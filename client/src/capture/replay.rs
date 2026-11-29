//! Папка кадров записи GvG как источник (`--replay <папка>`).
//! Кадры: PNG, сортируются по имени; время кадра = индекс / fps.

use super::{Frame, FrameSource};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub struct DirSource {
    files: Vec<PathBuf>,
    pos: usize,
    fps: f64,
}

impl DirSource {
    pub fn open(dir: &Path, fps: f64) -> Result<Self> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .with_context(|| format!("папка кадров {}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
            .collect();
        files.sort();
        Ok(Self { files, pos: 0, fps })
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

impl FrameSource for DirSource {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        let Some(path) = self.files.get(self.pos) else { return Ok(None) };
        let image = image::open(path).with_context(|| format!("кадр {}", path.display()))?.into_rgba8();
        let captured_at = self.pos as f64 / self.fps;
        self.pos += 1;
        Ok(Some(Frame { image, captured_at }))
    }
}
