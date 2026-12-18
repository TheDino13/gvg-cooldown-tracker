//! UI отдельного overlay-процесса. Здесь нет детекции, capture и сетевого клиента.

use super::ipc::OverlayIpc;
use super::model::{ChipData, OverlaySnapshot, ToastData};
use crate::config::{OverlayLayout, OverlayRect, TriggerCategory};
use crate::gui::native::{self, MonitorGeometry, WindowStatus};
use anyhow::{Context, Result};
use eframe::egui;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

const DARK: egui::Color32 = egui::Color32::from_rgba_premultiplied(7, 10, 16, 220);
const EDIT: egui::Color32 = egui::Color32::from_rgb(220, 170, 40);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Chips,
    Toasts,
}

impl BlockKind {
    fn label(self) -> &'static str {
        match self {
            Self::Chips => "Чипы",
            Self::Toasts => "Тосты",
        }
    }

    fn viewport_id(self) -> egui::ViewportId {
        match self {
            Self::Chips => egui::ViewportId::ROOT,
            Self::Toasts => toasts_viewport_id(),
        }
    }
}

fn toasts_viewport_id() -> egui::ViewportId {
    egui::ViewportId(egui::Id::new("gvg_overlay_toasts"))
}

struct BlockRuntime {
    kind: BlockKind,
    title: String,
    rect: OverlayRect,
    monitor: MonitorGeometry,
    last_pixel: Option<(egui::Pos2, egui::Vec2)>,
    pending: Option<(OverlayRect, f64)>,
    dragging: bool,
    resizing: bool,
    resize_origin: OverlayRect,
    resize_motion: egui::Vec2,
    native_status: String,
    next_native_at: f64,
}

impl BlockRuntime {
    fn new(kind: BlockKind, rect: OverlayRect) -> Self {
        let name = match kind {
            BlockKind::Chips => "Chips",
            BlockKind::Toasts => "Toasts",
        };
        Self {
            kind,
            title: format!("GvG Overlay {name} {}", std::process::id()),
            rect,
            monitor: native::primary_monitor(),
            last_pixel: None,
            pending: None,
            dragging: false,
            resizing: false,
            resize_origin: rect,
            resize_motion: egui::Vec2::ZERO,
            native_status: "ожидание HWND".into(),
            next_native_at: 0.0,
        }
    }

    fn requested_rect(&self) -> OverlayRect {
        self.pending.map(|(rect, _)| rect).unwrap_or(self.rect)
    }

    fn pixel_rect(&self, rect: OverlayRect) -> (egui::Pos2, egui::Vec2) {
        let monitor = &self.monitor;
        (
            egui::pos2(
                monitor.x + rect.x * monitor.width,
                monitor.y + rect.y * monitor.height,
            ),
            egui::vec2(rect.w * monitor.width, rect.h * monitor.height),
        )
    }

    fn builder(&self, editing: bool, visible: bool) -> egui::ViewportBuilder {
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.title.clone())
            .with_resizable(false)
            .with_transparent(false)
            .with_decorations(false)
            .with_always_on_top()
            .with_active(false)
            .with_taskbar(false)
            .with_close_button(false)
            .with_minimize_button(false)
            .with_maximize_button(false)
            .with_mouse_passthrough(!editing)
            .with_visible(visible);
        if !self.dragging && !self.resizing {
            let (position, size) = self.pixel_rect(self.requested_rect());
            builder = builder.with_position(position).with_inner_size(size);
        }
        builder
    }

    fn set_rect(&mut self, rect: OverlayRect) {
        self.rect = rect.sanitized(self.rect);
        self.pending = None;
        self.last_pixel = None;
        self.dragging = false;
        self.resizing = false;
        self.resize_motion = egui::Vec2::ZERO;
    }

    fn refresh_monitor(&mut self) {
        if let Some(monitor) = native::monitor_for_window(&self.title) {
            if monitor != self.monitor {
                self.monitor = monitor;
                self.last_pixel = None;
            }
        }
    }

    fn refresh_native(&mut self, now: f64) {
        if now < self.next_native_at {
            return;
        }
        self.next_native_at = now + 0.10;
        match native::configure(&self.title) {
            Ok(WindowStatus::Applied) => {
                self.native_status = "вне захвата".into();
            }
            Ok(WindowStatus::NotFound) => {
                self.native_status = "ожидание HWND".into();
                self.next_native_at = now + 0.5;
            }
            Ok(WindowStatus::Unsupported) => {
                self.native_status = "только Windows".into();
                self.next_native_at = now + 60.0;
            }
            Err(error) => {
                self.native_status = format!("ошибка окна: {error:#}");
                self.next_native_at = now + 2.0;
            }
        }
    }

    fn begin_resize(&mut self) {
        self.resize_origin = self.requested_rect();
        self.pending = None;
        self.resize_motion = egui::Vec2::ZERO;
        self.resizing = true;
    }

    fn end_resize(&mut self) {
        self.resizing = false;
        self.resize_motion = egui::Vec2::ZERO;
    }

    fn min_size_px(&self) -> egui::Vec2 {
        let scale = self.monitor.ui_scale();
        match self.kind {
            BlockKind::Chips => egui::vec2(160.0 * scale, 70.0 * scale),
            BlockKind::Toasts => egui::vec2(220.0 * scale, 54.0 * scale),
        }
    }

    fn preview_rect(&self) -> OverlayRect {
        if !self.resizing {
            return self.requested_rect();
        }
        let monitor = &self.monitor;
        let min = self.min_size_px();
        let width = (self.resize_origin.w * monitor.width + self.resize_motion.x)
            .clamp(min.x, monitor.width);
        let height = (self.resize_origin.h * monitor.height + self.resize_motion.y)
            .clamp(min.y, monitor.height);
        OverlayRect {
            x: self.resize_origin.x,
            y: self.resize_origin.y,
            w: width / monitor.width,
            h: height / monitor.height,
        }
        .sanitized(self.resize_origin)
    }

    fn preview_resize(&mut self, delta: egui::Vec2) {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            return;
        }
        if !self.resizing {
            self.begin_resize();
        }
        self.resize_motion += delta;
    }

    fn finish_resize(&mut self, now: f64) {
        if !self.resizing {
            return;
        }
        let preview = self.preview_rect();
        self.end_resize();
        if rect_changed(preview, self.rect, &self.monitor) {
            self.pending = Some((preview, now));
        }
    }

    fn sync_geometry(&mut self, outer: egui::Rect, now: f64) -> bool {
        if self.dragging || self.resizing {
            return false;
        }
        let monitor = &self.monitor;
        let actual = OverlayRect {
            x: (outer.min.x - monitor.x) / monitor.width,
            y: (outer.min.y - monitor.y) / monitor.height,
            w: outer.width() / monitor.width,
            h: outer.height() / monitor.height,
        }
        .sanitized(self.rect);

        let changed = if let Some((pending, since)) = self.pending {
            if rect_close(actual, pending, monitor) || now - since >= 1.0 {
                self.pending = None;
                rect_changed(actual, self.rect, monitor)
            } else {
                return false;
            }
        } else {
            rect_changed(actual, self.rect, monitor)
        };
        if changed {
            self.rect = actual;
            self.last_pixel = Some((outer.min, outer.size()));
        }
        changed
    }
}

fn rect_close(a: OverlayRect, b: OverlayRect, monitor: &MonitorGeometry) -> bool {
    (a.x - b.x).abs() * monitor.width <= 0.75
        && (a.y - b.y).abs() * monitor.height <= 0.75
        && (a.w - b.w).abs() * monitor.width <= 0.75
        && (a.h - b.h).abs() * monitor.height <= 0.75
}

fn rect_changed(a: OverlayRect, b: OverlayRect, monitor: &MonitorGeometry) -> bool {
    !rect_close(a, b, monitor)
}

#[derive(Default)]
struct BlockDraw {
    layout_changed: bool,
    close_requested: bool,
}

type TextureCache = HashMap<PathBuf, Option<egui::TextureHandle>>;

struct OverlayApp {
    rx: Receiver<OverlayIpc>,
    enabled: bool,
    editing: bool,
    edit_hotkey: String,
    snapshot: OverlaySnapshot,
    chips: BlockRuntime,
    toasts: BlockRuntime,
    textures: TextureCache,
    root_visible: Option<bool>,
    root_passthrough: Option<bool>,
}

impl OverlayApp {
    fn new(rx: Receiver<OverlayIpc>) -> Self {
        let layout = OverlayLayout::default();
        let mut chips = BlockRuntime::new(BlockKind::Chips, layout.chips);
        chips.last_pixel = Some(chips.pixel_rect(chips.rect));
        Self {
            rx,
            enabled: false,
            editing: false,
            edit_hotkey: layout.edit_hotkey,
            snapshot: OverlaySnapshot::default(),
            chips,
            toasts: BlockRuntime::new(BlockKind::Toasts, layout.toasts),
            textures: HashMap::new(),
            root_visible: Some(false),
            root_passthrough: Some(true),
        }
    }

    fn layout(&self) -> OverlayLayout {
        OverlayLayout {
            enabled: self.enabled,
            edit_hotkey: self.edit_hotkey.clone(),
            chips: self.chips.rect,
            toasts: self.toasts.rect,
        }
    }

    fn publish_layout(&self) {
        let message = OverlayIpc::LayoutChanged(self.layout());
        let stdout = std::io::stdout();
        let mut output = stdout.lock();
        let result: Result<()> = (|| {
            serde_json::to_writer(&mut output, &message)?;
            output.write_all(b"\n")?;
            output.flush()?;
            Ok(())
        })();
        if let Err(error) = result {
            tracing::warn!("overlay layout IPC: {error}");
        }
    }

    fn replace_layout(&mut self, layout: OverlayLayout) {
        let layout = layout.sanitized();
        self.enabled = layout.enabled;
        self.edit_hotkey = layout.edit_hotkey;
        self.chips.set_rect(layout.chips);
        self.toasts.set_rect(layout.toasts);
    }

    fn set_editing(&mut self, ctx: &egui::Context, editing: bool) {
        self.editing = editing;
        for block in [&mut self.chips, &mut self.toasts] {
            block.dragging = false;
            block.end_resize();
        }
        if editing {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn pump(&mut self, ctx: &egui::Context) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(OverlayIpc::Snapshot(snapshot)) => self.snapshot = snapshot,
                Ok(OverlayIpc::SetEnabled(enabled)) => {
                    self.enabled = enabled;
                    if !enabled {
                        self.set_editing(ctx, false);
                    }
                }
                Ok(OverlayIpc::SetEditing(editing)) => self.set_editing(ctx, editing),
                Ok(OverlayIpc::ReplaceLayout(layout)) => {
                    let enabled = layout.enabled;
                    self.replace_layout(layout);
                    if !enabled {
                        self.set_editing(ctx, false);
                    }
                }
                Ok(OverlayIpc::LayoutChanged(_)) => {}
                Ok(OverlayIpc::Error(error)) => tracing::warn!("overlay IPC: {error}"),
                Ok(OverlayIpc::Shutdown) | Err(TryRecvError::Disconnected) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return false;
                }
                Err(TryRecvError::Empty) => return true,
            }
        }
    }

    fn apply_root(&mut self, ctx: &egui::Context, visible: bool) {
        if self.root_visible != Some(visible) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(visible));
            self.root_visible = Some(visible);
        }
        let passthrough = !self.editing;
        if self.root_passthrough != Some(passthrough) {
            ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(passthrough));
            self.root_passthrough = Some(passthrough);
        }
        if !self.chips.dragging && !self.chips.resizing {
            let pixel = self.chips.pixel_rect(self.chips.requested_rect());
            if self.chips.last_pixel != Some(pixel) {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pixel.0));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(pixel.1));
                self.chips.last_pixel = Some(pixel);
            }
        }
    }
}

impl eframe::App for OverlayApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.pump(ctx) {
            return;
        }
        self.chips.refresh_monitor();
        self.toasts.refresh_monitor();

        let chips_visible = self.enabled && (self.editing || !self.snapshot.chips.is_empty());
        let toasts_visible = self.enabled && (self.editing || !self.snapshot.toasts.is_empty());
        self.apply_root(ctx, chips_visible);

        let mut layout_changed = false;
        let mut close_requested = false;
        if chips_visible {
            let result = {
                let Self {
                    chips,
                    snapshot,
                    textures,
                    editing,
                    ..
                } = self;
                draw_block(
                    ctx,
                    egui::ViewportClass::Root,
                    chips,
                    snapshot,
                    textures,
                    *editing,
                )
            };
            layout_changed |= result.layout_changed;
            close_requested |= result.close_requested;
        }

        if toasts_visible {
            let builder = self.toasts.builder(self.editing, true);
            let mut result = BlockDraw::default();
            {
                let Self {
                    toasts,
                    snapshot,
                    textures,
                    editing,
                    ..
                } = self;
                ctx.show_viewport_immediate(toasts_viewport_id(), builder, |ctx, class| {
                    result = draw_block(ctx, class, toasts, snapshot, textures, *editing);
                });
            }
            layout_changed |= result.layout_changed;
            close_requested |= result.close_requested;
        }

        if close_requested {
            self.enabled = false;
            self.set_editing(ctx, false);
            self.publish_layout();
        } else if layout_changed {
            self.publish_layout();
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

fn draw_block(
    ctx: &egui::Context,
    class: egui::ViewportClass,
    block: &mut BlockRuntime,
    snapshot: &OverlaySnapshot,
    textures: &mut TextureCache,
    editing: bool,
) -> BlockDraw {
    if class == egui::ViewportClass::Embedded {
        egui::Window::new(block.kind.label()).show(ctx, |ui| {
            draw_content(ctx, ui, block, snapshot, textures, editing);
        });
        return BlockDraw::default();
    }

    block.refresh_monitor();
    let now = crate::now_s();
    block.refresh_native(now);
    let mouse_down = native::primary_button_down();
    if block.dragging && !mouse_down {
        block.dragging = false;
    }
    if block.resizing && !mouse_down {
        block.finish_resize(now);
    }
    if !editing {
        block.dragging = false;
        block.end_resize();
    }
    let close_requested = ctx.input(|input| input.viewport().close_requested());
    if close_requested {
        ctx.send_viewport_cmd_to(block.kind.viewport_id(), egui::ViewportCommand::CancelClose);
    }
    let result = BlockDraw {
        layout_changed: ctx
            .input(|input| input.viewport().outer_rect)
            .is_some_and(|outer| block.sync_geometry(outer, now)),
        close_requested,
    };
    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show(ctx, |ui| {
            draw_content(ctx, ui, block, snapshot, textures, editing);
        });
    result
}

fn draw_content(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    block: &mut BlockRuntime,
    snapshot: &OverlaySnapshot,
    textures: &mut TextureCache,
    editing: bool,
) {
    let block_rect = ui.max_rect();
    let scale = block.monitor.ui_scale();
    if editing {
        ui.painter().rect_filled(
            block_rect,
            6.0 * scale,
            egui::Color32::from_rgba_premultiplied(20, 24, 32, 150),
        );
        draw_move_strip(ctx, ui, block, block_rect, scale);
    }

    let kind = block.kind;
    let scroll_id = match kind {
        BlockKind::Chips => "overlay_chips_scroll",
        BlockKind::Toasts => "overlay_toasts_scroll",
    };
    egui::ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false])
        .show(ui, |ui| match kind {
            BlockKind::Chips => {
                for chip in &snapshot.chips {
                    draw_chip(ctx, ui, chip, textures, scale);
                }
            }
            BlockKind::Toasts => {
                let now = crate::now_s();
                for toast in snapshot
                    .toasts
                    .iter()
                    .filter(|toast| toast.expires_at > now)
                    .take(3)
                {
                    draw_toast(ui, toast, scale);
                }
            }
        });

    if editing {
        ui.painter()
            .rect_stroke(block_rect, 6.0 * scale, egui::Stroke::new(1.5_f32, EDIT));
        draw_resize_handle(ui, block, block_rect, scale);
    }
}

fn draw_move_strip(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    block: &mut BlockRuntime,
    block_rect: egui::Rect,
    scale: f32,
) {
    let height = 24.0 * scale;
    let strip = egui::Rect::from_min_size(block_rect.min, egui::vec2(block_rect.width(), height));
    let response = ui.interact(strip, ui.id().with("move"), egui::Sense::drag());
    ui.painter()
        .rect_filled(strip, 4.0 * scale, egui::Color32::from_rgb(55, 65, 80));
    ui.painter().text(
        strip.center(),
        egui::Align2::CENTER_CENTER,
        format!("{} · Тяни за эту полосу", block.kind.label()),
        egui::FontId::proportional(11.0 * scale),
        egui::Color32::WHITE,
    );
    if response.is_pointer_button_down_on() {
        block.dragging = true;
    }
    if response.drag_started() {
        block.dragging = true;
        ctx.send_viewport_cmd_to(block.kind.viewport_id(), egui::ViewportCommand::StartDrag);
    }
    if response.drag_stopped() {
        block.dragging = false;
    }
    ui.add_space(height);
}

fn draw_resize_handle(
    ui: &mut egui::Ui,
    block: &mut BlockRuntime,
    block_rect: egui::Rect,
    scale: f32,
) {
    let size = egui::vec2(64.0 * scale, 22.0 * scale);
    let rect = egui::Rect::from_min_size(block_rect.right_bottom() - size, size);
    let response = ui.interact(rect, ui.id().with("resize"), egui::Sense::drag());
    if response.is_pointer_button_down_on() && !block.resizing {
        block.begin_resize();
    }
    if response.drag_started() && !block.resizing {
        block.begin_resize();
    }
    if response.dragged() && block.resizing {
        block.preview_resize(response.drag_delta());
    }
    if response.drag_stopped() {
        block.finish_resize(crate::now_s());
    }

    let color = if block.resizing {
        EDIT
    } else {
        egui::Color32::from_rgb(90, 105, 125)
    };
    ui.painter().rect_filled(rect, 4.0 * scale, color);
    let label = if block.resizing {
        let (_, size) = block.pixel_rect(block.preview_rect());
        format!("{:.0} × {:.0}", size.x, size.y)
    } else {
        "Ресайз".into()
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(10.0 * scale),
        egui::Color32::WHITE,
    );
}

fn draw_chip(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    chip: &ChipData,
    textures: &mut TextureCache,
    scale: f32,
) {
    let color = category_color(chip.category);
    let highlight = chip.remaining_s <= 1.0;
    let stroke = if highlight {
        egui::Stroke::new(2.0 * scale, color.gamma_multiply(1.25))
    } else {
        egui::Stroke::new(1.2 * scale, color)
    };
    egui::Frame::none()
        .fill(DARK)
        .stroke(stroke)
        .rounding(6.0 * scale)
        .inner_margin(egui::Margin::same(6.0 * scale))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                draw_icon(ctx, ui, chip, textures, color, scale);
                let seconds_width = 42.0 * scale;
                let label_width = (ui.available_width() - seconds_width - 6.0 * scale).max(20.0);
                ui.add_sized(
                    [label_width, 24.0 * scale],
                    egui::Label::new(egui::RichText::new(&chip.label).size(12.0 * scale))
                        .truncate(),
                );
                ui.add_sized(
                    [seconds_width, 24.0 * scale],
                    egui::Label::new(
                        egui::RichText::new(format!("{:.0}", chip.remaining_s.ceil()))
                            .size(17.0 * scale)
                            .color(if highlight {
                                color.gamma_multiply(1.25)
                            } else {
                                color
                            })
                            .strong(),
                    ),
                );
            });
        });
    ui.add_space(4.0 * scale);
}

fn draw_icon(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    chip: &ChipData,
    textures: &mut TextureCache,
    color: egui::Color32,
    scale: f32,
) {
    let size = egui::vec2(28.0 * scale, 28.0 * scale);
    if let Some(path) = &chip.icon {
        let texture = textures
            .entry(path.clone())
            .or_insert_with(|| load_texture(ctx, path));
        if let Some(texture) = texture {
            ui.add(egui::Image::new((texture.id(), texture.size_vec2())).fit_to_exact_size(size));
            return;
        }
    }
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 5.0 * scale, color.gamma_multiply(0.45));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        &chip.icon_text,
        egui::FontId::proportional(10.0 * scale),
        egui::Color32::WHITE,
    );
}

fn load_texture(ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
    match image::open(path) {
        Ok(image) => {
            let rgba = image.into_rgba8();
            let (width, height) = rgba.dimensions();
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                rgba.as_raw(),
            );
            Some(ctx.load_texture(path.to_string_lossy(), image, egui::TextureOptions::LINEAR))
        }
        Err(error) => {
            tracing::warn!("overlay icon {}: {error}", path.display());
            None
        }
    }
}

fn draw_toast(ui: &mut egui::Ui, toast: &ToastData, scale: f32) {
    let color = category_color(toast.category);
    egui::Frame::none()
        .fill(DARK)
        .stroke(egui::Stroke::new(1.0 * scale, color))
        .rounding(6.0 * scale)
        .inner_margin(egui::Margin::same(7.0 * scale))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(&toast.text).size(12.0 * scale)).truncate(),
            );
        });
    ui.add_space(4.0 * scale);
}

fn category_color(category: TriggerCategory) -> egui::Color32 {
    match category {
        TriggerCategory::HealCut => egui::Color32::from_rgb(235, 100, 90),
        TriggerCategory::DoubleDamage => egui::Color32::from_rgb(240, 140, 60),
        TriggerCategory::CityProtection => egui::Color32::from_rgb(80, 170, 255),
        TriggerCategory::Morale => egui::Color32::from_rgb(90, 190, 120),
        TriggerCategory::Boss => egui::Color32::from_rgb(220, 170, 40),
        TriggerCategory::Other => egui::Color32::from_rgb(130, 150, 170),
    }
}

pub fn run_child() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("overlay-ipc-stdin".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                match line {
                    Ok(line) if line.trim().is_empty() => {}
                    Ok(line) => match serde_json::from_str::<OverlayIpc>(&line) {
                        Ok(message) => {
                            if tx.send(message).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ =
                                tx.send(OverlayIpc::Error(format!("overlay IPC JSON: {error}")));
                        }
                    },
                    Err(error) => {
                        let _ = tx.send(OverlayIpc::Error(format!("overlay IPC read: {error}")));
                        break;
                    }
                }
            }
        })
        .context("поток чтения overlay stdin")?;

    let app = OverlayApp::new(rx);
    let title = app.chips.title.clone();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: app.chips.builder(false, false),
        ..Default::default()
    };
    eframe::run_native(&title, options, Box::new(move |_cc| Ok(Box::new(app))))
        .map_err(|error| anyhow::anyhow!(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(width: f32, height: f32) -> MonitorGeometry {
        MonitorGeometry {
            x: 0.0,
            y: 0.0,
            width,
            height,
            pixels_per_point: 1.0,
        }
    }

    fn block(kind: BlockKind, rect: OverlayRect, monitor: MonitorGeometry) -> BlockRuntime {
        let mut block = BlockRuntime::new(kind, rect);
        block.monitor = monitor;
        block
    }

    fn assert_rect_close(actual: OverlayRect, expected: OverlayRect) {
        assert!((actual.x - expected.x).abs() < 0.0001);
        assert!((actual.y - expected.y).abs() < 0.0001);
        assert!((actual.w - expected.w).abs() < 0.0001);
        assert!((actual.h - expected.h).abs() < 0.0001);
    }

    #[test]
    fn normalized_rects_map_to_1080p_and_786p() {
        let layout = OverlayLayout::default();
        for (width, height) in [(1920.0, 1080.0), (1385.0, 786.0)] {
            let chips = block(BlockKind::Chips, layout.chips, monitor(width, height));
            let (position, size) = chips.pixel_rect(layout.chips);
            assert!((position.x - layout.chips.x * width).abs() < 0.001);
            assert!((position.y - layout.chips.y * height).abs() < 0.001);
            assert!((size.x - layout.chips.w * width).abs() < 0.001);
            assert!((size.y - layout.chips.h * height).abs() < 0.001);
        }
    }

    #[test]
    fn normal_mode_is_click_through_and_edit_mode_accepts_mouse() {
        let block = block(
            BlockKind::Chips,
            OverlayLayout::default().chips,
            monitor(1920.0, 1080.0),
        );
        let normal = block.builder(false, true);
        assert_eq!(normal.mouse_passthrough, Some(true));
        assert_eq!(normal.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        assert_eq!(normal.resizable, Some(false));
        let editing = block.builder(true, true);
        assert_eq!(editing.mouse_passthrough, Some(false));
        assert_eq!(editing.resizable, Some(false));
    }

    #[test]
    fn resize_is_applied_only_after_release() {
        let origin = OverlayLayout::default().chips;
        let mut block = block(BlockKind::Chips, origin, monitor(1920.0, 1080.0));
        block.begin_resize();
        block.preview_resize(egui::vec2(96.0, 54.0));
        let preview = block.preview_rect();
        assert_eq!(block.rect, origin);
        assert!(block.pending.is_none());

        block.finish_resize(10.0);
        assert_eq!(block.rect, origin);
        let (pending, since) = block.pending.unwrap();
        assert_eq!(since, 10.0);
        assert_rect_close(pending, preview);

        let (position, size) = block.pixel_rect(preview);
        let outer = egui::Rect::from_min_size(position, size);
        assert!(block.sync_geometry(outer, 10.1));
        assert!(block.pending.is_none());
        assert_rect_close(block.rect, preview);
    }

    #[test]
    fn click_without_drag_does_not_schedule_resize() {
        let mut block = block(
            BlockKind::Toasts,
            OverlayLayout::default().toasts,
            monitor(1385.0, 786.0),
        );
        block.begin_resize();
        block.finish_resize(10.0);
        assert!(block.pending.is_none());
        assert!(!block.resizing);
    }

    #[test]
    fn chips_and_toasts_keep_independent_layouts() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut app = OverlayApp::new(rx);
        let layout = OverlayLayout {
            enabled: true,
            chips: OverlayRect::new(0.1, 0.2, 0.3, 0.4),
            toasts: OverlayRect::new(0.5, 0.6, 0.2, 0.1),
            ..OverlayLayout::default()
        };
        app.replace_layout(layout.clone());
        assert!(app.enabled);
        assert_eq!(app.chips.rect, layout.chips);
        assert_eq!(app.toasts.rect, layout.toasts);
        assert_ne!(app.chips.rect, app.toasts.rect);
    }
}
