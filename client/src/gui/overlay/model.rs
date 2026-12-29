//! Данные для компактного оверлея. Не зависят от egui и оконного backend.

use crate::config::{Profile, TriggerCategory, TriggerKind, TriggerSide};
use crate::detect::presence::{HudPresence, BULWARK_TRIGGER, GOOSE_TRIGGER};
use crate::event::Event;
use crate::gui::timers::{format_duration, Timer};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_CHIPS: usize = 8;
pub const MAX_TOASTS: usize = 3;
pub const TOAST_TTL_S: f64 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChipStatus {
    /// Способность ушла в КД; показываем оставшееся время перезарядки (`м:сс` или `N с`).
    Cooldown,
    /// Активная фаза эффекта (`timer_s`) до спада баффа/дебаффа.
    Effect,
    /// События ещё не было или таймер уже закончился.
    Ready,
}

impl ChipStatus {
    fn for_active(def: &crate::config::TriggerDef, effect_remaining_s: f64) -> Self {
        if effect_remaining_s > 0.0 {
            return Self::Effect;
        }
        if def.cooldown_s.is_some() || matches!(def.kind, TriggerKind::Skill | TriggerKind::Manual)
        {
            Self::Cooldown
        } else {
            Self::Effect
        }
    }
}

fn chip_icon_text(category: TriggerCategory, side: TriggerSide) -> String {
    let code = category.short_code();
    if side == TriggerSide::Enemy {
        format!("E·{code}")
    } else {
        code.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipData {
    pub trigger: String,
    pub label: String,
    /// Зарезервировано для кастомных иконок; текущий renderer всегда рисует placeholder.
    pub icon: Option<PathBuf>,
    pub icon_text: String,
    pub category: TriggerCategory,
    #[serde(default)]
    pub side: TriggerSide,
    pub status: ChipStatus,
    pub remaining_s: f64,
    #[serde(default)]
    pub effect_remaining_s: f64,
    /// Доля оставшегося времени текущей фазы (эффект или КД) в диапазоне `0.0..=1.0`.
    #[serde(default)]
    pub progress: f32,
    /// Подсветка перед окончанием КД; у долгого КД окно задаётся через `show_last_s`.
    #[serde(default)]
    pub highlight: bool,
}

impl ChipData {
    pub fn is_ready(&self) -> bool {
        self.status == ChipStatus::Ready
    }

    pub fn status_text(&self) -> String {
        match self.status {
            ChipStatus::Cooldown => format_duration(self.remaining_s),
            ChipStatus::Effect => {
                let secs = if self.effect_remaining_s > 0.0 {
                    self.effect_remaining_s
                } else {
                    self.remaining_s
                };
                format_duration(secs)
            }
            ChipStatus::Ready => "Ready".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToastData {
    pub text: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub actor: String,
    pub category: TriggerCategory,
    #[serde(default)]
    pub side: TriggerSide,
    #[serde(default)]
    pub created_at: f64,
    pub expires_at: f64,
}

impl ToastData {
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() {
            &self.text
        } else {
            &self.title
        }
    }

    pub fn ttl_fraction(&self, now: f64) -> f32 {
        let total = (self.expires_at - self.created_at).max(0.1);
        ((self.expires_at - now) / total).clamp(0.0, 1.0) as f32
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlaySnapshot {
    pub chips: Vec<ChipData>,
    pub toasts: Vec<ToastData>,
}

#[derive(Default)]
pub struct OverlayModel {
    toasts: Vec<ToastData>,
}

impl OverlayModel {
    pub fn on_event(&mut self, event: &Event, profile: &Profile, now: f64) {
        let Some(def) = profile.trigger(&event.trigger) else {
            return;
        };
        if !def.toast_enabled() {
            return;
        }
        self.toasts.retain(|toast| toast.expires_at > now);
        let short = def.short_label().to_string();
        self.toasts.push(ToastData {
            text: format!("{}: {short}", event.client_id),
            title: short,
            actor: event.client_id.clone(),
            category: def.category,
            side: def.side,
            created_at: now,
            expires_at: now + TOAST_TTL_S,
        });
        if self.toasts.len() > MAX_TOASTS {
            let excess = self.toasts.len() - MAX_TOASTS;
            self.toasts.drain(0..excess);
        }
    }

    pub fn snapshot(&mut self, timers: &[Timer], profile: &Profile, now: f64) -> OverlaySnapshot {
        self.snapshot_with_presence(timers, profile, now, None)
    }

    pub fn snapshot_with_presence(
        &mut self,
        timers: &[Timer],
        profile: &Profile,
        now: f64,
        presence: Option<HudPresence>,
    ) -> OverlaySnapshot {
        self.toasts.retain(|toast| toast.expires_at > now);
        OverlaySnapshot {
            chips: visible_chips_with_presence(timers, profile, now, presence),
            toasts: self.toasts.clone(),
        }
    }
}

/// Демо-снимок для preview: использует подписи, стороны и категории текущего пака,
/// но не создаёт событий и не меняет реальные таймеры. Показывает все три состояния
/// (готово, активный эффект, КД с подсветкой окончания) в фиксированном порядке пака.
pub fn preview_snapshot(profile: &Profile, now: f64) -> OverlaySnapshot {
    // (remaining_s, effect_remaining_s)
    const DEMO: [(f64, f64); MAX_CHIPS] = [
        (0.0, 0.0),
        (165.0, 12.0),
        (0.0, 0.0),
        (112.0, 9.0),
        (7.0, 0.0),
        (48.0, 0.0),
        (0.0, 0.0),
        (30.0, 0.0),
    ];
    const ACTORS: [&str; MAX_TOASTS] = ["*name*", "*name*", "*name*"];

    let chips: Vec<_> = profile
        .pack
        .triggers
        .iter()
        .filter(|def| def.status_duration_s().is_some())
        .take(MAX_CHIPS)
        .enumerate()
        .map(|(index, def)| {
            let (remaining_s, raw_effect) = DEMO.get(index).copied().unwrap_or((0.0, 0.0));
            let active = remaining_s > 0.0;
            let effect_remaining_s = if active && def.timer_s.is_some() {
                raw_effect.min(def.timer_s.unwrap_or(0.0) as f64)
            } else {
                0.0
            };
            let status = if active {
                ChipStatus::for_active(def, effect_remaining_s)
            } else {
                ChipStatus::Ready
            };
            let progress = match status {
                ChipStatus::Effect => {
                    let base = def
                        .timer_s
                        .or_else(|| def.status_duration_s())
                        .unwrap_or(1.0)
                        .max(0.1) as f64;
                    let left = if effect_remaining_s > 0.0 {
                        effect_remaining_s
                    } else {
                        remaining_s
                    };
                    (left / base).clamp(0.0, 1.0) as f32
                }
                ChipStatus::Cooldown => {
                    let base = def.status_duration_s().unwrap_or(1.0).max(0.1) as f64;
                    (remaining_s / base).clamp(0.0, 1.0) as f32
                }
                ChipStatus::Ready => 0.0,
            };
            ChipData {
                trigger: def.id.clone(),
                label: def.short_label().to_string(),
                icon: def.icon.as_ref().map(|path| profile.resolve_path(path)),
                icon_text: chip_icon_text(def.category, def.side),
                category: def.category,
                side: def.side,
                status,
                remaining_s,
                effect_remaining_s,
                progress,
                highlight: status == ChipStatus::Cooldown && remaining_s <= highlight_window_s(def),
            }
        })
        .collect();

    let toasts = profile
        .pack
        .triggers
        .iter()
        .filter(|def| def.toast_enabled())
        .take(MAX_TOASTS)
        .enumerate()
        .map(|(index, def)| {
            let short = def.short_label().to_string();
            let actor = ACTORS[index].to_string();
            // Разная остаточная доля TTL, чтобы в preview был виден индикатор времени.
            let elapsed = index as f64 * 0.6;
            ToastData {
                text: format!("{actor}: {short}"),
                title: short,
                actor,
                category: def.category,
                side: def.side,
                created_at: now - elapsed,
                expires_at: now + (TOAST_TTL_S - elapsed).max(0.5),
            }
        })
        .collect();

    OverlaySnapshot { chips, toasts }
}

fn highlight_window_s(def: &crate::config::TriggerDef) -> f64 {
    if def.long_cooldown {
        def.show_last_s() as f64
    } else {
        5.0
    }
}

/// Показывает триггеры с `cooldown_s` или legacy `timer_s` в фиксированном порядке пака,
/// чтобы чипы не прыгали под взглядом в бою.
pub fn visible_chips(timers: &[Timer], profile: &Profile, now: f64) -> Vec<ChipData> {
    visible_chips_with_presence(timers, profile, now, None)
}

/// То же, но Double Damage скрыт, пока его объект отсутствует в HUD. `None` —
/// presence ещё не измерен (первый кадр/preview), поэтому ничего не скрываем.
pub fn visible_chips_with_presence(
    timers: &[Timer],
    profile: &Profile,
    now: f64,
    presence: Option<HudPresence>,
) -> Vec<ChipData> {
    timers
        .iter()
        .filter_map(|timer| {
            let def = profile.trigger(&timer.trigger)?;
            // lockout_s — частота детектора, а не КД; timer_s без cooldown_s — legacy fallback.
            def.status_duration_s()?;
            let remaining_s = timer.remaining(now);
            let effect_remaining_s = timer.effect_remaining(now);
            let active = remaining_s > 0.0;
            let status = if active {
                ChipStatus::for_active(def, effect_remaining_s)
            } else {
                ChipStatus::Ready
            };
            Some(ChipData {
                trigger: timer.trigger.clone(),
                label: def.short_label().to_string(),
                icon: def.icon.as_ref().map(|path| profile.resolve_path(path)),
                icon_text: chip_icon_text(def.category, def.side),
                category: def.category,
                side: def.side,
                status,
                remaining_s,
                effect_remaining_s,
                progress: timer.progress(now),
                highlight: status == ChipStatus::Cooldown && remaining_s <= highlight_window_s(def),
            })
        })
        .filter(|chip| presence_allows(&chip.trigger, presence))
        .take(MAX_CHIPS)
        .collect()
}

fn presence_allows(trigger: &str, presence: Option<HudPresence>) -> bool {
    let Some(presence) = presence else {
        return true;
    };
    if trigger == GOOSE_TRIGGER {
        presence.goose
    } else if trigger == BULWARK_TRIGGER {
        presence.bulwark
    } else {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Action, Layout, Pack, PackMeta, TriggerDef, TriggerKind};
    use crate::event::Source;
    use crate::gui::timers::Detector;

    fn trigger(id: &str, timer_s: Option<f32>) -> TriggerDef {
        TriggerDef {
            id: id.into(),
            kind: TriggerKind::Manual,
            label: None,
            description: None,
            template: None,
            threshold: 0.85,
            min_frames: 2,
            lockout_s: 30.0,
            timer_s,
            cooldown_s: None,
            actions: vec![Action::Gui],
            voice_line: None,
            hotkey: None,
            short_label: None,
            icon: None,
            category: TriggerCategory::Other,
            side: TriggerSide::Neutral,
            long_cooldown: false,
            show_last_s: None,
            ocr_patterns: Vec::new(),
            ocr_exclude: Vec::new(),
            banner_tint: None,
            toast: None,
        }
    }

    fn profile(triggers: Vec<TriggerDef>) -> Profile {
        Profile {
            root: PathBuf::from("/tmp/gvg-overlay-test"),
            pack: Pack {
                pack: PackMeta {
                    version: 1,
                    name: "test".into(),
                },
                triggers,
            },
            layout: Layout::default(),
        }
    }

    fn timer(id: &str, now: f64, remaining_s: f64) -> Timer {
        Timer {
            trigger: id.into(),
            label: id.into(),
            description: None,
            hotkey: None,
            category: TriggerCategory::Other,
            side: TriggerSide::Neutral,
            duration_s: Some(remaining_s),
            effect_s: None,
            started_at: Some(now),
            ends_at: Some(now + remaining_s),
            effect_ends_at: None,
            by: Some(Detector::Me),
        }
    }

    fn ready_timer(id: &str) -> Timer {
        Timer {
            trigger: id.into(),
            label: id.into(),
            description: None,
            hotkey: None,
            category: TriggerCategory::Other,
            side: TriggerSide::Neutral,
            duration_s: Some(30.0),
            effect_s: None,
            started_at: None,
            ends_at: None,
            effect_ends_at: None,
            by: None,
        }
    }

    #[test]
    fn chips_keep_fixed_pack_order_and_allow_up_to_eight() {
        let now = 100.0;
        let ids = ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"];
        let profile = profile(ids.iter().map(|id| trigger(id, Some(30.0))).collect());
        let timers = vec![
            ready_timer("t0"),
            timer("t1", now, 10.0),
            ready_timer("t2"),
            timer("t3", now, 5.0),
            timer("t4", now, 15.0),
            ready_timer("t5"),
            timer("t6", now, 25.0),
            ready_timer("t7"),
            ready_timer("t8"),
        ];

        let chips = visible_chips(&timers, &profile, now);
        let visible_ids: Vec<_> = chips.iter().map(|chip| chip.trigger.as_str()).collect();
        assert_eq!(visible_ids, ["t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7"]);
    }

    #[test]
    fn enemy_side_adds_prefix_and_effect_phase_transitions_to_mm_ss_cooldown() {
        let now = 100.0;
        let mut def = trigger("city", Some(20.0));
        def.kind = TriggerKind::Buff;
        def.cooldown_s = Some(180.0);
        def.category = TriggerCategory::CityProtection;
        def.side = TriggerSide::Enemy;
        let profile = profile(vec![def]);

        let mut t = timer("city", now, 180.0);
        t.effect_s = Some(20.0);
        t.effect_ends_at = Some(now + 20.0);
        let timers = vec![t];

        // Во время эффекта (20 с) статус Effect.
        let chips = visible_chips(&timers, &profile, now + 5.0);
        assert_eq!(chips[0].icon_text, "E·CP");
        assert_eq!(chips[0].side, TriggerSide::Enemy);
        assert_eq!(chips[0].status, ChipStatus::Effect);
        assert_eq!(chips[0].status_text(), "15s");

        // После окончания эффекта — Cooldown в формате мм:сс.
        let chips = visible_chips(&timers, &profile, now + 25.0);
        assert_eq!(chips[0].status, ChipStatus::Cooldown);
        assert_eq!(chips[0].status_text(), "2:35");
    }

    #[test]
    fn long_cooldown_stays_visible_and_highlights_last_ten_seconds() {
        let now = 100.0;
        let mut def = trigger("city", Some(20.0));
        def.long_cooldown = true;
        let profile = profile(vec![def]);
        let timers = vec![timer("city", now, 15.0)];

        let chips = visible_chips(&timers, &profile, now);
        assert_eq!(chips.len(), 1);
        assert!(!chips[0].is_ready());
        assert!(!chips[0].highlight);

        let chips = visible_chips(&timers, &profile, now + 6.0);
        assert_eq!(chips.len(), 1);
        assert!(chips[0].highlight);

        let chips = visible_chips(&timers, &profile, now + 15.0);
        assert_eq!(chips.len(), 1);
        assert!(chips[0].is_ready());
        assert!(!chips[0].highlight);
        assert_eq!(profile.trigger("city").unwrap().show_last_s(), 10.0);
    }

    #[test]
    fn lockout_without_timer_does_not_make_a_chip() {
        let now = 100.0;
        let profile = profile(vec![trigger("boss", None)]);
        let timers = vec![timer("boss", now, 120.0)];
        assert!(visible_chips(&timers, &profile, now).is_empty());
    }

    #[test]
    fn cooldown_s_without_legacy_timer_makes_mm_ss_cooldown_chip() {
        let now = 100.0;
        let mut def = trigger("city", None);
        def.kind = TriggerKind::Alert;
        def.cooldown_s = Some(180.0);
        let profile = profile(vec![def]);
        let timers = vec![timer("city", now, 175.0)];

        let chips = visible_chips(&timers, &profile, now);

        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].status, ChipStatus::Cooldown);
        assert_eq!(chips[0].status_text(), "2:55");
    }

    #[test]
    fn presence_hides_and_restores_ready_and_active_double_damage() {
        let now = 100.0;
        let profile = profile(vec![
            trigger(GOOSE_TRIGGER, Some(10.0)),
            trigger(BULWARK_TRIGGER, Some(10.0)),
            trigger("other", Some(10.0)),
        ]);
        let timers = vec![
            ready_timer(GOOSE_TRIGGER),
            timer(BULWARK_TRIGGER, now, 5.0),
            ready_timer("other"),
        ];
        let ids = |presence: Option<HudPresence>| {
            visible_chips_with_presence(&timers, &profile, now, presence)
                .iter()
                .map(|chip| chip.trigger.clone())
                .collect::<Vec<_>>()
        };

        // Фиксированный порядок пака сохраняется.
        assert_eq!(ids(None), [GOOSE_TRIGGER, BULWARK_TRIGGER, "other"]);
        assert_eq!(
            ids(Some(HudPresence {
                goose: false,
                bulwark: false,
            })),
            ["other"]
        );
        assert_eq!(
            ids(Some(HudPresence {
                goose: true,
                bulwark: false,
            })),
            [GOOSE_TRIGGER, "other"]
        );
        assert_eq!(
            ids(Some(HudPresence {
                goose: false,
                bulwark: true,
            })),
            [BULWARK_TRIGGER, "other"]
        );
        assert_eq!(
            ids(Some(HudPresence {
                goose: true,
                bulwark: true,
            })),
            [GOOSE_TRIGGER, BULWARK_TRIGGER, "other"]
        );
    }

    #[test]
    fn toasts_keep_title_actor_ttl_and_respect_pack_flag() {
        let mut alpha = trigger("alpha", Some(10.0));
        alpha.short_label = Some("Alpha".into());
        let mut boss = trigger("boss", None);
        boss.toast = Some(false);
        let profile = profile(vec![
            alpha,
            trigger("beta", Some(10.0)),
            trigger("gamma", Some(10.0)),
            trigger("delta", Some(10.0)),
            boss,
        ]);
        let mut model = OverlayModel::default();

        model.on_event(
            &Event::new("alpha", Source::Manual, 1.0, 0.0, "*name*"),
            &profile,
            100.0,
        );
        model.on_event(
            &Event::new("boss", Source::Manual, 1.0, 0.0, "*name*"),
            &profile,
            100.0,
        );
        assert_eq!(model.toasts.len(), 1);
        assert_eq!(model.toasts[0].title, "Alpha");
        assert_eq!(model.toasts[0].actor, "*name*");
        assert!((model.toasts[0].ttl_fraction(101.25) - 0.5).abs() < 0.01);

        model.on_event(
            &Event::new("beta", Source::Manual, 1.0, 0.0, "*name*"),
            &profile,
            100.1,
        );
        model.on_event(
            &Event::new("gamma", Source::Manual, 1.0, 0.0, "*name*"),
            &profile,
            100.2,
        );
        model.on_event(
            &Event::new("delta", Source::Manual, 1.0, 0.0, "*name*"),
            &profile,
            100.3,
        );
        assert_eq!(model.toasts.len(), MAX_TOASTS);
        assert_eq!(model.toasts.last().unwrap().title, "delta");
    }

    #[test]
    fn toasts_expire_and_snapshot_json_roundtrips() {
        let profile = profile(vec![trigger("alpha", Some(10.0))]);
        let mut model = OverlayModel::default();
        model.on_event(
            &Event::new("alpha", Source::Manual, 1.0, 0.0, "*name*"),
            &profile,
            100.0,
        );
        assert_eq!(model.snapshot(&[], &profile, 102.4).toasts.len(), 1);
        let snapshot = model.snapshot(&[], &profile, 102.6);
        assert!(snapshot.toasts.is_empty());

        let json = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(
            serde_json::from_str::<OverlaySnapshot>(&json).unwrap(),
            snapshot
        );
    }

    #[test]
    fn preview_uses_pack_metadata_and_keeps_toasts_visible() {
        let now = 100.0;
        let mut alpha = trigger("alpha", Some(10.0));
        alpha.short_label = Some("Alpha short".into());
        alpha.category = TriggerCategory::HealCut;
        alpha.side = TriggerSide::Enemy;
        let mut city = trigger("city", Some(20.0));
        city.cooldown_s = Some(180.0);
        city.category = TriggerCategory::CityProtection;
        city.toast = Some(false);
        let mut morale = trigger("morale", None);
        morale.category = TriggerCategory::Morale;
        morale.short_label = Some("Zeal".into());
        let profile = profile(vec![alpha, city, morale]);

        let snapshot = preview_snapshot(&profile, now);
        assert_eq!(snapshot.chips.len(), 2);
        assert_eq!(snapshot.chips[0].trigger, "alpha");
        assert_eq!(snapshot.chips[0].icon_text, "E·HC");
        assert_eq!(snapshot.chips[0].status, ChipStatus::Ready);
        assert_eq!(snapshot.chips[1].trigger, "city");
        assert_eq!(snapshot.chips[1].status, ChipStatus::Effect);

        assert_eq!(snapshot.toasts.len(), 2);
        assert_eq!(snapshot.toasts[0].title, "Alpha short");
        assert_eq!(snapshot.toasts[0].actor, "*name*");
        assert!(snapshot.toasts.iter().all(|toast| toast.expires_at > now));
    }
}
