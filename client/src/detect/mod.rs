//! Детекторы. Нейросеть не нужна: иконки сидят в HUD и не зависят от камеры,
//! поэтому каждый триггер — сравнение маленькой зоны экрана с эталоном.
//!
//! | Признак              | Как находим                                              | Модуль     |
//! |----------------------|----------------------------------------------------------|------------|
//! | Баффы и дебаффы      | ZNCC по пирамиде + 3 полосы + цветовая проверка chroma   | [`ncc`]    |
//! | Остаток баффа        | 36 точек на кольце, где обрывается затемнение            | [`curtain`]|
//! | Оповещения           | тот же ZNCC + цветовая проверка по вырезке фразы         | [`ncc`]    |
//! | Свои скиллы          | средняя яркость ячейки против «готово»                   | [`skill`]  |

pub mod curtain;
pub mod ncc;
pub mod ocr;
pub mod presence;
pub mod skill;

use crate::capture::Frame;
use crate::config::{Profile, Roi, TriggerKind};
use crate::pipeline::Observation;
use anyhow::{Context, Result};
use image::{DynamicImage, GrayImage, RgbaImage};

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
    fn detect_rgba(&mut self, zone: &RgbaImage) -> Detection {
        let gray = DynamicImage::ImageRgba8(zone.clone()).into_luma8();
        self.detect(&gray)
    }
}

/// Детектор, привязанный к своей зоне экрана.
pub struct ZoneDetector {
    pub roi: Roi,
    /// Эталонное разрешение раскладки для масштабирования зоны баффа/скилла при
    /// другом разрешении кадра (например, скриншот 2086×1179 или монитор 1440p).
    pub ref_resolution: Option<(u32, u32)>,
    pub inner: Box<dyn Detector>,
}

impl ZoneDetector {
    pub fn observe(&mut self, frame: &Frame) -> (Observation, RgbaImage) {
        let mut zone = frame.crop_rgba(&self.roi);
        if let Some((rw, rh)) = self.ref_resolution {
            let (fw, fh) = (frame.width(), frame.height());
            if rw > 0 && rh > 0 && fw > 0 && fh > 0 {
                let dw = (fw as f32 / rw as f32 - 1.0).abs();
                let dh = (fh as f32 / rh as f32 - 1.0).abs();
                if dw > 0.02 || dh > 0.02 {
                    let (_, _, tw, th) = self.roi.to_pixels(rw, rh);
                    if tw > 0 && th > 0 && (zone.width() != tw || zone.height() != th) {
                        zone = image::imageops::resize(
                            &zone,
                            tw,
                            th,
                            image::imageops::FilterType::Triangle,
                        );
                    }
                }
            }
        }
        let d = self.inner.detect_rgba(&zone);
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
    Ok(image::open(path)
        .with_context(|| format!("эталон {}", path.display()))?
        .into_luma8())
}

pub fn load_rgba(path: &std::path::Path) -> Result<RgbaImage> {
    Ok(image::open(path)
        .with_context(|| format!("эталон {}", path.display()))?
        .into_rgba8())
}

/// Собирает детекторы для всех триггеров профиля, у которых есть зона и эталон.
pub fn build_detectors(profile: &Profile) -> Result<Vec<ZoneDetector>> {
    build_detectors_with(profile, ncc::Method::default())
}

/// То же с выбранным счётом совпадения (для сравнения NCC и ZNCC на записи).
pub fn build_detectors_with(profile: &Profile, method: ncc::Method) -> Result<Vec<ZoneDetector>> {
    let mut out = Vec::new();
    let ocr_cache = ocr::SharedOcrCache::new();
    let ocr_ready = ocr::is_available();
    for t in profile.triggers().filter(|t| t.is_detectable()) {
        let zone = t.zone.expect("is_detectable");
        let tpl_path = profile.safe_resolve_path(t.def.template.as_ref().expect("is_detectable"))?;
        let rgba_raw = load_rgba(&tpl_path)?;
        let rgba_tpl = ncc::rescale_rgba(&rgba_raw, zone.scale);
        let gray_tpl = DynamicImage::ImageRgba8(rgba_tpl.clone()).into_luma8();
        let inner: Box<dyn Detector> = match t.def.kind {
            TriggerKind::Alert => {
                // Для полупрозрачных текстовых баннеров цветовую проверку фона не применяем:
                // 3D-фон за текстом постоянно меняется. Если заданы `ocr_patterns` и доступен
                // Windows OCR — используем OCR с общим кэшем на кадр и ZNCC-резервом.
                let ncc_fallback: Box<dyn Detector> =
                    Box::new(ncc::NccDetector::new(&t.def.id, gray_tpl).with_method(method));
                if ocr_ready && !t.def.ocr_patterns.is_empty() {
                    Box::new(ocr::OcrAlertDetector::new(
                        &t.def.id,
                        t.def.ocr_patterns.clone(),
                        t.def.ocr_exclude.clone(),
                        t.def.banner_tint,
                        std::sync::Arc::clone(&ocr_cache),
                        ncc_fallback,
                    ))
                } else {
                    ncc_fallback
                }
            }
            TriggerKind::Buff => {
                let fresh = match &zone.fresh_template {
                    Some(p) => ncc::rescale(&load_gray(&profile.safe_resolve_path(p)?)?, zone.scale),
                    None => gray_tpl.clone(),
                };
                Box::new(
                    ncc::NccDetector::new(&t.def.id, gray_tpl)
                        .with_method(method)
                        .with_curtain(fresh)
                        .with_color_template(rgba_tpl),
                )
            }
            TriggerKind::Skill => {
                let mut d = skill::SkillDetector::new(&t.def.id, &gray_tpl);
                d.ratio = t.def.threshold;
                Box::new(d)
            }
            TriggerKind::Manual => continue,
        };
        let ref_resolution = match t.def.kind {
            TriggerKind::Buff | TriggerKind::Skill => {
                let [rw, rh] = profile.layout.layout.resolution;
                (rw > 0 && rh > 0).then_some((rw, rh))
            }
            TriggerKind::Alert | TriggerKind::Manual => None,
        };
        out.push(ZoneDetector {
            roi: zone.roi,
            ref_resolution,
            inner,
        });
    }
    Ok(out)
}
