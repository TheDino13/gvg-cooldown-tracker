//! Основное окно egui на втором мониторе и необязательный виджет поверх игры.
//!
//! Вкладка «Трекер»: строка статуса, сетка таймеров, лента событий, аварийные кнопки.
//! Вкладка «Калибровка»: см. [`calibration`]. Виджет использует те же таймеры и ленту.

pub mod calibration;
mod native;
pub mod overlay;
pub mod timers;
pub mod widget;

use crate::config::{Action, Profile, RendererKind, WidgetConfig};
use crate::event::{BusMsg, Event, Origin, Source, Status};
use crate::hotkeys::{HotkeyAction, Hotkeys};
use crate::runtime::{Command, Handle};
use eframe::egui;
use std::collections::VecDeque;
use std::path::PathBuf;
use timers::{Detector as Who, TimerBoard};
use tokio::sync::broadcast;
use widget::WidgetState;

pub const FEED_LEN: usize = 20;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Tracker,
    Calibration,
}

pub struct TrackerApp {
    profile: Profile,
    handle: Handle,
    rx: broadcast::Receiver<BusMsg>,
    hotkeys: Option<Hotkeys>,
    status: Status,
    timers: TimerBoard,
    feed: VecDeque<(Event, Who)>,
    tab: Tab,
    calibration: calibration::CalibrationState,
    widget: WidgetState,
    widget_focus_pending: bool,
}

impl TrackerApp {
    pub fn new(
        profile: Profile,
        handle: Handle,
        hotkeys: Option<Hotkeys>,
        widget: WidgetState,
    ) -> Self {
        let rx = handle.bus.subscribe();
        let timers = TimerBoard::from_profile(&profile);
        Self {
            calibration: calibration::CalibrationState::new(&profile),
            profile,
            handle,
            rx,
            hotkeys,
            status: Status::default(),
            timers,
            feed: VecDeque::with_capacity(FEED_LEN),
            tab: Tab::Tracker,
            widget,
            widget_focus_pending: false,
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        let actions = self
            .hotkeys
            .as_ref()
            .map(|hk| hk.poll())
            .unwrap_or_default();
        for action in actions {
            match action {
                HotkeyAction::Fire(trigger) => {
                    let _ = self.handle.commands.send(Command::Fire { trigger });
                }
                HotkeyAction::ToggleWidgetEdit => self.toggle_widget_edit(ctx),
            }
        }
        loop {
            match self.rx.try_recv() {
                Ok(BusMsg::Event { event, origin }) => {
                    let who = match (origin, event.source) {
                        (Origin::Remote, _) => Who::OtherOfficer(event.client_id.clone()),
                        (Origin::Local, Source::Manual) => Who::Button,
                        (Origin::Local, _) => Who::Me,
                    };
                    self.timers.start(&event, who.clone());
                    if self.feed.len() == FEED_LEN {
                        self.feed.pop_back();
                    }
                    self.feed.push_front((event, who));
                }
                Ok(BusMsg::ResetTimer { trigger }) => self.timers.reset(&trigger),
                Ok(BusMsg::Capture { running, fps }) => {
                    self.status.capture_running = running;
                    self.status.detection_fps = fps;
                }
                Ok(BusMsg::Server {
                    connected,
                    session_active,
                }) => {
                    self.status.server_connected = connected;
                    self.status.jungle_session_active = session_active;
                }
                Ok(BusMsg::PackUpdated { version }) => {
                    tracing::info!("на сервере новая версия пака: {version}");
                    // TODO(M3): скачать пак и перезапустить детекторы.
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    }

    fn toggle_widget_edit(&mut self, ctx: &egui::Context) {
        // С выключенным виджетом хоткей сразу включает его в режиме позиции.
        let editing = !self.widget.config.enabled || !self.widget.editing;
        self.set_widget_editing(ctx, editing);
    }

    fn set_widget_enabled(&mut self, ctx: &egui::Context, enabled: bool) {
        let was_editing = self.widget.editing;
        self.widget.set_enabled(enabled);
        if !enabled {
            self.widget_focus_pending = false;
            if was_editing {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
            }
        }
        self.widget.save_now();
    }

    fn set_widget_editing(&mut self, ctx: &egui::Context, editing: bool) {
        if editing && !self.widget.config.enabled {
            self.widget.set_enabled(true);
        }
        let editing = editing && self.widget.config.enabled;
        if self.widget.editing == editing {
            return;
        }
        self.widget.editing = editing;
        self.widget.dragging = false;
        self.widget.end_resize();
        if editing {
            self.widget_focus_pending = true;
        } else {
            self.widget_focus_pending = false;
            ctx.send_viewport_cmd_to(
                widget::viewport_id(),
                egui::ViewportCommand::MousePassthrough(true),
            );
            // Иначе невидимое click-through окно могло бы оставить за собой клавиатурный фокус.
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        self.widget.save_now();
    }

    fn widget_controls_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut enabled = self.widget.config.enabled;
        let editing = self.widget.editing;
        let hotkey = self.widget.config.edit_hotkey.clone();
        let mut edit_clicked = false;
        ui.horizontal(|ui| {
            ui.checkbox(&mut enabled, "Виджет поверх игры");
            if enabled
                && ui
                    .button(if editing {
                        "Готово"
                    } else {
                        "Позиция/размер"
                    })
                    .clicked()
            {
                edit_clicked = true;
            }
            if !hotkey.is_empty() {
                ui.small(format!("хоткей позиции/размера: {hotkey}"));
            }
        });
        if enabled != self.widget.config.enabled {
            self.set_widget_enabled(ctx, enabled);
        } else if edit_clicked {
            let editing = !self.widget.editing;
            self.set_widget_editing(ctx, editing);
        }
        ui.horizontal(|ui| {
            let status = if self.widget.config.enabled {
                self.widget.native_status.as_str()
            } else {
                "выключен"
            };
            ui.small(format!("Виджет: {status}"));
            if let Some(error) = &self.widget.save_error {
                ui.colored_label(egui::Color32::RED, format!("ошибка сохранения: {error}"));
            }
        });
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        let dot = |ok: bool| if ok { "🟢" } else { "🔴" };
        ui.horizontal(|ui| {
            ui.label(format!(
                "{} захват · {:.1} FPS",
                dot(self.status.capture_running),
                self.status.detection_fps
            ));
            ui.separator();
            ui.label(format!("{} сервер", dot(self.status.server_connected)));
            ui.separator();
            ui.label(format!(
                "{} джангл-сессия",
                dot(self.status.jungle_session_active)
            ));
        });
    }

    fn feed_ui(&self, ui: &mut egui::Ui) {
        ui.heading("Лента событий");
        for (e, who) in &self.feed {
            ui.label(format!(
                "{}  {}  {:.2}  {}",
                timers::clock(e.observed_at),
                self.profile
                    .trigger(&e.trigger)
                    .map(|t| t.label())
                    .unwrap_or(&e.trigger),
                e.confidence,
                who.caption()
            ));
        }
    }

    fn emergency_ui(&self, ui: &mut egui::Ui) {
        ui.heading("Аварийные кнопки");
        ui.horizontal_wrapped(|ui| {
            for t in self
                .profile
                .pack
                .triggers
                .iter()
                .filter(|t| t.has(Action::Voice))
            {
                if ui.button(format!("📢 {}", t.label())).clicked() {
                    let _ = self.handle.commands.send(Command::Fire {
                        trigger: t.id.clone(),
                    });
                }
            }
        });
    }
}

impl eframe::App for TrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        egui::TopBottomPanel::top("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Tracker, "Трекер");
                ui.selectable_value(&mut self.tab, Tab::Calibration, "Калибровка");
            });
            self.status_line(ui);
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Tracker => {
                egui::ScrollArea::vertical()
                    .id_salt("tracker_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.widget_controls_ui(ctx, ui);
                        ui.separator();
                        if let Some(trigger) = self.timers.ui(ui, crate::now_s()) {
                            let _ = self.handle.commands.send(Command::ResetTimer { trigger });
                        }
                        ui.separator();
                        self.emergency_ui(ui);
                        ui.separator();
                        self.feed_ui(ui);
                    });
            }
            Tab::Calibration => self.calibration.ui(ui, &mut self.profile),
        });

        if self.widget.config.enabled {
            let builder = self.widget.builder();
            let mut action = widget::UiAction::None;
            ctx.show_viewport_immediate(widget::viewport_id(), builder, |ctx, class| {
                action = widget::draw(
                    ctx,
                    class,
                    &mut self.widget,
                    &self.timers,
                    &self.feed,
                    &self.profile,
                );
            });
            match action {
                widget::UiAction::None => {}
                widget::UiAction::ToggleEdit => {
                    let editing = !self.widget.editing;
                    self.set_widget_editing(ctx, editing);
                }
                widget::UiAction::Disable => self.set_widget_enabled(ctx, false),
            }
            if self.widget.config.enabled && self.widget_focus_pending {
                ctx.send_viewport_cmd_to(widget::viewport_id(), egui::ViewportCommand::Focus);
                self.widget_focus_pending = false;
            }
        }
        self.widget.flush_save(crate::now_s());
        // Таймеры тикают: перерисовка 10 раз в секунду достаточно.
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn native_options(config: &WidgetConfig) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("GvG Cooldown Tracker")
        .with_inner_size([520.0, 720.0]);
    if let (Some(x), Some(y)) = (config.main_x, config.main_y) {
        viewport = viewport.with_position([x, y]);
    }
    let renderer = match config.renderer {
        RendererKind::Glow => eframe::Renderer::Glow,
        RendererKind::Wgpu => eframe::Renderer::Wgpu,
    };
    eframe::NativeOptions {
        renderer,
        viewport,
        ..Default::default()
    }
}

pub fn run(
    profile: Profile,
    handle: Handle,
    hotkeys: Option<Hotkeys>,
    widget_config: WidgetConfig,
    widget_path: PathBuf,
) -> anyhow::Result<()> {
    let options = native_options(&widget_config);
    let widget = WidgetState::new(widget_config, widget_path);
    eframe::run_native(
        "GvG Cooldown Tracker",
        options,
        Box::new(move |_cc| Ok(Box::new(TrackerApp::new(profile, handle, hotkeys, widget)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_renderer_is_glow() {
        let options = native_options(&WidgetConfig::default());
        assert!(matches!(options.renderer, eframe::Renderer::Glow));
        assert_eq!(options.viewport.position, None);
    }

    #[test]
    fn wgpu_and_main_position_are_configurable() {
        let config = WidgetConfig {
            renderer: RendererKind::Wgpu,
            main_x: Some(2381.0),
            main_y: Some(108.0),
            ..WidgetConfig::default()
        };
        let options = native_options(&config);
        assert!(matches!(options.renderer, eframe::Renderer::Wgpu));
        assert_eq!(options.viewport.position, Some(egui::pos2(2381.0, 108.0)));
    }
}
