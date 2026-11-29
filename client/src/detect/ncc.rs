//! Нормированная корреляция (NCC) эталона скольжением по зоне, через `imageproc`.
//!
//! Иконка баффа может встать в любую позицию ряда, а «использовал X» сдвигается по строке
//! из-за разной длины имени, поэтому эталон ищется по всей зоне, а не в одной точке.
//!
//! Внимание (проверить в M1): `CrossCorrelationNormalized` в imageproc — это NCC без вычитания
//! среднего. На тёмном HUD она может давать высокий счёт и на «пустой» зоне. Если разделение
//! «есть/нет» окажется плохим (см. открытый вопрос про маленькие иконки), заменить на
//! zero-mean NCC (аналог TM_CCOEFF_NORMED) — интерфейс [`best_match`] не меняется.

use super::{curtain, Detection, Detector};
use image::imageops::FilterType;
use image::GrayImage;
use imageproc::template_matching::{find_extremes, match_template, MatchTemplateMethod};

/// Лучшее совпадение эталона в зоне: (счёт 0..1, левый верхний угол).
pub fn best_match(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    if tpl.width() > zone.width() || tpl.height() > zone.height() || tpl.width() == 0 || tpl.height() == 0 {
        return (0.0, (0, 0));
    }
    let scores = match_template(zone, tpl, MatchTemplateMethod::CrossCorrelationNormalized);
    let ext = find_extremes(&scores);
    (ext.max_value.clamp(0.0, 1.0), ext.max_value_location)
}

pub fn rescale(img: &GrayImage, scale: f32) -> GrayImage {
    if (scale - 1.0).abs() < 1e-3 {
        return img.clone();
    }
    let w = ((img.width() as f32 * scale).round() as u32).max(1);
    let h = ((img.height() as f32 * scale).round() as u32).max(1);
    image::imageops::resize(img, w, h, FilterType::Triangle)
}

/// Подбор масштаба при калибровке: 0,8–1,25 с шагом 0,05. Результат пишется в раскладку,
/// на каждом кадре не перебирается.
pub fn best_scale(zone: &GrayImage, tpl: &GrayImage) -> (f32, f32) {
    let mut best = (1.0, 0.0);
    for i in 0..=9 {
        let s = 0.80 + 0.05 * i as f32;
        let (score, _) = best_match(zone, &rescale(tpl, s));
        if score > best.1 {
            best = (s, score);
        }
    }
    best
}

pub struct NccDetector {
    id: String,
    tpl: GrayImage,
    /// Для баффа: «свежая» иконка без шторки, для чтения остатка.
    fresh: Option<GrayImage>,
}

impl NccDetector {
    pub fn new(id: &str, tpl: GrayImage) -> Self {
        Self { id: id.to_string(), tpl, fresh: None }
    }

    pub fn with_curtain(mut self, fresh: GrayImage) -> Self {
        self.fresh = Some(fresh);
        self
    }
}

impl Detector for NccDetector {
    fn trigger_id(&self) -> &str {
        &self.id
    }

    fn detect(&mut self, zone: &GrayImage) -> Detection {
        let (confidence, loc) = best_match(zone, &self.tpl);
        let elapsed_frac = self.fresh.as_ref().map(|fresh| {
            let icon = image::imageops::crop_imm(zone, loc.0, loc.1, fresh.width(), fresh.height()).to_image();
            curtain::elapsed_fraction(&icon, fresh)
        });
        Detection { confidence, location: Some(loc), elapsed_frac }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    /// Синтетическая «иконка»: шахматка 8×8, чтобы у NCC был узор.
    fn icon() -> GrayImage {
        GrayImage::from_fn(16, 16, |x, y| Luma([if (x / 4 + y / 4) % 2 == 0 { 230 } else { 40 }]))
    }

    #[test]
    fn finds_icon_anywhere_in_row() {
        let tpl = icon();
        let mut zone = GrayImage::from_pixel(120, 24, Luma([20]));
        image::imageops::overlay(&mut zone, &tpl, 77, 4);
        let (score, loc) = best_match(&zone, &tpl);
        assert!(score > 0.99, "score={score}");
        assert_eq!(loc, (77, 4));
    }

    #[test]
    fn template_bigger_than_zone_is_zero() {
        let (s, _) = best_match(&GrayImage::new(8, 8), &icon());
        assert_eq!(s, 0.0);
    }
}
