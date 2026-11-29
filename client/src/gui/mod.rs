//! Окно egui на втором мониторе. Оверлей поверх игры не делаем.
//!
//! Вкладка «Трекер»: строка статуса, сетка таймеров, лента событий, аварийные кнопки.
//! Вкладка «Калибровка»: см. [`calibration`].

pub mod calibration;
pub mod timers;

use crate::config::{Action, Profile};
use crate::event::{BusMsg, Event, Origin, Source, Status};
use crate::hotkeys::Hotkeys;
use crate::runtime::{Command, Handle};
use eframe::egui;
use std::collections::VecDeque;
use timers::{Detector as Who, TimerBoard};
use tokio::sync::broadcast;

pub const FEED_LEN: usize = 20;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Tracker,
    Calibration,
}

pub struct TrackerApp {
    profile: Profile,
    handle: Handle,
    rx: broadcast::Receiver<BusMsg>,
    hotkeys: Option<Hotkeys>,
    status: Status,
    timers: TimerBoard,
    feed: VecDeque<(Event, Who)>,
    tab: Tab,
    calibration: calibration::CalibrationState,
}

impl TrackerApp {
    pub fn new(profile: Profile, handle: Handle, hotkeys: Option<Hotkeys>) -> Self {
        let rx = handle.bus.subscribe();
        let timers = TimerBoard::from_profile(&profile);
        Self {
            calibration: calibration::CalibrationState::new(&profile),
            profile,
            handle,
            rx,
            hotkeys,
            status: Status::default(),
            timers,
            feed: VecDeque::with_capacity(FEED_LEN),
            tab: Tab::Tracker,
        }
    }

    fn pump(&mut self) {
        if let Some(hk) = &self.hotkeys {
            for trigger in hk.poll() {
                let _ = self.handle.commands.send(Command::Fire { trigger });
            }
        }
        loop {
            match self.rx.try_recv() {
                Ok(BusMsg::Event { event, origin }) => {
                    let who = match (origin, event.source) {
                        (Origin::Remote, _) => Who::OtherOfficer(event.client_id.clone()),
                        (Origin::Local, Source::Manual) => Who::Button,
                        (Origin::Local, _) => Who::Me,
                    };
                    self.timers.start(&event, who.clone());
                    if self.feed.len() == FEED_LEN {
                        self.feed.pop_back();
                    }
                    self.feed.push_front((event, who));
                }
                Ok(BusMsg::ResetTimer { trigger }) => self.timers.reset(&trigger),
                Ok(BusMsg::Capture { running, fps }) => {
                    self.status.capture_running = running;
                    self.status.detection_fps = fps;
                }
                Ok(BusMsg::Server { connected, session_active }) => {
                    self.status.server_connected = connected;
                    self.status.jungle_session_active = session_active;
                }
                Ok(BusMsg::PackUpdated { version }) => {
                    tracing::info!("на сервере новая версия пака: {version}");
                    // TODO(M3): скачать пак и перезапустить детекторы.
                }
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        let dot = |ok: bool| if ok { "🟢" } else { "🔴" };
        ui.horizontal(|ui| {
            ui.label(format!("{} захват · {:.1} FPS", dot(self.status.capture_running), self.status.detection_fps));
            ui.separator();
            ui.label(format!("{} сервер", dot(self.status.server_connected)));
            ui.separator();
            ui.label(format!("{} джангл-сессия", dot(self.status.jungle_session_active)));
        });
    }

    fn feed_ui(&self, ui: &mut egui::Ui) {
        ui.heading("Лента событий");
        for (e, who) in &self.feed {
            ui.label(format!(
                "{}  {}  {:.2}  {}",
                timers::clock(e.observed_at),
                self.profile.trigger(&e.trigger).map(|t| t.label()).unwrap_or(&e.trigger),
                e.confidence,
                who.caption()
            ));
        }
    }

    fn emergency_ui(&self, ui: &mut egui::Ui) {
        ui.heading("Аварийные кнопки");
        ui.horizontal_wrapped(|ui| {
            for t in self.profile.pack.triggers.iter().filter(|t| t.has(Action::Voice)) {
                if ui.button(format!("📢 {}", t.label())).clicked() {
                    let _ = self.handle.commands.send(Command::Fire { trigger: t.id.clone() });
                }
            }
        });
    }
}

impl eframe::App for TrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump();
        egui::TopBottomPanel::top("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Tracker, "Трекер");
                ui.selectable_value(&mut self.tab, Tab::Calibration, "Калибровка");
            });
            self.status_line(ui);
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Tracker => {
                if let Some(trigger) = self.timers.ui(ui, crate::now_s()) {
                    let _ = self.handle.commands.send(Command::ResetTimer { trigger });
                }
                ui.separator();
                self.emergency_ui(ui);
                ui.separator();
                self.feed_ui(ui);
            }
            Tab::Calibration => self.calibration.ui(ui, &mut self.profile),
        });
        // Таймеры тикают: перерисовка 10 раз в секунду достаточно.
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

pub fn run(profile: Profile, handle: Handle, hotkeys: Option<Hotkeys>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("GvG Cooldown Tracker").with_inner_size([520.0, 720.0]),
        // TODO(M0): запоминать позицию окна, чтобы оно открывалось на втором мониторе.
        ..Default::default()
    };
    eframe::run_native("GvG Cooldown Tracker", options, Box::new(|_cc| Ok(Box::new(TrackerApp::new(profile, handle, hotkeys)))))
}
