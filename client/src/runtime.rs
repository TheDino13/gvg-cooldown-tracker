//! Склейка компонентов:
//!
//! ```text
//! поток захвата ──Observation──▶ задача конвейера ──Event──▶ шина ──▶ GUI
//! ручные кнопки/хоткеи ──Command──▶        │                  └─▶ (voice|gui) → net::client → сервер
//! net::client ◀── события других офицеров ─┘ (Origin::Remote → шина, локаут в конвейере)
//! ```

use crate::capture::{Frame, FrameSource};
use crate::config::{Action, ClientConfig, Profile};
use crate::detect::presence::{HudPresence, PresenceEvaluator};
use crate::detect::{build_detectors, ZoneDetector};
use crate::event::{Bus, BusMsg, Event, Origin};
use crate::pipeline::{Observation, Pipeline, DOUBTFUL_FROM};
use anyhow::Result;
use image::RgbaImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;

/// Сколько сомнительных кадров максимум хранится в `captures/` (защита диска от переполнения).
const MAX_CAPTURE_FILES: usize = 100;
/// Не сохранять сомнительный кадр одного и того же триггера чаще раза в 5 секунд.
const DOUBTFUL_COOLDOWN_S: f64 = 5.0;
/// Сколько чёрных кадров подряд считать признаком эксклюзивного fullscreen.
const BLACK_FRAME_STREAK_LIMIT: u32 = 8;

/// Команды из GUI и хоткеев.
#[derive(Debug, Clone)]
pub enum Command {
    /// Аварийная кнопка или хоткей: событие с `source: manual`.
    Fire { trigger: String },
    ResetTimer { trigger: String },
    /// Пересобрать детекторы и шлюзы конвейера после калибровки или обновления пака.
    ReloadProfile(Box<Profile>),
}

pub type SharedPresence = Arc<Mutex<Option<HudPresence>>>;
pub type SharedScores = Arc<Mutex<HashMap<String, f32>>>;
pub type SharedFrame = Arc<Mutex<Option<Arc<Frame>>>>;
pub type SharedDetectors = Arc<Mutex<Option<Vec<ZoneDetector>>>>;

/// Ручка, которую получает GUI.
#[derive(Clone)]
pub struct Handle {
    pub commands: mpsc::UnboundedSender<Command>,
    pub bus: Bus,
    pub client_id: String,
    /// Последний измеренный HUD presence; `None` — ещё не было пригодного кадра.
    pub presence: SharedPresence,
    /// Последние живые оценки совпадения детекторов (`trigger_id -> confidence`) для калибровки.
    pub live_scores: SharedScores,
    /// Последний захваченный кадр для мгновенного стоп-кадра в калибровке.
    pub latest_frame: SharedFrame,
    /// Количество сохранённых сомнительных кадров в `captures/`.
    pub captures_count: Arc<AtomicUsize>,
    /// Конфигурация клиента (для синхронизации пака и настроек в GUI).
    pub config: ClientConfig,
}

/// Запускает конвейер и связь с сервером на tokio-рантайме. GUI остаётся на главном потоке.
pub fn start(
    rt: &tokio::runtime::Runtime,
    cfg: ClientConfig,
    profile: Profile,
    source: Option<Box<dyn FrameSource>>,
) -> Result<Handle> {
    start_inner(rt, cfg, profile, source, true)
}

/// Локальный режим без сетевого клиента: используется изолированным `--preview`.
pub fn start_without_network(
    rt: &tokio::runtime::Runtime,
    cfg: ClientConfig,
    profile: Profile,
    source: Option<Box<dyn FrameSource>>,
) -> Result<Handle> {
    start_inner(rt, cfg, profile, source, false)
}

fn start_inner(
    rt: &tokio::runtime::Runtime,
    cfg: ClientConfig,
    mut profile: Profile,
    source: Option<Box<dyn FrameSource>>,
    network_enabled: bool,
) -> Result<Handle> {
    let bus = crate::event::new_bus();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();
    let (net_tx, net_rx) = mpsc::channel::<Event>(64);
    let (obs_tx, mut obs_rx) = mpsc::unbounded_channel::<Observation>();
    let presence = Arc::new(Mutex::new(None));
    let live_scores: SharedScores = Arc::new(Mutex::new(HashMap::new()));
    let latest_frame: SharedFrame = Arc::new(Mutex::new(None));
    let pending_detectors: SharedDetectors = Arc::new(Mutex::new(None));
    let captures_dir = profile.root.join("captures");
    let initial_captures = count_pngs(&captures_dir);
    let captures_count = Arc::new(AtomicUsize::new(initial_captures));

    // Связь с сервером.
    if network_enabled {
        rt.spawn(crate::net::client::run(
            cfg.clone(),
            profile.pack.pack.version,
            net_rx,
            bus.clone(),
        ));
    }

    // Поток захвата и детекции (без tokio: блокирующий захват, CPU-работа).
    if let Some(source) = source {
        let detectors = build_detectors(&profile)?;
        let thresholds: HashMap<String, f32> = profile
            .pack
            .triggers
            .iter()
            .map(|t| (t.id.clone(), t.threshold))
            .collect();
        let presence_evaluator = PresenceEvaluator::new()?;
        let bus = bus.clone();
        let capture_presence = Arc::clone(&presence);
        let capture_scores = Arc::clone(&live_scores);
        let capture_frame = Arc::clone(&latest_frame);
        let capture_reload = Arc::clone(&pending_detectors);
        let capture_counter = Arc::clone(&captures_count);
        let capture_dir = captures_dir.clone();
        std::thread::Builder::new().name("capture".into()).spawn(move || {
            capture_loop(
                source,
                detectors,
                thresholds,
                presence_evaluator,
                obs_tx,
                capture_dir,
                bus,
                capture_presence,
                capture_scores,
                capture_frame,
                capture_reload,
                capture_counter,
            )
        })?;
    }

    // Задача конвейера: наблюдения + команды + удалённые события → события.
    let mut pipeline = Pipeline::new(&profile, &cfg.client_id);
    let mut remote_rx = bus.subscribe();
    let bus2 = bus.clone();
    let reload_slot = Arc::clone(&pending_detectors);
    let client_id_for_task = cfg.client_id.clone();
    rt.spawn(async move {
        loop {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => match cmd {
                    Command::Fire { trigger } => {
                        if let Some(e) = pipeline.manual(&trigger) {
                            emit(&profile, &bus2, &net_tx, e).await;
                        }
                    }
                    Command::ResetTimer { trigger } => {
                        pipeline.reset(&trigger);
                        let _ = bus2.send(BusMsg::ResetTimer { trigger });
                    }
                    Command::ReloadProfile(new_profile) => {
                        match build_detectors(&new_profile) {
                            Ok(new_detectors) => {
                                if let Ok(mut slot) = reload_slot.lock() {
                                    *slot = Some(new_detectors);
                                }
                                profile = *new_profile;
                                pipeline = Pipeline::new(&profile, &client_id_for_task);
                                tracing::info!("детекторы и конвейер перезагружены (пак v{})", profile.pack.pack.version);
                            }
                            Err(e) => {
                                tracing::warn!("не удалось пересобрать детекторы: {e:#}");
                            }
                        }
                    }
                },
                Ok(msg) = remote_rx.recv() => {
                    if let BusMsg::Event { event, origin: Origin::Remote } = msg {
                        pipeline.note_remote(&event);
                    }
                }
                Some(obs) = obs_rx.recv() => {
                    if let Some(e) = pipeline.feed(&obs).event {
                        emit(&profile, &bus2, &net_tx, e).await;
                    }
                }
            }
        }
    });

    Ok(Handle {
        commands: cmd_tx,
        bus,
        client_id: cfg.client_id.clone(),
        presence,
        live_scores,
        latest_frame,
        captures_count,
        config: cfg,
    })
}

async fn emit(profile: &Profile, bus: &Bus, net: &mpsc::Sender<Event>, e: Event) {
    let _ = bus.send(BusMsg::Event {
        event: e.clone(),
        origin: Origin::Local,
    });
    // Допущение: на сервер уходит любое событие (и для голоса, и чтобы таймер появился
    // у всех офицеров гильдии). Озвучивать или нет, сервер решает по паку гильдии.
    if profile
        .trigger(&e.trigger)
        .is_some_and(|t| t.has(Action::Voice) || t.has(Action::Gui))
    {
        let _ = net.try_send(e);
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_loop(
    mut source: Box<dyn FrameSource>,
    mut detectors: Vec<ZoneDetector>,
    thresholds: HashMap<String, f32>,
    presence_evaluator: PresenceEvaluator,
    out: mpsc::UnboundedSender<Observation>,
    captures_dir: PathBuf,
    bus: Bus,
    presence: SharedPresence,
    live_scores: SharedScores,
    latest_frame: SharedFrame,
    pending_detectors: SharedDetectors,
    captures_count: Arc<AtomicUsize>,
) {
    let mut frames = 0u32;
    let mut window = Instant::now();
    let mut black_streak = 0u32;
    let mut last_doubtful_saved: HashMap<String, f64> = HashMap::new();
    loop {
        if let Ok(mut slot) = pending_detectors.lock() {
            if let Some(updated) = slot.take() {
                detectors = updated;
            }
        }

        let frame = match source.next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => {
                let _ = bus.send(BusMsg::Capture {
                    running: false,
                    fps: 0.0,
                    black_frame: false,
                });
                break;
            }
            Err(e) => {
                tracing::error!("захват: {e:#}");
                std::thread::sleep(std::time::Duration::from_secs(1));
                continue;
            }
        };

        if frame_is_black(&frame.image) {
            black_streak = black_streak.saturating_add(1);
        } else {
            black_streak = 0;
        }

        let shared_frame = Arc::new(frame);
        if let Ok(mut slot) = latest_frame.lock() {
            *slot = Some(Arc::clone(&shared_frame));
        }

        if let Some(observed) = presence_evaluator.evaluate(&shared_frame) {
            if let Ok(mut slot) = presence.lock() {
                *slot = Some(observed);
            }
        }

        for d in &mut detectors {
            let (obs, zone) = d.observe(&shared_frame);
            if let Ok(mut scores) = live_scores.lock() {
                scores.insert(obs.trigger.clone(), obs.confidence);
            }
            // M3: сохраняем сомнительные совпадения (0.70..threshold) в captures/ с rate-limit.
            if !captures_dir.as_os_str().is_empty() {
                let threshold = thresholds.get(&obs.trigger).copied().unwrap_or(0.85);
                if obs.confidence >= DOUBTFUL_FROM && obs.confidence < threshold {
                    let last = last_doubtful_saved.get(&obs.trigger).copied().unwrap_or(0.0);
                    if obs.at - last >= DOUBTFUL_COOLDOWN_S
                        && save_doubtful_capture(&captures_dir, &obs.trigger, obs.confidence, &zone)
                            .is_ok()
                    {
                        last_doubtful_saved.insert(obs.trigger.clone(), obs.at);
                        captures_count.store(count_pngs(&captures_dir), Ordering::Relaxed);
                    }
                }
            }
            if out.send(obs).is_err() {
                return;
            }
        }
        frames += 1;
        if window.elapsed().as_secs_f32() >= 1.0 {
            let fps = frames as f32 / window.elapsed().as_secs_f32();
            let _ = bus.send(BusMsg::Capture {
                running: true,
                fps,
                black_frame: black_streak >= BLACK_FRAME_STREAK_LIMIT,
            });
            frames = 0;
            window = Instant::now();
        }
    }
}

fn frame_is_black(img: &RgbaImage) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return true;
    }
    let step_x = (w / 16).max(1) as usize;
    let step_y = (h / 16).max(1) as usize;
    for y in (0..h as usize).step_by(step_y) {
        for x in (0..w as usize).step_by(step_x) {
            let p = img.get_pixel(x as u32, y as u32);
            if p[0] > 2 || p[1] > 2 || p[2] > 2 {
                return false;
            }
        }
    }
    true
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .take(48)
        .collect()
}

fn count_pngs(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .ok()
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
                .count()
        })
        .unwrap_or(0)
}

fn save_doubtful_capture(dir: &Path, trigger: &str, confidence: f32, zone: &RgbaImage) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut existing: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .collect();
    if existing.len() >= MAX_CAPTURE_FILES {
        existing.sort();
        for old in existing.iter().take(existing.len() + 1 - MAX_CAPTURE_FILES) {
            let _ = std::fs::remove_file(old);
        }
    }
    let ts_ms = (crate::now_s() * 1000.0) as u64;
    let safe_id = sanitize_filename(trigger);
    let score_pct = (confidence * 100.0).round() as u32;
    let file = dir.join(format!("{ts_ms}_{safe_id}_{score_pct}.png"));
    zone.save(file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Frame;
    use std::path::Path;

    struct OneFrame(Option<Frame>);

    impl FrameSource for OneFrame {
        fn next_frame(&mut self) -> Result<Option<Frame>> {
            Ok(self.0.take())
        }
    }

    fn data_file(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../data")
            .join(name)
    }

    fn frame(name: &str) -> Frame {
        Frame {
            image: image::open(data_file(name)).unwrap().into_rgba8(),
            captured_at: 0.0,
        }
    }

    fn run_one(frame: Frame, initial: Option<HudPresence>) -> Option<HudPresence> {
        let presence = Arc::new(Mutex::new(initial));
        let (out, _rx) = mpsc::unbounded_channel();
        capture_loop(
            Box::new(OneFrame(Some(frame))),
            Vec::new(),
            HashMap::new(),
            PresenceEvaluator::new().unwrap(),
            out,
            PathBuf::new(),
            crate::event::new_bus(),
            presence.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(None)),
            Arc::new(AtomicUsize::new(0)),
        );
        let observed = *presence.lock().unwrap();
        observed
    }

    #[test]
    fn capture_loop_publishes_hud_presence() {
        if ["Screenshot_2026-12-16_220425.png", "Screenshot_2026-12-16_235815.png"]
            .iter()
            .any(|name| !data_file(name).exists())
        {
            eprintln!("skip: reference PNG data/ is not included in git");
            return;
        }
        assert_eq!(
            run_one(frame("Screenshot_2026-12-16_220425.png"), None),
            Some(HudPresence {
                goose: false,
                bulwark: true,
            })
        );
        assert_eq!(
            run_one(frame("Screenshot_2026-12-16_235815.png"), None),
            Some(HudPresence {
                goose: true,
                bulwark: true,
            })
        );
    }

    #[test]
    fn ambiguous_frame_does_not_erase_last_presence() {
        let previous = Some(HudPresence {
            goose: true,
            bulwark: false,
        });
        let flat = Frame {
            image: image::RgbaImage::from_pixel(1919, 1079, image::Rgba([80, 80, 80, 255])),
            captured_at: 0.0,
        };
        assert_eq!(run_one(flat, previous), previous);
    }
}
