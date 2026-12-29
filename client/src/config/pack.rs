//! Общий пак гильдии: эталоны и настройки триггеров.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pack {
    pub pack: PackMeta,
    #[serde(rename = "trigger", default)]
    pub triggers: Vec<TriggerDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackMeta {
    /// Версия пака. Сервер поднимает её, когда кто-то переснял эталон после патча.
    pub version: u32,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerKind {
    /// Фраза в ленте оповещений («> spawn», «использовал X»).
    Alert,
    /// Иконка баффа/дебаффа в ряду (heal cut, double damage, защита города).
    Buff,
    /// Своя способность на панели.
    Skill,
    /// Только ручная кнопка/хоткей, детектора нет.
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BannerTint {
    /// Красная подложка вражеского алерта (`Enemy Desperate Surge`).
    Red,
    /// Нейтральная/сине-серая подложка союзного алерта.
    Neutral,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerSide {
    Ally,
    Enemy,
    #[default]
    Neutral,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerCategory {
    HealCut,
    DoubleDamage,
    CityProtection,
    Morale,
    Boss,
    #[default]
    Other,
}

impl TriggerCategory {
    pub fn short_code(self) -> &'static str {
        match self {
            Self::HealCut => "HC",
            Self::DoubleDamage => "DD",
            Self::CityProtection => "CP",
            Self::Morale => "Z",
            Self::Boss => "B",
            Self::Other => "•",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Voice,
    Gui,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerDef {
    pub id: String,
    pub kind: TriggerKind,
    /// Название в главной таблице и overlay; по умолчанию id.
    #[serde(default)]
    pub label: Option<String>,
    /// Необязательное описание во второй колонке главной таблицы.
    #[serde(default)]
    pub description: Option<String>,
    /// PNG-эталон относительно папки профиля. Для `manual` не нужен.
    #[serde(default)]
    pub template: Option<PathBuf>,
    #[serde(default = "default_threshold")]
    pub threshold: f32,
    #[serde(default = "default_min_frames")]
    pub min_frames: u32,
    pub lockout_s: f32,
    /// Длительность эффекта и база для перевода доли шторки в секунды.
    /// Если `cooldown_s` не задан, также используется как legacy-таймер GUI.
    #[serde(default)]
    pub timer_s: Option<f32>,
    /// Подтверждённый КД способности для GUI. Имеет приоритет над `timer_s`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_s: Option<f32>,
    #[serde(default = "default_actions")]
    pub actions: Vec<Action>,
    /// id строки из Custom Voice Lines (Jungle-таб FrostBloom).
    #[serde(default)]
    pub voice_line: Option<String>,
    /// Ручной запуск того же события, например "ctrl+alt+b".
    #[serde(default)]
    pub hotkey: Option<String>,
    /// Короткая подпись для компактного оверлея; по умолчанию используется `label`.
    #[serde(default)]
    pub short_label: Option<String>,
    /// Зарезервированная PNG-иконка относительно папки профиля для будущих кастомных иконок.
    /// Текущий компактный overlay всегда рисует цветной placeholder с кодом категории.
    #[serde(default)]
    pub icon: Option<PathBuf>,
    /// Цветовая категория чипа и тоста.
    #[serde(default)]
    pub category: TriggerCategory,
    /// Сторона способности: своя (`ally`), вражеская (`enemy`) или нейтральная (`neutral`).
    #[serde(default)]
    pub side: TriggerSide,
    /// Долгий кулдаун подсвечивается в последние `show_last_s` секунд, но чип не скрывается.
    #[serde(default)]
    pub long_cooldown: bool,
    /// Окно подсветки долгого кулдауна. По умолчанию 10 секунд.
    #[serde(default)]
    pub show_last_s: Option<f32>,
    /// Необязательные фразы для встроенного Windows OCR (для полупрозрачных текстовых алертов).
    /// Если заданы на Windows, OCR работает независимо от разрешения, масштаба и 3D-фона.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ocr_patterns: Vec<String>,
    /// Необязательные стоп-фразы OCR: если хоть одна совпала, алерт не срабатывает
    /// (например, отсеять `Xuanyuan Cult Outpost` от спавна босса с тем же хвостом фразы).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ocr_exclude: Vec<String>,
    /// Необязательный фильтр оттенка подложки баннера (`red` / `neutral`), чтобы отличать
    /// союзный и вражеский алерт с одинаковым текстом (например, Desperate Surge).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner_tint: Option<BannerTint>,
    /// Показывать тост. `false` используют для событий, которые игра уже показывает баннером.
    #[serde(default)]
    pub toast: Option<bool>,
}

impl TriggerDef {
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.id)
    }
    pub fn description(&self) -> Option<&str> {
        self.description
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }
    pub fn has(&self, a: Action) -> bool {
        self.actions.contains(&a)
    }
    pub fn short_label(&self) -> &str {
        self.short_label.as_deref().unwrap_or_else(|| self.label())
    }
    /// Длительность статус-таймера GUI: явный КД либо legacy `timer_s`.
    pub fn status_duration_s(&self) -> Option<f32> {
        self.cooldown_s.or(self.timer_s)
    }
    pub fn toast_enabled(&self) -> bool {
        self.toast.unwrap_or(true)
    }
    pub fn show_last_s(&self) -> f32 {
        self.show_last_s.unwrap_or(10.0).max(0.0)
    }
}

fn default_threshold() -> f32 {
    0.85
}
fn default_min_frames() -> u32 {
    2
}
fn default_actions() -> Vec<Action> {
    vec![Action::Gui]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_is_optional_and_trimmed() {
        let pack: Pack = toml::from_str(
            r#"
[pack]
version = 1

[[trigger]]
id = "with_description"
kind = "manual"
lockout_s = 10.0
description = "  Heal cut 60%  "

[[trigger]]
id = "without_description"
kind = "manual"
lockout_s = 10.0
description = "   "
"#,
        )
        .unwrap();

        assert_eq!(pack.triggers[0].description(), Some("Heal cut 60%"));
        assert_eq!(pack.triggers[1].description(), None);
    }

    #[test]
    fn cooldown_has_priority_but_legacy_timer_still_works() {
        let pack: Pack = toml::from_str(
            r#"
[pack]
version = 1

[[trigger]]
id = "city"
kind = "buff"
lockout_s = 25
timer_s = 20
cooldown_s = 180

[[trigger]]
id = "legacy"
kind = "alert"
lockout_s = 20
timer_s = 15
"#,
        )
        .unwrap();

        let city = &pack.triggers[0];
        assert_eq!(city.timer_s, Some(20.0));
        assert_eq!(city.cooldown_s, Some(180.0));
        assert_eq!(city.status_duration_s(), Some(180.0));
        assert_eq!(pack.triggers[1].status_duration_s(), Some(15.0));
        assert_eq!(pack.triggers[1].cooldown_s, None);
    }
}
