//! Личная раскладка: зоны и компактный overlay, потому что HUD у каждого настроен по-своему.
//! Зоны создаются калибровкой в GUI, руками их писать не нужно.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OverlayRect {
    /// Доли рабочей области монитора: x/y — левый верхний угол, w/h — размер.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl OverlayRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(crate) fn sanitized(self, fallback: Self) -> Self {
        let finite = |value: f32, default: f32| {
            if value.is_finite() { value } else { default }
        };
        Self {
            x: finite(self.x, fallback.x).clamp(-1.0, 2.0),
            y: finite(self.y, fallback.y).clamp(-1.0, 2.0),
            w: finite(self.w, fallback.w).clamp(0.05, 1.0),
            h: finite(self.h, fallback.h).clamp(0.05, 1.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayLayout {
    pub enabled: bool,
    pub edit_hotkey: String,
    pub chips: OverlayRect,
    pub toasts: OverlayRect,
}

impl Default for OverlayLayout {
    fn default() -> Self {
        Self {
            enabled: false,
            edit_hotkey: "ctrl+alt+w".into(),
            chips: OverlayRect::new(0.015, 0.29, 0.20, 0.21),
            // Правый край: 0.72 + 0.25 = 0.97, то есть отступ 3%.
            toasts: OverlayRect::new(0.72, 0.54, 0.25, 0.18),
        }
    }
}

impl OverlayLayout {
    pub fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        self.chips = self.chips.sanitized(defaults.chips);
        self.toasts = self.toasts.sanitized(defaults.toasts);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layout {
    pub layout: LayoutMeta,
    #[serde(rename = "zone", default)]
    pub zones: Vec<Zone>,
    #[serde(default)]
    pub overlay: OverlayLayout,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            layout: LayoutMeta {
                resolution: [1920, 1080],
                ui_scale: 1.0,
            },
            zones: Vec::new(),
            overlay: OverlayLayout::default(),
        }
    }
}

impl Layout {
    pub fn sanitized(mut self) -> Self {
        self.overlay = self.overlay.sanitized();
        self
    }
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
    /// Масштаб эталона, подобранный при калибровке (0,5–1,5). Не перебирается на каждом кадре.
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

    #[test]
    fn overlay_defaults_are_disabled_and_normalized() {
        let overlay = OverlayLayout::default();
        assert!(!overlay.enabled);
        assert_eq!(overlay.edit_hotkey, "ctrl+alt+w");
        assert_eq!(overlay.chips, OverlayRect::new(0.015, 0.29, 0.20, 0.21));
        assert!((overlay.toasts.x + overlay.toasts.w - 0.97).abs() < 0.0001);
        assert_eq!(overlay.toasts.y, 0.54);
    }

    #[test]
    fn missing_overlay_uses_defaults_and_invalid_geometry_is_sanitized() {
        let layout: Layout = toml::from_str("[layout]\nresolution = [1920, 1080]\n").unwrap();
        assert!(!layout.overlay.enabled);

        let overlay = OverlayLayout {
            chips: OverlayRect::new(f32::NAN, -50.0, 0.0, 50.0),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(overlay.chips.x, OverlayLayout::default().chips.x);
        assert_eq!(overlay.chips.y, -1.0);
        assert_eq!(overlay.chips.w, 0.05);
        assert_eq!(overlay.chips.h, 1.0);
    }
}
