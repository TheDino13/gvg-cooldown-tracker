//! Обвязка синтетического прогона: профиль из эталонов опорного кадра, калибровка масштаба,
//! источник кадров в памяти и запись кадров на диск для `--replay`.

#![allow(dead_code)]

use super::synth::{self, RenderCfg, Renderer, Scenario};
use gvg_tracker::capture::{Frame, FrameSource};
use gvg_tracker::config::{Profile, TriggerKind};
use gvg_tracker::detect::{load_gray, ncc};
use std::path::{Path, PathBuf};

pub fn synthetic_pack() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles/synthetic/pack.toml")
}

/// Папка профиля под разрешение `cfg`: синтетический пак, эталоны с опорного кадра 2560×1440,
/// раскладка с зонами из геометрии и масштабом, подобранным на калибровочном кадре.
pub fn build_profile(dir: &Path, cfg: &RenderCfg) -> Profile {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::copy(synthetic_pack(), dir.join("pack.toml")).unwrap();
    synth::write_templates(dir);
    std::fs::write(dir.join("layout.toml"), synth::layout_toml(cfg, &[])).unwrap();
    let profile = Profile::load(dir).unwrap();

    // Калибровка: на кадре этого игрока (с его шумом и сжатием) подобрать масштаб эталона.
    let r = Renderer::new(*cfg);
    let frame = Frame { image: r.render(&synth::calibration_scene(), 0.0, 999), captured_at: 0.0 };
    let mut scales: Vec<(&str, f32)> = Vec::new();
    for t in profile.triggers().filter(|t| t.is_detectable()) {
        if !matches!(t.def.kind, TriggerKind::Alert | TriggerKind::Buff) {
            continue;
        }
        let zone = frame.crop_gray(&t.zone.unwrap().roi);
        let tpl = load_gray(&profile.resolve_path(t.def.template.as_ref().unwrap())).unwrap();
        let (s, _) = ncc::best_scale(&zone, &tpl);
        scales.push((leak(&t.def.id), s));
    }
    std::fs::write(dir.join("layout.toml"), synth::layout_toml(cfg, &scales)).unwrap();
    Profile::load(dir).unwrap()
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// Сценарий как источник кадров, без диска.
pub struct SynthSource {
    pub renderer: Renderer,
    pub scenario: Scenario,
    pub pos: usize,
}

impl SynthSource {
    pub fn new(cfg: RenderCfg, scenario: Scenario) -> Self {
        Self { renderer: Renderer::new(cfg), scenario, pos: 0 }
    }
}

impl FrameSource for SynthSource {
    fn next_frame(&mut self) -> anyhow::Result<Option<Frame>> {
        if self.pos >= self.scenario.frames() {
            return Ok(None);
        }
        let t = self.pos as f64 / self.scenario.fps;
        let image = self.renderer.render(&self.scenario, t, self.pos as u64);
        self.pos += 1;
        Ok(Some(Frame { image, captured_at: t }))
    }
}

/// Кадры в PNG + `expected.toml`, как будет выглядеть настоящая запись (`ffmpeg -vf fps=5`).
pub fn write_frames(dir: &Path, cfg: RenderCfg, scenario: &Scenario) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("expected.toml"), scenario.expected_toml()).unwrap();
    let mut src = SynthSource::new(cfg, scenario.clone());
    let mut i = 0;
    while let Some(f) = src.next_frame().unwrap() {
        f.image.save(dir.join(format!("frame_{i:05}.png"))).unwrap();
        i += 1;
    }
}
