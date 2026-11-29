//! Личная раскладка: только зоны, потому что HUD у каждого настроен по-своему.
//! Создаётся калибровкой в GUI, руками её писать не нужно.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    pub layout: LayoutMeta,
    #[serde(rename = "zone", default)]
    pub zones: Vec<Zone>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutMeta {
    pub resolution: [u32; 2],
    #[serde(default = "one")]
    pub ui_scale: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zone {
    /// id триггера из пака.
    pub trigger: String,
    pub roi: Roi,
    /// Масштаб эталона, подобранный при калибровке (0,8–1,25). Не перебирается на каждом кадре.
    #[serde(default = "one")]
    pub scale: f32,
    /// Для `buff`: эталон «свежей» иконки без шторки, снятый этим игроком (необязательно).
    #[serde(default)]
    pub fresh_template: Option<std::path::PathBuf>,
}

/// Прямоугольник `x1, y1, x2, y2` в долях экрана.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Roi(pub [f32; 4]);

impl Roi {
    /// Перевод в пиксели: `(x, y, w, h)` с обрезкой по краю кадра.
    pub fn to_pixels(&self, frame_w: u32, frame_h: u32) -> (u32, u32, u32, u32) {
        let [x1, y1, x2, y2] = self.0;
        let cl = |v: f32| v.clamp(0.0, 1.0);
        let px = |v: f32, n: u32| (cl(v) * n as f32).round() as u32;
        let (ax, bx) = (px(x1.min(x2), frame_w), px(x1.max(x2), frame_w));
        let (ay, by) = (px(y1.min(y2), frame_h), px(y1.max(y2), frame_h));
        (ax, ay, (bx - ax).max(1), (by - ay).max(1))
    }
}

fn one() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roi_to_pixels() {
        let r = Roi([0.02, 0.62, 0.30, 0.78]);
        let (x, y, w, h) = r.to_pixels(2560, 1440);
        assert_eq!((x, y), (51, 893));
        assert_eq!((w, h), (717, 230));
    }

    #[test]
    fn roi_is_clamped_and_normalized() {
        let r = Roi([1.2, 0.5, 0.9, -0.1]);
        let (x, y, w, h) = r.to_pixels(1000, 1000);
        assert_eq!((x, y, w, h), (900, 0, 100, 500));
    }
}
