//! Склейка компонентов:
//!
//! ```text
//! поток захвата ──Observation──▶ задача конвейера ──Event──▶ шина ──▶ GUI
//! ручные кнопки/хоткеи ──Command──▶        │                  └─▶ (voice|gui) → net::client → сервер
//! net::client ◀── события других офицеров ─┘ (Origin::Remote → шина, локаут в конвейере)
//! ```

use crate::capture::FrameSource;
use crate::config::{Action, ClientConfig, Profile};
use crate::detect::{build_detectors, ZoneDetector};
use crate::event::{Bus, BusMsg, Event, Origin};
use crate::pipeline::{Observation, Pipeline};
use anyhow::Result;
use std::path::PathBuf;
use tokio::sync::mpsc;

/// Команды из GUI и хоткеев.
#[derive(Debug, Clone)]
pub enum Command {
    /// Аварийная кнопка или хоткей: событие с `source: manual`.
    Fire { trigger: String },
    ResetTimer { trigger: String },
}

/// Ручка, которую получает GUI.
#[derive(Clone)]
pub struct Handle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub bus: Bus,
    pub client_id: String,
}

/// Запускает конвейер и связь с сервером на tokio-рантайме. GUI остаётся на главном потоке.
pub fn start(rt: &tokio::runtime::Runtime, cfg: ClientConfig, profile: Profile, source: Option<Box<dyn FrameSource>>) -> Result<Handle> {
    let bus = crate::event::new_bus();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();
    let (net_tx, net_rx) = mpsc::channel::<Event>(64);
    let (obs_tx, mut obs_rx) = mpsc::unbounded_channel::<Observation>();

    // Связь с сервером.
    rt.spawn(crate::net::client::run(cfg.clone(), profile.pack.pack.version, net_rx, bus.clone()));

    // Поток захвата и детекции (без tokio: блокирующий захват, CPU-работа).
    if let Some(source) = source {
        let detectors = build_detectors(&profile)?;
        let captures = cfg.profile_dir.join("captures");
        let bus = bus.clone();
        std::thread::Builder::new().name("capture".into()).spawn(move || capture_loop(source, detectors, obs_tx, captures, bus))?;
    }

    // Задача конвейера: наблюдения + команды + удалённые события → события.
    let mut pipeline = Pipeline::new(&profile, &cfg.client_id);
    let mut remote_rx = bus.subscribe();
    let bus2 = bus.clone();
    rt.spawn(async move {
        loop {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => match cmd {
                    Command::Fire { trigger } => {
                        if let Some(e) = pipeline.manual(&trigger) { emit(&profile, &bus2, &net_tx, e).await; }
                    }
                    Command::ResetTimer { trigger } => {
                        pipeline.reset(&trigger);
                        let _ = bus2.send(BusMsg::ResetTimer { trigger });
                    }
                },
                Ok(msg) = remote_rx.recv() => {
                    if let BusMsg::Event { event, origin: Origin::Remote } = msg { pipeline.note_remote(&event); }
                }
                Some(obs) = obs_rx.recv() => {
                    if let Some(e) = pipeline.feed(&obs).event { emit(&profile, &bus2, &net_tx, e).await; }
                }
            }
        }
    });

    Ok(Handle { commands: cmd_tx, bus, client_id: cfg.client_id })
}

async fn emit(profile: &Profile, bus: &Bus, net: &mpsc::Sender<Event>, e: Event) {
    let _ = bus.send(BusMsg::Event { event: e.clone(), origin: Origin::Local });
    // Допущение: на сервер уходит любое событие (и для голоса, и чтобы таймер появился
    // у всех офицеров гильдии). Озвучивать или нет, сервер решает по паку гильдии.
    if profile.trigger(&e.trigger).is_some_and(|t| t.has(Action::Voice) || t.has(Action::Gui)) {
        let _ = net.try_send(e);
    }
}

fn capture_loop(
    mut source: Box<dyn FrameSource>,
    mut detectors: Vec<ZoneDetector>,
    out: mpsc::UnboundedSender<Observation>,
    captures_dir: PathBuf,
    bus: Bus,
) {
    let mut frames = 0u32;
    let mut window = std::time::Instant::now();
    loop {
        let frame = match source.next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => {
                let _ = bus.send(BusMsg::Capture { running: false, fps: 0.0 });
                break;
            }
            Err(e) => {
                tracing::error!("захват: {e:#}");
                std::thread::sleep(std::time::Duration::from_secs(1));
                continue;
            }
        };
        for d in &mut detectors {
            let (obs, _zone) = d.observe(&frame);
            // TODO(M3): сомнительные совпадения (0,7..порог) сохранять в captures_dir.
            let _ = &captures_dir;
            if out.send(obs).is_err() {
                return;
            }
        }
        frames += 1;
        if window.elapsed().as_secs_f32() >= 1.0 {
            let fps = frames as f32 / window.elapsed().as_secs_f32();
            let _ = bus.send(BusMsg::Capture { running: true, fps });
            frames = 0;
            window = std::time::Instant::now();
        }
    }
}
