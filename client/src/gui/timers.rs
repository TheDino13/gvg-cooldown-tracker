//! Tactical HUD 2-column ability tile grid with circular progress rings, custom vector icons,
//! large monospace countdowns, and one-click local timer reset.

use crate::config::{Action, Profile, TriggerCategory, TriggerSide};
use crate::event::Event;
use crate::gui::{icons, theme};
use eframe::egui;

/// Threshold for "coming up soon" warning highlight, in seconds.
pub const SOON_S: f64 = 10.0;

const TILE_HEIGHT: f32 = 82.0;
const TILE_GAP: f32 = 8.0;
const TWO_COL_MIN_WIDTH: f32 = 410.0;

/// User interaction triggered from a tile in the Tactical HUD grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimerAction {
    Fire(String),
    Reset(String),
}

/// Formats duration for GUI and overlay: `m:ss` from 60 seconds, otherwise `Ns`.
pub fn format_duration(seconds: f64) -> String {
    let total = seconds.ceil().max(0.0) as u64;
    if total >= 60 {
        format!("{}:{:02}", total / 60, total % 60)
    } else {
        format!("{total}s")
    }
}

/// Compact hotkey label (`ctrl+alt+1` -> `Alt+1`).
pub fn short_hotkey(hotkey: &str) -> String {
    let trimmed = hotkey.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("ctrl+alt+") {
        return format!("Alt+{}", rest.to_ascii_uppercase());
    }
    trimmed.to_string()
}

/// Strips redundant leading `"Enemy "` when an explicit `ENEMY` pill badge is already shown.
pub fn display_trigger_label(label: &str, side: TriggerSide) -> &str {
    if side == TriggerSide::Enemy {
        let lower = label.to_ascii_lowercase();
        if lower.starts_with("enemy ") {
            return label[6..].trim_start();
        }
    }
    label
}

fn grid_columns(available_width: f32) -> usize {
    if available_width.is_finite() && available_width < TWO_COL_MIN_WIDTH {
        1
    } else {
        2
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Detector {
    Me,
    OtherOfficer(String),
    Button,
}

impl Detector {
    pub fn caption(&self) -> String {
        match self {
            Detector::Me => "you".into(),
            Detector::OtherOfficer(id) => format!("officer {id}"),
            Detector::Button => "manual".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerState {
    /// Event-only trigger without a cooldown (e.g., Zeal or Boss Spawn).
    Event,
    Ready,
    /// Active effect phase (`timer_s`) while the buff/debuff is live.
    Effect,
    Cooldown,
    Soon,
}

#[derive(Debug, Clone)]
pub struct Timer {
    pub trigger: String,
    pub label: String,
    pub description: Option<String>,
    pub hotkey: Option<String>,
    pub category: TriggerCategory,
    pub side: TriggerSide,
    /// Status timer duration: `cooldown_s` or legacy `timer_s`.
    pub duration_s: Option<f64>,
    /// Active effect duration for curtain math and the `EFFECT` phase.
    pub effect_s: Option<f64>,
    pub started_at: Option<f64>,
    pub ends_at: Option<f64>,
    pub effect_ends_at: Option<f64>,
    pub by: Option<Detector>,
}

impl Timer {
    pub fn remaining(&self, now: f64) -> f64 {
        self.ends_at.map(|t| (t - now).max(0.0)).unwrap_or(0.0)
    }

    pub fn effect_remaining(&self, now: f64) -> f64 {
        self.effect_ends_at
            .map(|t| (t - now).max(0.0))
            .unwrap_or(0.0)
    }

    pub fn state(&self, now: f64) -> TimerState {
        if self.duration_s.is_none() {
            return TimerState::Event;
        }
        let remaining = self.remaining(now);
        if remaining <= 0.0 {
            return TimerState::Ready;
        }
        if self.effect_remaining(now) > 0.0 {
            return TimerState::Effect;
        }
        if remaining <= SOON_S {
            TimerState::Soon
        } else {
            TimerState::Cooldown
        }
    }

    /// Remaining fraction of the active phase (`0.0..=1.0`).
    pub fn progress(&self, now: f64) -> f32 {
        match self.state(now) {
            TimerState::Effect => {
                let total = self.effect_s.or(self.duration_s).unwrap_or(1.0).max(0.1);
                (self.effect_remaining(now) / total).clamp(0.0, 1.0) as f32
            }
            TimerState::Cooldown | TimerState::Soon => {
                let total = self.duration_s.unwrap_or(1.0).max(0.1);
                (self.remaining(now) / total).clamp(0.0, 1.0) as f32
            }
            TimerState::Event | TimerState::Ready => 0.0,
        }
    }

    pub fn is_active(&self, now: f64) -> bool {
        matches!(
            self.state(now),
            TimerState::Effect | TimerState::Cooldown | TimerState::Soon
        )
    }
}

pub struct TimerBoard {
    pub timers: Vec<Timer>,
}

impl TimerBoard {
    pub fn from_profile(p: &Profile) -> Self {
        let timers = p
            .pack
            .triggers
            .iter()
            .filter(|t| t.has(Action::Gui))
            .map(|t| Timer {
                trigger: t.id.clone(),
                label: t.label().to_string(),
                description: t.description().map(str::to_string),
                hotkey: t.hotkey.clone(),
                category: t.category,
                side: t.side,
                duration_s: t.status_duration_s().map(|duration| duration as f64),
                effect_s: t.timer_s.map(|duration| duration as f64),
                started_at: None,
                ends_at: None,
                effect_ends_at: None,
                by: None,
            })
            .collect();
        Self { timers }
    }

    /// Starts or syncs a timer. For curtain-tracked buffs, `elapsed_frac` trims the effect duration.
    pub fn start(&mut self, e: &Event, by: Detector) {
        let Some(t) = self.timers.iter_mut().find(|t| t.trigger == e.trigger) else {
            return;
        };
        t.started_at = Some(e.observed_at);
        t.by = Some(by);
        let Some(duration_s) = t.duration_s else {
            t.ends_at = None;
            t.effect_ends_at = None;
            return;
        };
        let elapsed = e.elapsed_frac.unwrap_or(0.0).clamp(0.0, 1.0) as f64
            * t.effect_s.unwrap_or(duration_s);
        t.ends_at = Some(e.observed_at + duration_s - elapsed);
        t.effect_ends_at = t.effect_s.map(|effect| e.observed_at + effect - elapsed);
    }

    pub fn reset(&mut self, trigger: &str) {
        if let Some(t) = self.timers.iter_mut().find(|t| t.trigger == trigger) {
            t.started_at = None;
            t.ends_at = None;
            t.effect_ends_at = None;
            t.by = None;
        }
    }

    /// Renders the 2-column Tactical HUD card grid.
    pub fn ui(&self, ui: &mut egui::Ui, now: f64) -> Option<TimerAction> {
        if self.timers.is_empty() {
            ui.label("No GUI triggers in pack");
            return None;
        }

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("COMMAND SKILLS & COOLDOWNS")
                    .size(10.5)
                    .strong()
                    .color(theme::MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("Click card to fire")
                        .size(10.5)
                        .color(theme::MUTED.gamma_multiply(0.8)),
                );
            });
        });
        ui.add_space(4.0);

        let avail_w = ui.available_width().max(200.0);
        let cols = grid_columns(avail_w);
        let tile_w = ((avail_w - TILE_GAP * (cols.saturating_sub(1) as f32)) / cols as f32)
            .max(160.0);

        let mut action = None;
        for (row_idx, row_timers) in self.timers.chunks(cols).enumerate() {
            let row_rect = egui::Rect::from_min_size(
                ui.available_rect_before_wrap().min,
                egui::vec2(avail_w, TILE_HEIGHT),
            );
            ui.allocate_rect(row_rect, egui::Sense::hover());
            for (col_idx, timer) in row_timers.iter().enumerate() {
                let x = row_rect.left() + col_idx as f32 * (tile_w + TILE_GAP);
                let rect = egui::Rect::from_min_size(
                    egui::pos2(x, row_rect.top()),
                    egui::vec2(tile_w, TILE_HEIGHT),
                );
                if let Some(a) = draw_tile(ui, rect, timer, now, row_idx * cols + col_idx) {
                    action = Some(a);
                }
            }
            ui.add_space(TILE_GAP);
        }
        action
    }
}

fn tile_reset_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(rect.right() - 29.0, rect.top() + 29.0),
        egui::vec2(22.0, 22.0),
    )
}

fn draw_tile(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    timer: &Timer,
    now: f64,
    index: usize,
) -> Option<TimerAction> {
    let state = timer.state(now);
    let active = timer.is_active(now);
    let is_effect = state == TimerState::Effect;
    let is_ready_or_event = matches!(state, TimerState::Ready | TimerState::Event);

    let cat_color = theme::category_color(timer.category);
    let side_color = theme::side_color(timer.side, timer.category);
    let value_color = match state {
        TimerState::Ready => theme::READY,
        TimerState::Effect => cat_color,
        TimerState::Soon => theme::WARNING,
        TimerState::Cooldown => theme::OVERLAY_COOLDOWN_VALUE,
        TimerState::Event => theme::MUTED,
    };
    let ring_color = match state {
        TimerState::Ready => theme::READY,
        TimerState::Soon => theme::WARNING,
        _ => cat_color,
    };

    // Single card hit-target avoids overlapping `Sense::click()` contention in egui;
    // clicks landing inside `reset_rect` dispatch `TimerAction::Reset`, all others `Fire`.
    let card_resp = ui
        .interact(rect, ui.id().with(("tile_card", index)), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);

    let reset_rect = active.then(|| tile_reset_rect(rect));
    let pointer_pos = ui.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()));
    let reset_hovered = reset_rect.is_some_and(|r| pointer_pos.is_some_and(|p| r.contains(p)));
    let click_pos = card_resp.interact_pointer_pos().or(pointer_pos);
    let reset_clicked =
        card_resp.clicked() && reset_rect.is_some_and(|r| click_pos.is_some_and(|p| r.contains(p)));
    let card_hovered = card_resp.hovered() && !reset_hovered;

    let bg = if card_hovered {
        theme::SURFACE_HOVER
    } else if is_effect {
        theme::OVERLAY_EFFECT_SURFACE
    } else {
        theme::SURFACE
    };
    let (border_w, border_col) = if is_effect {
        (1.5_f32, cat_color)
    } else if state == TimerState::Soon {
        (1.5_f32, theme::WARNING)
    } else if card_hovered {
        (1.0_f32, theme::FOCUS.gamma_multiply(0.8))
    } else {
        (1.0_f32, theme::SUBTLE_BORDER)
    };

    let rounding = egui::Rounding::same(6.0);
    ui.painter().rect_filled(rect, rounding, bg);
    ui.painter()
        .rect_stroke(rect, rounding, egui::Stroke::new(border_w, border_col));

    // Left 3px side-accent bar inset slightly inside the rounded card.
    let stripe = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 1.0, rect.top() + 4.0),
        egui::vec2(3.0, (rect.height() - 8.0).max(8.0)),
    );
    ui.painter()
        .rect_filled(stripe, egui::Rounding::same(1.5), side_color);

    // Circular progress ring + custom tactical vector icon on the left.
    let ring_center = egui::pos2(rect.left() + 31.0, rect.center().y);
    let ring_radius = 19.5;
    icons::draw_progress_ring(
        ui.painter(),
        ring_center,
        ring_radius,
        3.2,
        timer.progress(now),
        ring_color,
        is_ready_or_event,
    );
    icons::draw_trigger_icon(
        ui.painter(),
        ring_center,
        22.0,
        &timer.trigger,
        timer.category,
        icons::ring_icon_color(is_ready_or_event, ring_color),
    );

    // Content column to the right of the circular ring.
    let content_left = rect.left() + 59.0;
    let content_right = rect.right() - 8.0;

    // Top row: trigger name (left) + hotkey keycap (right) or side pill when no hotkey.
    let hotkey_short = timer.hotkey.as_deref().map(short_hotkey);
    let top_badge_w = if let Some(hk) = &hotkey_short {
        (hk.len() as f32 * 6.2 + 10.0).max(34.0)
    } else {
        38.0
    };
    let name_rect = egui::Rect::from_min_max(
        egui::pos2(content_left, rect.top() + 8.0),
        egui::pos2((content_right - top_badge_w - 4.0).max(content_left), rect.top() + 26.0),
    );
    let clean_name = display_trigger_label(&timer.label, timer.side);
    let mut name_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("tile_name", index))
            .max_rect(name_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    name_ui.add(
        egui::Label::new(
            egui::RichText::new(clean_name)
                .size(12.5)
                .strong()
                .color(theme::TEXT),
        )
        .truncate(),
    );

    let top_right_rect = egui::Rect::from_min_max(
        egui::pos2(content_right - top_badge_w, rect.top() + 9.0),
        egui::pos2(content_right, rect.top() + 25.0),
    );
    if let Some(hk) = &hotkey_short {
        ui.painter().rect_filled(
            top_right_rect,
            egui::Rounding::same(3.5),
            theme::BACKGROUND,
        );
        ui.painter().rect_stroke(
            top_right_rect,
            egui::Rounding::same(3.5),
            egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER),
        );
        ui.painter().text(
            top_right_rect.center(),
            egui::Align2::CENTER_CENTER,
            hk,
            egui::FontId::monospace(9.5),
            theme::MUTED,
        );
    } else {
        draw_side_pill(ui.painter(), top_right_rect, timer.side);
    }

    // Middle row: big tabular monospace timer (left) + side pill (when hotkey used top-right) + ↺ reset.
    let val_text = status_text(timer, now);
    ui.painter().text(
        egui::pos2(content_left, rect.top() + 41.0),
        egui::Align2::LEFT_CENTER,
        val_text,
        egui::FontId::monospace(16.5),
        value_color,
    );

    if hotkey_short.is_some() {
        let pill_right = if reset_rect.is_some() {
            content_right - 24.0
        } else {
            content_right
        };
        let pill_rect = egui::Rect::from_min_max(
            egui::pos2((pill_right - 38.0).max(content_left + 64.0), rect.top() + 33.0),
            egui::pos2(pill_right, rect.top() + 49.0),
        );
        if pill_rect.width() >= 28.0 {
            draw_side_pill(ui.painter(), pill_rect, timer.side);
        }
    }

    if let Some(rrect) = reset_rect {
        let rfill = if reset_hovered {
            theme::TEXT.gamma_multiply(0.14)
        } else {
            theme::TEXT.gamma_multiply(0.05)
        };
        ui.painter()
            .rect_filled(rrect, egui::Rounding::same(4.0), rfill);
        icons::draw_reset_icon(
            ui.painter(),
            rrect.center(),
            4.6,
            if reset_hovered {
                theme::TEXT
            } else {
                theme::MUTED
            },
        );
    }

    // Bottom row: phase or ability description subtitle.
    let subtitle = tile_subtitle(timer, now);
    let sub_rect = egui::Rect::from_min_max(
        egui::pos2(content_left, rect.bottom() - 22.0),
        egui::pos2(content_right, rect.bottom() - 6.0),
    );
    let mut sub_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("tile_sub", index))
            .max_rect(sub_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    sub_ui.add(
        egui::Label::new(
            egui::RichText::new(subtitle)
                .size(10.5)
                .color(if is_effect {
                    theme::TEXT.gamma_multiply(0.85)
                } else {
                    theme::MUTED
                }),
        )
        .truncate(),
    );

    if reset_hovered {
        let _ = card_resp
            .clone()
            .on_hover_text("Reset timer locally (false positive)");
    } else {
        let _ = card_resp.clone().on_hover_text(timer_details(timer));
    }

    if reset_clicked {
        Some(TimerAction::Reset(timer.trigger.clone()))
    } else if card_resp.clicked() {
        Some(TimerAction::Fire(timer.trigger.clone()))
    } else {
        None
    }
}

fn draw_side_pill(painter: &egui::Painter, rect: egui::Rect, side: TriggerSide) {
    let (label, color) = match side {
        TriggerSide::Ally => ("ALLY", theme::FOCUS),
        TriggerSide::Enemy => ("ENEMY", theme::DANGER),
        TriggerSide::Neutral => ("BOSS", theme::WARNING),
    };
    painter.rect_filled(rect, egui::Rounding::same(3.0), color.gamma_multiply(0.14));
    painter.rect_stroke(
        rect,
        egui::Rounding::same(3.0),
        egui::Stroke::new(1.0_f32, color.gamma_multiply(0.42)),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(8.5),
        color,
    );
}

fn tile_subtitle(timer: &Timer, now: f64) -> String {
    match timer.state(now) {
        TimerState::Effect => format!("EFFECT · CD {}", format_duration(timer.remaining(now))),
        TimerState::Soon => "COMING UP".into(),
        TimerState::Cooldown => {
            if let Some(by) = &timer.by {
                format!("COOLDOWN · {}", by.caption())
            } else {
                "COOLDOWN".into()
            }
        }
        TimerState::Ready | TimerState::Event => timer
            .description
            .clone()
            .unwrap_or_else(|| "Manual / Auto".into()),
    }
}

fn timer_details(timer: &Timer) -> String {
    let mut details = timer.label.clone();
    if let Some(description) = timer.description.as_deref() {
        details.push('\n');
        details.push_str(description);
    }
    if let Some(hotkey) = timer.hotkey.as_deref() {
        details.push_str(&format!("\nHotkey: {hotkey}"));
    }
    if let Some(by) = &timer.by {
        details.push_str(&format!("\nTriggered by: {}", by.caption()));
    }
    details.push_str("\n\nClick to manually trigger this event");
    details
}

fn status_text(timer: &Timer, now: f64) -> String {
    match timer.state(now) {
        TimerState::Event => {
            if let Some(started) = timer.started_at {
                let ago = (now - started).max(0.0) as u64;
                if ago < 60 {
                    return format!("{ago}s ago");
                }
            }
            "—".to_string()
        }
        TimerState::Ready => "READY".to_string(),
        TimerState::Effect => format_duration(timer.effect_remaining(now)),
        TimerState::Cooldown | TimerState::Soon => format_duration(timer.remaining(now)),
    }
}

/// Formats event timestamp in `HH:MM:SS` local PC time (with safe UTC fallback).
pub fn clock(unix_s: f64) -> String {
    if let Some((h, m, s)) = local_hms(unix_s as i64) {
        return format!("{h:02}:{m:02}:{s:02}");
    }
    let s = (unix_s.max(0.0) as u64) % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(windows)]
fn local_hms(unix_s: i64) -> Option<(i32, i32, i32)> {
    #[repr(C)]
    #[derive(Default)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
    }
    extern "C" {
        fn _localtime64_s(tm: *mut Tm, time: *const i64) -> i32;
    }
    let mut tm = Tm::default();
    let ok = unsafe { _localtime64_s(&mut tm, &unix_s) == 0 };
    ok.then_some((tm.tm_hour, tm.tm_min, tm.tm_sec))
}

#[cfg(unix)]
fn local_hms(unix_s: i64) -> Option<(i32, i32, i32)> {
    #[repr(C)]
    #[derive(Default)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const std::ffi::c_char,
    }
    extern "C" {
        fn localtime_r(time: *const i64, tm: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm::default();
    let ptr = unsafe { localtime_r(&unix_s, &mut tm) };
    (!ptr.is_null()).then_some((tm.tm_hour, tm.tm_min, tm.tm_sec))
}

#[cfg(not(any(windows, unix)))]
fn local_hms(_unix_s: i64) -> Option<(i32, i32, i32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Source;

    fn board() -> TimerBoard {
        TimerBoard {
            timers: vec![Timer {
                trigger: "hc".into(),
                label: "HC".into(),
                description: Some("Heal cut 60%".into()),
                hotkey: Some("ctrl+alt+3".into()),
                category: TriggerCategory::HealCut,
                side: TriggerSide::Ally,
                duration_s: Some(40.0),
                effect_s: None,
                started_at: None,
                ends_at: None,
                effect_ends_at: None,
                by: None,
            }],
        }
    }

    #[test]
    fn format_duration_uses_mm_ss_from_sixty_seconds() {
        assert_eq!(format_duration(0.0), "0s");
        assert_eq!(format_duration(12.2), "13s");
        assert_eq!(format_duration(59.0), "59s");
        assert_eq!(format_duration(60.0), "1:00");
        assert_eq!(format_duration(175.0), "2:55");
    }

    #[test]
    fn short_hotkey_strips_ctrl_alt_prefix() {
        assert_eq!(short_hotkey("ctrl+alt+1"), "Alt+1");
        assert_eq!(short_hotkey("ctrl+alt+b"), "Alt+B");
        assert_eq!(short_hotkey("F9"), "F9");
    }

    #[test]
    fn grid_switches_between_two_and_one_column_and_strips_enemy_prefix() {
        assert_eq!(grid_columns(520.0), 2);
        assert_eq!(grid_columns(360.0), 1);
        assert_eq!(
            display_trigger_label("Enemy City Protection", TriggerSide::Enemy),
            "City Protection"
        );
        assert_eq!(
            display_trigger_label("City Protection", TriggerSide::Ally),
            "City Protection"
        );
    }

    #[test]
    fn status_formats_ready_effect_cooldown_and_event() {
        let mut b = board();
        assert_eq!(status_text(&b.timers[0], 0.0), "READY");

        b.timers[0].ends_at = Some(12.2);
        assert_eq!(status_text(&b.timers[0], 0.0), "13s");

        b.timers[0].ends_at = Some(175.0);
        assert_eq!(status_text(&b.timers[0], 0.0), "2:55");

        b.timers[0].effect_s = Some(20.0);
        b.timers[0].effect_ends_at = Some(14.2);
        assert_eq!(b.timers[0].state(0.0), TimerState::Effect);
        assert_eq!(status_text(&b.timers[0], 0.0), "15s");
        assert!(tile_subtitle(&b.timers[0], 0.0).contains("EFFECT"));
    }

    #[test]
    fn details_include_full_text_hotkey_source_and_keyboard_action() {
        let mut b = board();
        b.timers[0].by = Some(Detector::Me);
        let details = timer_details(&b.timers[0]);

        assert!(details.contains("HC"));
        assert!(details.contains("Heal cut 60%"));
        assert!(details.contains("Hotkey: ctrl+alt+3"));
        assert!(details.contains("Triggered by: you"));
        assert!(details.contains("Click to manually trigger this event"));
    }

    #[test]
    fn event_without_duration_shows_event_state_not_ready() {
        let mut b = board();
        b.timers[0].duration_s = None;
        assert_eq!(b.timers[0].state(1000.0), TimerState::Event);
        assert_eq!(status_text(&b.timers[0], 1000.0), "—");

        let event = Event::new("hc", Source::Manual, 1.0, 1000.0, "pc");
        b.start(&event, Detector::Button);

        assert_eq!(b.timers[0].ends_at, None);
        assert_eq!(b.timers[0].state(1012.0), TimerState::Event);
        assert_eq!(status_text(&b.timers[0], 1012.0), "12s ago");
        assert_eq!(b.timers[0].by, Some(Detector::Button));
    }

    #[test]
    fn curtain_shortens_timer() {
        let mut b = board();
        let mut e = Event::new("hc", Source::Auto, 0.9, 1000.0, "pc");
        e.elapsed_frac = Some(0.25);
        b.start(&e, Detector::Me);
        assert_eq!(b.timers[0].remaining(1000.0), 30.0);
        assert_eq!(b.timers[0].state(1026.0), TimerState::Soon);
        assert_eq!(b.timers[0].state(1031.0), TimerState::Ready);
    }

    #[test]
    fn curtain_uses_effect_duration_not_cooldown_and_tracks_effect_phase() {
        let mut b = board();
        b.timers[0].duration_s = Some(180.0);
        b.timers[0].effect_s = Some(20.0);
        let mut e = Event::new("hc", Source::Auto, 0.9, 1000.0, "pc");
        e.elapsed_frac = Some(0.25);

        b.start(&e, Detector::Me);

        assert_eq!(b.timers[0].remaining(1000.0), 175.0);
        assert_eq!(b.timers[0].effect_remaining(1000.0), 15.0);
        assert_eq!(b.timers[0].state(1000.0), TimerState::Effect);
        assert_eq!(b.timers[0].state(1016.0), TimerState::Cooldown);
    }

    #[test]
    fn reset_button_click_resets_instead_of_firing_card() {
        let mut b = board();
        let event = Event::new("hc", Source::Manual, 1.0, 1000.0, "pc");
        b.start(&event, Detector::Button);
        assert!(b.timers[0].is_active(1005.0));

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(520.0, 200.0));

        // First pass to measure exact rendered tile rect from egui's painted shapes.
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = b.ui(ui, 1005.0);
                });
            },
        );
        let tile_rect = out
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r) if (r.rect.height() - TILE_HEIGHT).abs() < 0.5 => {
                    Some(r.rect)
                }
                _ => None,
            })
            .expect("tile card rect should be painted");
        let reset_center = tile_reset_rect(tile_rect).center();
        let card_left = egui::pos2(tile_rect.left() + 30.0, tile_rect.center().y);

        let click_at = |ctx: &egui::Context, b: &TimerBoard, pos: egui::Pos2| -> Option<TimerAction> {
            // Press frame
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let _ = b.ui(ui, 1005.0);
                    });
                },
            );
            // Release frame
            let mut action = None;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        action = b.ui(ui, 1005.0);
                    });
                },
            );
            action
        };

        assert_eq!(
            click_at(&ctx, &b, reset_center),
            Some(TimerAction::Reset("hc".into()))
        );
        assert_eq!(
            click_at(&ctx, &b, card_left),
            Some(TimerAction::Fire("hc".into()))
        );
    }
}
