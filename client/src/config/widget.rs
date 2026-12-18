//! Локальные настройки необязательного виджета поверх игры.
//!
//! Хранятся отдельно от `client.toml`, чтобы перемещение виджета не перезаписывало
//! файл с токеном и комментариями пользователя.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_WIDGET_WIDTH: f32 = 380.0;
pub const DEFAULT_WIDGET_HEIGHT: f32 = 520.0;
pub const MIN_WIDGET_WIDTH: f32 = 240.0;
pub const MIN_WIDGET_HEIGHT: f32 = 320.0;
pub const MAX_WIDGET_WIDTH: f32 = 3840.0;
pub const MAX_WIDGET_HEIGHT: f32 = 2160.0;

/// Ограничивает размер окна и защищает конфигурацию от NaN/бесконечности.
pub fn clamp_widget_size(width: f32, height: f32) -> (f32, f32) {
    let width = if width.is_finite() {
        width.clamp(MIN_WIDGET_WIDTH, MAX_WIDGET_WIDTH)
    } else {
        DEFAULT_WIDGET_WIDTH
    };
    let height = if height.is_finite() {
        height.clamp(MIN_WIDGET_HEIGHT, MAX_WIDGET_HEIGHT)
    } else {
        DEFAULT_WIDGET_HEIGHT
    };
    (width, height)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererKind {
    /// Легкий renderer; multi-viewport на втором мониторе может зависать в glow/драйвере.
    #[default]
    Glow,
    /// Обходной renderer для второго монитора; требует заметно больше памяти.
    Wgpu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetConfig {
    /// Виджет выключен при первом запуске и пока пользователь явно не включит его.
    pub enabled: bool,
    /// Глобальный хоткей режима позиции и размера. Пустая строка отключает хоткей.
    pub edit_hotkey: String,
    /// Левый верхний угол окна в логических координатах egui; могут быть отрицательными.
    pub x: f32,
    pub y: f32,
    /// Размер окна в логических координатах egui. Пропорции не фиксированы.
    pub width: f32,
    pub height: f32,
    /// Renderer для всех viewport: `glow` (по умолчанию) или `wgpu`.
    pub renderer: RendererKind,
    /// Необязательная стартовая позиция главного окна; обе координаты должны быть заданы.
    pub main_x: Option<f32>,
    pub main_y: Option<f32>,
}

impl Default for WidgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            edit_hotkey: "ctrl+alt+w".into(),
            x: 60.0,
            y: 60.0,
            width: DEFAULT_WIDGET_WIDTH,
            height: DEFAULT_WIDGET_HEIGHT,
            renderer: RendererKind::Glow,
            main_x: None,
            main_y: None,
        }
    }
}

impl WidgetConfig {
    /// Отсутствующий файл означает настройки по умолчанию, а не ошибку.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("чтение {}", path.display())),
        };
        let cfg: Self =
            toml::from_str(&text).with_context(|| format!("разбор {}", path.display()))?;
        Ok(cfg.sanitized())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("папка {}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text).with_context(|| format!("запись {}", path.display()))
    }

    fn sanitized(mut self) -> Self {
        let defaults = Self::default();
        if !self.x.is_finite() {
            self.x = defaults.x;
        }
        if !self.y.is_finite() {
            self.y = defaults.y;
        }
        let (width, height) = clamp_widget_size(self.width, self.height);
        self.width = width;
        self.height = height;
        if self.main_x.is_some_and(|v| !v.is_finite()) {
            self.main_x = None;
        }
        if self.main_y.is_some_and(|v| !v.is_finite()) {
            self.main_y = None;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_path() -> PathBuf {
        std::env::temp_dir().join(format!("gvg-widget-{}.toml", uuid::Uuid::new_v4()))
    }

    #[test]
    fn missing_file_is_disabled_by_default() {
        let path = temp_path();
        let cfg = WidgetConfig::load(&path).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.edit_hotkey, "ctrl+alt+w");
        assert_eq!(cfg.width, DEFAULT_WIDGET_WIDTH);
        assert_eq!(cfg.height, DEFAULT_WIDGET_HEIGHT);
        assert_eq!(cfg.renderer, RendererKind::Glow);
        assert_eq!(cfg.main_x, None);
        assert_eq!(cfg.main_y, None);
        assert!(!path.exists());
    }

    #[test]
    fn roundtrip_preserves_geometry_renderer_and_enabled() {
        let path = temp_path();
        let cfg = WidgetConfig {
            enabled: true,
            edit_hotkey: "ctrl+alt+j".into(),
            x: -120.5,
            y: 740.0,
            width: 640.0,
            height: 360.0,
            renderer: RendererKind::Wgpu,
            main_x: Some(2381.0),
            main_y: Some(108.0),
        };
        cfg.save(&path).unwrap();
        assert_eq!(WidgetConfig::load(&path).unwrap(), cfg);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn omitted_fields_use_defaults() {
        let path = temp_path();
        std::fs::write(&path, "enabled = true\nx = 12.5\n").unwrap();
        let cfg = WidgetConfig::load(&path).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.x, 12.5);
        assert_eq!(cfg.y, WidgetConfig::default().y);
        assert_eq!(cfg.width, DEFAULT_WIDGET_WIDTH);
        assert_eq!(cfg.height, DEFAULT_WIDGET_HEIGHT);
        assert_eq!(cfg.renderer, RendererKind::Glow);
        assert_eq!(cfg.main_x, None);
        assert_eq!(cfg.main_y, None);
        assert_eq!(cfg.edit_hotkey, "ctrl+alt+w");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn sizes_are_clamped_and_non_finite_values_use_defaults() {
        assert_eq!(
            clamp_widget_size(100.0, 5000.0),
            (MIN_WIDGET_WIDTH, MAX_WIDGET_HEIGHT)
        );
        assert_eq!(
            clamp_widget_size(f32::NAN, f32::INFINITY),
            (DEFAULT_WIDGET_WIDTH, DEFAULT_WIDGET_HEIGHT)
        );
    }
}
