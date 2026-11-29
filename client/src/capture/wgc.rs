//! Windows Graphics Capture через crate `windows-capture`.
//!
//! TODO(M1):
//! - захват монитора с игрой (или окна по заголовку), формат BGRA8;
//! - отдавать кадр не чаще `frame_interval_ms` (100–200 мс), лишние кадры отбрасывать;
//! - чёрный кадр подряд N раз → подсказка в статусе «включите режим окно без рамки»
//!   (эксклюзивный полноэкранный режим часто отдаёт чёрный кадр);
//! - запасной путь: DXGI Desktop Duplication, если WGC недоступен.
//!
//! `windows-capture` работает через колбэк (`GraphicsCaptureApiHandler::on_frame_arrived`),
//! поэтому здесь колбэк кладёт последний кадр в слот, а [`WgcSource::next_frame`] ждёт
//! следующего тика и забирает его.

use super::{Frame, FrameSource};
use anyhow::Result;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct WgcSource {
    latest: Arc<Mutex<Option<Frame>>>,
    interval: Duration,
    next_tick: Instant,
}

impl WgcSource {
    pub fn start(interval: Duration) -> Result<Self> {
        let latest = Arc::new(Mutex::new(None));
        // TODO(M1): запустить windows_capture::capture::GraphicsCaptureApiHandler::start_free_threaded
        // с обработчиком, который пишет BGRA-буфер в `latest` (с конвертацией в RGBA).
        let _source = Self { latest, interval, next_tick: Instant::now() };
        anyhow::bail!("Windows Graphics Capture ещё не реализован (этап M1)")
    }
}

impl FrameSource for WgcSource {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        // Живой захват не заканчивается: ждём тика и свежего кадра.
        loop {
            let now = Instant::now();
            if self.next_tick > now {
                std::thread::sleep(self.next_tick - now);
            }
            self.next_tick = Instant::now() + self.interval;
            if let Some(f) = self.latest.lock().unwrap().take() {
                return Ok(Some(f));
            }
        }
    }
}
