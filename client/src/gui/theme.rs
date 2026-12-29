//! Общие semantic-цвета главного окна и overlay.
//! Контраст зафиксирован тестами, чтобы декоративные изменения не ухудшали читаемость.

use crate::config::{TriggerCategory, TriggerSide};
use eframe::egui::Color32;

pub(crate) const BACKGROUND: Color32 = Color32::from_rgb(11, 15, 25);
pub(crate) const SURFACE: Color32 = Color32::from_rgb(19, 25, 40);
pub(crate) const SURFACE_HOVER: Color32 = Color32::from_rgb(28, 37, 56);
pub(crate) const TEXT: Color32 = Color32::from_rgb(241, 245, 249);
pub(crate) const MUTED: Color32 = Color32::from_rgb(148, 163, 184);
pub(crate) const BORDER: Color32 = Color32::from_rgb(100, 116, 139);
pub(crate) const SUBTLE_BORDER: Color32 = Color32::from_rgb(38, 50, 72);
pub(crate) const FOCUS: Color32 = Color32::from_rgb(125, 211, 252);
pub(crate) const READY: Color32 = Color32::from_rgb(52, 211, 153);
pub(crate) const WARNING: Color32 = Color32::from_rgb(251, 191, 36);
pub(crate) const DANGER: Color32 = Color32::from_rgb(252, 129, 129);

/// Fill remains opaque inside egui; overall alpha is applied via Win32 `overlay.opacity`,
/// keeping text crisp without falling into the `#000000` `LWA_COLORKEY`.
pub(crate) const OVERLAY_SURFACE: Color32 = Color32::from_rgb(12, 17, 29);
pub(crate) const OVERLAY_COOLDOWN_SURFACE: Color32 = Color32::from_rgb(15, 21, 35);
pub(crate) const OVERLAY_EFFECT_SURFACE: Color32 = Color32::from_rgb(19, 27, 48);
pub(crate) const OVERLAY_COOLDOWN_VALUE: Color32 = Color32::from_rgb(203, 213, 225);
pub(crate) const OVERLAY_EDIT_SURFACE: Color32 = SURFACE;
pub(crate) const OVERLAY_STRIP: Color32 = SURFACE_HOVER;
pub(crate) const OVERLAY_HANDLE: Color32 = BORDER;

pub(crate) fn category_color(category: TriggerCategory) -> Color32 {
    match category {
        TriggerCategory::HealCut => DANGER,
        TriggerCategory::DoubleDamage => Color32::from_rgb(251, 146, 60),
        TriggerCategory::CityProtection => FOCUS,
        TriggerCategory::Morale => Color32::from_rgb(74, 222, 128),
        TriggerCategory::Boss => Color32::from_rgb(251, 191, 36),
        TriggerCategory::Other => MUTED,
    }
}

pub(crate) fn side_color(side: TriggerSide, category: TriggerCategory) -> Color32 {
    match side {
        TriggerSide::Ally => FOCUS,
        TriggerSide::Enemy => DANGER,
        TriggerSide::Neutral => category_color(category),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color32) -> f32 {
        let channel = |value: u8| {
            let srgb = value as f32 / 255.0;
            if srgb <= 0.04045 {
                srgb / 12.92
            } else {
                ((srgb + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.7152 * 0.0
            + 0.0722 * channel(color.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let a = luminance(a);
        let b = luminance(b);
        let (lighter, darker) = if a >= b { (a, b) } else { (b, a) };
        (lighter + 0.05) / (darker + 0.05)
    }

    fn overlay_over_white(surface: Color32) -> Color32 {
        let alpha = crate::config::DEFAULT_OVERLAY_OPACITY;
        let channel = |value: u8| (value as f32 * alpha + 255.0 * (1.0 - alpha)).round() as u8;
        Color32::from_rgb(
            channel(surface.r()),
            channel(surface.g()),
            channel(surface.b()),
        )
    }

    fn assert_text_contrast(color: Color32, background: Color32) {
        let ratio = contrast(color, background);
        assert!(
            ratio >= 4.5,
            "text contrast {ratio:.2}:1 is below 4.5:1 for {color:?} on {background:?}"
        );
    }

    #[test]
    fn semantic_text_colors_meet_aa_on_main_surfaces() {
        for background in [BACKGROUND, SURFACE, SURFACE_HOVER] {
            for color in [TEXT, MUTED, FOCUS, READY, WARNING, DANGER] {
                assert_text_contrast(color, background);
            }
        }
    }

    #[test]
    fn borders_and_focus_meet_non_text_contrast() {
        for background in [
            BACKGROUND,
            SURFACE,
            SURFACE_HOVER,
            overlay_over_white(OVERLAY_SURFACE),
        ] {
            for color in [BORDER, FOCUS] {
                let ratio = contrast(color, background);
                assert!(
                    ratio >= 3.0,
                    "non-text contrast {ratio:.2}:1 is below 3:1 for {color:?} on {background:?}"
                );
            }
        }
    }

    #[test]
    fn overlay_text_and_categories_meet_aa_over_light_game_background() {
        for surface in [
            OVERLAY_SURFACE,
            OVERLAY_COOLDOWN_SURFACE,
            OVERLAY_EFFECT_SURFACE,
        ] {
            // Ни одна подложка overlay не должна совпадать с чёрным LWA_COLORKEY (0, 0, 0).
            assert_ne!(surface, Color32::BLACK);
            let background = overlay_over_white(surface);
            for color in [
                TEXT,
                MUTED,
                OVERLAY_COOLDOWN_VALUE,
                FOCUS,
                READY,
                WARNING,
                DANGER,
                category_color(TriggerCategory::HealCut),
                category_color(TriggerCategory::DoubleDamage),
                category_color(TriggerCategory::CityProtection),
                category_color(TriggerCategory::Morale),
                category_color(TriggerCategory::Boss),
                category_color(TriggerCategory::Other),
            ] {
                assert_text_contrast(color, background);
            }
        }
    }
}
