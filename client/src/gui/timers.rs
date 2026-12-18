//! Сетка таймеров: карточка на каждый триггер с крупным обратным отсчётом отката.
//! Цвет: готово / на откате / скоро готово. Подпись: кто заметил.

use crate::config::{Action, Profile};
use crate::event::Event;
use eframe::egui;

/// «Скоро готово», когда осталось меньше этого, с.
pub const SOON_S: f64 = 5.0;

const MIN_CARD_WIDTH: f32 = 220.0;
const MAX_COLUMNS: usize = 3;
const GRID_SPACING: f32 = 12.0;

/// Выбирает число колонок по реальной ширине окна и не даёт Grid сжать карточки до слов по буквам.
fn grid_layout(available_width: f32, timer_count: usize) -> (usize, f32) {
    let width = available_width.max(MIN_CARD_WIDTH);
    let fitting_columns =
        ((width + GRID_SPACING) / (MIN_CARD_WIDTH + GRID_SPACING)).floor() as usize;
    let columns = fitting_columns
        .clamp(1, MAX_COLUMNS)
        .min(timer_count.max(1));
    let card_width = (width - (columns - 1) as f32 * GRID_SPACING) / columns as f32;
    (columns, card_width)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Detector {
    Me,
    OtherOfficer(String),
    Button,
}

impl Detector {
    pub fn caption(&self) -> String {
        match self {
            Detector::Me => "ты".into(),
            Detector::OtherOfficer(id) => format!("офицер {id}"),
            Detector::Button => "кнопка".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerState {
    Ready,
    Cooldown,
    Soon,
}

#[derive(Debug, Clone)]
pub struct Timer {
    pub trigger: String,
    pub label: String,
    pub duration_s: f64,
    /// Момент, когда откат закончится.
    pub ends_at: Option<f64>,
    pub by: Option<Detector>,
}

impl Timer {
    pub fn remaining(&self, now: f64) -> f64 {
        self.ends_at.map(|t| (t - now).max(0.0)).unwrap_or(0.0)
    }

    pub fn state(&self, now: f64) -> TimerState {
        match self.remaining(now) {
            r if r <= 0.0 => TimerState::Ready,
            r if r <= SOON_S => TimerState::Soon,
            _ => TimerState::Cooldown,
        }
    }
}

pub struct TimerBoard {
    pub timers: Vec<Timer>,
}

impl TimerBoard {
    pub fn from_profile(p: &Profile) -> Self {
        let timers = p
            .pack
            .triggers
            .iter()
            .filter(|t| t.has(Action::Gui))
            .map(|t| Timer {
                trigger: t.id.clone(),
                label: t.label().to_string(),
                duration_s: t.timer_s.unwrap_or(t.lockout_s) as f64,
                ends_at: None,
                by: None,
            })
            .collect();
        Self { timers }
    }

    /// Старт/подстройка таймера. Для баффа с долей шторки остаток берётся с экрана.
    pub fn start(&mut self, e: &Event, by: Detector) {
        let Some(t) = self.timers.iter_mut().find(|t| t.trigger == e.trigger) else {
            return;
        };
        let elapsed = e.elapsed_frac.unwrap_or(0.0).clamp(0.0, 1.0) as f64 * t.duration_s;
        t.ends_at = Some(e.observed_at + t.duration_s - elapsed);
        t.by = Some(by);
    }

    pub fn reset(&mut self, trigger: &str) {
        if let Some(t) = self.timers.iter_mut().find(|t| t.trigger == trigger) {
            t.ends_at = None;
            t.by = None;
        }
    }

    /// Рисует сетку. Возвращает id триггера, если нажали «сбросить таймер».
    pub fn ui(&self, ui: &mut egui::Ui, now: f64) -> Option<String> {
        if self.timers.is_empty() {
            ui.label("Нет GUI-триггеров в паке");
            return None;
        }
        let (columns, card_width) = grid_layout(ui.available_width(), self.timers.len());
        let mut reset = None;
        egui::Grid::new("timers")
            .num_columns(columns)
            .min_col_width(card_width)
            // Конечная ширина включает перенос текста: без неё Grid растягивает колонку под всю подпись.
            .max_col_width(card_width)
            .spacing([GRID_SPACING, GRID_SPACING])
            .show(ui, |ui| {
                for (i, t) in self.timers.iter().enumerate() {
                    let color = match t.state(now) {
                        TimerState::Ready => egui::Color32::from_rgb(60, 170, 90),
                        TimerState::Soon => egui::Color32::from_rgb(220, 170, 40),
                        TimerState::Cooldown => egui::Color32::from_rgb(200, 60, 60),
                    };
                    egui::Frame::group(ui.style())
                        .stroke(egui::Stroke::new(2.0_f32, color))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                // TODO(M1): показывать PNG-эталон как иконку карточки.
                                ui.add(egui::Label::new(&t.label).wrap());
                                let txt = match t.state(now) {
                                    TimerState::Ready => "готово".to_string(),
                                    _ => format!("{:.0}", t.remaining(now).ceil()),
                                };
                                ui.label(egui::RichText::new(txt).size(32.0).color(color));
                                if let Some(by) = &t.by {
                                    ui.small(by.caption());
                                }
                                if ui.small_button("сбросить").clicked() {
                                    reset = Some(t.trigger.clone());
                                }
                            });
                        });
                    if i % columns == columns - 1 {
                        ui.end_row();
                    }
                }
                if !self.timers.len().is_multiple_of(columns) {
                    ui.end_row();
                }
            });
        reset
    }
}

/// Время события для ленты, ЧЧ:ММ:СС по UTC.
/// TODO(M0): показывать по местному времени ПК.
pub fn clock(unix_s: f64) -> String {
    let s = unix_s as u64 % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Source;

    fn board() -> TimerBoard {
        TimerBoard {
            timers: vec![Timer {
                trigger: "hc".into(),
                label: "HC".into(),
                duration_s: 40.0,
                ends_at: None,
                by: None,
            }],
        }
    }

    #[test]
    fn grid_keeps_readable_card_width_at_problem_size() {
        let (columns, card_width) = grid_layout(500.0, 8);
        assert_eq!(columns, 2);
        assert_eq!(card_width, 244.0);
    }

    #[test]
    fn grid_adapts_to_window_width_and_timer_count() {
        assert_eq!(grid_layout(400.0, 8), (1, 400.0));
        assert_eq!(grid_layout(500.0, 1), (1, 500.0));
        let (columns, card_width) = grid_layout(800.0, 8);
        assert_eq!(columns, 3);
        assert!((card_width - 258.6667).abs() < 0.01);
    }

    #[test]
    fn curtain_shortens_timer() {
        let mut b = board();
        let mut e = Event::new("hc", Source::Auto, 0.9, 1000.0, "pc");
        e.elapsed_frac = Some(0.25);
        b.start(&e, Detector::Me);
        assert_eq!(b.timers[0].remaining(1000.0), 30.0);
        assert_eq!(b.timers[0].state(1026.0), TimerState::Soon);
        assert_eq!(b.timers[0].state(1031.0), TimerState::Ready);
    }
}
