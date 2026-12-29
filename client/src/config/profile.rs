//! Профиль = пак + раскладка, слитые для конвейера.

use super::{Layout, Pack, TriggerDef, TriggerKind, Zone};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

/// Проверяет, что относительный путь ресурса (`template`, `icon`, `fresh_template`)
/// не выходит за пределы папки профиля (защита от path traversal).
pub fn validate_relative_asset_path(rel: &Path) -> Result<()> {
    let raw = rel.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') {
        bail!("пустой или недопустимый путь к файлу профиля");
    }
    if rel.is_absolute() {
        bail!("абсолютный путь в профиле запрещён: {}", rel.display());
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("выход за пределы папки профиля запрещён: {}", rel.display());
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Profile {
    pub root: PathBuf,
    pub pack: Pack,
    pub layout: Layout,
}

/// Триггер с его зоной. Зоны нет — работает только ручная кнопка.
#[derive(Debug, Clone)]
pub struct ResolvedTrigger<'a> {
    pub def: &'a TriggerDef,
    pub zone: Option<&'a Zone>,
}

impl ResolvedTrigger<'_> {
    pub fn is_detectable(&self) -> bool {
        self.def.kind != TriggerKind::Manual && self.zone.is_some() && self.def.template.is_some()
    }
}

impl Profile {
    pub fn load(dir: &Path) -> Result<Self> {
        let pack: Pack = read_toml(&dir.join("pack.toml"))?;
        let layout_path = dir.join("layout.toml");
        let layout_text = std::fs::read_to_string(&layout_path)
            .with_context(|| format!("читаю {}", layout_path.display()))?;
        let layout_value: toml::Value = toml::from_str(&layout_text)
            .with_context(|| format!("разбираю {}", layout_path.display()))?;
        let migrate_chips = needs_vertical_strip_migration(&layout_value);
        let mut layout: Layout = toml::from_str::<Layout>(&layout_text)
            .with_context(|| format!("разбираю {}", layout_path.display()))?
            .sanitized();
        if migrate_chips {
            layout.overlay = layout.overlay.migrated_vertical_strip();
        }
        let p = Self { root: dir.to_path_buf(), pack, layout };
        p.validate()?;
        Ok(p)
    }

    /// Импорт слитого `profile.toml` из примера в архитектуре (`[profile]` + `[[trigger]]` с `roi`).
    pub fn from_merged(dir: &Path, text: &str) -> Result<Self> {
        #[derive(Deserialize)]
        struct Merged {
            profile: super::LayoutMeta,
            #[serde(rename = "trigger")]
            triggers: Vec<MergedTrigger>,
        }
        #[derive(Deserialize)]
        struct MergedTrigger {
            #[serde(flatten)]
            def: TriggerDef,
            roi: Option<super::Roi>,
        }
        let m: Merged = toml::from_str(text)?;
        let zones = m
            .triggers
            .iter()
            .filter_map(|t| {
                t.roi.map(|roi| Zone { trigger: t.def.id.clone(), roi, scale: 1.0, fresh_template: None })
            })
            .collect();
        let p = Self {
            root: dir.to_path_buf(),
            pack: Pack {
                pack: super::PackMeta { version: 1, name: "imported".into() },
                triggers: m.triggers.into_iter().map(|t| t.def).collect(),
            },
            layout: Layout {
                layout: m.profile,
                zones,
                ..Default::default()
            },
        };
        p.validate()?;
        Ok(p)
    }

    pub fn validate(&self) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        for t in &self.pack.triggers {
            if !seen.insert(&t.id) {
                bail!("триггер {} описан в паке дважды", t.id);
            }
            if !(0.0..=1.0).contains(&t.threshold) {
                bail!("триггер {}: порог {} вне 0..1", t.id, t.threshold);
            }
            if t.kind != TriggerKind::Manual && t.template.is_none() {
                bail!("триггер {}: нет эталона (template)", t.id);
            }
            if let Some(tpl) = &t.template {
                validate_relative_asset_path(tpl)
                    .with_context(|| format!("триггер {} template", t.id))?;
            }
            if let Some(icon) = &t.icon {
                validate_relative_asset_path(icon)
                    .with_context(|| format!("триггер {} icon", t.id))?;
            }
        }
        for z in &self.layout.zones {
            if !seen.contains(&z.trigger) {
                bail!("в раскладке зона для неизвестного триггера {}", z.trigger);
            }
            if let Some(fresh) = &z.fresh_template {
                validate_relative_asset_path(fresh)
                    .with_context(|| format!("зона {} fresh_template", z.trigger))?;
            }
        }
        Ok(())
    }

    pub fn triggers(&self) -> impl Iterator<Item = ResolvedTrigger<'_>> {
        self.pack.triggers.iter().map(|def| ResolvedTrigger {
            def,
            zone: self.layout.zones.iter().find(|z| z.trigger == def.id),
        })
    }

    pub fn trigger(&self, id: &str) -> Option<&TriggerDef> {
        self.pack.triggers.iter().find(|t| t.id == id)
    }

    pub fn resolve_path(&self, rel: &Path) -> PathBuf {
        self.safe_resolve_path(rel)
            .unwrap_or_else(|_| self.root.join("__invalid_path__"))
    }

    /// Безопасное разрешение пути относительно `self.root` с проверкой выхода за пределы
    /// каталога (включая защиту от symlink-escape при существующих файлах).
    pub fn safe_resolve_path(&self, rel: &Path) -> Result<PathBuf> {
        validate_relative_asset_path(rel)?;
        let joined = self.root.join(rel);
        if let (Ok(root_canon), Ok(target_canon)) =
            (std::fs::canonicalize(&self.root), std::fs::canonicalize(&joined))
        {
            if !target_canon.starts_with(&root_canon) {
                bail!(
                    "путь {} указывает за пределы профиля {}",
                    rel.display(),
                    self.root.display()
                );
            }
        }
        Ok(joined)
    }

    pub fn save_layout(&self) -> Result<()> {
        std::fs::write(self.root.join("layout.toml"), toml::to_string_pretty(&self.layout)?)?;
        Ok(())
    }

    pub fn save_pack(&self) -> Result<()> {
        std::fs::write(self.root.join("pack.toml"), toml::to_string_pretty(&self.pack)?)?;
        Ok(())
    }
}

fn needs_vertical_strip_migration(layout: &toml::Value) -> bool {
    let Some(overlay) = layout.get("overlay") else {
        return false;
    };
    // Мигрируем только широкий ряд предыдущей версии. Старая вертикальная раскладка
    // без scale и текущая раскладка со strip_version остаются нетронутыми.
    if overlay.get("strip_version").is_some() || overlay.get("scale").is_none() {
        return false;
    }
    let Some(chips) = overlay.get("chips") else {
        return false;
    };
    let width = chips.get("w").and_then(|value| value.as_float());
    let height = chips.get("h").and_then(|value| value.as_float());
    matches!((width, height), (Some(width), Some(height)) if width > height)
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = std::fs::read_to_string(path).with_context(|| format!("читаю {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("разбираю {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MERGED: &str = r#"
[profile]
resolution = [2560, 1440]
ui_scale = 1.0

[[trigger]]
id = "boss_spawn"
kind = "alert"
roi = [0.02, 0.62, 0.30, 0.78]
template = "templates/boss_spawn.png"
threshold = 0.85
min_frames = 2
lockout_s = 120
actions = ["voice", "gui"]
voice_line = "boss"
hotkey = "ctrl+alt+b"

[[trigger]]
id = "enemy_heal_cut"
kind = "buff"
roi = [0.40, 0.80, 0.60, 0.86]
template = "templates/heal_cut.png"
threshold = 0.85
min_frames = 3
lockout_s = 45
timer_s = 45
actions = ["gui"]
"#;

    #[test]
    fn imports_merged_profile_from_architecture_doc() {
        let p = Profile::from_merged(Path::new("."), MERGED).unwrap();
        assert_eq!(p.pack.triggers.len(), 2);
        assert_eq!(p.layout.zones.len(), 2);
        let boss = p.triggers().next().unwrap();
        assert!(boss.is_detectable());
        assert!(boss.def.has(super::super::Action::Voice));
        assert_eq!(p.trigger("enemy_heal_cut").unwrap().timer_s, Some(45.0));
    }

    #[test]
    fn vertical_strip_migration_is_limited_to_previous_wide_row() {
        let wide: toml::Value = toml::from_str(
            "[overlay]\nscale = 0.85\n[overlay.chips]\nw = 0.51\nh = 0.065\n",
        )
        .unwrap();
        assert!(needs_vertical_strip_migration(&wide));

        let old_vertical: toml::Value = toml::from_str(
            "[overlay]\n[overlay.chips]\nw = 0.15\nh = 0.30\n",
        )
        .unwrap();
        assert!(!needs_vertical_strip_migration(&old_vertical));

        let current: toml::Value = toml::from_str(
            "[overlay]\nscale = 1.0\nstrip_version = 2\n[overlay.chips]\nw = 0.60\nh = 0.075\n",
        )
        .unwrap();
        assert!(!needs_vertical_strip_migration(&current));

        let missing: toml::Value = toml::from_str("[layout]\nresolution = [1920, 1080]\n").unwrap();
        assert!(!needs_vertical_strip_migration(&missing));
    }

    #[test]
    fn example_profile_in_repo_is_valid() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles/example");
        let profile = Profile::load(&dir).unwrap();
        let order: Vec<_> = profile
            .pack
            .triggers
            .iter()
            .map(|trigger| trigger.id.as_str())
            .collect();
        assert_eq!(
            order,
            [
                "city_protection",
                "city_protection_icon",
                "desperate_surge",
                "enemyDesperateSurge",
                "hair_pulling",
                "you_got_a_problem",
                "zeal",
                "boss_spawn",
            ]
        );
        for (id, cooldown_s, effect_s) in [
            ("city_protection", 180.0, 20.0),
            ("city_protection_icon", 180.0, 20.0),
            ("desperate_surge", 120.0, 15.0),
            ("enemyDesperateSurge", 120.0, 15.0),
            ("hair_pulling", 90.0, 10.0),
            ("you_got_a_problem", 90.0, 10.0),
        ] {
            let def = profile.trigger(id).unwrap();
            assert_eq!(def.cooldown_s, Some(cooldown_s), "{id}");
            assert_eq!(def.status_duration_s(), Some(cooldown_s), "{id}");
            assert_eq!(def.timer_s, Some(effect_s), "{id}");
        }
    }

    #[test]
    fn rejects_path_traversal_in_profile_assets() {
        assert!(validate_relative_asset_path(Path::new("templates/ok.png")).is_ok());
        assert!(validate_relative_asset_path(Path::new("../secret.png")).is_err());
        assert!(validate_relative_asset_path(Path::new("templates/../../etc/passwd")).is_err());
        assert!(validate_relative_asset_path(Path::new("/abs/path.png")).is_err());
        assert!(validate_relative_asset_path(Path::new("")).is_err());
    }
}
