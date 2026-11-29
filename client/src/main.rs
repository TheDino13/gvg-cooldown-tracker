//! Точка входа: `gvg-tracker.exe [--config client.toml] [--replay <папка кадров>]`.

use anyhow::{Context, Result};
use clap::Parser;
use gvg_tracker::config::{ClientConfig, Profile};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(version, about = "GvG Cooldown Tracker")]
struct Args {
    /// Файл настроек клиента (адрес сервера, токен, папка профиля).
    #[arg(long, default_value = "client.toml")]
    config: PathBuf,
    /// Папка профиля (pack.toml + layout.toml); по умолчанию из client.toml.
    #[arg(long)]
    profile: Option<PathBuf>,
    /// Прогнать кадры записи GvG через конвейер и вывести пропуски/ложные. Без сети и GUI.
    #[arg(long, value_name = "ПАПКА_КАДРОВ")]
    replay: Option<PathBuf>,
    /// Частота кадров записи для --replay (ffmpeg -vf fps=5).
    #[arg(long, default_value_t = 5.0)]
    fps: f64,
    /// Не запускать захват экрана: только ручные кнопки и хоткеи (этап M0).
    #[arg(long)]
    no_capture: bool,
    /// С --replay: проигрывать кадры в реальном времени через весь рантайм и сервер из client.toml,
    /// как будто это живой захват. Проверка связки с ботом без игры.
    #[arg(long, requires = "replay")]
    live: bool,
    /// Без окна: печатать события шины в консоль (свои, чужие, статус сервера).
    /// С --live выходит через 3 с после последнего кадра.
    #[arg(long)]
    headless: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let args = Args::parse();

    if let (Some(frames), true) = (&args.replay, args.live) {
        let cfg = ClientConfig::load(&args.config).with_context(|| format!("настройки {}", args.config.display()))?;
        let profile = Profile::load(args.profile.as_ref().unwrap_or(&cfg.profile_dir))?;
        let src = gvg_tracker::capture::replay::DirSource::open(frames, args.fps)?;
        let source = Box::new(gvg_tracker::capture::replay::PacedSource::new(src, args.fps));
        let rt = tokio::runtime::Runtime::new()?;
        let handle = gvg_tracker::runtime::start(&rt, cfg, profile.clone(), Some(source))?;
        return if args.headless { rt.block_on(headless(handle, true)) } else { run_ui(profile, handle) };
    }

    if let Some(frames) = &args.replay {
        let dir = args.profile.clone().context("для --replay нужен --profile")?;
        let profile = Profile::load(&dir)?;
        let r = gvg_tracker::replay::run(&profile, frames, args.fps)?;
        if let Some(expected) = gvg_tracker::replay::load_expected(frames)? {
            println!("запас по порогу (пик у событий / максимум вдали от них):");
            for m in gvg_tracker::replay::margins(&profile, &r, &expected) {
                let f = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.3}"));
                println!("  {:<22} порог {:.2}  у событий ≥ {}  вдали ≤ {}", m.trigger, m.threshold, f(m.weakest_hit), f(m.strongest_miss));
            }
        }
        println!("кадров: {}, событий: {}", r.frames, r.fired.len());
        for (t, at) in &r.fired {
            println!("  {at:8.1} с  {t}");
        }
        println!("пропущено: {}", r.missed.len());
        for m in &r.missed {
            println!("  {:8.1} с  {}", m.at_s, m.trigger);
        }
        println!("ложных: {}", r.false_positives.len());
        for (t, at) in &r.false_positives {
            println!("  {at:8.1} с  {t}");
        }
        std::process::exit(if r.is_clean() { 0 } else { 1 });
    }

    let cfg = ClientConfig::load(&args.config).with_context(|| format!("настройки {}", args.config.display()))?;
    let profile = Profile::load(args.profile.as_ref().unwrap_or(&cfg.profile_dir))?;
    let rt = tokio::runtime::Runtime::new()?;
    let source = if args.no_capture { None } else { capture_source(&cfg) };
    let handle = gvg_tracker::runtime::start(&rt, cfg, profile.clone(), source)?;
    if args.headless {
        return rt.block_on(headless(handle, false));
    }
    run_ui(profile, handle)
}

/// Печать шины в консоль одной строкой JSON на сообщение (удобно разбирать скриптом).
async fn headless(handle: gvg_tracker::runtime::Handle, exit_after_capture: bool) -> Result<()> {
    use gvg_tracker::event::{BusMsg, Origin};
    let mut rx = handle.bus.subscribe();
    let mut deadline: Option<tokio::time::Instant> = None;
    loop {
        let msg = match deadline {
            Some(d) => match tokio::time::timeout_at(d, rx.recv()).await {
                Ok(m) => m,
                Err(_) => return Ok(()),
            },
            None => rx.recv().await,
        };
        let line = match msg {
            Ok(BusMsg::Event { event, origin }) => serde_json::json!({
                "kind": if origin == Origin::Local { "local" } else { "remote" },
                "trigger": event.trigger, "source": event.source, "client_id": event.client_id,
                "confidence": event.confidence, "observed_at": event.observed_at, "elapsed_frac": event.elapsed_frac,
            }),
            Ok(BusMsg::Server { connected, session_active }) => {
                serde_json::json!({"kind": "server", "connected": connected, "session_active": session_active})
            }
            Ok(BusMsg::Capture { running, fps }) => {
                if !running && exit_after_capture {
                    deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(3));
                }
                serde_json::json!({"kind": "capture", "running": running, "fps": fps})
            }
            Ok(BusMsg::PackUpdated { version }) => serde_json::json!({"kind": "pack_updated", "version": version}),
            Ok(BusMsg::ResetTimer { trigger }) => serde_json::json!({"kind": "reset", "trigger": trigger}),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => serde_json::json!({"kind": "lagged", "n": n}),
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
        };
        println!("{line}");
    }
}

#[cfg(windows)]
fn capture_source(cfg: &ClientConfig) -> Option<Box<dyn gvg_tracker::capture::FrameSource>> {
    let interval = std::time::Duration::from_millis(cfg.frame_interval_ms);
    match gvg_tracker::capture::wgc::WgcSource::start(interval) {
        Ok(s) => Some(Box::new(s)),
        Err(e) => {
            tracing::warn!("захват экрана недоступен, работают только ручные кнопки: {e:#}");
            None
        }
    }
}

#[cfg(not(windows))]
fn capture_source(_cfg: &ClientConfig) -> Option<Box<dyn gvg_tracker::capture::FrameSource>> {
    tracing::warn!("захват экрана есть только под Windows; работают ручные кнопки");
    None
}

#[cfg(feature = "gui")]
fn run_ui(profile: Profile, handle: gvg_tracker::runtime::Handle) -> Result<()> {
    let hotkeys = match gvg_tracker::hotkeys::Hotkeys::register(&profile) {
        Ok(h) => Some(h),
        Err(e) => {
            tracing::warn!("хоткеи не зарегистрированы: {e:#}");
            None
        }
    };
    gvg_tracker::gui::run(profile, handle, hotkeys).map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(not(feature = "gui"))]
fn run_ui(_profile: Profile, _handle: gvg_tracker::runtime::Handle) -> Result<()> {
    anyhow::bail!("собрано без GUI (--no-default-features)")
}
