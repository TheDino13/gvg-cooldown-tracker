//! Источники кадров.
//!
//! - [`wgc`] — Windows Graphics Capture (crate `windows-capture`), запасной путь DXGI Desktop Duplication.
//! - [`replay`] — папка PNG-кадров записи GvG (`ffmpeg -vf fps=5`), для `--replay` и тестов.
//!
//! Из кадра вырезаются только зоны триггеров, весь кадр не обрабатывается.

pub mod replay;
#[cfg(windows)]
pub mod wgc;

use crate::config::Roi;
use image::{GrayImage, RgbaImage};

pub struct Frame {
    pub image: RgbaImage,
    /// Время кадра в секундах (Unix для живого захвата, от начала записи для replay).
    pub captured_at: f64,
}

impl Frame {
    pub fn width(&self) -> u32 {
        self.image.width()
    }
    pub fn height(&self) -> u32 {
        self.image.height()
    }

    /// Вырезка зоны с исходным цветом: нужна presence-детекторам HUD.
    pub fn crop_rgba(&self, roi: &Roi) -> RgbaImage {
        let (x, y, w, h) = roi.to_pixels(self.width(), self.height());
        image::imageops::crop_imm(&self.image, x, y, w, h).to_image()
    }

    /// Вырезка зоны в оттенках серого: всё сравнение идёт в сером.
    pub fn crop_gray(&self, roi: &Roi) -> GrayImage {
        image::DynamicImage::ImageRgba8(self.crop_rgba(roi)).into_luma8()
    }
}

pub trait FrameSource: Send {
    /// Следующий кадр. `Ok(None)` — источник закончился (конец записи).
    fn next_frame(&mut self) -> anyhow::Result<Option<Frame>>;
}
