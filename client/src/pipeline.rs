//! Как кадр превращается в событие:
//! 1. детектор выдаёт наблюдение (триггер, уверенность, время кадра);
//! 2. дебаунс: событие засчитывается после `min_frames` наблюдений подряд выше порога;
//! 3. локаут: после срабатывания триггер молчит `lockout_s` секунд;
//! 4. событие уходит во внутреннюю шину (GUI и отправитель на сервер).

use crate::config::{Profile, TriggerDef};
use crate::event::{Event, Source};
use std::collections::HashMap;

/// Нижняя граница «сомнительных» совпадений: от неё до порога кадр сохраняется в `captures/`.
pub const DOUBTFUL_FROM: f32 = 0.70;

#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    pub trigger: String,
    pub confidence: f32,
    pub at: f64,
    pub elapsed_frac: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateResult {
    Below,
    /// Ниже порога, но выше [`DOUBTFUL_FROM`]: кандидат для `captures/`.
    Doubtful,
    Counting,
    Fired,
    LockedOut,
}

/// Дебаунс + локаут одного триггера.
#[derive(Debug, Clone)]
pub struct TriggerGate {
    pub threshold: f32,
    pub min_frames: u32,
    pub lockout_s: f64,
    streak: u32,
    last_fired: Option<f64>,
}

impl TriggerGate {
    pub fn new(threshold: f32, min_frames: u32, lockout_s: f64) -> Self {
        Self { threshold, min_frames: min_frames.max(1), lockout_s, streak: 0, last_fired: None }
    }

    pub fn from_def(d: &TriggerDef) -> Self {
        Self::new(d.threshold, d.min_frames, d.lockout_s as f64)
    }

    pub fn is_locked(&self, at: f64) -> bool {
        self.last_fired.is_some_and(|t| at - t < self.lockout_s)
    }

    pub fn feed(&mut self, confidence: f32, at: f64) -> GateResult {
        if confidence < self.threshold {
            self.streak = 0;
            return if confidence >= DOUBTFUL_FROM { GateResult::Doubtful } else { GateResult::Below };
        }
        if self.is_locked(at) {
            return GateResult::LockedOut;
        }
        self.streak += 1;
        if self.streak >= self.min_frames {
            self.streak = 0;
            self.last_fired = Some(at);
            GateResult::Fired
        } else {
            GateResult::Counting
        }
    }

    /// Событие пришло извне (ручная кнопка, другой офицер): включаем локаут,
    /// чтобы детектор этого ПК не дал второе событие на ту же иконку.
    pub fn note_external(&mut self, at: f64) {
        self.streak = 0;
        self.last_fired = Some(at);
    }

    pub fn reset(&mut self) {
        self.streak = 0;
        self.last_fired = None;
    }
}

/// Конвейер всех триггеров профиля.
pub struct Pipeline {
    client_id: String,
    gates: HashMap<String, TriggerGate>,
}

#[derive(Debug, Default)]
pub struct FeedOutput {
    pub event: Option<Event>,
    pub doubtful: bool,
}

impl Pipeline {
    pub fn new(profile: &Profile, client_id: impl Into<String>) -> Self {
        let gates = profile.pack.triggers.iter().map(|d| (d.id.clone(), TriggerGate::from_def(d))).collect();
        Self { client_id: client_id.into(), gates }
    }

    pub fn feed(&mut self, obs: &Observation) -> FeedOutput {
        let Some(gate) = self.gates.get_mut(&obs.trigger) else { return FeedOutput::default() };
        match gate.feed(obs.confidence, obs.at) {
            GateResult::Fired => {
                let mut e = Event::new(&obs.trigger, Source::Auto, obs.confidence, obs.at, &self.client_id);
                e.elapsed_frac = obs.elapsed_frac;
                FeedOutput { event: Some(e), doubtful: false }
            }
            GateResult::Doubtful => FeedOutput { event: None, doubtful: true },
            _ => FeedOutput::default(),
        }
    }

    /// Ручная кнопка/хоткей: без дебаунса и без локаута (человек всегда главнее детектора),
    /// но включает локаут для автоматики.
    pub fn manual(&mut self, trigger: &str) -> Option<Event> {
        let gate = self.gates.get_mut(trigger)?;
        let e = Event::manual(trigger, &self.client_id);
        gate.note_external(e.observed_at);
        Some(e)
    }

    pub fn note_remote(&mut self, e: &Event) {
        if let Some(g) = self.gates.get_mut(&e.trigger) {
            g.note_external(e.observed_at);
        }
    }

    pub fn reset(&mut self, trigger: &str) {
        if let Some(g) = self.gates.get_mut(trigger) {
            g.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_frame_spike_is_ignored() {
        let mut g = TriggerGate::new(0.85, 2, 120.0);
        assert_eq!(g.feed(0.95, 0.0), GateResult::Counting);
        assert_eq!(g.feed(0.10, 0.15), GateResult::Below);
        assert_eq!(g.feed(0.95, 0.30), GateResult::Counting);
        assert_eq!(g.feed(0.95, 0.45), GateResult::Fired);
    }

    #[test]
    fn lockout_gives_one_event_for_long_icon() {
        let mut g = TriggerGate::new(0.85, 2, 120.0);
        let mut fired = 0;
        for i in 0..400 {
            if g.feed(0.9, i as f64 * 0.15) == GateResult::Fired {
                fired += 1;
            }
        }
        assert_eq!(fired, 1, "60 секунд иконки на экране = одно событие");
        // После локаута снова срабатывает.
        g.feed(0.9, 200.0);
        assert_eq!(g.feed(0.9, 200.15), GateResult::Fired);
    }

    #[test]
    fn doubtful_band() {
        let mut g = TriggerGate::new(0.85, 1, 10.0);
        assert_eq!(g.feed(0.75, 0.0), GateResult::Doubtful);
        assert_eq!(g.feed(0.5, 0.0), GateResult::Below);
    }

    #[test]
    fn external_event_locks_auto_detector() {
        let mut g = TriggerGate::new(0.85, 1, 30.0);
        g.note_external(100.0);
        assert_eq!(g.feed(0.99, 105.0), GateResult::LockedOut);
        assert_eq!(g.feed(0.99, 131.0), GateResult::Fired);
    }
}
