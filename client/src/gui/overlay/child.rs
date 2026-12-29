//! UI отдельного overlay-процесса. Здесь нет детекции, capture и сетевого клиента.

use super::ipc::{read_bounded_line, OverlayIpc, MAX_IPC_LINE_BYTES};
use super::model::{ChipData, ChipStatus, OverlaySnapshot, ToastData};
use crate::config::{OverlayLayout, OverlayRect, TriggerSide, DEFAULT_OVERLAY_OPACITY};
use crate::gui::{apply_rectangular_style, icons};
use crate::gui::native::{self, MonitorGeometry, WindowStatus};
use crate::gui::theme;
use anyhow::Result;
use eframe::egui;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

type IconCache = HashMap<PathBuf, Option<egui::TextureHandle>>;

/// Единый запас по максимальному stroke: подсветка не должна сдвигать текст чипа.
const FRAME_MARGIN_SCALE: f32 = 2.0;

fn inside_stroke(rect: egui::Rect, stroke: egui::Stroke) -> egui::Rect {
    // RectShape рисует stroke по центру границы. Сдвиг внутрь на половину ширины
    // оставляет весь stroke видимым вместо обрезания внешней половины.
    rect.shrink((stroke.width * 0.5).max(0.0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Chips,
    Toasts,
}

impl BlockKind {
    fn label(self) -> &'static str {
        match self {
            Self::Chips => "Chips",
            Self::Toasts => "Toasts",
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
    user_scale: f32,
    opacity: f32,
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
            user_scale: 1.0,
            opacity: DEFAULT_OVERLAY_OPACITY,
            last_pixel: None,
            pending: None,
            dragging: false,
            resizing: false,
            resize_origin: rect,
            resize_motion: egui::Vec2::ZERO,
            native_status: "waiting for HWND".into(),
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

    fn immediate_builder(
        &self,
        editing: bool,
        visible: bool,
        already_mounted: bool,
    ) -> egui::ViewportBuilder {
        let mut builder = self.builder(editing, visible);
        if already_mounted {
            // Геометрия immediate viewport принадлежит только explicit commands.
            builder.position = None;
            builder.inner_size = None;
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
        match native::configure(&self.title, self.opacity) {
            Ok(WindowStatus::Applied) => {
                self.native_status = "excluded from capture".into();
            }
            Ok(WindowStatus::NotFound) => {
                self.native_status = "waiting for HWND".into();
                self.next_native_at = now + 0.5;
            }
            Ok(WindowStatus::Unsupported) => {
                self.native_status = "Windows only".into();
                self.next_native_at = now + 60.0;
            }
            Err(error) => {
                self.native_status = format!("window error: {error:#}");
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

    fn ui_scale(&self) -> f32 {
        self.monitor.ui_scale() * self.user_scale
    }

    fn min_size_px(&self) -> egui::Vec2 {
        let scale = self.ui_scale();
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

    fn nudge(&mut self, delta: egui::Vec2, resize: bool, now: f64) {
        if !delta.x.is_finite() || !delta.y.is_finite() || delta == egui::Vec2::ZERO {
            return;
        }
        if resize {
            self.begin_resize();
            self.preview_resize(delta);
            self.finish_resize(now);
        } else {
            let requested = self.requested_rect();
            let (position, size) = self.pixel_rect(requested);
            let monitor = &self.monitor;
            let moved = OverlayRect {
                x: (position.x + delta.x - monitor.x) / monitor.width,
                y: (position.y + delta.y - monitor.y) / monitor.height,
                w: size.x / monitor.width,
                h: size.y / monitor.height,
            }
            .sanitized(requested);
            if rect_changed(moved, requested, &self.monitor) {
                self.pending = Some((moved, now));
            }
        }
        // Геометрия применится через обычный pending → native viewport → sync_geometry.
        self.last_pixel = None;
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

/// Видимость содержимого (chips, toasts). Root HWND при этом остаётся прозрачным.
fn visible_blocks(enabled: bool, editing: bool, snapshot: &OverlaySnapshot) -> (bool, bool) {
    let chips = enabled && (editing || !snapshot.chips.is_empty());
    let toasts = enabled && (editing || !snapshot.toasts.is_empty());
    (chips, toasts)
}

struct OverlayApp {
    rx: Receiver<OverlayIpc>,
    enabled: bool,
    editing: bool,
    edit_hotkey: String,
    snapshot: OverlaySnapshot,
    chips: BlockRuntime,
    toasts: BlockRuntime,
    root_passthrough: Option<bool>,
    // Immediate viewport остаётся смонтированным после первого показа, чтобы его можно было
    // надёжно скрыть при выходе из preview. До первого показа отдельное окно не создаётся.
    toasts_mounted: bool,
    toasts_visible: Option<bool>,
    toasts_passthrough: Option<bool>,
    icon_cache: IconCache,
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
            root_passthrough: Some(true),
            toasts_mounted: false,
            toasts_visible: Some(false),
            toasts_passthrough: Some(true),
            icon_cache: HashMap::new(),
        }
    }

    fn layout(&self) -> OverlayLayout {
        OverlayLayout {
            enabled: self.enabled,
            edit_hotkey: self.edit_hotkey.clone(),
            scale: self.chips.user_scale,
            opacity: self.chips.opacity,
            strip_version: OverlayLayout::default().strip_version,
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
        self.chips.user_scale = layout.scale;
        self.toasts.user_scale = layout.scale;
        self.chips.opacity = layout.opacity;
        self.toasts.opacity = layout.opacity;
        self.chips.next_native_at = 0.0;
        self.toasts.next_native_at = 0.0;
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

    fn apply_root(&mut self, ctx: &egui::Context) {
        // Root нельзя скрывать: в glow/winit скрытие root вместе с immediate child
        // останавливает update и обработку IPC. Без чипов root остаётся прозрачным
        // (clear_color + Win32 colorkey) и click-through, а не показывается пустой панелью.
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

    fn apply_toasts_window(&mut self, ctx: &egui::Context, visible: bool) {
        // В egui 0.29.1 ViewportBuilder::patch ошибочно сравнивает visible с active.
        // Так как overlay использует with_active(false), builder может не отправить Visible(false).
        // Поэтому переходы видимости второго окна отправляем явно.
        if self.toasts_visible != Some(visible) {
            ctx.send_viewport_cmd_to(
                toasts_viewport_id(),
                egui::ViewportCommand::Visible(visible),
            );
            self.toasts_visible = Some(visible);
        }
        let passthrough = !self.editing;
        if self.toasts_passthrough != Some(passthrough) {
            ctx.send_viewport_cmd_to(
                toasts_viewport_id(),
                egui::ViewportCommand::MousePassthrough(passthrough),
            );
            self.toasts_passthrough = Some(passthrough);
        }
        // Immediate viewport не применяет patched position/size с with_active(false),
        // поэтому геометрию toasts отправляем явно, как Visible и MousePassthrough.
        if !self.toasts.dragging && !self.toasts.resizing {
            let requested = self.toasts.requested_rect();
            let pixel = self.toasts.pixel_rect(requested);
            if self.toasts.last_pixel != Some(pixel) {
                // Не принимаем старый outer rect до того, как native viewport применит команду.
                self.toasts.pending = Some((requested, crate::now_s()));
                ctx.send_viewport_cmd_to(
                    toasts_viewport_id(),
                    egui::ViewportCommand::OuterPosition(pixel.0),
                );
                ctx.send_viewport_cmd_to(
                    toasts_viewport_id(),
                    egui::ViewportCommand::InnerSize(pixel.1),
                );
                self.toasts.last_pixel = Some(pixel);
            }
        }
    }
}

impl eframe::App for OverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Чёрный цвет удаляется Win32 colorkey в native::configure. Поэтому пустой root
        // остаётся невидимым, но продолжает получать события и IPC.
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.pump(ctx) {
            return;
        }
        self.chips.refresh_monitor();
        self.toasts.refresh_monitor();

        let (chips_visible, toasts_visible) =
            visible_blocks(self.enabled, self.editing, &self.snapshot);
        self.apply_root(ctx);

        let mut layout_changed = false;
        let mut close_requested = false;
        let result = {
            let Self {
                chips,
                snapshot,
                editing,
                icon_cache,
                ..
            } = self;
            let empty = OverlaySnapshot::default();
            let visible_snapshot: &OverlaySnapshot = if chips_visible { snapshot } else { &empty };
            draw_block(
                ctx,
                egui::ViewportClass::Root,
                chips,
                visible_snapshot,
                *editing,
                icon_cache,
            )
        };
        layout_changed |= result.layout_changed;
        close_requested |= result.close_requested;

        // После первого показа продолжаем обновлять viewport даже скрытым. Иначе egui
        // удаляет его из кадра до обработки команды Visible(false), и тосты остаются на экране.
        if toasts_visible || self.toasts_mounted {
            let already_mounted = self.toasts_mounted;
            self.toasts_mounted = true;
            self.apply_toasts_window(ctx, toasts_visible);
            let builder =
                self.toasts
                    .immediate_builder(self.editing, toasts_visible, already_mounted);
            let mut result = BlockDraw::default();
            {
                let Self {
                    toasts,
                    snapshot,
                    editing,
                    icon_cache,
                    ..
                } = self;
                ctx.show_viewport_immediate(toasts_viewport_id(), builder, |ctx, class| {
                    if toasts_visible {
                        result = draw_block(ctx, class, toasts, snapshot, *editing, icon_cache);
                    }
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
    editing: bool,
    icon_cache: &mut IconCache,
) -> BlockDraw {
    if class == egui::ViewportClass::Embedded {
        egui::Window::new(block.kind.label()).show(ctx, |ui| {
            draw_content(ctx, ui, block, snapshot, editing, icon_cache);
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
            draw_content(ctx, ui, block, snapshot, editing, icon_cache);
        });
    result
}

fn keyboard_nudge(ctx: &egui::Context, scale: f32) -> Option<(egui::Vec2, bool)> {
    ctx.input(|input| {
        if !input.focused {
            return None;
        }
        let step = if input.modifiers.ctrl { 1.0 } else { 8.0 } * scale;
        let mut delta = egui::Vec2::ZERO;
        if input.key_pressed(egui::Key::ArrowLeft) {
            delta.x -= step;
        }
        if input.key_pressed(egui::Key::ArrowRight) {
            delta.x += step;
        }
        if input.key_pressed(egui::Key::ArrowUp) {
            delta.y -= step;
        }
        if input.key_pressed(egui::Key::ArrowDown) {
            delta.y += step;
        }
        (delta != egui::Vec2::ZERO).then_some((delta, input.modifiers.shift))
    })
}

fn draw_content(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    block: &mut BlockRuntime,
    snapshot: &OverlaySnapshot,
    editing: bool,
    icon_cache: &mut IconCache,
) {
    let block_rect = ui.max_rect();
    let scale = block.ui_scale();
    if editing {
        if let Some((delta, resize)) = keyboard_nudge(ctx, block.monitor.ui_scale()) {
            block.nudge(delta, resize, crate::now_s());
        }
        ui.painter()
            .rect_filled(block_rect, 0.0, theme::OVERLAY_EDIT_SURFACE);
        draw_move_strip(ctx, ui, block, block_rect, scale);
    }

    let kind = block.kind;
    let scrollbar = if editing {
        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
    } else {
        egui::scroll_area::ScrollBarVisibility::AlwaysHidden
    };
    match kind {
        BlockKind::Chips => {
            egui::ScrollArea::vertical()
                .id_salt("overlay_chips_scroll")
                .auto_shrink([false, false])
                .scroll_bar_visibility(scrollbar)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    for chip in &snapshot.chips {
                        draw_chip(ctx, ui, chip, scale, icon_cache);
                    }
                });
        }
        BlockKind::Toasts => {
            egui::ScrollArea::vertical()
                .id_salt("overlay_toasts_scroll")
                .auto_shrink([false, false])
                .scroll_bar_visibility(scrollbar)
                .show(ui, |ui| {
                    let now = crate::now_s();
                    let active_toasts: Vec<_> = snapshot
                        .toasts
                        .iter()
                        .filter(|toast| toast.expires_at > now)
                        .take(3)
                        .collect();
                    if active_toasts.is_empty() && editing {
                        draw_ghost_toasts(ui, scale);
                    } else {
                        for toast in active_toasts {
                            draw_toast(ui, toast, now, scale);
                        }
                    }
                });
        }
    }

    if editing {
        let stroke = egui::Stroke::new(1.5_f32, theme::WARNING);
        ui.painter()
            .rect_stroke(inside_stroke(block_rect, stroke), 0.0, stroke);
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
    let height = 26.0 * scale;
    let strip = egui::Rect::from_min_size(block_rect.min, egui::vec2(block_rect.width(), height));
    let response = ui.interact(strip, ui.id().with("move"), egui::Sense::drag());
    ui.painter().rect_filled(strip, 0.0, theme::OVERLAY_STRIP);
    ui.painter().text(
        egui::pos2(strip.left() + 8.0 * scale, strip.center().y),
        egui::Align2::LEFT_CENTER,
        block.kind.label(),
        egui::FontId::proportional(10.0 * scale),
        theme::TEXT,
    );
    let response = response.on_hover_text(
        "Drag this bar to move. Arrows: nudge 8 px; Shift+Arrows: resize; Ctrl: 1 px step",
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
    let size = if block.resizing {
        egui::vec2(96.0 * scale, 22.0 * scale)
    } else {
        egui::vec2(26.0 * scale, 20.0 * scale)
    };
    let rect = egui::Rect::from_min_size(block_rect.right_bottom() - size, size);
    let response = ui
        .interact(rect, ui.id().with("resize"), egui::Sense::drag())
        .on_hover_cursor(egui::CursorIcon::ResizeNwSe)
        .on_hover_text("Drag to resize (applied on mouse release)");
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
        theme::WARNING
    } else {
        theme::OVERLAY_HANDLE
    };
    ui.painter().rect_filled(rect, 0.0, color);
    if block.resizing {
        let (_, size) = block.pixel_rect(block.preview_rect());
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{:.0} × {:.0}", size.x, size.y),
            egui::FontId::proportional(10.0 * scale),
            theme::BACKGROUND,
        );
    } else {
        // Три диагональных штриха для визуальной узнаваемости ручки ресайза.
        let grip = egui::Stroke::new(1.5 * scale, theme::TEXT);
        for offset in [5.0_f32, 9.5, 14.0] {
            let d = offset * scale;
            let p1 = egui::pos2(rect.right() - d, rect.bottom() - 2.0 * scale);
            let p2 = egui::pos2(rect.right() - 2.0 * scale, rect.bottom() - d);
            ui.painter().line_segment([p1, p2], grip);
        }
    }
}

fn chip_surface(chip: &ChipData) -> egui::Color32 {
    match chip.status {
        ChipStatus::Ready => theme::OVERLAY_SURFACE,
        ChipStatus::Effect => theme::OVERLAY_EFFECT_SURFACE,
        ChipStatus::Cooldown => theme::OVERLAY_COOLDOWN_SURFACE,
    }
}

fn draw_chip(
    _ctx: &egui::Context,
    ui: &mut egui::Ui,
    chip: &ChipData,
    scale: f32,
    _icon_cache: &mut IconCache,
) {
    let color = theme::category_color(chip.category);
    let side_accent = theme::side_color(chip.side, chip.category);
    let surface = chip_surface(chip);
    let is_ready = chip.is_ready();
    let is_effect = chip.status == ChipStatus::Effect;
    let is_cooldown = chip.status == ChipStatus::Cooldown;

    let (border_width, border_color) = if is_effect {
        (1.5 * scale, color)
    } else if chip.highlight {
        (1.5 * scale, theme::WARNING)
    } else {
        (1.0 * scale, theme::SUBTLE_BORDER)
    };
    let stroke = egui::Stroke::new(border_width, border_color);

    // Floating tactical HUD chips with a clean 3px breathing gap between cards.
    let available = ui.available_rect_before_wrap();
    let slot = egui::Rect::from_min_size(
        available.min,
        egui::vec2(available.width(), 44.0 * scale),
    );
    let _response = ui.allocate_rect(slot, egui::Sense::hover());
    let margin_x = FRAME_MARGIN_SCALE * scale;
    let rect = egui::Rect::from_min_max(
        egui::pos2(slot.left() + margin_x, slot.top()),
        egui::pos2(slot.right() - margin_x, slot.bottom()),
    );
    ui.painter().rect_filled(rect, 0.0, surface);
    ui.painter()
        .rect_stroke(inside_stroke(rect, stroke), 0.0, stroke);

    // Subtle top specular highlight inside the card for depth.
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() + 4.0 * scale, rect.top() + 1.0 * scale),
            egui::pos2(rect.right() - 1.0 * scale, rect.top() + 1.0 * scale),
        ],
        egui::Stroke::new(1.0 * scale, theme::TEXT.gamma_multiply(0.07)),
    );

    // Crisp left side-accent bar (ally cyan, enemy crimson).
    let stripe_w = 3.5 * scale;
    let stripe_rect = egui::Rect::from_min_size(rect.min, egui::vec2(stripe_w, rect.height()));
    ui.painter().rect_filled(stripe_rect, 0.0, side_accent);

    // Sleek bottom progress bar for active effects & cooldowns.
    if !is_ready {
        let bar_h = 3.0 * scale;
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left() + stripe_w, rect.bottom() - bar_h),
            egui::pos2(rect.right() - 1.0 * scale, rect.bottom() - 1.0 * scale),
        );
        ui.painter()
            .rect_filled(track, 0.0, theme::OVERLAY_SURFACE);
        let fill_w = (track.width() * chip.progress.clamp(0.0, 1.0)).max(2.0 * scale);
        let bar_color = if is_effect {
            color
        } else if chip.highlight {
            theme::WARNING
        } else {
            side_accent.gamma_multiply(0.75)
        };
        let fill_rect = egui::Rect::from_min_size(
            track.min,
            egui::vec2(fill_w.min(track.width()), track.height()),
        );
        ui.painter().rect_filled(fill_rect, 0.0, bar_color);
    }

    let pad = 6.0 * scale;
    let content = egui::Rect::from_min_max(
        egui::pos2(rect.left() + stripe_w + pad, rect.top() + 4.0 * scale),
        egui::pos2(rect.right() - pad, rect.bottom() - 5.0 * scale),
    );
    let icon_size = 28.0 * scale;
    let spacing = 8.0 * scale;
    let status_width = 64.0 * scale;
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(content.left() + icon_size * 0.5, content.center().y),
        egui::vec2(icon_size, icon_size),
    );
    let status_rect = egui::Rect::from_min_max(
        egui::pos2(content.right() - status_width, content.min.y),
        content.max,
    );
    let label_left = icon_rect.right() + spacing;
    let label_right = (status_rect.left() - spacing).max(label_left);
    let title_rect = egui::Rect::from_min_max(
        egui::pos2(label_left, content.min.y + 1.0 * scale),
        egui::pos2(label_right, content.center().y + 2.0 * scale),
    );

    draw_icon(ui, chip, color, scale, icon_rect, is_cooldown);

    let clean_label = chip
        .label
        .strip_prefix("Enemy ")
        .or_else(|| chip.label.strip_prefix("ENEMY · "))
        .unwrap_or(&chip.label);
    let label_color = if is_cooldown && !chip.highlight {
        theme::MUTED
    } else {
        theme::TEXT
    };
    let mut label_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(title_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let response = label_ui.add(
        egui::Label::new(
            egui::RichText::new(clean_label)
                .size(12.0 * scale)
                .strong()
                .color(label_color),
        )
        .truncate()
        .halign(egui::Align::LEFT),
    );
    let _ = response.on_hover_text(chip.label.clone());

    // Side indicator below the ability name (no abbreviations needed).
    let (side_text, side_col) = match chip.side {
        TriggerSide::Ally => ("ALLY", theme::FOCUS),
        TriggerSide::Enemy => ("ENEMY", theme::DANGER),
        TriggerSide::Neutral => ("BOSS", theme::WARNING),
    };
    ui.painter().text(
        egui::pos2(label_left, content.max.y - 6.0 * scale),
        egui::Align2::LEFT_CENTER,
        side_text,
        egui::FontId::proportional(8.5 * scale),
        if is_cooldown && !chip.highlight {
            side_col.gamma_multiply(0.75)
        } else {
            side_col
        },
    );

    if is_effect {
        ui.painter().text(
            egui::pos2(status_rect.right(), status_rect.center().y - 5.0 * scale),
            egui::Align2::RIGHT_CENTER,
            chip.status_text(),
            egui::FontId::monospace(14.0 * scale),
            color,
        );
        ui.painter().text(
            egui::pos2(status_rect.right(), status_rect.center().y + 8.0 * scale),
            egui::Align2::RIGHT_CENTER,
            "EFFECT",
            egui::FontId::proportional(8.5 * scale),
            theme::TEXT,
        );
    } else {
        let status_color = match chip.status {
            ChipStatus::Ready => theme::READY,
            ChipStatus::Cooldown if chip.highlight => theme::WARNING,
            ChipStatus::Cooldown => theme::OVERLAY_COOLDOWN_VALUE,
            ChipStatus::Effect => color,
        };
        let status_size = (if is_ready { 11.5 } else { 14.0 }) * scale;
        let mut status_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(status_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        status_ui.add(
            egui::Label::new(
                egui::RichText::new(chip.status_text())
                    .size(status_size)
                    .color(status_color)
                    .strong()
                    .monospace(),
            )
            .truncate()
            .halign(egui::Align::RIGHT),
        );
    }
    ui.add_space(3.0 * scale);
}

fn draw_icon(
    ui: &mut egui::Ui,
    chip: &ChipData,
    color: egui::Color32,
    scale: f32,
    rect: egui::Rect,
    muted: bool,
) {
    let _ = ui.interact(
        rect,
        ui.id().with("chip_icon").with(&chip.trigger),
        egui::Sense::hover(),
    );
    let is_ready = chip.is_ready();
    let ring_color = if is_ready {
        theme::READY
    } else if chip.highlight {
        theme::WARNING
    } else if muted {
        theme::OVERLAY_COOLDOWN_VALUE
    } else {
        color
    };
    let radius = (rect.width().min(rect.height()) * 0.48).max(9.0 * scale);
    icons::draw_progress_ring(
        ui.painter(),
        rect.center(),
        radius,
        2.5 * scale,
        chip.progress,
        ring_color,
        is_ready,
    );
    icons::draw_trigger_icon(
        ui.painter(),
        rect.center(),
        radius * 1.28,
        &chip.trigger,
        chip.category,
        icons::ring_icon_color(is_ready, ring_color),
    );
}

fn draw_ghost_toasts(ui: &mut egui::Ui, scale: f32) {
    let margin_x = FRAME_MARGIN_SCALE * scale;
    for label in ["Sample toast #1 (2.5s)", "Sample toast #2"] {
        let available = ui.available_rect_before_wrap();
        let slot = egui::Rect::from_min_size(
            available.min,
            egui::vec2(available.width(), 32.0 * scale),
        );
        ui.allocate_rect(slot, egui::Sense::hover());
        let rect = egui::Rect::from_min_max(
            egui::pos2(slot.left() + margin_x, slot.top()),
            egui::pos2(slot.right() - margin_x, slot.bottom()),
        );
        ui.painter()
            .rect_filled(rect, 0.0, theme::OVERLAY_COOLDOWN_SURFACE);
        let stroke = egui::Stroke::new(1.0 * scale, theme::BORDER);
        ui.painter()
            .rect_stroke(inside_stroke(rect, stroke), 0.0, stroke);
        ui.painter().text(
            egui::pos2(rect.left() + 8.0 * scale, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.0 * scale),
            theme::MUTED,
        );
        ui.add_space(4.0 * scale);
    }
}

fn draw_toast(ui: &mut egui::Ui, toast: &ToastData, now: f64, scale: f32) {
    let color = theme::category_color(toast.category);
    let margin_x = FRAME_MARGIN_SCALE * scale;
    let available = ui.available_rect_before_wrap();
    let slot = egui::Rect::from_min_size(
        available.min,
        egui::vec2(available.width(), 34.0 * scale),
    );
    let _resp = ui
        .allocate_rect(slot, egui::Sense::hover())
        .on_hover_text(toast.text.clone());
    let rect = egui::Rect::from_min_max(
        egui::pos2(slot.left() + margin_x, slot.top()),
        egui::pos2(slot.right() - margin_x, slot.bottom()),
    );

    ui.painter().rect_filled(rect, 0.0, theme::OVERLAY_SURFACE);
    let stroke = egui::Stroke::new(1.0 * scale, theme::SUBTLE_BORDER);
    ui.painter()
        .rect_stroke(inside_stroke(rect, stroke), 0.0, stroke);

    // Левая 4 px полоса категории.
    let bar_w = 4.0 * scale;
    ui.painter().rect_filled(
        egui::Rect::from_min_size(rect.min, egui::vec2(bar_w, rect.height())),
        0.0,
        color,
    );

    // Нижняя убывающая полоса оставшегося времени (TTL).
    let ttl_h = 2.0 * scale;
    let ttl_track = egui::Rect::from_min_max(
        egui::pos2(rect.left() + bar_w, rect.bottom() - ttl_h - 1.0 * scale),
        egui::pos2(rect.right() - 1.0 * scale, rect.bottom() - 1.0 * scale),
    );
    let ttl_w = (ttl_track.width() * toast.ttl_fraction(now)).max(1.0 * scale);
    ui.painter().rect_filled(
        egui::Rect::from_min_size(ttl_track.min, egui::vec2(ttl_w, ttl_track.height())),
        0.0,
        color,
    );

    let pad = 6.0 * scale;
    let content = egui::Rect::from_min_max(
        egui::pos2(rect.left() + bar_w + pad, rect.top() + 3.0 * scale),
        egui::pos2(rect.right() - pad, rect.bottom() - ttl_h - 3.0 * scale),
    );

    let actor_w = if toast.actor.is_empty() {
        0.0
    } else {
        (content.width() * 0.34).min(78.0 * scale)
    };
    let title_rect = egui::Rect::from_min_max(
        content.min,
        egui::pos2((content.right() - actor_w - 4.0 * scale).max(content.left()), content.max.y),
    );

    let mut title_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(title_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    title_ui.add(
        egui::Label::new(
            egui::RichText::new(toast.display_title())
                .size(12.0 * scale)
                .color(theme::TEXT)
                .strong(),
        )
        .truncate()
        .halign(egui::Align::LEFT),
    );

    if !toast.actor.is_empty() {
        let actor_rect = egui::Rect::from_min_max(
            egui::pos2(content.right() - actor_w, content.min.y),
            content.max,
        );
        let mut actor_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(actor_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        actor_ui.add(
            egui::Label::new(
                egui::RichText::new(&toast.actor)
                    .size(11.0 * scale)
                    .color(theme::MUTED),
            )
            .truncate()
            .halign(egui::Align::RIGHT),
        );
    }

    ui.add_space(4.0 * scale);
}

fn spawn_ipc_reader(
    tx: std::sync::mpsc::Sender<OverlayIpc>,
    ctx: egui::Context,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("overlay-ipc-stdin".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut lock = stdin.lock();
            loop {
                match read_bounded_line(&mut lock, MAX_IPC_LINE_BYTES) {
                    Ok(None) => break,
                    Ok(Some(line)) if line.trim().is_empty() => {}
                    Ok(Some(line)) => match serde_json::from_str::<OverlayIpc>(&line) {
                        Ok(message) => {
                            if tx.send(message).is_err() {
                                break;
                            }
                            // Обработать snapshot сразу, не дожидаясь таймерного repaint.
                            // Явно будим root: вызов пришёл не из UI-потока.
                            ctx.request_repaint_of(egui::ViewportId::ROOT);
                        }
                        Err(error) => {
                            let _ =
                                tx.send(OverlayIpc::Error(format!("overlay IPC JSON: {error}")));
                            ctx.request_repaint_of(egui::ViewportId::ROOT);
                        }
                    },
                    Err(error) => {
                        let _ = tx.send(OverlayIpc::Error(format!("overlay IPC read: {error}")));
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                        break;
                    }
                }
            }
            // Разбудить update для обработки Disconnected после закрытия stdin.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        })
}

pub fn run_child() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let app = OverlayApp::new(rx);
    let title = app.chips.title.clone();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: app.chips.builder(false, true),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        options,
        Box::new(move |cc| {
            apply_rectangular_style(&cc.egui_ctx);
            spawn_ipc_reader(tx, cc.egui_ctx.clone())
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TriggerCategory;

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
    fn chip_surfaces_are_distinct_and_opaque_for_colorkey_safety() {
        let mut chip = ChipData {
            trigger: "city".into(),
            label: "City".into(),
            icon: None,
            icon_text: "CP".into(),
            category: TriggerCategory::CityProtection,
            side: TriggerSide::Ally,
            status: ChipStatus::Ready,
            remaining_s: 0.0,
            effect_remaining_s: 0.0,
            progress: 0.0,
            highlight: false,
        };
        assert_eq!(chip_surface(&chip), theme::OVERLAY_SURFACE);
        chip.status = ChipStatus::Cooldown;
        chip.remaining_s = 12.0;
        assert_eq!(chip_surface(&chip), theme::OVERLAY_COOLDOWN_SURFACE);
        chip.status = ChipStatus::Effect;
        chip.effect_remaining_s = 10.0;
        assert_eq!(chip_surface(&chip), theme::OVERLAY_EFFECT_SURFACE);
    }

    #[test]
    fn custom_strokes_stay_inside_their_rectangles() {
        let rect = egui::Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(110.0, 80.0));
        let stroke = egui::Stroke::new(2.0_f32, theme::TEXT);
        let inset = inside_stroke(rect, stroke);

        assert_eq!(inset.min, egui::pos2(11.0, 21.0));
        assert_eq!(inset.max, egui::pos2(109.0, 79.0));
        assert!(inset.min.x - stroke.width * 0.5 >= rect.min.x);
        assert!(inset.max.x + stroke.width * 0.5 <= rect.max.x);
    }

    #[test]
    fn chip_and_toast_borders_are_square_and_unclipped() {
        fn visit(
            shape: &egui::Shape,
            clip: egui::Rect,
            out: &mut Vec<(egui::epaint::RectShape, egui::Rect)>,
        ) {
            match shape {
                egui::Shape::Rect(rect) => out.push((*rect, clip)),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        visit(shape, clip, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        apply_rectangular_style(&ctx);
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 300.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none())
                    .show(ctx, |ui| {
                        let mut chip = ChipData {
                            trigger: "double".into(),
                            label: "DD: Goose".into(),
                            icon: None,
                            icon_text: "E·DD".into(),
                            category: TriggerCategory::DoubleDamage,
                            side: TriggerSide::Enemy,
                            status: ChipStatus::Effect,
                            remaining_s: 85.0,
                            effect_remaining_s: 5.0,
                            progress: 0.5,
                            highlight: false,
                        };
                        let mut icons = HashMap::new();
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                            draw_chip(ctx, ui, &chip, 1.0, &mut icons);
                            chip.status = ChipStatus::Cooldown;
                            chip.effect_remaining_s = 0.0;
                            chip.remaining_s = 40.0;
                            chip.progress = 0.44;
                            draw_chip(ctx, ui, &chip, 1.0, &mut icons);
                        });
                        let toast = ToastData {
                            text: "*name*: Enemy HC".into(),
                            title: "Enemy HC".into(),
                            actor: "*name*".into(),
                            category: TriggerCategory::HealCut,
                            side: TriggerSide::Enemy,
                            created_at: 99.0,
                            expires_at: 101.5,
                        };
                        draw_toast(ui, &toast, 100.0, 1.0);
                    });
            },
        );

        let mut rectangles = Vec::new();
        for clipped in &output.shapes {
            visit(&clipped.shape, clipped.clip_rect, &mut rectangles);
        }
        let borders: Vec<_> = rectangles
            .iter()
            .filter(|(rect, _)| {
                rect.stroke.width > 0.0 && rect.stroke.color != egui::Color32::TRANSPARENT
            })
            .collect();
        assert!(borders.len() >= 3, "expected chip, icon and toast borders");
        for (rect, clip) in borders {
            assert_eq!(rect.rounding, egui::Rounding::ZERO);
            let outer = rect.rect.expand(rect.stroke.width * 0.5);
            assert!(
                clip.contains_rect(outer),
                "border {outer:?} escapes clip {clip:?}"
            );
        }

        let chip_frames: Vec<_> = rectangles
            .iter()
            .filter(|(rect, _)| {
                (rect.fill == theme::OVERLAY_EFFECT_SURFACE
                    || rect.fill == theme::OVERLAY_COOLDOWN_SURFACE)
                    && rect.rect.height() >= 40.0
            })
            .collect();
        assert_eq!(chip_frames.len(), 2, "two chips");
        let first = chip_frames[0].0.rect;
        let second = chip_frames[1].0.rect;
        assert!((first.min.x - second.min.x).abs() < 0.001);
        assert!((first.width() - second.width()).abs() < 0.001);
        assert!(
            (second.min.y - first.max.y - 3.0).abs() < 0.5,
            "vertical chips must have crisp 3px separation: first={first:?}, second={second:?}"
        );
    }

    #[test]
    fn edit_mode_has_no_permanent_instruction_text() {
        fn collect_text(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(text) => {
                    out.push_str(text.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect_text(shape, out);
                    }
                }
                _ => {}
            }
        }

        let ctx = egui::Context::default();
        apply_rectangular_style(&ctx);
        let mut block = block(
            BlockKind::Chips,
            OverlayLayout::default().chips,
            monitor(1920.0, 1080.0),
        );
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 200.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::none())
                    .show(ctx, |ui| {
                        let mut icons = HashMap::new();
                        draw_content(
                            ctx,
                            ui,
                            &mut block,
                            &OverlaySnapshot::default(),
                            true,
                            &mut icons,
                        );
                    });
            },
        );
        let mut text = String::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        assert!(text.contains("Chips"), "block label is missing: {text}");
        for forbidden in ["Drag", "Arrows", "Shift", "Resize"] {
            assert!(!text.contains(forbidden), "permanent help text: {text}");
        }
    }

    #[test]
    fn personal_scale_multiplies_automatic_monitor_scale() {
        let monitor = monitor(1385.0, 786.0);
        let mut block = block(BlockKind::Chips, OverlayLayout::default().chips, monitor);
        block.user_scale = 1.25;
        assert_eq!(block.ui_scale(), monitor.ui_scale() * 1.25);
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
    fn keyboard_nudge_reads_arrows_modifiers_and_focus() {
        fn nudge(modifiers: egui::Modifiers, focused: bool) -> Option<(egui::Vec2, bool)> {
            let ctx = egui::Context::default();
            let mut result = None;
            let _ = ctx.run(
                egui::RawInput {
                    focused,
                    modifiers,
                    events: vec![egui::Event::Key {
                        key: egui::Key::ArrowRight,
                        physical_key: Some(egui::Key::ArrowRight),
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ctx| result = keyboard_nudge(ctx, 1.0),
            );
            result
        }

        assert_eq!(
            nudge(egui::Modifiers::NONE, true),
            Some((egui::vec2(8.0, 0.0), false))
        );
        assert_eq!(
            nudge(egui::Modifiers::SHIFT, true),
            Some((egui::vec2(8.0, 0.0), true))
        );
        assert_eq!(
            nudge(egui::Modifiers::CTRL, true),
            Some((egui::vec2(1.0, 0.0), false))
        );
        assert_eq!(nudge(egui::Modifiers::NONE, false), None);
    }

    #[test]
    fn keyboard_move_uses_pending_native_geometry() {
        let origin = OverlayLayout::default().chips;
        let mut block = block(BlockKind::Chips, origin, monitor(1920.0, 1080.0));

        block.nudge(egui::vec2(8.0, 4.0), false, 10.0);

        let (pending, since) = block.pending.unwrap();
        assert_eq!(since, 10.0);
        assert!(pending.x > origin.x);
        assert!(pending.y > origin.y);
        assert_eq!(block.rect, origin);
        assert!(!block.dragging);
    }

    #[test]
    fn keyboard_resize_uses_existing_deferred_resize() {
        let origin = OverlayLayout::default().chips;
        let mut block = block(BlockKind::Chips, origin, monitor(1920.0, 1080.0));

        block.nudge(egui::vec2(16.0, 8.0), true, 10.0);

        let (pending, since) = block.pending.unwrap();
        assert_eq!(since, 10.0);
        assert!(pending.w > origin.w);
        assert!(pending.h > origin.h);
        assert_eq!(block.rect, origin);
        assert!(!block.resizing);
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
    fn mounted_immediate_viewport_does_not_patch_geometry() {
        let block = block(
            BlockKind::Toasts,
            OverlayLayout::default().toasts,
            monitor(1920.0, 1080.0),
        );
        let first = block.immediate_builder(false, true, false);
        assert!(first.position.is_some());
        assert!(first.inner_size.is_some());
        let mounted = block.immediate_builder(false, true, true);
        assert!(mounted.position.is_none());
        assert!(mounted.inner_size.is_none());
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
            scale: 1.25,
            opacity: 0.55,
            chips: OverlayRect::new(0.1, 0.2, 0.3, 0.4),
            toasts: OverlayRect::new(0.5, 0.6, 0.2, 0.1),
            ..OverlayLayout::default()
        };
        app.replace_layout(layout.clone());
        assert!(app.enabled);
        assert_eq!(app.chips.rect, layout.chips);
        assert_eq!(app.toasts.rect, layout.toasts);
        assert_ne!(app.chips.rect, app.toasts.rect);
        assert_eq!(app.chips.user_scale, 1.25);
        assert_eq!(app.toasts.user_scale, 1.25);
        assert_eq!(app.chips.opacity, 0.55);
        assert_eq!(app.toasts.opacity, 0.55);
        assert_eq!(app.layout().scale, 1.25);
        assert_eq!(app.layout().opacity, 0.55);
    }

    #[test]
    fn toast_only_needs_no_chips_and_empty_snapshot_hides_content() {
        let snapshot = OverlaySnapshot {
            chips: Vec::new(),
            toasts: vec![ToastData {
                text: "*name*: Desperate Surge".into(),
                title: "Desperate Surge".into(),
                actor: "*name*".into(),
                category: TriggerCategory::HealCut,
                side: TriggerSide::Ally,
                created_at: 97.5,
                expires_at: 100.0,
            }],
        };
        assert_eq!(visible_blocks(true, false, &snapshot), (false, true));
        assert_eq!(
            visible_blocks(true, false, &OverlaySnapshot::default()),
            (false, false)
        );
        assert_eq!(visible_blocks(false, false, &snapshot), (false, false));
        assert_eq!(
            visible_blocks(true, true, &OverlaySnapshot::default()),
            (true, true)
        );
    }

    #[test]
    fn toasts_hide_is_sent_as_an_explicit_viewport_command() {
        let ctx = egui::Context::default();
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut app = OverlayApp::new(rx);
        app.toasts_mounted = true;

        app.apply_toasts_window(&ctx, true);
        app.apply_toasts_window(&ctx, false);

        let hidden = ctx.viewport_for(toasts_viewport_id(), |state| {
            state
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Visible(false)))
        });
        assert!(
            hidden,
            "Visible(false) must not rely on egui builder patching"
        );
    }

    #[test]
    fn toasts_geometry_is_sent_as_explicit_viewport_commands() {
        let ctx = egui::Context::default();
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut app = OverlayApp::new(rx);
        app.toasts_mounted = true;

        app.apply_toasts_window(&ctx, true);
        assert!(app.toasts.pending.is_some());

        let (position, size) = ctx.viewport_for(toasts_viewport_id(), |state| {
            (
                state.commands.iter().any(|command| {
                    matches!(command, egui::ViewportCommand::OuterPosition(_))
                }),
                state.commands.iter().any(|command| {
                    matches!(command, egui::ViewportCommand::InnerSize(_))
                }),
            )
        });
        assert!(position, "OuterPosition must be sent explicitly");
        assert!(size, "InnerSize must be sent explicitly");
    }
}
