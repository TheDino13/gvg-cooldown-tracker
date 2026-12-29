//! Windows Graphics Capture через crate `windows-capture` (этап M1).
//!
//! Поддерживает захват:
//! - основного монитора (`None` / `"primary"`);
//! - монитора по 1-based индексу (`"monitor:2"`);
//! - окна по подстроке заголовка (`"window:Where Winds Meet"`).
//!
//! Ограничивает частоту кадров внутри колбэка до `interval`, чтобы не копировать D3D11
//! текстуры на 60+ FPS, и обнаруживает серию чёрных кадров (эксклюзивный fullscreen).

use super::{Frame, FrameSource};
use anyhow::{anyhow, Context, Result};
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_capture::capture::{CaptureControl, Context as CaptureContext, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame as WgcFrame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;

type HandlerError = Box<dyn std::error::Error + Send + Sync>;

struct SharedSlot {
    latest: Mutex<Option<Frame>>,
    notify: Condvar,
    closed: AtomicBool,
}

impl SharedSlot {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            latest: Mutex::new(None),
            notify: Condvar::new(),
            closed: AtomicBool::new(false),
        })
    }

    fn push(&self, frame: Frame) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = Some(frame);
            self.notify.notify_all();
        }
    }

    fn mark_closed(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.notify.notify_all();
    }
}

struct HandlerFlags {
    slot: Arc<SharedSlot>,
    min_interval: Duration,
}

struct WgcHandler {
    slot: Arc<SharedSlot>,
    min_interval: Duration,
    last_copied: Option<Instant>,
}

impl GraphicsCaptureApiHandler for WgcHandler {
    type Flags = HandlerFlags;
    type Error = HandlerError;

    fn new(ctx: CaptureContext<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            slot: ctx.flags.slot,
            min_interval: ctx.flags.min_interval,
            last_copied: None,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut WgcFrame,
        _capture_control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let now = Instant::now();
        if let Some(prev) = self.last_copied {
            if now.duration_since(prev) < self.min_interval {
                return Ok(());
            }
        }
        let width = frame.width();
        let height = frame.height();
        if width == 0 || height == 0 {
            return Ok(());
        }
        let mut buffer = frame.buffer()?;
        let raw = buffer.as_nopadding_buffer()?;
        let expected = (width as usize) * (height as usize) * 4;
        if raw.len() < expected {
            return Ok(());
        }
        if let Some(image) = RgbaImage::from_raw(width, height, raw[..expected].to_vec()) {
            self.last_copied = Some(now);
            self.slot.push(Frame {
                image,
                captured_at: crate::now_s(),
            });
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        self.slot.mark_closed();
        Ok(())
    }
}

pub struct WgcSource {
    slot: Arc<SharedSlot>,
    control: Option<CaptureControl<WgcHandler, HandlerError>>,
    interval: Duration,
    next_tick: Instant,
}

impl WgcSource {
    /// Запускает захват основного монитора.
    pub fn start(interval: Duration) -> Result<Self> {
        Self::start_target(interval, None)
    }

    /// Запускает захват выбранной цели (`None`/`"primary"`, `"monitor:N"`, `"window:Подстрока"`).
    pub fn start_target(interval: Duration, target: Option<&str>) -> Result<Self> {
        let interval = interval.max(Duration::from_millis(50));
        let slot = SharedSlot::new();
        // Внутри колбэка копируем чуть чаще, чем опрос `next_frame`, чтобы не пропускать тик.
        let copy_interval = interval.mul_f32(0.8).max(Duration::from_millis(40));
        let min_update = MinimumUpdateIntervalSettings::Custom(copy_interval);
        let spec = target.map(str::trim).filter(|s| !s.is_empty());

        let start_item = |item: windows_capture::monitor::Monitor,
                          label: &str|
         -> Result<CaptureControl<WgcHandler, HandlerError>> {
            let preferred = Settings::new(
                item,
                CursorCaptureSettings::WithoutCursor,
                DrawBorderSettings::WithoutBorder,
                SecondaryWindowSettings::Default,
                min_update,
                DirtyRegionSettings::Default,
                ColorFormat::Rgba8,
                HandlerFlags {
                    slot: Arc::clone(&slot),
                    min_interval: copy_interval,
                },
            );
            match WgcHandler::start_free_threaded(preferred) {
                Ok(ctrl) => Ok(ctrl),
                Err(first_err) => {
                    tracing::info!(
                        "WGC ({label}): расширенные настройки не поддерживаются ({first_err}), пробую совместимый режим"
                    );
                    let compat = Settings::new(
                        item,
                        CursorCaptureSettings::Default,
                        DrawBorderSettings::Default,
                        SecondaryWindowSettings::Default,
                        MinimumUpdateIntervalSettings::Default,
                        DirtyRegionSettings::Default,
                        ColorFormat::Rgba8,
                        HandlerFlags {
                            slot: Arc::clone(&slot),
                            min_interval: copy_interval,
                        },
                    );
                    WgcHandler::start_free_threaded(compat)
                        .map_err(|e| anyhow!("запуск WGC ({label}): {e}"))
                }
            }
        };

        let start_window = |item: Window,
                            label: &str|
         -> Result<CaptureControl<WgcHandler, HandlerError>> {
            let preferred = Settings::new(
                item,
                CursorCaptureSettings::WithoutCursor,
                DrawBorderSettings::WithoutBorder,
                SecondaryWindowSettings::Default,
                min_update,
                DirtyRegionSettings::Default,
                ColorFormat::Rgba8,
                HandlerFlags {
                    slot: Arc::clone(&slot),
                    min_interval: copy_interval,
                },
            );
            match WgcHandler::start_free_threaded(preferred) {
                Ok(ctrl) => Ok(ctrl),
                Err(first_err) => {
                    tracing::info!(
                        "WGC ({label}): расширенные настройки не поддерживаются ({first_err}), пробую совместимый режим"
                    );
                    let compat = Settings::new(
                        item,
                        CursorCaptureSettings::Default,
                        DrawBorderSettings::Default,
                        SecondaryWindowSettings::Default,
                        MinimumUpdateIntervalSettings::Default,
                        DirtyRegionSettings::Default,
                        ColorFormat::Rgba8,
                        HandlerFlags {
                            slot: Arc::clone(&slot),
                            min_interval: copy_interval,
                        },
                    );
                    WgcHandler::start_free_threaded(compat)
                        .map_err(|e| anyhow!("запуск WGC ({label}): {e}"))
                }
            }
        };

        let control = match spec {
            None | Some("primary") => {
                let monitor = Monitor::primary()
                    .map_err(|e| anyhow!("не найден основной монитор: {e}"))?;
                start_item(monitor, "основной монитор")?
            }
            Some(s) if s.starts_with("monitor:") => {
                let idx_str = s.trim_start_matches("monitor:").trim();
                let idx: usize = idx_str
                    .parse()
                    .with_context(|| format!("некорректный индекс монитора '{idx_str}'"))?;
                let monitor = Monitor::from_index(idx)
                    .map_err(|e| anyhow!("монитор #{idx} не найден: {e}"))?;
                start_item(monitor, &format!("монитор #{idx}"))?
            }
            Some(s) if s.starts_with("window:") => {
                let title = s.trim_start_matches("window:").trim();
                let window = Window::from_contains_name(title)
                    .map_err(|e| anyhow!("окно '{title}' не найдено: {e}"))?;
                start_window(window, &format!("окно '{title}'"))?
            }
            Some(other) => {
                let window = Window::from_contains_name(other)
                    .map_err(|e| anyhow!("окно '{other}' не найдено: {e}"))?;
                start_window(window, &format!("окно '{other}'"))?
            }
        };

        Ok(Self {
            slot,
            control: Some(control),
            interval,
            next_tick: Instant::now(),
        })
    }

    /// Быстрый одиночный снимок экрана/окна для вкладки «Калибровка» (исключает наш overlay
    /// благодаря `WDA_EXCLUDEFROMCAPTURE`).
    pub fn grab_once(target: Option<&str>, timeout: Duration) -> Result<Frame> {
        let source = Self::start_target(Duration::from_millis(50), target)?;
        let deadline = Instant::now() + timeout;
        let mut guard = source
            .slot
            .latest
            .lock()
            .map_err(|_| anyhow!("блокировка буфера кадра повреждена"))?;
        loop {
            if let Some(frame) = guard.take() {
                drop(guard);
                return Ok(frame);
            }
            let now = Instant::now();
            if now >= deadline || source.slot.closed.load(Ordering::Relaxed) {
                anyhow::bail!("не удалось получить стоп-кадр экрана за {:.1} с", timeout.as_secs_f32());
            }
            let wait = deadline.saturating_duration_since(now).min(Duration::from_millis(200));
            let (g, _) = source
                .slot
                .notify
                .wait_timeout(guard, wait)
                .map_err(|_| anyhow!("ожидание стоп-кадра прервано"))?;
            guard = g;
        }
    }
}

impl Drop for WgcSource {
    fn drop(&mut self) {
        self.slot.mark_closed();
        if let Some(ctrl) = self.control.take() {
            let _ = ctrl.stop();
        }
    }
}

impl FrameSource for WgcSource {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        let now = Instant::now();
        if self.next_tick > now {
            std::thread::sleep(self.next_tick - now);
        }
        self.next_tick = Instant::now() + self.interval;

        let mut guard = self
            .slot
            .latest
            .lock()
            .map_err(|_| anyhow!("блокировка буфера WGC повреждена"))?;
        let deadline = Instant::now() + self.interval.max(Duration::from_millis(500));
        loop {
            if let Some(frame) = guard.take() {
                return Ok(Some(frame));
            }
            if self.slot.closed.load(Ordering::Relaxed)
                || self.control.as_ref().is_some_and(CaptureControl::is_finished)
            {
                return Ok(None);
            }
            let now = Instant::now();
            if now >= deadline {
                // Статичный экран может не присылать новые dirty-кадры; ждём следующего тика.
                let (g, _) = self
                    .slot
                    .notify
                    .wait_timeout(guard, self.interval)
                    .map_err(|_| anyhow!("ожидание кадра WGC прервано"))?;
                guard = g;
                continue;
            }
            let wait = deadline.saturating_duration_since(now);
            let (g, _) = self
                .slot
                .notify
                .wait_timeout(guard, wait)
                .map_err(|_| anyhow!("ожидание кадра WGC прервано"))?;
            guard = g;
        }
    }
}

/// Available capture targets for the Settings dropdown: monitors and visible windows.
pub fn list_capture_targets() -> Vec<(String, String)> {
    let mut out = vec![("primary".into(), "Primary monitor".into())];
    if let Ok(monitors) = Monitor::enumerate() {
        for (i, m) in monitors.into_iter().enumerate() {
            let idx = i + 1;
            let name = m.name().unwrap_or_else(|_| format!("Monitor #{idx}"));
            let size = match (m.width(), m.height()) {
                (Ok(w), Ok(h)) => format!(" ({w}×{h})"),
                _ => String::new(),
            };
            out.push((format!("monitor:{idx}"), format!("Monitor {idx}: {name}{size}")));
        }
    }
    if let Ok(windows) = Window::enumerate() {
        for w in windows {
            let Ok(title) = w.title() else { continue };
            let trimmed = title.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("GvG Cooldown Tracker")
                || trimmed.starts_with("GvG Overlay ")
            {
                continue;
            }
            out.push((format!("window:{trimmed}"), format!("Window: {trimmed}")));
        }
    }
    out
}

/// Быстрая проверка, является ли кадр полностью чёрным (эксклюзивный fullscreen или защищённое окно).
pub fn is_black_frame(img: &RgbaImage) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return true;
    }
    let step_x = (w / 16).max(1);
    let step_y = (h / 16).max(1);
    for y in (0..h).step_by(step_y as usize) {
        for x in (0..w).step_by(step_x as usize) {
            let p = img.get_pixel(x, y);
            if p[0] > 2 || p[1] > 2 || p[2] > 2 {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn black_frame_detection_distinguishes_blank_and_lit_frames() {
        let blank = RgbaImage::from_pixel(320, 180, Rgba([0, 0, 0, 255]));
        assert!(is_black_frame(&blank));

        let mut lit = blank.clone();
        for y in 80..100 {
            for x in 140..180 {
                lit.put_pixel(x, y, Rgba([80, 120, 200, 255]));
            }
        }
        assert!(!is_black_frame(&lit));
    }
}
