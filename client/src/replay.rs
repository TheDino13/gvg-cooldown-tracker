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
use crate::pipeline::Pipeline;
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
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.missed.is_empty() && self.false_positives.is_empty()
    }
}

pub fn run(profile: &Profile, frames_dir: &Path, fps: f64) -> Result<Report> {
    let mut src = DirSource::open(frames_dir, fps)?;
    let mut detectors = build_detectors(profile)?;
    let mut pipeline = Pipeline::new(profile, "replay");
    let mut report = Report::default();
    while let Some(frame) = src.next_frame()? {
        report.frames += 1;
        for d in &mut detectors {
            let (obs, _zone) = d.observe(&frame);
            if let Some(e) = pipeline.feed(&obs).event {
                report.fired.push((e.trigger, e.observed_at));
            }
        }
    }
    let expected_path = frames_dir.join("expected.toml");
    if expected_path.exists() {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            event: Vec<Expected>,
        }
        let f: File = toml::from_str(&std::fs::read_to_string(expected_path)?)?;
        score(&mut report, f.event);
    }
    Ok(report)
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
