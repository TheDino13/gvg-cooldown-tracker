//! Основное окно egui на втором мониторе и необязательный overlay поверх игры.
//!
//! Вкладка «Трекер»: строка статуса, сетка таймеров, лента событий, аварийные кнопки.
//! Вкладка «Калибровка»: см. [`calibration`]. Overlay работает в отдельном UI-процессе.

pub mod calibration;
mod native;
pub mod overlay;
pub mod timers;

use crate::config::{Action, OverlayLayout, OverlayRect, Profile, RendererKind, WidgetConfig};
use crate::event::{BusMsg, Event, Origin, Source, Status};
use crate::hotkeys::{HotkeyAction, Hotkeys};
use crate::runtime::{Command, Handle};
use anyhow::{Context, Result};
use eframe::egui;
use overlay::ipc::{OverlayHandle, OverlayIpc, OverlayProcess};
use overlay::model::OverlayModel;
use serde::Deserialize;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::TryRecvError;
use timers::{Detector as Who, TimerBoard};
use tokio::sync::broadcast;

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
    overlay_model: OverlayModel,
    _overlay_process: Option<OverlayProcess>,
    overlay_handle: Option<OverlayHandle>,
    overlay_connected: bool,
    overlay_editing: bool,
    overlay_status: String,
    overlay_save_error: Option<String>,
}

impl TrackerApp {
    pub fn new(profile: Profile, handle: Handle, hotkeys: Option<Hotkeys>) -> Self {
        let rx = handle.bus.subscribe();
        let timers = TimerBoard::from_profile(&profile);
        let (overlay_process, overlay_handle, overlay_status) =
            match OverlayProcess::spawn(profile.layout.overlay.clone()) {
                Ok((process, handle)) => {
                    let status = if profile.layout.overlay.enabled {
                        "процесс запущен"
                    } else {
                        "выключен"
                    }
                    .into();
                    (Some(process), Some(handle), status)
                }
                Err(error) => {
                    tracing::warn!("overlay не запущен: {error:#}");
                    (None, None, format!("ошибка запуска: {error:#}"))
                }
            };
        let overlay_connected = overlay_handle.is_some();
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
            overlay_model: OverlayModel::default(),
            _overlay_process: overlay_process,
            overlay_handle,
            overlay_connected,
            overlay_editing: false,
            overlay_status,
            overlay_save_error: None,
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        let now = crate::now_s();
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
                HotkeyAction::ToggleOverlayEdit => self.toggle_overlay_edit(ctx),
            }
        }
        loop {
            match self.rx.try_recv() {
                Ok(BusMsg::Event { event, origin }) => {
                    self.overlay_model.on_event(&event, &self.profile, now);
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
        self.pump_overlay_messages(ctx);
        self.publish_overlay_snapshot(now);
    }

    fn pump_overlay_messages(&mut self, ctx: &egui::Context) {
        while let Some(handle) = &self.overlay_handle {
            let message = handle.event_rx.try_recv();
            match message {
                Ok(message) => self.handle_overlay_message(ctx, message),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.overlay_connected {
                        self.overlay_connected = false;
                        self.overlay_editing = false;
                        self.overlay_status = "overlay-процесс остановлен".into();
                        ctx.send_viewport_cmd_to(
                            egui::ViewportId::ROOT,
                            egui::ViewportCommand::Focus,
                        );
                    }
                    break;
                }
            }
        }
    }

    fn handle_overlay_message(&mut self, ctx: &egui::Context, message: OverlayIpc) {
        match message {
            OverlayIpc::LayoutChanged(layout) => self.apply_overlay_layout(ctx, layout),
            OverlayIpc::Error(error) => {
                self.overlay_status = format!("ошибка IPC: {error}");
            }
            _ => {}
        }
    }

    fn apply_overlay_layout(&mut self, ctx: &egui::Context, layout: OverlayLayout) {
        let layout = layout.sanitized();
        let focus_main = !layout.enabled;
        self.profile.layout.overlay = layout;
        if focus_main {
            self.overlay_editing = false;
            self.send_overlay(OverlayIpc::SetEditing(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        if self.overlay_connected {
            self.overlay_status = if self.profile.layout.overlay.enabled {
                "процесс запущен"
            } else {
                "выключен"
            }
            .into();
        }
        self.save_overlay_layout();
    }

    fn publish_overlay_snapshot(&mut self, now: f64) {
        let snapshot = self
            .overlay_model
            .snapshot(&self.timers.timers, &self.profile, now);
        if let Some(handle) = &self.overlay_handle {
            if let Ok(mut slot) = handle.snapshot.lock() {
                *slot = Some(snapshot);
            }
        }
    }

    fn send_overlay(&mut self, message: OverlayIpc) {
        if !self.overlay_connected {
            return;
        }
        let result = self
            .overlay_handle
            .as_ref()
            .map(|handle| handle.command_tx.send(message));
        match result {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                self.overlay_connected = false;
                self.overlay_editing = false;
                self.overlay_status = format!("ошибка IPC: {error}");
            }
            None => {
                self.overlay_connected = false;
                self.overlay_status = "overlay-процесс не запущен".into();
            }
        }
    }

    fn save_overlay_layout(&mut self) {
        match self.profile.save_layout() {
            Ok(()) => self.overlay_save_error = None,
            Err(error) => self.overlay_save_error = Some(format!("{error:#}")),
        }
    }

    fn toggle_overlay_edit(&mut self, ctx: &egui::Context) {
        let editing = !self.profile.layout.overlay.enabled || !self.overlay_editing;
        self.set_overlay_editing(ctx, editing);
    }

    fn set_overlay_enabled(&mut self, ctx: &egui::Context, enabled: bool) {
        if self.profile.layout.overlay.enabled == enabled {
            return;
        }
        self.profile.layout.overlay.enabled = enabled;
        if !enabled && self.overlay_editing {
            self.overlay_editing = false;
            self.send_overlay(OverlayIpc::SetEditing(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        self.send_overlay(OverlayIpc::SetEnabled(enabled));
        if self.overlay_connected {
            self.overlay_status = if enabled {
                "включён"
            } else {
                "выключен"
            }
            .into();
        }
        self.save_overlay_layout();
    }

    fn set_overlay_editing(&mut self, ctx: &egui::Context, editing: bool) {
        if editing && !self.profile.layout.overlay.enabled {
            self.set_overlay_enabled(ctx, true);
        }
        let editing = editing && self.profile.layout.overlay.enabled;
        if self.overlay_editing == editing {
            return;
        }
        self.overlay_editing = editing;
        self.send_overlay(OverlayIpc::SetEditing(editing));
        if !self.overlay_connected {
            self.overlay_editing = false;
        }
        if !editing {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
    }

    fn overlay_controls_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut enabled = self.profile.layout.overlay.enabled;
        let editing = self.overlay_editing;
        let hotkey = self.profile.layout.overlay.edit_hotkey.clone();
        let mut edit_clicked = false;
        ui.horizontal(|ui| {
            ui.checkbox(&mut enabled, "Компактный overlay");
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
        if enabled != self.profile.layout.overlay.enabled {
            self.set_overlay_enabled(ctx, enabled);
        } else if edit_clicked {
            self.set_overlay_editing(ctx, !self.overlay_editing);
        }
        ui.horizontal(|ui| {
            ui.small(format!("Overlay: {}", self.overlay_status));
            if let Some(error) = &self.overlay_save_error {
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
                        self.overlay_controls_ui(ctx, ui);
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

const LEGACY_DEFAULT_WIDTH: f32 = 380.0;
const LEGACY_DEFAULT_HEIGHT: f32 = 520.0;
const LEGACY_MIN_WIDTH: f32 = 240.0;
const LEGACY_MIN_HEIGHT: f32 = 320.0;
const LEGACY_MAX_WIDTH: f32 = 3840.0;
const LEGACY_MAX_HEIGHT: f32 = 2160.0;

fn clamp_legacy_size(width: f32, height: f32) -> (f32, f32) {
    let width = if width.is_finite() {
        width.clamp(LEGACY_MIN_WIDTH, LEGACY_MAX_WIDTH)
    } else {
        LEGACY_DEFAULT_WIDTH
    };
    let height = if height.is_finite() {
        height.clamp(LEGACY_MIN_HEIGHT, LEGACY_MAX_HEIGHT)
    } else {
        LEGACY_DEFAULT_HEIGHT
    };
    (width, height)
}

#[derive(Deserialize)]
#[serde(default)]
struct LegacyWidgetConfig {
    enabled: bool,
    edit_hotkey: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Default for LegacyWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            edit_hotkey: "ctrl+alt+w".into(),
            x: 60.0,
            y: 60.0,
            width: LEGACY_DEFAULT_WIDTH,
            height: LEGACY_DEFAULT_HEIGHT,
        }
    }
}

impl LegacyWidgetConfig {
    fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("чтение {}", path.display()));
            }
        };
        let config: Self =
            toml::from_str(&text).with_context(|| format!("разбор {}", path.display()))?;
        Ok(config.sanitized())
    }

    fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        if !self.x.is_finite() {
            self.x = defaults.x;
        }
        if !self.y.is_finite() {
            self.y = defaults.y;
        }
        (self.width, self.height) = clamp_legacy_size(self.width, self.height);
        self
    }
}

pub fn migrate_legacy_widget(profile: &mut Profile, widget_path: &Path) -> Result<bool> {
    migrate_legacy_widget_with_monitor(profile, widget_path, native::primary_monitor())
}

fn migrate_legacy_widget_with_monitor(
    profile: &mut Profile,
    widget_path: &Path,
    monitor: native::MonitorGeometry,
) -> Result<bool> {
    if !widget_path.is_file() || layout_has_overlay(&profile.root.join("layout.toml"))? {
        return Ok(false);
    }
    let legacy = LegacyWidgetConfig::load(widget_path)?;
    let defaults = OverlayLayout::default();
    let chips = OverlayRect {
        x: (legacy.x - monitor.x) / monitor.width.max(1.0),
        y: (legacy.y - monitor.y) / monitor.height.max(1.0),
        w: legacy.width / monitor.width.max(1.0),
        h: legacy.height / monitor.height.max(1.0),
    }
    .sanitized(defaults.chips);
    profile.layout.overlay = OverlayLayout {
        enabled: legacy.enabled,
        edit_hotkey: legacy.edit_hotkey,
        chips,
        toasts: defaults.toasts,
    }
    .sanitized();
    profile
        .save_layout()
        .context("сохранение мигрированной раскладки overlay")?;
    Ok(true)
}

fn layout_has_overlay(path: &Path) -> Result<bool> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("чтение {}", path.display())),
    };
    let layout: toml::Value =
        toml::from_str(&text).with_context(|| format!("разбор {}", path.display()))?;
    Ok(layout.get("overlay").is_some())
}

pub fn run(
    profile: Profile,
    handle: Handle,
    hotkeys: Option<Hotkeys>,
    widget_config: WidgetConfig,
) -> Result<()> {
    let options = native_options(&widget_config);
    let app = TrackerApp::new(profile, handle, hotkeys);
    eframe::run_native(
        "GvG Cooldown Tracker",
        options,
        Box::new(move |_cc| Ok(Box::new(app))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Layout, LayoutMeta, Pack, PackMeta, Roi, Zone};
    use std::path::PathBuf;

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("gvg-overlay-migration-{}", uuid::Uuid::new_v4()))
    }

    fn profile(root: &Path) -> Profile {
        Profile {
            root: root.into(),
            pack: Pack {
                pack: PackMeta {
                    version: 1,
                    name: "test".into(),
                },
                triggers: Vec::new(),
            },
            layout: Layout {
                layout: LayoutMeta {
                    resolution: [1920, 1080],
                    ui_scale: 1.0,
                },
                zones: Vec::new(),
                overlay: OverlayLayout::default(),
            },
        }
    }

    fn monitor() -> native::MonitorGeometry {
        native::MonitorGeometry {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
            pixels_per_point: 1.0,
        }
    }

    #[test]
    fn legacy_size_is_clamped_and_non_finite_values_use_defaults() {
        assert_eq!(
            clamp_legacy_size(100.0, 5000.0),
            (LEGACY_MIN_WIDTH, LEGACY_MAX_HEIGHT)
        );
        assert_eq!(
            clamp_legacy_size(f32::NAN, f32::INFINITY),
            (LEGACY_DEFAULT_WIDTH, LEGACY_DEFAULT_HEIGHT)
        );
    }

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
        };
        let options = native_options(&config);
        assert!(matches!(options.renderer, eframe::Renderer::Wgpu));
        assert_eq!(options.viewport.position, Some(egui::pos2(2381.0, 108.0)));
    }

    #[test]
    fn migration_preserves_legacy_overlay_and_zones() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let layout_path = root.join("layout.toml");
        std::fs::write(
            &layout_path,
            "[layout]\nresolution = [1920, 1080]\nui_scale = 1.0\n\n[[zone]]\ntrigger = \"city\"\nroi = [0.1, 0.2, 0.3, 0.4]\n",
        )
        .unwrap();
        let widget_path = root.join("widget.toml");
        std::fs::write(
            &widget_path,
            "enabled = true\nedit_hotkey = \"ctrl+alt+j\"\nx = 96.0\ny = 108.0\nwidth = 384.0\nheight = 324.0\nrenderer = \"wgpu\"\n",
        )
        .unwrap();
        let mut profile = profile(&root);
        profile.layout.zones.push(Zone {
            trigger: "city".into(),
            roi: Roi([0.1, 0.2, 0.3, 0.4]),
            scale: 1.0,
            fresh_template: None,
        });

        assert!(migrate_legacy_widget_with_monitor(&mut profile, &widget_path, monitor()).unwrap());
        assert!(profile.layout.overlay.enabled);
        assert_eq!(profile.layout.overlay.edit_hotkey, "ctrl+alt+j");
        assert_eq!(
            profile.layout.overlay.chips,
            OverlayRect::new(0.05, 0.1, 0.2, 0.3)
        );
        assert_eq!(
            profile.layout.overlay.toasts,
            OverlayLayout::default().toasts
        );

        let saved: Layout =
            toml::from_str(&std::fs::read_to_string(&layout_path).unwrap()).unwrap();
        assert_eq!(saved.zones.len(), 1);
        assert_eq!(saved.zones[0].trigger, "city");
        assert!(saved.overlay.enabled);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migration_does_not_replace_existing_overlay() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let layout_path = root.join("layout.toml");
        let original = "[layout]\nresolution = [1920, 1080]\nui_scale = 1.0\n\n[overlay]\nenabled = true\nedit_hotkey = \"ctrl+alt+j\"\n";
        std::fs::write(&layout_path, original).unwrap();
        let widget_path = root.join("widget.toml");
        std::fs::write(
            &widget_path,
            "enabled = false\nedit_hotkey = \"ctrl+alt+x\"\n",
        )
        .unwrap();
        let mut profile = profile(&root);
        profile.layout.overlay.enabled = true;
        profile.layout.overlay.edit_hotkey = "ctrl+alt+j".into();

        assert!(
            !migrate_legacy_widget_with_monitor(&mut profile, &widget_path, monitor()).unwrap()
        );
        assert_eq!(std::fs::read_to_string(&layout_path).unwrap(), original);
        assert_eq!(profile.layout.overlay.edit_hotkey, "ctrl+alt+j");
        std::fs::remove_dir_all(root).unwrap();
    }
}
