//! Личная раскладка: зоны и компактный overlay, потому что HUD у каждого настроен по-своему.
//! Зоны создаются калибровкой в GUI, руками их писать не нужно.

use serde::{Deserialize, Serialize};

pub const MIN_OVERLAY_SCALE: f32 = 0.70;
pub const MAX_OVERLAY_SCALE: f32 = 1.60;
pub const MIN_OVERLAY_OPACITY: f32 = 0.20;
pub const MAX_OVERLAY_OPACITY: f32 = 1.0;
pub const DEFAULT_OVERLAY_OPACITY: f32 = 0.90;
pub(crate) const OVERLAY_STRIP_VERSION: u32 = 2;

const fn current_strip_version() -> u32 {
    OVERLAY_STRIP_VERSION
}

fn clean_overlay_scale(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_OVERLAY_SCALE, MAX_OVERLAY_SCALE)
    } else {
        1.0
    }
}

fn clean_overlay_opacity(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_OVERLAY_OPACITY, MAX_OVERLAY_OPACITY)
    } else {
        DEFAULT_OVERLAY_OPACITY
    }
}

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

    fn scaled_about_center(self, factor: f32, fallback: Self) -> Self {
        let old = self.sanitized(fallback);
        let w = (old.w * factor).clamp(0.05, 1.0);
        let h = (old.h * factor).clamp(0.05, 1.0);
        let center_x = old.x + old.w * 0.5;
        let center_y = old.y + old.h * 0.5;
        Self {
            x: (center_x - w * 0.5).clamp(0.0, (1.0 - w).max(0.0)),
            y: (center_y - h * 0.5).clamp(0.0, (1.0 - h).max(0.0)),
            w,
            h,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayLayout {
    pub enabled: bool,
    pub edit_hotkey: String,
    /// Личный множитель к автоматическому масштабу от высоты/DPI монитора.
    pub scale: f32,
    /// Общая непрозрачность обоих overlay-окон: 0.20–1.0 (20–100%).
    pub opacity: f32,
    /// Версия geometry strip; нужна только для одноразовых миграций личной раскладки.
    #[serde(default = "current_strip_version")]
    pub strip_version: u32,
    pub chips: OverlayRect,
    pub toasts: OverlayRect,
}

impl Default for OverlayLayout {
    fn default() -> Self {
        Self {
            enabled: false,
            edit_hotkey: "ctrl+alt+w".into(),
            scale: 1.0,
            opacity: DEFAULT_OVERLAY_OPACITY,
            strip_version: current_strip_version(),
            // Вертикальный strip: шесть карточек по 48 px помещаются без прокрутки на Full HD.
            chips: OverlayRect::new(0.015, 0.27, 0.20, 0.28),
            // Правый край: 0.72 + 0.25 = 0.97, то есть отступ 3%.
            toasts: OverlayRect::new(0.72, 0.54, 0.25, 0.18),
        }
    }
}

impl OverlayLayout {
    pub fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        self.scale = clean_overlay_scale(self.scale);
        self.opacity = clean_overlay_opacity(self.opacity);
        self.strip_version = current_strip_version();
        self.chips = self.chips.sanitized(defaults.chips);
        self.toasts = self.toasts.sanitized(defaults.toasts);
        self
    }

    /// Меняет личный масштаб, размеры обоих блоков — вокруг их центров и без ухода за экран.
    pub fn with_scale(&self, scale: f32) -> Self {
        let old_scale = clean_overlay_scale(self.scale);
        let new_scale = clean_overlay_scale(scale);
        if (new_scale - old_scale).abs() < f32::EPSILON {
            return self.clone().sanitized();
        }
        let factor = new_scale / old_scale;
        let defaults = Self::default();
        let mut scaled = self.clone();
        scaled.scale = new_scale;
        scaled.chips = scaled.chips.scaled_about_center(factor, defaults.chips);
        scaled.toasts = scaled.toasts.scaled_about_center(factor, defaults.toasts);
        scaled.sanitized()
    }

    /// Меняет только общую непрозрачность; геометрия и масштаб остаются нетронутыми.
    pub fn with_opacity(&self, opacity: f32) -> Self {
        let mut changed = self.clone();
        changed.opacity = clean_overlay_opacity(opacity);
        changed.sanitized()
    }

    /// Сбрасывает позиции, размеры, масштаб и непрозрачность к значениям по умолчанию,
    /// сохраняя флаг включения и горячую клавишу.
    pub fn reset_appearance(&self) -> Self {
        Self {
            enabled: self.enabled,
            edit_hotkey: self.edit_hotkey.clone(),
            ..Self::default()
        }
        .sanitized()
    }

    /// Одноразовый возврат широкого ряда к вертикальному strip. Позиция и scale сохраняются.
    pub(crate) fn migrated_vertical_strip(mut self) -> Self {
        let defaults = Self::default();
        let old = self.chips.sanitized(defaults.chips);
        let scale = clean_overlay_scale(self.scale);
        let w = (defaults.chips.w * scale).clamp(0.05, 1.0);
        let h = (defaults.chips.h * scale).clamp(0.05, 1.0);
        self.chips = OverlayRect {
            x: old.x.clamp(0.0, 1.0 - w),
            y: old.y.clamp(0.0, 1.0 - h),
            w,
            h,
        };
        self.sanitized()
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
        assert_eq!(overlay.scale, 1.0);
        assert_eq!(overlay.opacity, DEFAULT_OVERLAY_OPACITY);
        assert_eq!(overlay.strip_version, OVERLAY_STRIP_VERSION);
        assert_eq!(overlay.chips, OverlayRect::new(0.015, 0.27, 0.20, 0.28));
        assert!((overlay.toasts.x + overlay.toasts.w - 0.97).abs() < 0.0001);
        assert_eq!(overlay.toasts.y, 0.54);
    }

    #[test]
    fn personal_scale_resizes_both_blocks_and_stays_on_screen() {
        let base = OverlayLayout {
            chips: OverlayRect::new(0.20, 0.30, 0.40, 0.10),
            toasts: OverlayRect::new(0.60, 0.50, 0.20, 0.10),
            ..Default::default()
        };
        let scaled = base.with_scale(1.25);
        assert_eq!(scaled.scale, 1.25);
        assert!((scaled.chips.w - base.chips.w * 1.25).abs() < 0.0001);
        assert!((scaled.chips.h - base.chips.h * 1.25).abs() < 0.0001);
        assert!((scaled.toasts.w - base.toasts.w * 1.25).abs() < 0.0001);
        assert!((scaled.toasts.h - base.toasts.h * 1.25).abs() < 0.0001);
        assert!((scaled.chips.x + scaled.chips.w * 0.5 - 0.40).abs() < 0.0001);
        assert!((scaled.toasts.y + scaled.toasts.h * 0.5 - 0.55).abs() < 0.0001);

        let restored = scaled.with_scale(1.0);
        assert!((restored.chips.w - base.chips.w).abs() < 0.0001);
        assert!((restored.toasts.h - base.toasts.h).abs() < 0.0001);

        let large = base.with_scale(100.0);
        assert_eq!(large.scale, MAX_OVERLAY_SCALE);
        for rect in [large.chips, large.toasts] {
            assert!(rect.x >= 0.0 && rect.y >= 0.0);
            assert!(rect.x + rect.w <= 1.0001);
            assert!(rect.y + rect.h <= 1.0001);
        }
        assert_eq!(
            OverlayLayout {
                scale: f32::NAN,
                ..Default::default()
            }
            .sanitized()
            .scale,
            1.0
        );
        assert_eq!(
            OverlayLayout {
                scale: 0.01,
                ..Default::default()
            }
            .sanitized()
            .scale,
            MIN_OVERLAY_SCALE
        );
    }

    #[test]
    fn opacity_is_clamped_and_does_not_change_geometry_or_scale() {
        let base = OverlayLayout {
            scale: 0.85,
            chips: OverlayRect::new(0.10, 0.20, 0.30, 0.40),
            toasts: OverlayRect::new(0.50, 0.60, 0.20, 0.10),
            ..Default::default()
        };
        let changed = base.with_opacity(0.55);
        assert_eq!(changed.opacity, 0.55);
        assert_eq!(changed.scale, base.scale);
        assert_eq!(changed.chips, base.chips);
        assert_eq!(changed.toasts, base.toasts);
        assert_eq!(base.with_opacity(0.01).opacity, MIN_OVERLAY_OPACITY);
        assert_eq!(base.with_opacity(2.0).opacity, MAX_OVERLAY_OPACITY);
        assert_eq!(
            base.with_opacity(f32::NAN).opacity,
            DEFAULT_OVERLAY_OPACITY
        );
        let legacy: OverlayLayout = toml::from_str("scale = 0.85\n").unwrap();
        assert_eq!(legacy.opacity, DEFAULT_OVERLAY_OPACITY);
    }

    #[test]
    fn horizontal_row_migration_restores_vertical_strip() {
        let old = OverlayLayout {
            scale: 0.85,
            chips: OverlayRect::new(0.14, 0.55, 0.51, 0.065),
            toasts: OverlayRect::new(0.70, 0.40, 0.20, 0.15),
            ..Default::default()
        };
        let migrated = old.clone().migrated_vertical_strip();
        let defaults = OverlayLayout::default();
        assert!((migrated.chips.w - defaults.chips.w * old.scale).abs() < 0.0001);
        assert!((migrated.chips.h - defaults.chips.h * old.scale).abs() < 0.0001);
        assert_eq!(migrated.chips.x, old.chips.x);
        assert_eq!(migrated.chips.y, old.chips.y);
        assert_eq!(migrated.scale, old.scale);
        assert_eq!(migrated.strip_version, OVERLAY_STRIP_VERSION);
        assert_eq!(migrated.toasts, old.toasts);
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
