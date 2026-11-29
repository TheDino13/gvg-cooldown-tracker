//! Детекторы. Нейросеть не нужна: иконки сидят в HUD и не зависят от камеры,
//! поэтому каждый триггер — сравнение маленькой зоны экрана с эталоном.
//!
//! | Признак              | Как находим                                   | Модуль     |
//! |----------------------|-----------------------------------------------|------------|
//! | Баффы и дебаффы      | NCC эталона скольжением по зоне ряда, в сером | [`ncc`]    |
//! | Остаток баффа        | 36 точек на кольце, где обрывается затемнение | [`curtain`]|
//! | Оповещения           | тот же NCC по вырезке фразы                   | [`ncc`]    |
//! | Свои скиллы          | средняя яркость ячейки против «готово»        | [`skill`]  |

pub mod curtain;
pub mod ncc;
pub mod skill;

use crate::capture::Frame;
use crate::config::{Profile, Roi, TriggerKind};
use crate::pipeline::Observation;
use anyhow::{Context, Result};
use image::GrayImage;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Detection {
    /// 0..1, сравнивается с порогом триггера.
    pub confidence: f32,
    /// Левый верхний угол найденного эталона внутри зоны.
    pub location: Option<(u32, u32)>,
    /// Для баффа: прошедшая доля отката по шторке.
    pub elapsed_frac: Option<f32>,
}

pub trait Detector: Send {
    fn trigger_id(&self) -> &str;
    fn detect(&mut self, zone: &GrayImage) -> Detection;
}

/// Детектор, привязанный к своей зоне экрана.
pub struct ZoneDetector {
    pub roi: Roi,
    pub inner: Box<dyn Detector>,
}

impl ZoneDetector {
    pub fn observe(&mut self, frame: &Frame) -> (Observation, GrayImage) {
        let zone = frame.crop_gray(&self.roi);
        let d = self.inner.detect(&zone);
        let obs = Observation {
            trigger: self.inner.trigger_id().to_string(),
            confidence: d.confidence,
            at: frame.captured_at,
            elapsed_frac: d.elapsed_frac,
        };
        (obs, zone)
    }
}

pub fn load_gray(path: &std::path::Path) -> Result<GrayImage> {
    Ok(image::open(path).with_context(|| format!("эталон {}", path.display()))?.into_luma8())
}

/// Собирает детекторы для всех триггеров профиля, у которых есть зона и эталон.
pub fn build_detectors(profile: &Profile) -> Result<Vec<ZoneDetector>> {
    build_detectors_with(profile, ncc::Method::default())
}

/// То же с выбранным счётом совпадения (для сравнения NCC и ZNCC на записи).
pub fn build_detectors_with(profile: &Profile, method: ncc::Method) -> Result<Vec<ZoneDetector>> {
    let mut out = Vec::new();
    for t in profile.triggers().filter(|t| t.is_detectable()) {
        let zone = t.zone.expect("is_detectable");
        let tpl_path = profile.resolve_path(t.def.template.as_ref().expect("is_detectable"));
        let tpl = ncc::rescale(&load_gray(&tpl_path)?, zone.scale);
        let inner: Box<dyn Detector> = match t.def.kind {
            TriggerKind::Alert => {
                Box::new(ncc::NccDetector::new(&t.def.id, tpl).with_method(method))
            }
            TriggerKind::Buff => {
                let fresh = match &zone.fresh_template {
                    Some(p) => ncc::rescale(&load_gray(&profile.resolve_path(p))?, zone.scale),
                    None => tpl.clone(),
                };
                Box::new(ncc::NccDetector::new(&t.def.id, tpl).with_method(method).with_curtain(fresh))
            }
            TriggerKind::Skill => {
                let mut d = skill::SkillDetector::new(&t.def.id, &tpl);
                d.ratio = t.def.threshold;
                Box::new(d)
            }
            TriggerKind::Manual => continue,
        };
        out.push(ZoneDetector { roi: zone.roi, inner });
    }
    Ok(out)
}
