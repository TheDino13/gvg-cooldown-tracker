//! Профиль = пак + раскладка, слитые для конвейера.

use super::{Layout, Pack, TriggerDef, TriggerKind, Zone};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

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
        let layout: Layout = read_toml::<Layout>(&dir.join("layout.toml"))?.sanitized();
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
        }
        for z in &self.layout.zones {
            if !seen.contains(&z.trigger) {
                bail!("в раскладке зона для неизвестного триггера {}", z.trigger);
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
        self.root.join(rel)
    }

    pub fn save_layout(&self) -> Result<()> {
        std::fs::write(self.root.join("layout.toml"), toml::to_string_pretty(&self.layout)?)?;
        Ok(())
    }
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
    fn example_profile_in_repo_is_valid() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles/example");
        Profile::load(&dir).unwrap();
    }
}
