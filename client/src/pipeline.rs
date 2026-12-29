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

/// Сколько секунд после расчётного конца баффа ещё держать локаут: иконка гаснет не мгновенно,
/// у офицеров кадры расходятся на задержку сети и захвата, а шторка читается с точностью
/// около 1/36 круга (плюс шум) — поэтому к 3 с добавляется 5 % отката.
pub const BUFF_TAIL_S: f64 = 3.0;
pub const BUFF_TAIL_FRAC: f64 = 0.05;

/// Дебаунс + локаут одного триггера.
#[derive(Debug, Clone)]
pub struct TriggerGate {
    pub threshold: f32,
    pub min_frames: u32,
    pub lockout_s: f64,
    /// Для баффа локаут идёт до расчётного конца ЭФФЕКТА по шторке, а не просто
    /// `lockout_s` от события. `buff_timer_s` — это `timer_s`, длительность эффекта,
    /// не `cooldown_s`. Иначе иконка, увиденная чуть позже (другой офицер, задержка),
    /// под конец срабатывает второй раз — сквозной прогон с тремя клиентами это показал.
    pub buff_timer_s: Option<f64>,
    streak: u32,
    locked_until: Option<f64>,
}

impl TriggerGate {
    pub fn new(threshold: f32, min_frames: u32, lockout_s: f64) -> Self {
        Self { threshold, min_frames: min_frames.max(1), lockout_s, buff_timer_s: None, streak: 0, locked_until: None }
    }

    fn lock(&mut self, at: f64, elapsed_frac: Option<f32>) {
        let until = match (self.buff_timer_s, elapsed_frac) {
            (Some(t), Some(e)) => at + (1.0 - e.clamp(0.0, 1.0) as f64) * t + BUFF_TAIL_S + BUFF_TAIL_FRAC * t,
            _ => at + self.lockout_s,
        };
        self.streak = 0;
        // Локаут только продлевается: событие другого офицера с чуть иным чтением шторки не
        // должно укоротить уже стоящий (так в сквозном прогоне бафф объявлялся второй раз).
        self.locked_until = Some(self.locked_until.map_or(until, |u| u.max(until)));
    }

    pub fn from_def(d: &TriggerDef) -> Self {
        // Детектор скилла сам выдаёт 1.0 ровно на одном кадре (переход «готово → откат»),
        // поэтому дебаунс больше одного кадра его бы никогда не пропустил.
        let min_frames = if d.kind == crate::config::TriggerKind::Skill { 1 } else { d.min_frames };
        let mut g = Self::new(d.threshold, min_frames, d.lockout_s as f64);
        if d.kind == crate::config::TriggerKind::Buff {
            g.buff_timer_s = d.timer_s.map(f64::from);
        }
        g
    }

    pub fn is_locked(&self, at: f64) -> bool {
        self.locked_until.is_some_and(|u| at < u)
    }

    pub fn feed(&mut self, confidence: f32, at: f64) -> GateResult {
        self.feed_with(confidence, at, None)
    }

    /// `elapsed_frac` — доля отката, прочитанная со шторки (только у баффов).
    pub fn feed_with(&mut self, confidence: f32, at: f64, elapsed_frac: Option<f32>) -> GateResult {
        if confidence < self.threshold {
            self.streak = 0;
            return if confidence >= DOUBTFUL_FROM { GateResult::Doubtful } else { GateResult::Below };
        }
        if self.is_locked(at) {
            return GateResult::LockedOut;
        }
        self.streak += 1;
        if self.streak >= self.min_frames {
            self.lock(at, elapsed_frac);
            GateResult::Fired
        } else {
            GateResult::Counting
        }
    }

    /// Событие пришло извне (ручная кнопка, другой офицер): включаем локаут,
    /// чтобы детектор этого ПК не дал второе событие на ту же иконку.
    pub fn note_external(&mut self, at: f64) {
        self.lock(at, None);
    }

    /// То же для события другого офицера: у баффа в нём есть его чтение шторки.
    pub fn note_external_with(&mut self, at: f64, elapsed_frac: Option<f32>) {
        self.lock(at, elapsed_frac);
    }

    pub fn reset(&mut self) {
        self.streak = 0;
        self.locked_until = None;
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
        match gate.feed_with(obs.confidence, obs.at, obs.elapsed_frac) {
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
            g.note_external_with(e.observed_at, e.elapsed_frac);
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
    fn buff_lockout_follows_curtain() {
        let mut g = TriggerGate::new(0.85, 1, 45.0);
        g.buff_timer_s = Some(45.0);
        // Другой офицер увидел бафф свежим: держим до конца баффа + хвост, а не 45 с ровно.
        g.note_external_with(100.0, Some(0.0));
        assert_eq!(g.feed_with(0.95, 149.0, Some(0.98)), GateResult::LockedOut);
        assert_eq!(g.feed_with(0.95, 150.5, Some(0.0)), GateResult::Fired);
        // Событие под самый конец баффа не глушит следующий бафф на 45 с.
        let mut g2 = TriggerGate::new(0.85, 1, 45.0);
        g2.buff_timer_s = Some(45.0);
        g2.note_external_with(200.0, Some(1.0));
        assert_eq!(g2.feed_with(0.95, 210.0, Some(0.0)), GateResult::Fired);
        // Чужое событие с более поздним чтением шторки не укорачивает свой локаут.
        let mut g3 = TriggerGate::new(0.85, 1, 90.0);
        g3.buff_timer_s = Some(90.0);
        assert_eq!(g3.feed_with(0.95, 0.0, Some(0.40)), GateResult::Fired);
        g3.note_external_with(0.0, Some(0.45));
        assert_eq!(g3.feed_with(0.95, 54.0, Some(1.0)), GateResult::LockedOut);
    }

    #[test]
    fn external_event_locks_auto_detector() {
        let mut g = TriggerGate::new(0.85, 1, 30.0);
        g.note_external(100.0);
        assert_eq!(g.feed(0.99, 105.0), GateResult::LockedOut);
        assert_eq!(g.feed(0.99, 131.0), GateResult::Fired);
    }
}
