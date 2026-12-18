//! Нормированная корреляция (NCC) эталона скольжением по зоне.
//!
//! Иконка баффа может встать в любую позицию ряда, а «использовал X» сдвигается по строке
//! из-за разной длины имени, поэтому эталон ищется по всей зоне, а не в одной точке.
//!
//! Основной метод — **zero-mean NCC** (аналог OpenCV `TM_CCOEFF_NORMED`, [`best_match`]).
//! Эксперимент на скриншотах из `data/` (см. `examples/ncc_risk.rs`) показал, что
//! `CrossCorrelationNormalized` из imageproc (без вычитания среднего, [`best_match_raw`])
//! на тёмном HUD даёт высокий счёт и на «пустой» зоне: разделение «есть/нет» было нулевым
//! или отрицательным, тогда как у zero-mean разрыв положительный.

use super::{curtain, Detection, Detector};
use image::imageops::FilterType;
use image::GrayImage;
use imageproc::template_matching::{find_extremes, match_template, MatchTemplateMethod};

/// Сырая NCC без вычитания среднего — `imageproc CrossCorrelationNormalized`.
/// Оставлена для сравнения в эксперименте `examples/ncc_risk.rs`; на тёмном HUD
/// даёт высокий счёт даже на пустой зоне, поэтому в детекторах не используется.
pub fn best_match_raw(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    if tpl.width() > zone.width() || tpl.height() > zone.height() || tpl.width() == 0 || tpl.height() == 0 {
        return (0.0, (0, 0));
    }
    let scores = match_template(zone, tpl, MatchTemplateMethod::CrossCorrelationNormalized);
    let ext = find_extremes(&scores);
    (ext.max_value.clamp(0.0, 1.0), ext.max_value_location)
}

/// Лучшее совпадение эталона в зоне: (счёт -1..1, левый верхний угол).
/// Zero-mean NCC — см. модульную документацию.
pub fn best_match(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    best_match_zero_mean(zone, tpl)
}

/// Zero-mean NCC (аналог OpenCV `TM_CCOEFF_NORMED`): из числителя и знаменателя
/// вычтены средние окна и эталона. На тёмном HUD ведёт себя заметно лучше
/// [`MatchTemplateMethod::CrossCorrelationNormalized`].
///
/// Считается через сырую корреляцию `CrossCorrelation` (Σ I·T по окну) плюс
/// summed-area tables окна для ΣI и ΣI² — O(1) на окно.
pub fn best_match_zero_mean(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    if tpl.width() > zone.width() || tpl.height() > zone.height() || tpl.width() == 0 || tpl.height() == 0 {
        return (0.0, (0, 0));
    }
    let cc = match_template(zone, tpl, MatchTemplateMethod::CrossCorrelation);
    let (tw, th) = (tpl.width() as usize, tpl.height() as usize);
    let n = (tw * th) as f64;
    let mut t_sum = 0f64;
    let mut t_sq = 0f64;
    for p in tpl.pixels() {
        let v = p[0] as f64;
        t_sum += v;
        t_sq += v * v;
    }
    let t_var = t_sq - t_sum * t_sum / n;
    if t_var <= 1e-6 {
        return (0.0, (0, 0));
    }
    let (zw, zh) = (zone.width() as usize, zone.height() as usize);
    let stride = zw + 1;
    let mut sat = vec![0f64; stride * (zh + 1)];
    let mut sat2 = vec![0f64; stride * (zh + 1)];
    for y in 0..zh {
        let mut row = 0f64;
        let mut row2 = 0f64;
        for x in 0..zw {
            let v = zone.get_pixel(x as u32, y as u32)[0] as f64;
            row += v;
            row2 += v * v;
            sat[(y + 1) * stride + x + 1] = sat[y * stride + x + 1] + row;
            sat2[(y + 1) * stride + x + 1] = sat2[y * stride + x + 1] + row2;
        }
    }
    let mut best = (f32::NEG_INFINITY, (0u32, 0u32));
    for y in 0..=(zh - th) {
        for x in 0..=(zw - tw) {
            let (x1, y1) = (x + tw, y + th);
            let s = sat[y1 * stride + x1] - sat[y * stride + x1] - sat[y1 * stride + x] + sat[y * stride + x];
            let s2 = sat2[y1 * stride + x1] - sat2[y * stride + x1] - sat2[y1 * stride + x] + sat2[y * stride + x];
            let i_var = s2 - s * s / n;
            if i_var <= 1e-6 {
                continue;
            }
            let num = cc.get_pixel(x as u32, y as u32)[0] as f64 - s * t_sum / n;
            let score = (num / (i_var * t_var).sqrt()) as f32;
            if score > best.0 {
                best = (score, (x as u32, y as u32));
            }
        }
    }
    if best.0.is_finite() { (best.0.clamp(-1.0, 1.0), best.1) } else { (0.0, (0, 0)) }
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

    #[test]
    fn zero_mean_finds_icon_anywhere_in_row() {
        let tpl = icon();
        let mut zone = GrayImage::from_pixel(120, 24, Luma([20]));
        image::imageops::overlay(&mut zone, &tpl, 77, 4);
        let (score, loc) = best_match_zero_mean(&zone, &tpl);
        assert!(score > 0.99, "score={score}");
        assert_eq!(loc, (77, 4));
    }

    #[test]
    fn raw_ncc_scores_high_on_flat_empty_zone_but_zero_mean_does_not() {
        // Главный риск из README: CrossCorrelationNormalized без вычитания среднего
        // на тёмной плоской зоне даёт высокий счёт даже без иконки.
        let flat = GrayImage::from_pixel(120, 24, Luma([20]));
        let (s_raw, _) = best_match_raw(&flat, &icon());
        let (s_zm, _) = best_match(&flat, &icon());
        assert!(s_raw > 0.7, "raw on flat zone = {s_raw}");
        assert_eq!(s_zm, 0.0, "zero-mean на плоской зоне = 0");
    }
}
