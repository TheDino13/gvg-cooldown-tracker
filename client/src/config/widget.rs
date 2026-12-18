use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererKind {
    #[default]
    Glow,
    Wgpu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetConfig {
    pub renderer: RendererKind,
    pub main_x: Option<f32>,
    pub main_y: Option<f32>,
}

impl Default for WidgetConfig {
    fn default() -> Self {
        Self {
            renderer: RendererKind::Glow,
            main_x: None,
            main_y: None,
        }
    }
}

impl WidgetConfig {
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

    fn sanitized(mut self) -> Self {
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
    fn missing_file_uses_main_window_defaults() {
        let path = temp_path();
        let cfg = WidgetConfig::load(&path).unwrap();
        assert_eq!(cfg, WidgetConfig::default());
        assert!(!path.exists());
    }

    #[test]
    fn current_config_ignores_legacy_overlay_fields() {
        let path = temp_path();
        std::fs::write(
            &path,
            "enabled = true\nedit_hotkey = \"ctrl+alt+j\"\nx = 12.5\nrenderer = \"wgpu\"\nmain_x = 2381.0\nmain_y = 108.0\n",
        )
        .unwrap();
        let cfg = WidgetConfig::load(&path).unwrap();
        assert_eq!(cfg.renderer, RendererKind::Wgpu);
        assert_eq!(cfg.main_x, Some(2381.0));
        assert_eq!(cfg.main_y, Some(108.0));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn omitted_fields_use_defaults() {
        let path = temp_path();
        std::fs::write(&path, "main_x = 12.5\n").unwrap();
        let cfg = WidgetConfig::load(&path).unwrap();
        assert_eq!(cfg.renderer, RendererKind::Glow);
        assert_eq!(cfg.main_x, Some(12.5));
        assert_eq!(cfg.main_y, None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn non_finite_main_position_is_ignored() {
        let path = temp_path();
        std::fs::write(&path, "main_x = nan\nmain_y = inf\n").unwrap();
        let cfg = WidgetConfig::load(&path).unwrap();
        assert_eq!(cfg.main_x, None);
        assert_eq!(cfg.main_y, None);
        std::fs::remove_file(path).unwrap();
    }
}
