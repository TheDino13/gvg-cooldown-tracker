//! Основное окно egui на втором мониторе и необязательный overlay поверх игры.
//!
//! Вкладка «Трекер»: строка статуса, компактная таблица таймеров и лента событий.
//! Вкладка «Калибровка»: см. [`calibration`]. Overlay работает в отдельном UI-процессе.

pub mod calibration;
pub(crate) mod icons;
mod native;
pub mod overlay;
pub(crate) mod theme;
pub mod timers;

use crate::config::{
    ClientConfig, OverlayLayout, OverlayRect, Profile, RendererKind, WidgetConfig,
    MAX_OVERLAY_OPACITY, MAX_OVERLAY_SCALE, MIN_OVERLAY_OPACITY, MIN_OVERLAY_SCALE,
};
use crate::event::{BusMsg, Event, Origin, Source, Status};
use crate::hotkeys::{HotkeyAction, Hotkeys};
use crate::runtime::{Command, Handle};
use anyhow::{Context, Result};
use calibration::CalibrationAction;
use eframe::egui;
use overlay::ipc::{OverlayHandle, OverlayIpc, OverlayProcess};
use overlay::model::{preview_snapshot, OverlayModel};
use serde::Deserialize;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use timers::{Detector as Who, TimerAction, TimerBoard};
use tokio::sync::broadcast;

pub const FEED_LEN: usize = 20;

fn rounded_widget(widget: &mut egui::style::WidgetVisuals) {
    widget.rounding = egui::Rounding::same(5.0);
    // Hover/active must not expand past widget bounds or clip rects.
    widget.expansion = 0.0;
}

fn themed_widget(
    widget: &mut egui::style::WidgetVisuals,
    fill: egui::Color32,
    border: egui::Color32,
    border_width: f32,
) {
    rounded_widget(widget);
    widget.weak_bg_fill = fill;
    widget.bg_fill = fill;
    widget.bg_stroke = egui::Stroke::new(border_width, border);
    widget.fg_stroke = egui::Stroke::new(1.0_f32, theme::TEXT);
}

fn rectangular_style() -> egui::Style {
    let mut style = egui::Style::default();
    style.visuals.window_rounding = egui::Rounding::same(6.0);
    style.visuals.menu_rounding = egui::Rounding::same(6.0);
    style.visuals.window_fill = theme::BACKGROUND;
    style.visuals.panel_fill = theme::BACKGROUND;
    style.visuals.window_stroke = egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER);
    style.visuals.extreme_bg_color = theme::SURFACE;
    style.visuals.code_bg_color = theme::SURFACE_HOVER;
    style.visuals.faint_bg_color = theme::SURFACE;
    style.visuals.selection.bg_fill = theme::FOCUS.gamma_multiply(0.18);
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, theme::FOCUS);
    style.visuals.hyperlink_color = theme::FOCUS;
    style.visuals.warn_fg_color = theme::WARNING;
    style.visuals.error_fg_color = theme::DANGER;

    themed_widget(
        &mut style.visuals.widgets.noninteractive,
        theme::SURFACE,
        theme::SUBTLE_BORDER,
        1.0,
    );
    themed_widget(
        &mut style.visuals.widgets.inactive,
        theme::SURFACE,
        theme::SUBTLE_BORDER,
        1.0,
    );
    themed_widget(
        &mut style.visuals.widgets.hovered,
        theme::SURFACE_HOVER,
        theme::FOCUS,
        1.0,
    );
    themed_widget(
        &mut style.visuals.widgets.active,
        theme::SURFACE_HOVER,
        theme::FOCUS,
        1.5,
    );
    style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.5_f32, theme::TEXT);
    themed_widget(
        &mut style.visuals.widgets.open,
        theme::SURFACE,
        theme::FOCUS,
        1.0,
    );

    style.visuals.handle_shape = egui::style::HandleShape::Circle;
    style.visuals.clip_rect_margin = 8.0;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.interact_size = egui::vec2(40.0, 24.0);
    style.spacing.button_padding = egui::vec2(9.0, 4.0);
    for (text_style, size, family) in [
        (egui::TextStyle::Small, 11.0, egui::FontFamily::Proportional),
        (egui::TextStyle::Body, 13.0, egui::FontFamily::Proportional),
        (
            egui::TextStyle::Button,
            13.0,
            egui::FontFamily::Proportional,
        ),
        (
            egui::TextStyle::Heading,
            18.0,
            egui::FontFamily::Proportional,
        ),
        (
            egui::TextStyle::Monospace,
            13.0,
            egui::FontFamily::Monospace,
        ),
    ] {
        style
            .text_styles
            .insert(text_style, egui::FontId::new(size, family));
    }
    style
}

pub(crate) fn apply_rectangular_style(ctx: &egui::Context) {
    ctx.set_style(rectangular_style());
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Tracker,
    Calibration,
    Settings,
}

struct SettingsDraft {
    config_path: PathBuf,
    server_url: String,
    guild_id: String,
    client_id: String,
    new_token: String,
    frame_interval_ms: u64,
    capture_target: String,
    allow_insecure_ws: bool,
    auto_check_updates: bool,
    available_targets: Vec<(String, String)>,
    message: Option<(String, bool)>,
}

impl SettingsDraft {
    fn from_config(cfg: &ClientConfig, config_path: PathBuf) -> Self {
        let mut draft = Self {
            config_path,
            server_url: cfg.server_url.clone(),
            guild_id: cfg.guild_id.clone(),
            client_id: cfg.client_id.clone(),
            new_token: String::new(),
            frame_interval_ms: cfg.frame_interval_ms,
            capture_target: cfg.capture_target.clone().unwrap_or_else(|| "primary".into()),
            allow_insecure_ws: cfg.allow_insecure_ws,
            auto_check_updates: cfg.auto_check_updates,
            available_targets: Vec::new(),
            message: None,
        };
        draft.refresh_targets();
        draft
    }

    fn refresh_targets(&mut self) {
        #[cfg(windows)]
        {
            self.available_targets = crate::capture::wgc::list_capture_targets();
        }
        #[cfg(not(windows))]
        {
            self.available_targets = vec![("primary".into(), "Primary monitor".into())];
        }
    }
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
    settings: SettingsDraft,
    overlay_model: OverlayModel,
    _overlay_process: Option<OverlayProcess>,
    overlay_handle: Option<OverlayHandle>,
    overlay_connected: bool,
    overlay_editing: bool,
    overlay_preview: bool,
    overlay_settings_open: bool,
    overlay_status: String,
    overlay_save_error: Option<String>,
    pack_update_version: Option<u32>,
    pack_sync_rx: Option<Receiver<Result<Profile, String>>>,
    pack_sync_status: Option<(String, bool)>,
    app_update_available: Option<crate::updater::ReleaseInfo>,
    app_update_check_rx: Option<Receiver<Result<crate::updater::UpdateCheck, String>>>,
    app_update_install_rx: Option<Receiver<Result<PathBuf, String>>>,
    app_update_status: Option<(String, bool)>,
}

impl TrackerApp {
    pub fn new(
        profile: Profile,
        handle: Handle,
        hotkeys: Option<Hotkeys>,
        config_path: PathBuf,
        preview: bool,
    ) -> Self {
        let mut profile = profile;
        if preview {
            profile.layout.overlay.enabled = true;
        }
        let rx = handle.bus.subscribe();
        let timers = TimerBoard::from_profile(&profile);
        let settings = SettingsDraft::from_config(&handle.config, config_path);
        let (overlay_process, overlay_handle, overlay_status) =
            match OverlayProcess::spawn(profile.layout.overlay.clone()) {
                Ok((process, handle)) => {
                    let status = if profile.layout.overlay.enabled {
                        "running"
                    } else {
                        "disabled"
                    }
                    .into();
                    (Some(process), Some(handle), status)
                }
                Err(error) => {
                    tracing::warn!("overlay failed to start: {error:#}");
                    (None, None, format!("startup error: {error:#}"))
                }
            };
        let overlay_connected = overlay_handle.is_some();
        let auto_check = handle.config.auto_check_updates && !preview;
        let mut app = Self {
            calibration: calibration::CalibrationState::new(&profile),
            settings,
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
            overlay_preview: preview,
            overlay_settings_open: false,
            overlay_status,
            overlay_save_error: None,
            pack_update_version: None,
            pack_sync_rx: None,
            pack_sync_status: None,
            app_update_available: None,
            app_update_check_rx: None,
            app_update_install_rx: None,
            app_update_status: None,
        };
        if auto_check && !app.handle.config.update_repo.trim().is_empty() {
            app.start_update_check(true);
        }
        app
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
                Ok(BusMsg::Capture {
                    running,
                    fps,
                    black_frame,
                }) => {
                    self.status.capture_running = running;
                    self.status.detection_fps = fps;
                    self.status.black_frame_warning = black_frame;
                }
                Ok(BusMsg::Server {
                    connected,
                    session_active,
                }) => {
                    self.status.server_connected = connected;
                    self.status.jungle_session_active = session_active;
                }
                Ok(BusMsg::PackUpdated { version }) => {
                    tracing::info!("server advertised new pack version: {version}");
                    if version > self.profile.pack.pack.version {
                        self.pack_update_version = Some(version);
                    }
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
        self.poll_pack_sync();
        self.poll_app_updates(ctx);
        self.pump_overlay_messages(ctx);
        self.publish_overlay_snapshot(now);
    }

    fn start_update_check(&mut self, silent: bool) {
        if self.app_update_check_rx.is_some() || self.app_update_install_rx.is_some() {
            return;
        }
        let repo = self.handle.config.update_repo.trim().to_string();
        if repo.is_empty() {
            if !silent {
                self.app_update_status = Some(("Update repository is not configured".into(), true));
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.app_update_check_rx = Some(rx);
        if !silent {
            self.app_update_status = Some(("Checking GitHub Releases…".into(), false));
        }
        std::thread::Builder::new()
            .name("app-update-check".into())
            .spawn(move || {
                let res = (|| -> Result<crate::updater::UpdateCheck> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    rt.block_on(crate::updater::check_for_updates(&repo))
                })()
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(res);
            })
            .ok();
    }

    fn start_update_install(&mut self) {
        if self.app_update_install_rx.is_some() {
            return;
        }
        let Some(release) = self.app_update_available.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.app_update_install_rx = Some(rx);
        self.app_update_status = Some((
            format!("Downloading and verifying v{}…", release.version),
            false,
        ));
        std::thread::Builder::new()
            .name("app-update-install".into())
            .spawn(move || {
                let res = (|| -> Result<PathBuf> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    rt.block_on(crate::updater::download_and_install(&release))
                })()
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(res);
            })
            .ok();
    }

    fn poll_app_updates(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.app_update_check_rx {
            match rx.try_recv() {
                Ok(Ok(crate::updater::UpdateCheck::Available(rel))) => {
                    let ver = rel.version.clone();
                    self.app_update_available = Some(rel);
                    self.app_update_check_rx = None;
                    self.app_update_status = Some((format!("Update available: v{ver}"), false));
                }
                Ok(Ok(crate::updater::UpdateCheck::UpToDate { current })) => {
                    self.app_update_available = None;
                    self.app_update_check_rx = None;
                    if self.app_update_status.is_some() {
                        self.app_update_status =
                            Some((format!("Up to date (v{current})"), false));
                    }
                }
                Ok(Err(err)) => {
                    self.app_update_check_rx = None;
                    if self.app_update_status.is_some() {
                        self.app_update_status = Some((format!("Update check failed: {err}"), true));
                    } else {
                        tracing::debug!("startup update check skipped/failed: {err}");
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.app_update_check_rx = None;
                }
            }
        }
        if let Some(rx) = &self.app_update_install_rx {
            match rx.try_recv() {
                Ok(Ok(exe_path)) => {
                    self.app_update_install_rx = None;
                    match crate::updater::relaunch_exe(&exe_path) {
                        Ok(()) => {
                            self.app_update_status =
                                Some(("Update installed — restarting…".into(), false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(err) => {
                            self.app_update_status = Some((
                                format!("Update installed; please restart manually ({err:#})"),
                                false,
                            ));
                        }
                    }
                }
                Ok(Err(err)) => {
                    self.app_update_install_rx = None;
                    self.app_update_status = Some((format!("Update install failed: {err}"), true));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.app_update_install_rx = None;
                }
            }
        }
    }

    fn start_pack_sync(&mut self) {
        if self.pack_sync_rx.is_some() {
            return;
        }
        let cfg = self.handle.config.clone();
        let profile = self.profile.clone();
        let (tx, rx) = mpsc::channel();
        self.pack_sync_rx = Some(rx);
        self.pack_sync_status = Some(("Downloading guild pack from server…".into(), false));
        std::thread::Builder::new()
            .name("pack-sync".into())
            .spawn(move || {
                let res = (|| -> Result<Profile> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    let remote = rt.block_on(crate::net::pack_sync::fetch_remote_pack(&cfg))?;
                    crate::net::pack_sync::apply_remote_pack(&profile, remote)
                })()
                .map_err(|e| format!("{e:#}"));
                let _ = tx.send(res);
            })
            .ok();
    }

    fn poll_pack_sync(&mut self) {
        let Some(rx) = &self.pack_sync_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(updated)) => {
                let version = updated.pack.pack.version;
                self.profile = updated;
                self.timers = TimerBoard::from_profile(&self.profile);
                self.calibration = calibration::CalibrationState::new(&self.profile);
                self.pack_update_version = None;
                self.pack_sync_rx = None;
                self.pack_sync_status = Some((format!("Pack updated to v{version}"), false));
                let _ = self
                    .handle
                    .commands
                    .send(Command::ReloadProfile(Box::new(self.profile.clone())));
            }
            Ok(Err(err)) => {
                self.pack_sync_rx = None;
                self.pack_sync_status = Some((format!("Pack sync error: {err}"), true));
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.pack_sync_rx = None;
            }
        }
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
                        self.overlay_status = "overlay process stopped".into();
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
                self.overlay_status = format!("IPC error: {error}");
            }
            _ => {}
        }
    }

    fn apply_overlay_layout(&mut self, ctx: &egui::Context, layout: OverlayLayout) {
        let layout = layout.sanitized();
        let focus_main = !layout.enabled;
        self.profile.layout.overlay = layout;
        if focus_main {
            self.overlay_preview = false;
            self.overlay_editing = false;
            self.send_overlay(OverlayIpc::SetEditing(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        if self.overlay_connected {
            self.overlay_status = if self.profile.layout.overlay.enabled {
                "running"
            } else {
                "disabled"
            }
            .into();
        }
        self.save_overlay_layout();
    }

    fn publish_overlay_snapshot(&mut self, now: f64) {
        let snapshot = if self.overlay_preview {
            preview_snapshot(&self.profile, now)
        } else {
            let presence = self.handle.presence.lock().ok().and_then(|slot| *slot);
            self.overlay_model.snapshot_with_presence(
                &self.timers.timers,
                &self.profile,
                now,
                presence,
            )
        };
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
                self.overlay_status = format!("IPC error: {error}");
            }
            None => {
                self.overlay_connected = false;
                self.overlay_status = "overlay process not running".into();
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

    fn set_overlay_scale(&mut self, scale: f32) {
        let layout = self.profile.layout.overlay.with_scale(scale);
        if layout == self.profile.layout.overlay {
            return;
        }
        self.profile.layout.overlay = layout.clone();
        self.send_overlay(OverlayIpc::ReplaceLayout(layout));
        self.save_overlay_layout();
    }

    fn set_overlay_opacity(&mut self, opacity: f32) {
        let layout = self.profile.layout.overlay.with_opacity(opacity);
        if layout == self.profile.layout.overlay {
            return;
        }
        self.profile.layout.overlay = layout.clone();
        self.send_overlay(OverlayIpc::ReplaceLayout(layout));
        self.save_overlay_layout();
    }

    fn set_overlay_preview(&mut self, ctx: &egui::Context, preview: bool) {
        if self.overlay_preview == preview {
            return;
        }
        if preview && !self.profile.layout.overlay.enabled {
            self.set_overlay_enabled(ctx, true);
        }
        self.overlay_preview = preview;
        // Кнопка находится внутри update после pump: сразу публикуем обычный снимок,
        // чтобы демо-чипы и тосты не оставались в IPC до следующего тика.
        self.publish_overlay_snapshot(crate::now_s());
    }

    fn set_overlay_enabled(&mut self, ctx: &egui::Context, enabled: bool) {
        if self.profile.layout.overlay.enabled == enabled {
            return;
        }
        self.profile.layout.overlay.enabled = enabled;
        if !enabled {
            self.overlay_preview = false;
        }
        if !enabled && self.overlay_editing {
            self.overlay_editing = false;
            self.send_overlay(OverlayIpc::SetEditing(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
        self.send_overlay(OverlayIpc::SetEnabled(enabled));
        if self.overlay_connected {
            self.overlay_status = if enabled {
                "enabled"
            } else {
                "disabled"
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

    fn reset_overlay_appearance(&mut self) {
        let layout = self.profile.layout.overlay.reset_appearance();
        if layout == self.profile.layout.overlay {
            return;
        }
        self.profile.layout.overlay = layout.clone();
        self.send_overlay(OverlayIpc::ReplaceLayout(layout));
        self.save_overlay_layout();
    }

    fn overlay_controls_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut enabled = self.profile.layout.overlay.enabled;
        let editing = self.overlay_editing;
        let preview = self.overlay_preview;
        let hotkey = self.profile.layout.overlay.edit_hotkey.clone();
        let mut edit_clicked = false;
        let mut preview_clicked = false;
        let mut reset_clicked = false;

        egui::Frame::none()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
            .rounding(egui::Rounding::same(6.0))
            .inner_margin(egui::Margin::symmetric(10.0, 7.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut enabled, "Compact Overlay");
                    if !hotkey.is_empty() {
                        egui::Frame::none()
                            .fill(theme::BACKGROUND)
                            .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
                            .rounding(egui::Rounding::same(4.0))
                            .inner_margin(egui::Margin::symmetric(5.0, 1.0))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(timers::short_hotkey(&hotkey))
                                        .size(10.5)
                                        .monospace()
                                        .color(theme::MUTED),
                                )
                                .on_hover_text(format!("Global position edit hotkey: {hotkey}"));
                            });
                    }
                    if enabled {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .selectable_label(self.overlay_settings_open, "Options")
                                .on_hover_text("Overlay scale, opacity, and layout reset")
                                .clicked()
                            {
                                self.overlay_settings_open = !self.overlay_settings_open;
                            }
                            if ui
                                .selectable_label(preview, if preview { "Stop" } else { "Preview" })
                                .on_hover_text(
                                    "Show demo chips and toasts from the pack without sending events",
                                )
                                .clicked()
                            {
                                preview_clicked = true;
                            }
                            if ui
                                .selectable_label(editing, if editing { "Done" } else { "Position" })
                                .on_hover_text("Toggle moving and resizing overlay blocks")
                                .clicked()
                            {
                                edit_clicked = true;
                            }
                        });
                    }
                });
            });

        if enabled != self.profile.layout.overlay.enabled {
            self.set_overlay_enabled(ctx, enabled);
        } else if edit_clicked {
            self.set_overlay_editing(ctx, !self.overlay_editing);
        } else if preview_clicked {
            self.set_overlay_preview(ctx, !preview);
        }

        if let Some(error) = &self.overlay_save_error {
            ui.colored_label(theme::DANGER, format!("Save error: {error}"));
        }
        if !self.overlay_connected && self.profile.layout.overlay.enabled {
            ui.colored_label(theme::WARNING, format!("Overlay: {}", self.overlay_status));
        }
        if self.overlay_preview {
            ui.horizontal(|ui| {
                let (dot_rect, _) =
                    ui.allocate_exact_size(egui::vec2(7.0, 12.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 3.0, theme::FOCUS);
                ui.colored_label(
                    theme::FOCUS,
                    egui::RichText::new("Preview: pack demo mode, no events are sent").size(11.5),
                );
            });
        }

        if !self.profile.layout.overlay.enabled || !self.overlay_settings_open {
            return;
        }

        egui::Frame::none()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
            .rounding(egui::Rounding::same(6.0))
            .inner_margin(egui::Margin::same(8.0))
            .show(ui, |ui| {
                let min_scale_percent = (MIN_OVERLAY_SCALE * 100.0).round() as i32;
                let max_scale_percent = (MAX_OVERLAY_SCALE * 100.0).round() as i32;
                let mut scale_percent = (self.profile.layout.overlay.scale * 100.0).round() as i32;
                let mut new_scale = None;
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label("Scale");
                    if ui
                        .button("−5%")
                        .on_hover_text("Decrease overlay scale by 5%")
                        .clicked()
                    {
                        new_scale =
                            Some((scale_percent - 5).clamp(min_scale_percent, max_scale_percent));
                    }
                    ui.spacing_mut().slider_width = 130.0;
                    let response = ui.add_sized(
                        [130.0, 22.0],
                        egui::Slider::new(
                            &mut scale_percent,
                            min_scale_percent..=max_scale_percent,
                        )
                        .step_by(5.0)
                        .show_value(false),
                    );
                    let response = response.labelled_by(label.id);
                    if response.changed() {
                        new_scale = Some(scale_percent);
                    }
                    let _ = response.on_hover_text(
                        "Personal scale for chips and toasts on this PC: 70–160%, 5% step",
                    );
                    if ui
                        .button("+5%")
                        .on_hover_text("Increase overlay scale by 5%")
                        .clicked()
                    {
                        new_scale =
                            Some((scale_percent + 5).clamp(min_scale_percent, max_scale_percent));
                    }
                    ui.monospace(format!("{scale_percent}%"));
                });
                if let Some(percent) = new_scale {
                    self.set_overlay_scale(percent as f32 / 100.0);
                }

                let min_opacity_percent = (MIN_OVERLAY_OPACITY * 100.0).round() as i32;
                let max_opacity_percent = (MAX_OVERLAY_OPACITY * 100.0).round() as i32;
                let mut opacity_percent =
                    (self.profile.layout.overlay.opacity * 100.0).round() as i32;
                let mut new_opacity = None;
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label("Opacity");
                    if ui
                        .button("−5%")
                        .on_hover_text("Decrease overlay opacity by 5%")
                        .clicked()
                    {
                        new_opacity = Some(
                            (opacity_percent - 5)
                                .clamp(min_opacity_percent, max_opacity_percent),
                        );
                    }
                    ui.spacing_mut().slider_width = 130.0;
                    let response = ui.add_sized(
                        [130.0, 22.0],
                        egui::Slider::new(
                            &mut opacity_percent,
                            min_opacity_percent..=max_opacity_percent,
                        )
                        .step_by(5.0)
                        .show_value(false),
                    );
                    let response = response.labelled_by(label.id);
                    if response.changed() {
                        new_opacity = Some(opacity_percent);
                    }
                    let _ = response.on_hover_text(
                        "Overall opacity for chips and toasts on this PC: 20–100%, 5% step",
                    );
                    if ui
                        .button("+5%")
                        .on_hover_text("Increase overlay opacity by 5%")
                        .clicked()
                    {
                        new_opacity = Some(
                            (opacity_percent + 5)
                                .clamp(min_opacity_percent, max_opacity_percent),
                        );
                    }
                    ui.monospace(format!("{opacity_percent}%"));
                });
                if let Some(percent) = new_opacity {
                    self.set_overlay_opacity(percent as f32 / 100.0);
                }

                ui.horizontal_wrapped(|ui| {
                    ui.small(format!("Status: {}", self.overlay_status));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(egui::RichText::new("Reset View").color(theme::WARNING))
                            .on_hover_text(
                                "Restore default positions, sizes, scale (100%), and opacity (90%)",
                            )
                            .clicked()
                        {
                            reset_clicked = true;
                        }
                    });
                });
            });
        if reset_clicked {
            self.reset_overlay_appearance();
        }
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        let has_token = !self.handle.config.token.trim().is_empty();
        let (capture_text, capture_color) = if self.status.capture_running {
            (
                format!("Capture {:.1} FPS", self.status.detection_fps),
                theme::READY,
            )
        } else {
            ("Capture off".to_string(), theme::MUTED)
        };
        let (server_text, server_color) = if self.status.server_connected {
            ("Synced".to_string(), theme::READY)
        } else if !has_token {
            ("Local mode".to_string(), theme::MUTED)
        } else {
            ("Offline".to_string(), theme::DANGER)
        };
        let (jungle_text, jungle_color) = if self.status.jungle_session_active {
            ("Voice active".to_string(), theme::READY)
        } else {
            ("Voice idle".to_string(), theme::MUTED)
        };
        let pill = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
            egui::Frame::none()
                .fill(color.gamma_multiply(0.11))
                .stroke(egui::Stroke::new(1.0_f32, color.gamma_multiply(0.32)))
                .rounding(egui::Rounding::same(10.0))
                .inner_margin(egui::Margin::symmetric(8.0, 2.5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(6.0, 12.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 2.8, color);
                        ui.label(egui::RichText::new(text).size(11.0).color(color));
                    });
                });
        };
        ui.horizontal_wrapped(|ui| {
            pill(ui, capture_text, capture_color);
            pill(ui, server_text, server_color);
            pill(ui, jungle_text, jungle_color);
            if crate::detect::ocr::is_available() {
                pill(ui, "OCR Ready".to_string(), theme::FOCUS);
            }
        });
        if self.status.black_frame_warning {
            egui::Frame::none()
                .fill(theme::WARNING.gamma_multiply(0.12))
                .stroke(egui::Stroke::new(1.0_f32, theme::WARNING.gamma_multiply(0.6)))
                .rounding(egui::Rounding::same(5.0))
                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                .show(ui, |ui| {
                    ui.colored_label(
                        theme::WARNING,
                        egui::RichText::new(
                            "Black capture frame — switch the game to Borderless Window or change capture target in Settings",
                        )
                        .size(11.5),
                    );
                });
        }
        if !self.status.server_connected && has_token {
            egui::Frame::none()
                .fill(theme::DANGER.gamma_multiply(0.10))
                .stroke(egui::Stroke::new(1.0_f32, theme::DANGER.gamma_multiply(0.55)))
                .rounding(egui::Rounding::same(5.0))
                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                .show(ui, |ui| {
                    ui.colored_label(
                        theme::DANGER,
                        egui::RichText::new(
                            "Server disconnected — timers, overlay, and hotkeys are still running locally",
                        )
                        .size(11.5),
                    );
                });
        }
        if let Some(release) = self.app_update_available.clone() {
            let mut install_clicked = false;
            egui::Frame::none()
                .fill(theme::FOCUS.gamma_multiply(0.12))
                .stroke(egui::Stroke::new(1.0_f32, theme::FOCUS.gamma_multiply(0.6)))
                .rounding(egui::Rounding::same(5.0))
                .inner_margin(egui::Margin::symmetric(8.0, 4.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            theme::FOCUS,
                            egui::RichText::new(format!(
                                "New version v{} available (current v{})",
                                release.version,
                                crate::updater::CURRENT_VERSION
                            ))
                            .size(11.5),
                        );
                        if ui
                            .add_enabled(
                                self.app_update_install_rx.is_none(),
                                egui::Button::new("Download & Restart"),
                            )
                            .clicked()
                        {
                            install_clicked = true;
                        }
                    });
                });
            if install_clicked {
                self.start_update_install();
            }
        }
        if let Some((msg, is_err)) = &self.pack_sync_status {
            ui.colored_label(
                if *is_err { theme::DANGER } else { theme::READY },
                egui::RichText::new(msg).size(11.5),
            );
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.strong("Server Connection");
                ui.add_space(4.0);
                egui::Grid::new("settings_conn_grid")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Server URL:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.server_url)
                                .desired_width(280.0),
                        );
                        ui.end_row();

                        ui.label("Guild ID:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.guild_id)
                                .desired_width(180.0),
                        );
                        ui.end_row();

                        ui.label("Client ID:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.client_id)
                                .desired_width(180.0),
                        );
                        ui.end_row();

                        ui.label("New Token:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.new_token)
                                .password(true)
                                .hint_text("•••• (leave blank to keep existing)")
                                .desired_width(240.0),
                        );
                        ui.end_row();
                    });

                ui.checkbox(
                    &mut self.settings.allow_insecure_ws,
                    "Allow unencrypted ws:// (local debugging only)",
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.strong("Screen Capture (Windows Graphics Capture)");
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Capture target:");
                    let selected_label = self
                        .settings
                        .available_targets
                        .iter()
                        .find(|(k, _)| k == &self.settings.capture_target)
                        .map(|(_, v)| v.clone())
                        .unwrap_or_else(|| self.settings.capture_target.clone());
                    egui::ComboBox::from_id_salt("capture_target_combo")
                        .selected_text(selected_label)
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            for (key, label) in &self.settings.available_targets {
                                ui.selectable_value(
                                    &mut self.settings.capture_target,
                                    key.clone(),
                                    label,
                                );
                            }
                        });
                    if ui.button("Refresh").clicked() {
                        self.settings.refresh_targets();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Frame interval (ms):");
                    ui.add(
                        egui::Slider::new(&mut self.settings.frame_interval_ms, 50..=500)
                            .step_by(10.0),
                    );
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                ui.strong(format!(
                    "Application Updates (v{})",
                    crate::updater::CURRENT_VERSION
                ));
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.settings.auto_check_updates,
                    "Check for updates on startup",
                );
                let mut check_updates_clicked = false;
                let mut install_update_clicked = false;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.app_update_check_rx.is_none()
                                && self.app_update_install_rx.is_none(),
                            egui::Button::new("Check for Updates"),
                        )
                        .clicked()
                    {
                        check_updates_clicked = true;
                    }
                    if let Some(release) = &self.app_update_available {
                        if ui
                            .add_enabled(
                                self.app_update_install_rx.is_none(),
                                egui::Button::new(format!(
                                    "Install v{} & Restart",
                                    release.version
                                )),
                            )
                            .clicked()
                        {
                            install_update_clicked = true;
                        }
                    }
                });
                if check_updates_clicked {
                    self.start_update_check(false);
                }
                if install_update_clicked {
                    self.start_update_install();
                }
                if let Some((msg, is_err)) = &self.app_update_status {
                    ui.colored_label(if *is_err { theme::DANGER } else { theme::READY }, msg);
                }

                ui.add_space(8.0);
                if ui.button("Save Settings").clicked() {
                    let mut updated = self.handle.config.clone();
                    updated.server_url = self.settings.server_url.trim().to_string();
                    updated.guild_id = self.settings.guild_id.trim().to_string();
                    updated.client_id = self.settings.client_id.trim().to_string();
                    if !self.settings.new_token.trim().is_empty() {
                        updated.token = self.settings.new_token.trim().to_string();
                    }
                    updated.frame_interval_ms = self.settings.frame_interval_ms;
                    updated.capture_target = if self.settings.capture_target == "primary" {
                        None
                    } else {
                        Some(self.settings.capture_target.clone())
                    };
                    updated.allow_insecure_ws = self.settings.allow_insecure_ws;
                    updated.auto_check_updates = self.settings.auto_check_updates;
                    match updated.save(&self.settings.config_path) {
                        Ok(()) => {
                            self.handle.config = updated;
                            self.settings.new_token.clear();
                            self.settings.message = Some((
                                "Settings saved. Restart the app to apply a new server URL or capture target.".into(),
                                false,
                            ));
                        }
                        Err(e) => {
                            self.settings.message = Some((format!("Error: {e:#}"), true));
                        }
                    }
                }
                if let Some((msg, is_err)) = &self.settings.message {
                    ui.colored_label(if *is_err { theme::DANGER } else { theme::READY }, msg);
                }
            });
    }

    fn feed_ui(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(format!("Event Feed · {}", self.feed.len()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("Local time")
                        .size(11.0)
                        .color(theme::MUTED),
                );
            });
        });
        egui::ScrollArea::vertical()
            .id_salt("event_feed_scroll")
            .max_height(132.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if self.feed.is_empty() {
                    ui.colored_label(
                        theme::MUTED,
                        "No events yet. Click a trigger name to manually fire an event.",
                    );
                    return;
                }
                for (e, who) in &self.feed {
                    let def = self.profile.trigger(&e.trigger);
                    let label = def.map(|t| t.label()).unwrap_or(&e.trigger);
                    let cat_color = def
                        .map(|t| theme::category_color(t.category))
                        .unwrap_or(theme::MUTED);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(timers::clock(e.observed_at))
                                .size(11.5)
                                .monospace()
                                .color(theme::MUTED),
                        );
                        ui.label(egui::RichText::new("■").size(9.0).color(cat_color));
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(label).size(12.0).color(theme::TEXT),
                            )
                            .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(who.caption())
                                    .size(11.0)
                                    .color(theme::MUTED),
                            );
                            if e.source == Source::Auto {
                                ui.label(
                                    egui::RichText::new(format!("{:.2}", e.confidence))
                                        .size(11.0)
                                        .monospace()
                                        .color(theme::MUTED),
                                );
                            }
                        });
                    });
                }
            });
    }
}

impl eframe::App for TrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        egui::TopBottomPanel::top("status")
            .frame(
                egui::Frame::none()
                    .fill(theme::BACKGROUND)
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, Tab::Tracker, "Tracker");
                    ui.selectable_value(&mut self.tab, Tab::Calibration, "Calibration");
                    ui.selectable_value(&mut self.tab, Tab::Settings, "Settings");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("v{}", crate::updater::CURRENT_VERSION))
                                .size(11.0)
                                .monospace()
                                .color(theme::MUTED),
                        );
                        if let Some(version) = self.pack_update_version {
                            let mut sync_clicked = false;
                            if ui
                                .add_enabled(
                                    self.pack_sync_rx.is_none(),
                                    egui::Button::new(
                                        egui::RichText::new(format!("↑ Pack v{version}"))
                                            .size(11.5)
                                            .color(theme::WARNING),
                                    ),
                                )
                                .on_hover_text("Click to download the updated guild pack from server")
                                .clicked()
                            {
                                sync_clicked = true;
                            }
                            if sync_clicked {
                                self.start_pack_sync();
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                self.status_line(ui);
            });
        egui::TopBottomPanel::bottom("app_footer")
            .frame(
                egui::Frame::none()
                    .fill(theme::BACKGROUND)
                    .inner_margin(egui::Margin::symmetric(12.0, 4.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("thanks aichi for helping")
                                .size(10.5)
                                .italics()
                                .color(theme::MUTED.gamma_multiply(0.8)),
                        );
                    });
                });
            });
        if self.tab == Tab::Tracker {
            egui::TopBottomPanel::bottom("event_feed")
                .frame(
                    egui::Frame::none()
                        .fill(theme::BACKGROUND)
                        .inner_margin(egui::Margin::symmetric(12.0, 4.0)),
                )
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(theme::SURFACE)
                        .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
                        .rounding(egui::Rounding::same(6.0))
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            self.feed_ui(ui);
                        });
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme::BACKGROUND)
                    .inner_margin(egui::Margin::symmetric(12.0, 4.0)),
            )
            .show(ctx, |ui| match self.tab {
                Tab::Tracker => {
                    egui::ScrollArea::vertical()
                        .id_salt("tracker_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.overlay_controls_ui(ctx, ui);
                            ui.add_space(8.0);
                            match self.timers.ui(ui, crate::now_s()) {
                                Some(TimerAction::Fire(trigger)) => {
                                    let _ = self.handle.commands.send(Command::Fire { trigger });
                                }
                                Some(TimerAction::Reset(trigger)) => {
                                    let _ =
                                        self.handle.commands.send(Command::ResetTimer { trigger });
                                }
                                None => {}
                            }
                        });
                }
                Tab::Calibration => {
                    if self
                        .calibration
                        .ui(ctx, ui, &mut self.profile, &self.handle)
                        == CalibrationAction::ProfileChanged
                    {
                        self.timers = TimerBoard::from_profile(&self.profile);
                        let _ = self
                            .handle
                            .commands
                            .send(Command::ReloadProfile(Box::new(self.profile.clone())));
                    }
                }
                Tab::Settings => self.settings_ui(ui),
            });
        // Timers tick smoothly at 10 Hz.
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// Generates a crisp 32×32 tactical shield app icon for the taskbar and window title bar.
fn app_icon() -> egui::IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let fx = (x as f32 - 15.5) / 14.0;
            let fy = (y as f32 - 15.5) / 14.0;
            // Tactical pentagon shield silhouette.
            let inside = if fy < -0.55 {
                fx.abs() <= (fy + 1.05) * 1.85
            } else if fy < 0.30 {
                fx.abs() <= 0.92
            } else {
                fx.abs() <= (1.0 - (fy - 0.30) / 0.72) * 0.92
            };
            if !inside {
                continue;
            }
            let border = fx.abs() > 0.78 || fy < -0.82 || (fy > 0.30 && fx.abs() > (1.0 - (fy - 0.30) / 0.72) * 0.78);
            // Inner timer arc/hands
            let dist = (fx * fx + (fy + 0.05) * (fy + 0.05)).sqrt();
            let ring = (dist - 0.45).abs() < 0.09;
            let hand = (fx.abs() < 0.07 && (-0.38..0.05).contains(&fy))
                || (fy.abs() < 0.07 && (-0.02..0.32).contains(&fx));
            let px: [u8; 4] = if border {
                [56, 189, 248, 255] // focus cyan border
            } else if ring || hand {
                [248, 250, 252, 255] // crisp white clock
            } else {
                [18, 24, 38, 255] // dark slate fill
            };
            rgba[idx..idx + 4].copy_from_slice(&px);
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

fn native_options(config: &WidgetConfig) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!(
            "GvG Cooldown Tracker v{}",
            crate::updater::CURRENT_VERSION
        ))
        .with_icon(std::sync::Arc::new(app_icon()))
        .with_inner_size([560.0, 680.0])
        .with_min_inner_size([480.0, 520.0]);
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
        scale: 1.0,
        opacity: defaults.opacity,
        strip_version: defaults.strip_version,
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
    config_path: PathBuf,
    preview: bool,
) -> Result<()> {
    let options = native_options(&widget_config);
    let app = TrackerApp::new(profile, handle, hotkeys, config_path, preview);
    eframe::run_native(
        "GvG Cooldown Tracker",
        options,
        Box::new(move |cc| {
            apply_rectangular_style(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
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
    fn rectangular_style_removes_rounding_and_preserves_border_room() {
        let style = rectangular_style();
        assert_eq!(style.visuals.window_rounding, egui::Rounding::same(6.0));
        assert_eq!(style.visuals.menu_rounding, egui::Rounding::same(6.0));
        for widget in [
            &style.visuals.widgets.noninteractive,
            &style.visuals.widgets.inactive,
            &style.visuals.widgets.hovered,
            &style.visuals.widgets.active,
            &style.visuals.widgets.open,
        ] {
            assert_eq!(widget.rounding, egui::Rounding::same(5.0));
            assert_eq!(widget.expansion, 0.0);
        }
        assert!(style.visuals.clip_rect_margin >= 8.0);
        assert_eq!(style.visuals.panel_fill, theme::BACKGROUND);
        assert_eq!(style.spacing.interact_size.y, 24.0);
        assert_eq!(style.text_styles[&egui::TextStyle::Body].size, 13.0);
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
