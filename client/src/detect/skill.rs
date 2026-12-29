//! Свои скиллы: средняя яркость ячейки против эталона «готово». Шторка отката темнее.
//! Стоит микросекунды. Этап M2.
//!
//! `confidence` = текущая яркость / яркость «готово». Ячейка «на откате», когда
//! `confidence` < порога триггера. Событие (старт таймера) — переход готово → откат,
//! поэтому детектор выдаёт 1.0 ровно на кадрах сразу после перехода, а дальше 0.

use super::{Detection, Detector};
use image::GrayImage;

pub fn mean(img: &GrayImage) -> f32 {
    let n = (img.width() * img.height()).max(1) as f32;
    img.pixels().map(|p| p[0] as f32).sum::<f32>() / n
}

pub struct SkillDetector {
    id: String,
    ready_mean: f32,
    /// Порог доли яркости (берётся из `threshold` триггера при сборке; по умолчанию 0,8).
    pub ratio: f32,
    was_ready: bool,
}

impl SkillDetector {
    pub fn new(id: &str, ready_tpl: &GrayImage) -> Self {
        Self { id: id.to_string(), ready_mean: mean(ready_tpl).max(1.0), ratio: 0.8, was_ready: true }
    }

    pub fn brightness_ratio(&self, cell: &GrayImage) -> f32 {
        mean(cell) / self.ready_mean
    }
}

impl Detector for SkillDetector {
    fn trigger_id(&self) -> &str {
        &self.id
    }

    fn detect(&mut self, cell: &GrayImage) -> Detection {
        let ready = self.brightness_ratio(cell) >= self.ratio;
        let went_on_cooldown = self.was_ready && !ready;
        self.was_ready = ready;
        // TODO(M2): долю отката тоже можно читать по шторке, как у баффов.
        Detection { confidence: if went_on_cooldown { 1.0 } else { 0.0 }, location: None, elapsed_frac: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    #[test]
    fn fires_once_on_ready_to_cooldown() {
        let ready = GrayImage::from_pixel(10, 10, Luma([200]));
        let cd = GrayImage::from_pixel(10, 10, Luma([80]));
        let mut d = SkillDetector::new("s", &ready);
        assert_eq!(d.detect(&ready).confidence, 0.0);
        assert_eq!(d.detect(&cd).confidence, 1.0);
        assert_eq!(d.detect(&cd).confidence, 0.0);
        assert_eq!(d.detect(&ready).confidence, 0.0);
    }
}
