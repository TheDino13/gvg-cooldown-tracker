//! Необязательный click-through виджет: отдельный native viewport того же процесса.
//! Основное окно остаётся обычным окном для второго монитора.

use super::native::{self, WindowStatus};
use super::timers::{clock, Detector, TimerBoard, TimerState};
use crate::config::{
    clamp_widget_size, Profile, WidgetConfig, MAX_WIDGET_HEIGHT, MAX_WIDGET_WIDTH,
    MIN_WIDGET_HEIGHT, MIN_WIDGET_WIDTH,
};
use crate::event::Event;
use eframe::egui;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

pub const FEED_LEN: usize = 5;

pub fn viewport_id() -> egui::ViewportId {
    egui::ViewportId(egui::Id::new("gvg_tracker_widget"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    None,
    ToggleEdit,
    Disable,
}

pub struct WidgetState {
    pub config: WidgetConfig,
    pub editing: bool,
    pub dragging: bool,
    pub resizing: bool,
    pub capture_excluded: bool,
    pub native_status: String,
    pub save_error: Option<String>,
    path: PathBuf,
    title: String,
    dirty: bool,
    next_save_at: f64,
    next_native_at: f64,
    resize_origin: egui::Vec2,
    resize_motion: egui::Vec2,
    pending_resize: Option<(egui::Vec2, f64)>,
}

impl WidgetState {
    pub fn new(config: WidgetConfig, path: PathBuf) -> Self {
        let native_status = if config.enabled {
            "окно виджета ещё не создано"
        } else {
            "выключен"
        }
        .to_string();
        Self {
            config,
            editing: false,
            dragging: false,
            resizing: false,
            capture_excluded: false,
            native_status,
            save_error: None,
            path,
            title: format!("GvG Tracker Widget {}", std::process::id()),
            dirty: false,
            next_save_at: 0.0,
            next_native_at: 0.0,
            resize_origin: egui::Vec2::ZERO,
            resize_motion: egui::Vec2::ZERO,
            pending_resize: None,
        }
    }

    pub fn builder(&self) -> egui::ViewportBuilder {
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.title.clone())
            // Resize только нашей полосой на mouse-up; нативный corner resize у Glow падает.
            .with_resizable(false)
            .with_min_inner_size([MIN_WIDGET_WIDTH, MIN_WIDGET_HEIGHT])
            .with_max_inner_size([MAX_WIDGET_WIDTH, MAX_WIDGET_HEIGHT])
            .with_transparent(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_active(false)
            .with_taskbar(false)
            .with_close_button(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_mouse_passthrough(!self.editing);
        // Не боремся с OS drag/resize собственными командами геометрии на каждом кадре.
        if !self.dragging && !self.resizing {
            builder = builder
                .with_inner_size([self.requested_size().x, self.requested_size().y])
                .with_position([self.config.x, self.config.y]);
        }
        builder
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.config.enabled == enabled {
            return;
        }
        self.config.enabled = enabled;
        self.editing = false;
        self.dragging = false;
        self.resizing = false;
        self.resize_motion = egui::Vec2::ZERO;
        self.pending_resize = None;
        self.capture_excluded = false;
        self.next_native_at = 0.0;
        self.native_status = if enabled {
            "окно виджета ещё не создано"
        } else {
            "выключен"
        }
        .into();
        self.dirty = true;
    }

    pub fn sync_position(&mut self, pos: egui::Pos2) {
        if !pos.x.is_finite() || !pos.y.is_finite() {
            return;
        }
        if (self.config.x - pos.x).abs() > 0.5 || (self.config.y - pos.y).abs() > 0.5 {
            self.config.x = pos.x;
            self.config.y = pos.y;
            self.dirty = true;
        }
    }

    pub fn sync_size(&mut self, size: egui::Vec2) {
        if !size.x.is_finite() || !size.y.is_finite() {
            return;
        }
        let (width, height) = clamp_widget_size(size.x, size.y);
        if (self.config.width - width).abs() > 0.5 || (self.config.height - height).abs() > 0.5 {
            self.config.width = width;
            self.config.height = height;
            self.dirty = true;
        }
    }

    fn requested_size(&self) -> egui::Vec2 {
        self.pending_resize
            .map(|(size, _)| size)
            .unwrap_or_else(|| egui::vec2(self.config.width, self.config.height))
    }

    pub fn begin_resize(&mut self) {
        self.resize_origin = self.requested_size();
        self.pending_resize = None;
        self.resize_motion = egui::Vec2::ZERO;
        self.resizing = true;
    }

    fn preview_size(&self) -> egui::Vec2 {
        if !self.resizing {
            return self.requested_size();
        }
        let (width, height) = clamp_widget_size(
            self.resize_origin.x + self.resize_motion.x,
            self.resize_origin.y + self.resize_motion.y,
        );
        egui::vec2(width, height)
    }

    fn preview_resize(&mut self, delta: egui::Vec2) -> egui::Vec2 {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return self.preview_size();
        }
        if !self.resizing {
            self.begin_resize();
        }
        self.resize_motion += delta;
        self.preview_size()
    }

    fn finish_resize(&mut self, now: f64) {
        if !self.resizing {
            return;
        }
        let size = self.preview_size();
        self.resizing = false;
        self.resize_motion = egui::Vec2::ZERO;
        if size != self.requested_size() {
            self.pending_resize = Some((size, now));
        }
    }

    pub fn end_resize(&mut self) {
        self.resizing = false;
        self.resize_motion = egui::Vec2::ZERO;
    }

    fn sync_window_size(&mut self, size: egui::Vec2, now: f64) {
        if let Some((pending, since)) = self.pending_resize {
            let matches = (size.x - pending.x).abs() <= 0.5 && (size.y - pending.y).abs() <= 0.5;
            if matches {
                self.pending_resize = None;
                self.sync_size(pending);
            } else if now - since >= 1.0 {
                // Если WM не применил запрос, через секунду принимаем фактический размер.
                self.pending_resize = None;
                self.sync_size(size);
            }
        } else {
            self.sync_size(size);
        }
    }

    pub fn save_now(&mut self) {
        self.next_save_at = 0.0;
        self.flush_save(crate::now_s());
    }

    pub fn flush_save(&mut self, now: f64) {
        if !self.dirty || now < self.next_save_at {
            return;
        }
        self.next_save_at = now + 1.0;
        match self.config.save(&self.path) {
            Ok(()) => {
                self.dirty = false;
                self.save_error = None;
            }
            Err(e) => self.save_error = Some(format!("{e:#}")),
        }
    }

    /// Вызывается до отрисовки viewport: применяет color-key, layered-стиль и affinity.
    /// Повтор нужен, потому что winit меняет extended style при переключении edit mode.
    pub fn refresh_native(&mut self, now: f64) {
        if !self.config.enabled || now < self.next_native_at {
            return;
        }
        self.next_native_at = now + 0.05;
        match native::configure(&self.title) {
            Ok(WindowStatus::Applied) => {
                if !self.capture_excluded {
                    tracing::info!("окно виджета настроено: color-key и исключение из захвата");
                }
                self.capture_excluded = true;
                self.native_status = "окно исключено из захвата (WDA_EXCLUDEFROMCAPTURE)".into();
            }
            Ok(WindowStatus::NotFound) => {
                self.native_status = "ожидание HWND виджета".into();
                self.next_native_at = now + 0.5;
            }
            Ok(WindowStatus::Unsupported) => {
                self.native_status = "настройка виджета доступна только на Windows".into();
                self.next_native_at = now + 60.0;
            }
            Err(e) => {
                self.native_status = format!("ошибка настройки окна: {e:#}");
                self.next_native_at = now + 2.0;
            }
        }
    }
}

/// Рисует содержимое второго viewport. Действия кнопок применяет корневое окно.
pub fn draw(
    ctx: &egui::Context,
    class: egui::ViewportClass,
    state: &mut WidgetState,
    timers: &TimerBoard,
    feed: &VecDeque<(Event, Detector)>,
    profile: &Profile,
) -> UiAction {
    let embedded = class == egui::ViewportClass::Embedded;
    if !embedded {
        // HWND уже создан, но кадр ещё не отрисован: применяем color-key и affinity.
        state.refresh_native(crate::now_s());
        let mouse_down = native::primary_button_down();
        if state.dragging && !mouse_down {
            state.dragging = false;
        }
        if state.resizing && !mouse_down {
            state.finish_resize(crate::now_s());
        }
        // Нажатие временно отключает geometry feedback, пока идёт drag или preview resize.
        if state.editing && mouse_down && !state.dragging && !state.resizing {
            state.begin_resize();
        }
        if !state.editing {
            state.dragging = false;
            state.end_resize();
        }
        if state.editing && !state.dragging && !state.resizing {
            let rect = ctx.input(|i| i.viewport().outer_rect);
            if let Some(rect) = rect {
                state.sync_position(rect.min);
                state.sync_window_size(rect.size(), crate::now_s());
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            return UiAction::Disable;
        }
    }

    let mut action = UiAction::None;
    if embedded {
        // Запасной путь для backend без native viewports; на Windows/eframe используется ветка ниже.
        egui::Window::new("GvG Tracker — виджет").show(ctx, |ui| {
            action = content(ctx, ui, false, state, timers, feed, profile);
        });
    } else {
        egui::CentralPanel::default()
            .frame(egui::Frame::none().inner_margin(4.0))
            .show(ctx, |ui| {
                let stroke = if state.editing {
                    egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(220, 170, 40))
                } else {
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(130, 150, 170))
                };
                egui::Frame::none()
                    // Непрозрачная карточка; чёрный margin снаружи уходит через LWA_COLORKEY.
                    .fill(egui::Color32::from_rgb(10, 14, 22))
                    .stroke(stroke)
                    .rounding(0.0_f32)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        action = content(ctx, ui, true, state, timers, feed, profile);
                    });
            });
    }
    ctx.request_repaint_after(Duration::from_millis(100));
    action
}

fn content(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    native_viewport: bool,
    state: &mut WidgetState,
    timers: &TimerBoard,
    feed: &VecDeque<(Event, Detector)>,
    profile: &Profile,
) -> UiAction {
    let mut action = UiAction::None;
    if state.editing {
        if native_viewport {
            let response =
                ui.allocate_response(egui::vec2(ui.available_width(), 30.0), egui::Sense::drag());
            ui.painter()
                .rect_filled(response.rect, 4.0, egui::Color32::from_rgb(55, 65, 80));
            ui.painter().text(
                response.rect.center(),
                egui::Align2::CENTER_CENTER,
                "Тяни за эту полосу, чтобы переместить виджет",
                egui::FontId::proportional(12.0),
                egui::Color32::WHITE,
            );
            if response.is_pointer_button_down_on() {
                // Блокируем position feedback уже на нажатии, до порога drag_started.
                state.dragging = true;
            }
            if response.drag_started() {
                state.dragging = true;
                ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::StartDrag);
            }
            if response.drag_stopped() {
                state.dragging = false;
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Готово").clicked() {
                action = UiAction::ToggleEdit;
            }
            if ui.button("Скрыть").clicked() {
                action = UiAction::Disable;
            }
            ui.small(&state.config.edit_hotkey);
        });
    } else {
        ui.horizontal(|ui| {
            ui.strong("GvG Cooldown Tracker");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = if state.capture_excluded {
                    ("вне захвата", egui::Color32::from_rgb(90, 190, 120))
                } else {
                    ("проверка захвата", egui::Color32::from_rgb(220, 170, 40))
                };
                ui.label(egui::RichText::new(text).size(10.0).color(color));
            });
        });
    }

    // Высоту берём из viewport, а не из available_height(): иначе ScrollArea меняет
    // собственное ограничение от уже занятого места и может зациклить layout.
    let viewport_height = ctx
        .input(|i| i.viewport().outer_rect.map(|r| r.height()))
        .unwrap_or(state.config.height);
    let chrome_height = if state.editing { 190.0 } else { 120.0 };
    let body_height = (viewport_height - chrome_height).max(100.0);
    let timers_height = (body_height * 0.62).clamp(70.0, 600.0);
    let feed_height = (body_height * 0.38).clamp(50.0, 500.0);

    ui.separator();
    ui.strong("Таймеры");
    let now = crate::now_s();
    egui::ScrollArea::vertical()
        .id_salt("widget_timers")
        .max_height(timers_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if timers.timers.is_empty() {
                ui.label("Нет GUI-триггеров в паке");
            }
            for timer in &timers.timers {
                let (text, color) = match timer.state(now) {
                    TimerState::Ready => {
                        ("готово".to_string(), egui::Color32::from_rgb(90, 190, 120))
                    }
                    TimerState::Soon => (
                        format!("{:.0}", timer.remaining(now).ceil()),
                        egui::Color32::from_rgb(230, 180, 60),
                    ),
                    TimerState::Cooldown => (
                        format!("{:.0}", timer.remaining(now).ceil()),
                        egui::Color32::from_rgb(235, 100, 90),
                    ),
                };
                ui.horizontal(|ui| {
                    let value_width = 64.0;
                    let label_width = (ui.available_width() - value_width - 8.0).max(32.0);
                    ui.add_sized(
                        [label_width, 20.0],
                        egui::Label::new(egui::RichText::new(&timer.label).size(12.0)).truncate(),
                    );
                    ui.add_sized(
                        [value_width, 20.0],
                        egui::Label::new(
                            egui::RichText::new(text).size(16.0).color(color).strong(),
                        ),
                    );
                });
            }
        });

    ui.separator();
    ui.strong("Последние события");
    egui::ScrollArea::vertical()
        .id_salt("widget_feed")
        .max_height(feed_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if feed.is_empty() {
                ui.label("Пока нет событий");
            }
            for (event, who) in feed.iter().take(FEED_LEN) {
                let label = profile
                    .trigger(&event.trigger)
                    .map(|t| t.label())
                    .unwrap_or(&event.trigger);
                let text = format!(
                    "{}  {} · {}",
                    clock(event.observed_at),
                    label,
                    who.caption()
                );
                ui.add(egui::Label::new(egui::RichText::new(text).size(11.0)).truncate());
            }
        });

    if state.editing && native_viewport {
        ui.separator();
        let response =
            ui.allocate_response(egui::vec2(ui.available_width(), 24.0), egui::Sense::drag());
        let label = if state.resizing {
            let size = state.preview_size();
            format!("Отпусти для применения: {:.0} × {:.0}", size.x, size.y)
        } else {
            "Тяни для изменения размера".to_string()
        };
        ui.painter()
            .rect_filled(response.rect, 4.0, egui::Color32::from_rgb(55, 65, 80));
        ui.painter().text(
            response.rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(12.0),
            egui::Color32::WHITE,
        );
        if response.is_pointer_button_down_on() && !state.resizing {
            state.begin_resize();
        }
        if response.drag_started() && !state.resizing {
            state.begin_resize();
        }
        if response.dragged() && state.resizing {
            state.preview_resize(response.drag_delta());
        }
        if response.drag_stopped() {
            state.finish_resize(crate::now_s());
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> WidgetState {
        WidgetState::new(WidgetConfig::default(), PathBuf::from("unused-widget.toml"))
    }

    #[test]
    fn normal_mode_is_topmost_and_click_through() {
        let builder = state().builder();
        // Прозрачность чёрного margin делается нативным LWA_COLORKEY, не alpha backbuffer.
        assert_eq!(builder.transparent, Some(false));
        assert_eq!(builder.decorations, Some(false));
        assert_eq!(builder.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        assert_eq!(builder.mouse_passthrough, Some(true));
        assert_eq!(builder.active, Some(false));
        assert_eq!(builder.resizable, Some(false));
        assert_eq!(builder.inner_size, Some(egui::vec2(380.0, 520.0)));
        assert!(builder.position.is_some());
    }

    #[test]
    fn edit_mode_accepts_mouse_with_custom_resize() {
        let mut state = state();
        state.editing = true;
        let builder = state.builder();
        assert_eq!(builder.mouse_passthrough, Some(false));
        assert_eq!(builder.resizable, Some(false));
    }

    #[test]
    fn drag_does_not_send_geometry_feedback() {
        let mut state = state();
        state.dragging = true;
        let builder = state.builder();
        assert_eq!(builder.position, None);
        assert_eq!(builder.inner_size, None);
    }

    #[test]
    fn drag_preview_defers_size_until_release() {
        let mut state = state();
        state.begin_resize();
        let preview = state.preview_resize(egui::vec2(200.0, -100.0));
        assert_eq!(preview, egui::vec2(580.0, 420.0));
        assert_eq!(state.config.width, 380.0);
        assert_eq!(state.config.height, 520.0);
        assert!(!state.dirty);
        assert!(state.pending_resize.is_none());
        assert_eq!(state.builder().inner_size, None);

        state.finish_resize(10.0);
        assert!(!state.resizing);
        assert_eq!(state.pending_resize, Some((preview, 10.0)));
        assert_eq!(state.config.width, 380.0);
        assert_eq!(state.builder().inner_size, Some(preview));

        state.sync_window_size(preview, 10.1);
        assert!(state.pending_resize.is_none());
        assert_eq!(state.config.width, 580.0);
        assert_eq!(state.config.height, 420.0);
        assert!(state.dirty);
    }

    #[test]
    fn pending_resize_timeout_uses_actual_window_size() {
        let mut state = state();
        state.begin_resize();
        state.preview_resize(egui::vec2(200.0, -100.0));
        state.finish_resize(10.0);

        state.sync_window_size(egui::vec2(400.0, 400.0), 10.5);
        assert_eq!(state.config.width, 380.0);
        assert!(state.pending_resize.is_some());

        state.sync_window_size(egui::vec2(400.0, 400.0), 11.0);
        assert!(state.pending_resize.is_none());
        assert_eq!(state.config.width, 400.0);
        assert_eq!(state.config.height, 400.0);
        assert!(state.dirty);
    }

    #[test]
    fn click_without_drag_does_not_schedule_resize() {
        let mut state = state();
        state.begin_resize();
        state.finish_resize(10.0);
        assert!(state.pending_resize.is_none());
        assert!(!state.dirty);
    }

    #[test]
    fn moved_position_is_saved_as_dirty() {
        let mut state = state();
        state.sync_position(egui::pos2(-200.0, 300.0));
        assert_eq!(state.config.x, -200.0);
        assert_eq!(state.config.y, 300.0);
        assert!(state.dirty);
    }

    #[test]
    fn synced_size_is_saved_as_dirty() {
        let mut state = state();
        state.sync_size(egui::vec2(500.0, 400.0));
        assert_eq!(state.config.width, 500.0);
        assert_eq!(state.config.height, 400.0);
        assert!(state.dirty);
    }
}
