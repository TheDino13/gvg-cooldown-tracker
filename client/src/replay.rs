//! Режим `--replay <папка кадров>`: прогоняет кадры записи GvG (`ffmpeg -vf fps=5`)
//! через тот же конвейер и считает пропущенные и ложные события.
//!
//! Допущение: разметка лежит рядом с кадрами в `expected.toml`:
//! ```toml
//! [[event]]
//! trigger = "boss_spawn"
//! at_s = 312.4      # секунды от начала записи
//! ```
//! Событие засчитано, если сработало в окне ±[`MATCH_WINDOW_S`] от разметки.

use crate::capture::{replay::DirSource, FrameSource};
use crate::config::Profile;
use crate::detect::build_detectors;
use crate::pipeline::{Observation, Pipeline};
use anyhow::Result;
use serde::Deserialize;
use std::path::Path;

pub const MATCH_WINDOW_S: f64 = 2.0;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Expected {
    pub trigger: String,
    pub at_s: f64,
}

#[derive(Debug, Default)]
pub struct Report {
    pub frames: usize,
    pub fired: Vec<(String, f64)>,
    pub missed: Vec<Expected>,
    pub false_positives: Vec<(String, f64)>,
    /// Все наблюдения детекторов по кадрам: из них считается запас по порогу.
    pub trace: Vec<Observation>,
}

/// Запас по порогу одного триггера на размеченной записи.
#[derive(Debug, Clone, PartialEq)]
pub struct Margin {
    pub trigger: String,
    /// Худший из пиков уверенности у размеченных событий (окно `[at_s, at_s + MATCH_WINDOW_S]`).
    pub weakest_hit: Option<f32>,
    /// Лучшая уверенность вдали от событий (дальше локаута после разметки).
    pub strongest_miss: Option<f32>,
    pub threshold: f32,
}

impl Margin {
    /// Сколько можно сдвинуть порог в каждую сторону: (до пропуска, до ложного).
    pub fn slack(&self) -> (Option<f32>, Option<f32>) {
        (self.weakest_hit.map(|h| h - self.threshold), self.strongest_miss.map(|m| self.threshold - m))
    }
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.missed.is_empty() && self.false_positives.is_empty()
    }
}

pub fn run(profile: &Profile, frames_dir: &Path, fps: f64) -> Result<Report> {
    let mut src = DirSource::open(frames_dir, fps)?;
    let expected = load_expected(frames_dir)?;
    run_source(profile, &mut src, expected)
}

/// `expected.toml` рядом с кадрами, если есть.
pub fn load_expected(frames_dir: &Path) -> Result<Option<Vec<Expected>>> {
    let path = frames_dir.join("expected.toml");
    if !path.exists() {
        return Ok(None);
    }
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        event: Vec<Expected>,
    }
    let f: File = toml::from_str(&std::fs::read_to_string(path)?)?;
    Ok(Some(f.event))
}

/// Прогон любого источника кадров (папка, синтетика в памяти) через детекторы и конвейер.
pub fn run_source(profile: &Profile, src: &mut dyn FrameSource, expected: Option<Vec<Expected>>) -> Result<Report> {
    run_detectors(profile, build_detectors(profile)?, src, expected)
}

pub fn run_detectors(
    profile: &Profile,
    mut detectors: Vec<crate::detect::ZoneDetector>,
    src: &mut dyn FrameSource,
    expected: Option<Vec<Expected>>,
) -> Result<Report> {
    let mut pipeline = Pipeline::new(profile, "replay");
    let mut report = Report::default();
    while let Some(frame) = src.next_frame()? {
        report.frames += 1;
        for d in &mut detectors {
            let (obs, _zone) = d.observe(&frame);
            if let Some(e) = pipeline.feed(&obs).event {
                report.fired.push((e.trigger, e.observed_at));
            }
            report.trace.push(obs);
        }
    }
    if let Some(expected) = expected {
        score(&mut report, expected);
    }
    Ok(report)
}

/// Запас по порогу для каждого триггера с разметкой. Работает и на настоящем датасете:
/// показывает, насколько пики у событий выше порога и насколько фон ниже него.
pub fn margins(profile: &Profile, report: &Report, expected: &[Expected]) -> Vec<Margin> {
    let mut out = Vec::new();
    for def in &profile.pack.triggers {
        let marks: Vec<f64> = expected.iter().filter(|e| e.trigger == def.id).map(|e| e.at_s).collect();
        let obs: Vec<&Observation> = report.trace.iter().filter(|o| o.trigger == def.id).collect();
        if obs.is_empty() {
            continue;
        }
        let hold = (def.lockout_s as f64).max(MATCH_WINDOW_S);
        let mut weakest_hit: Option<f32> = None;
        for at in &marks {
            let peak = obs
                .iter()
                .filter(|o| o.at >= *at - 0.5 && o.at <= at + MATCH_WINDOW_S)
                .map(|o| o.confidence)
                .fold(None, |m: Option<f32>, c| Some(m.map_or(c, |m| m.max(c))));
            if let Some(p) = peak {
                weakest_hit = Some(weakest_hit.map_or(p, |w| w.min(p)));
            }
        }
        let strongest_miss = obs
            .iter()
            .filter(|o| !marks.iter().any(|at| o.at >= at - MATCH_WINDOW_S && o.at <= at + hold))
            .map(|o| o.confidence)
            .fold(None, |m: Option<f32>, c| Some(m.map_or(c, |m| m.max(c))));
        out.push(Margin { trigger: def.id.clone(), weakest_hit, strongest_miss, threshold: def.threshold });
    }
    out
}

/// Сопоставление сработавших событий с разметкой (жадно, по ближайшему).
pub fn score(report: &mut Report, expected: Vec<Expected>) {
    let mut used = vec![false; report.fired.len()];
    for exp in expected {
        let hit = report
            .fired
            .iter()
            .enumerate()
            .filter(|(i, (t, at))| !used[*i] && *t == exp.trigger && (at - exp.at_s).abs() <= MATCH_WINDOW_S)
            .min_by(|a, b| (a.1 .1 - exp.at_s).abs().total_cmp(&(b.1 .1 - exp.at_s).abs()))
            .map(|(i, _)| i);
        match hit {
            Some(i) => used[i] = true,
            None => report.missed.push(exp),
        }
    }
    report.false_positives =
        report.fired.iter().zip(&used).filter(|(_, u)| !**u).map(|(f, _)| f.clone()).collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoring() {
        let mut r = Report {
            fired: vec![("boss".into(), 10.0), ("boss".into(), 50.0), ("hc".into(), 20.5)],
            ..Default::default()
        };
        score(
            &mut r,
            vec![
                Expected { trigger: "boss".into(), at_s: 11.0 },
                Expected { trigger: "hc".into(), at_s: 20.0 },
                Expected { trigger: "hc".into(), at_s: 90.0 },
            ],
        );
        assert_eq!(r.missed, vec![Expected { trigger: "hc".into(), at_s: 90.0 }]);
        assert_eq!(r.false_positives, vec![("boss".to_string(), 50.0)]);
    }
}
