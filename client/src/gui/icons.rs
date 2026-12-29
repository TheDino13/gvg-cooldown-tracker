//! Crisp geometric vector icons and circular progress rings rendered via `egui::Painter`.
//!
//! Shared between the main Tactical HUD tile grid and the in-game overlay chips so icons
//! stay razor-sharp at every scale (70%–160%) with zero PNG blurring.

use crate::config::TriggerCategory;
use crate::gui::theme;
use eframe::egui::{self, Color32, Pos2, Shape, Stroke};
use std::f32::consts::{FRAC_PI_2, TAU};

/// Draws a dark circular badge with a subtle ring track and a clockwise sweeping progress arc.
/// `progress` is in `0.0..=1.0` (1.0 = full ring).
pub(crate) fn draw_progress_ring(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    stroke_width: f32,
    progress: f32,
    color: Color32,
    is_ready_or_event: bool,
) {
    // Inner dark disk (never #000000 so it remains safe under Windows LWA_COLORKEY).
    painter.circle_filled(center, radius, Color32::from_rgb(12, 18, 30));
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(stroke_width, Color32::from_rgb(30, 43, 66)),
    );

    let frac = if is_ready_or_event {
        1.0
    } else {
        progress.clamp(0.0, 1.0)
    };
    if frac <= 0.005 {
        return;
    }

    let arc_color = if is_ready_or_event {
        color.gamma_multiply(0.45)
    } else {
        color
    };

    if frac >= 0.995 {
        painter.circle_stroke(center, radius, Stroke::new(stroke_width, arc_color));
        return;
    }

    let steps = ((frac * 48.0).ceil() as usize).max(4);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let angle = -FRAC_PI_2 + TAU * frac * (i as f32 / steps as f32);
        pts.push(Pos2::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        ));
    }
    painter.add(Shape::line(pts, Stroke::new(stroke_width, arc_color)));
}

/// Draws a custom tactical vector icon centered at `center` within a `size × size` box.
/// Maps a 0..24 coordinate space cleanly to `size` for sharp scaling.
pub(crate) fn draw_trigger_icon(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    trigger_id: &str,
    category: TriggerCategory,
    color: Color32,
) {
    let s = size / 24.0;
    let ox = center.x - size * 0.5;
    let oy = center.y - size * 0.5;
    let pt = |x: f32, y: f32| Pos2::new(ox + x * s, oy + y * s);
    let sw = (2.0 * s).max(1.2);
    let stroke = Stroke::new(sw, color);
    let fill = color.gamma_multiply(0.18);

    match category {
        TriggerCategory::CityProtection => {
            // Tactical kite shield + central rib.
            let outline = vec![
                pt(12.0, 3.0),
                pt(19.5, 6.5),
                pt(19.5, 12.8),
                pt(16.5, 17.8),
                pt(12.0, 21.2),
                pt(7.5, 17.8),
                pt(4.5, 12.8),
                pt(4.5, 6.5),
            ];
            painter.add(Shape::convex_polygon(outline.clone(), fill, stroke));
            painter.line_segment([pt(12.0, 7.2), pt(12.0, 16.8)], Stroke::new(sw * 0.9, color));
        }
        TriggerCategory::HealCut => {
            // Broken heart split by a jagged lightning crack (Desperate Surge / Heal Cut).
            let left_half = vec![
                pt(11.0, 20.0),
                pt(4.5, 13.5),
                pt(3.4, 9.8),
                pt(5.2, 6.2),
                pt(8.6, 5.4),
                pt(11.2, 7.4),
                pt(9.7, 11.2),
                pt(12.1, 12.9),
                pt(10.5, 16.6),
            ];
            let right_half = vec![
                pt(13.2, 20.0),
                pt(19.5, 13.5),
                pt(20.6, 9.8),
                pt(18.8, 6.2),
                pt(15.4, 5.4),
                pt(12.9, 7.2),
                pt(14.3, 11.0),
                pt(11.9, 12.7),
                pt(13.4, 16.6),
            ];
            painter.add(Shape::line(left_half, stroke));
            painter.add(Shape::line(right_half, stroke));
            // Subtle inner glow dots inside the two lobes.
            painter.circle_filled(pt(7.6, 9.8), 2.1 * s, fill);
            painter.circle_filled(pt(16.4, 9.8), 2.1 * s, fill);
        }
        TriggerCategory::DoubleDamage => {
            // Upward double chevrons at top + Goose or Bulwark tower silhouette below.
            let chev_stroke = Stroke::new((2.1 * s).max(1.3), color);
            painter.add(Shape::line(
                vec![pt(7.2, 7.4), pt(12.0, 3.4), pt(16.8, 7.4)],
                chev_stroke,
            ));
            painter.add(Shape::line(
                vec![pt(7.2, 11.2), pt(12.0, 7.2), pt(16.8, 11.2)],
                chev_stroke,
            ));

            let id_lower = trigger_id.to_ascii_lowercase();
            let is_bulwark = id_lower.contains("bulwark") || id_lower.contains("problem");
            let sub_stroke = Stroke::new((1.6 * s).max(1.1), color);
            let sub_fill = color.gamma_multiply(0.28);

            if is_bulwark {
                // Bulwark pagoda tower silhouette.
                let body = vec![
                    pt(8.4, 15.6),
                    pt(15.6, 15.6),
                    pt(15.6, 20.8),
                    pt(8.4, 20.8),
                ];
                let roof = vec![pt(6.6, 14.2), pt(17.4, 14.2), pt(15.6, 15.8), pt(8.4, 15.8)];
                painter.add(Shape::convex_polygon(body, sub_fill, sub_stroke));
                painter.add(Shape::convex_polygon(roof, sub_fill, sub_stroke));
                painter.line_segment(
                    [pt(6.4, 21.0), pt(17.6, 21.0)],
                    Stroke::new((1.8 * s).max(1.1), color),
                );
            } else {
                // Goose silhouette (beak + neck + body + legs).
                let goose_body = vec![
                    pt(9.8, 16.8),
                    pt(17.0, 16.6),
                    pt(15.4, 19.6),
                    pt(9.6, 19.6),
                ];
                painter.add(Shape::convex_polygon(goose_body, sub_fill, sub_stroke));
                // Neck + beak facing left
                painter.add(Shape::line(
                    vec![pt(7.0, 14.2), pt(9.2, 14.2), pt(10.0, 17.0)],
                    Stroke::new((1.8 * s).max(1.2), color),
                ));
                // Two tiny legs
                painter.line_segment([pt(11.2, 19.6), pt(10.6, 21.7)], sub_stroke);
                painter.line_segment([pt(13.8, 19.6), pt(14.4, 21.7)], sub_stroke);
            }
        }
        TriggerCategory::Morale => {
            // Blazing fighting-spirit flame (Zeal / Morale).
            let flame = vec![
                pt(12.2, 3.2),
                pt(15.6, 8.2),
                pt(18.2, 12.2),
                pt(18.0, 16.2),
                pt(15.6, 19.6),
                pt(12.0, 20.8),
                pt(8.4, 19.6),
                pt(6.0, 16.2),
                pt(6.0, 12.4),
                pt(8.6, 8.2),
                pt(10.2, 11.2),
            ];
            painter.add(Shape::closed_line(flame, stroke));
            // Inner bright spark
            let inner = vec![
                pt(12.0, 13.0),
                pt(14.0, 16.2),
                pt(12.0, 18.6),
                pt(10.0, 16.2),
            ];
            painter.add(Shape::convex_polygon(inner, color, Stroke::NONE));
        }
        TriggerCategory::Boss => {
            // 3-point tactical crown (Boss Spawn).
            let crown = vec![
                pt(4.5, 18.0),
                pt(5.8, 8.5),
                pt(10.0, 12.6),
                pt(12.0, 6.2),
                pt(14.0, 12.6),
                pt(18.2, 8.5),
                pt(19.5, 18.0),
            ];
            painter.add(Shape::closed_line(crown, stroke));
            painter.line_segment(
                [pt(5.2, 18.0), pt(18.8, 18.0)],
                Stroke::new((2.2 * s).max(1.2), color),
            );
            painter.circle_filled(pt(12.0, 14.5), 1.6 * s, fill);
        }
        TriggerCategory::Other => {
            let diamond = vec![
                pt(12.0, 5.0),
                pt(19.0, 12.0),
                pt(12.0, 19.0),
                pt(5.0, 12.0),
            ];
            painter.add(Shape::convex_polygon(diamond, fill, stroke));
        }
    }
}

/// Helper to pick crisp icon color inside a progress ring.
pub(crate) fn ring_icon_color(is_ready_or_event: bool, accent: Color32) -> Color32 {
    if is_ready_or_event {
        theme::TEXT
    } else {
        accent
    }
}

/// Draws a crisp counter-clockwise reset arrow icon (avoids missing Unicode glyphs in default fonts).
pub(crate) fn draw_reset_icon(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    let sw = 1.4_f32;
    let stroke = Stroke::new(sw, color);
    // Arc from ~-135 deg around to ~160 deg (leaving a clean top-left opening for the arrowhead).
    let start = -0.35 * TAU;
    let sweep = 0.78 * TAU;
    let steps = 16;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = start + sweep * (i as f32 / steps as f32);
        pts.push(Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin()));
    }
    painter.add(Shape::line(pts, stroke));

    // Small arrowhead at the start of the arc pointing counter-clockwise.
    let tip = Pos2::new(
        center.x + radius * start.cos(),
        center.y + radius * start.sin(),
    );
    let head = radius * 0.62;
    painter.line_segment(
        [tip, Pos2::new(tip.x + head * 0.9, tip.y - head * 0.15)],
        stroke,
    );
    painter.line_segment(
        [tip, Pos2::new(tip.x + head * 0.1, tip.y - head * 0.9)],
        stroke,
    );
}
