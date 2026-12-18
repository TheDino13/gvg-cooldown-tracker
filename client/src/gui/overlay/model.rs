//! Данные для компактного оверлея. Не зависят от egui и оконного backend.

use crate::config::{Profile, TriggerCategory};
use crate::event::Event;
use crate::gui::timers::Timer;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_CHIPS: usize = 5;
pub const MAX_TOASTS: usize = 3;
pub const TOAST_TTL_S: f64 = 2.5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChipData {
    pub trigger: String,
    pub label: String,
    pub icon: Option<PathBuf>,
    pub icon_text: String,
    pub category: TriggerCategory,
    pub remaining_s: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToastData {
    pub text: String,
    pub category: TriggerCategory,
    pub expires_at: f64,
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
        self.toasts.push(ToastData {
            text: format!("{}: {}", event.client_id, def.short_label()),
            category: def.category,
            expires_at: now + TOAST_TTL_S,
        });
        if self.toasts.len() > MAX_TOASTS {
            let excess = self.toasts.len() - MAX_TOASTS;
            self.toasts.drain(0..excess);
        }
    }

    pub fn snapshot(
        &mut self,
        timers: &[Timer],
        profile: &Profile,
        now: f64,
    ) -> OverlaySnapshot {
        self.toasts.retain(|toast| toast.expires_at > now);
        OverlaySnapshot {
            chips: visible_chips(timers, profile, now),
            toasts: self.toasts.clone(),
        }
    }
}

pub fn visible_chips(timers: &[Timer], profile: &Profile, now: f64) -> Vec<ChipData> {
    let mut chips: Vec<_> = timers
        .iter()
        .filter_map(|timer| {
            let def = profile.trigger(&timer.trigger)?;
            // lockout_s — это частота детектора, а не обязательно длительность баффа.
            def.timer_s?;
            let remaining_s = timer.remaining(now);
            if remaining_s <= 0.0 {
                return None;
            }
            if def.long_cooldown && remaining_s > def.show_last_s() as f64 {
                return None;
            }
            Some(ChipData {
                trigger: timer.trigger.clone(),
                label: def.short_label().to_string(),
                icon: def.icon.as_ref().map(|path| profile.resolve_path(path)),
                icon_text: def.category.short_code().to_string(),
                category: def.category,
                remaining_s,
            })
        })
        .collect();
    chips.sort_by(|a, b| {
        a.remaining_s
            .total_cmp(&b.remaining_s)
            .then_with(|| a.trigger.cmp(&b.trigger))
    });
    chips.truncate(MAX_CHIPS);
    chips
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        Action, Layout, Pack, PackMeta, TriggerDef, TriggerKind,
    };
    use crate::event::Source;
    use crate::gui::timers::Detector;

    fn trigger(id: &str, timer_s: Option<f32>) -> TriggerDef {
        TriggerDef {
            id: id.into(),
            kind: TriggerKind::Manual,
            label: None,
            template: None,
            threshold: 0.85,
            min_frames: 2,
            lockout_s: 30.0,
            timer_s,
            actions: vec![Action::Gui],
            voice_line: None,
            hotkey: None,
            short_label: None,
            icon: None,
            category: TriggerCategory::Other,
            long_cooldown: false,
            show_last_s: None,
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
            duration_s: remaining_s,
            ends_at: Some(now + remaining_s),
            by: Some(Detector::Me),
        }
    }

    #[test]
    fn active_chips_are_sorted_and_limited_to_five_shortest() {
        let now = 100.0;
        let ids = ["t0", "t1", "t2", "t3", "t4", "t5"];
        let remaining = [30.0, 10.0, 20.0, 5.0, 15.0, 25.0];
        let profile = profile(ids.iter().map(|id| trigger(id, Some(30.0))).collect());
        let timers: Vec<_> = ids
            .iter()
            .zip(remaining)
            .map(|(id, left)| timer(id, now, left))
            .collect();

        let chips = visible_chips(&timers, &profile, now);
        let ids: Vec<_> = chips.iter().map(|chip| chip.trigger.as_str()).collect();
        assert_eq!(ids, ["t3", "t1", "t4", "t2", "t5"]);
    }

    #[test]
    fn long_cooldown_appears_only_in_last_ten_seconds_and_ready_is_hidden() {
        let now = 100.0;
        let mut def = trigger("city", Some(20.0));
        def.long_cooldown = true;
        let profile = profile(vec![def]);
        let timers = vec![timer("city", now, 15.0)];
        assert!(visible_chips(&timers, &profile, now).is_empty());
        assert!(visible_chips(&timers, &profile, now + 6.0).len() == 1);
        assert!(visible_chips(&timers, &profile, now + 15.0).is_empty());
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
    fn toasts_are_limited_and_respect_pack_flag() {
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

        model.on_event(&Event::new("alpha", Source::Manual, 1.0, 0.0, "Ai-chi"), &profile, 100.0);
        model.on_event(&Event::new("boss", Source::Manual, 1.0, 0.0, "Ai-chi"), &profile, 100.0);
        assert_eq!(model.toasts.len(), 1);
        assert_eq!(model.toasts[0].text, "Ai-chi: Alpha");

        model.on_event(&Event::new("beta", Source::Manual, 1.0, 0.0, "Ai-chi"), &profile, 100.1);
        model.on_event(&Event::new("gamma", Source::Manual, 1.0, 0.0, "Ai-chi"), &profile, 100.2);
        model.on_event(&Event::new("delta", Source::Manual, 1.0, 0.0, "Ai-chi"), &profile, 100.3);
        assert_eq!(model.toasts.len(), MAX_TOASTS);
        assert_eq!(model.toasts.last().unwrap().text, "Ai-chi: delta");
        assert!(!model.toasts.iter().any(|toast| toast.text == "Ai-chi: Alpha"));
    }

    #[test]
    fn toasts_expire_and_snapshot_json_roundtrips() {
        let profile = profile(vec![trigger("alpha", Some(10.0))]);
        let mut model = OverlayModel::default();
        model.on_event(&Event::new("alpha", Source::Manual, 1.0, 0.0, "Ai-chi"), &profile, 100.0);
        assert_eq!(model.snapshot(&[], &profile, 102.4).toasts.len(), 1);
        let snapshot = model.snapshot(&[], &profile, 102.6);
        assert!(snapshot.toasts.is_empty());

        let json = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(serde_json::from_str::<OverlaySnapshot>(&json).unwrap(), snapshot);
    }
}
