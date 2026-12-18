//! Точка входа: `gvg-tracker.exe [--config client.toml] [--replay <папка кадров>]`.

use anyhow::{Context, Result};
use clap::Parser;
use gvg_tracker::config::{ClientConfig, Profile, WidgetConfig};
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
    /// Скриншот (PNG) или папка скриншотов: напечатать уверенность каждого триггера на каждом
    /// кадре, без дебаунса. Для проверки эталонов и порогов на 10–15 скриншотах.
    #[arg(long, value_name = "PNG_ИЛИ_ПАПКА")]
    score: Option<PathBuf>,
    /// Скриншот, где видны все отслеживаемые иконки и фразы: подобрать масштаб эталонов
    /// (0,5–1,5) для каждой зоны и записать его в layout.toml профиля.
    #[arg(long, value_name = "PNG")]
    fit_scale: Option<PathBuf>,
    /// Без окна: печатать события шины в консоль (свои, чужие, статус сервера).
    /// С --live выходит через 3 с после последнего кадра.
    #[arg(long)]
    headless: bool,
    #[arg(long, hide = true)]
    overlay_child: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    if args.overlay_child {
        return run_overlay_child();
    }

    if let Some(path) = &args.score {
        let profile = Profile::load(&args.profile.clone().context("для --score нужен --profile")?)?;
        return score_images(&profile, path);
    }
    if let Some(png) = &args.fit_scale {
        let mut profile = Profile::load(&args.profile.clone().context("для --fit-scale нужен --profile")?)?;
        return fit_scale(&mut profile, png);
    }

    if let (Some(frames), true) = (&args.replay, args.live) {
        let cfg = ClientConfig::load(&args.config).with_context(|| format!("настройки {}", args.config.display()))?;
        let profile = Profile::load(args.profile.as_ref().unwrap_or(&cfg.profile_dir))?;
        let src = gvg_tracker::capture::replay::DirSource::open(frames, args.fps)?;
        let source = Box::new(gvg_tracker::capture::replay::PacedSource::new(src, args.fps));
        let rt = tokio::runtime::Runtime::new()?;
        let handle = gvg_tracker::runtime::start(&rt, cfg, profile.clone(), Some(source))?;
        if args.headless {
            return rt.block_on(headless(handle, true));
        }
        let (widget, widget_path) = load_widget(&args.config)?;
        return run_ui(profile, handle, widget, widget_path);
    }

    if let Some(frames) = &args.replay {
        let dir = args
            .profile
            .clone()
            .context("для --replay нужен --profile")?;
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

    let cfg = ClientConfig::load(&args.config)
        .with_context(|| format!("настройки {}", args.config.display()))?;
    let profile = Profile::load(args.profile.as_ref().unwrap_or(&cfg.profile_dir))?;
    let rt = tokio::runtime::Runtime::new()?;
    let source = if args.no_capture {
        None
    } else {
        capture_source(&cfg)
    };
    let handle = gvg_tracker::runtime::start(&rt, cfg, profile.clone(), source)?;
    if args.headless {
        return rt.block_on(headless(handle, false));
    }
    let (widget, widget_path) = load_widget(&args.config)?;
    run_ui(profile, handle, widget, widget_path)
}

#[cfg(feature = "gui")]
fn run_overlay_child() -> Result<()> {
    gvg_tracker::gui::overlay::child::run_child()
}

#[cfg(not(feature = "gui"))]
fn run_overlay_child() -> Result<()> {
    anyhow::bail!("overlay-процесс требует сборку с GUI")
}

fn load_widget(config: &std::path::Path) -> Result<(WidgetConfig, PathBuf)> {
    let path = config.with_file_name("widget.toml");
    let widget = WidgetConfig::load(&path)
        .with_context(|| format!("настройки главного окна {}", path.display()))?;
    Ok((widget, path))
}

fn png_files(path: &std::path::Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(path)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .collect();
    v.sort();
    Ok(v)
}

/// `--score`: уверенность всех детекторов на каждом скриншоте.
fn score_images(profile: &Profile, path: &std::path::Path) -> Result<()> {
    let mut detectors = gvg_tracker::detect::build_detectors(profile)?;
    for file in png_files(path)? {
        let frame = gvg_tracker::capture::Frame { image: image::open(&file)?.into_rgba8(), captured_at: 0.0 };
        println!("{}", file.display());
        for d in &mut detectors {
            let (obs, _) = d.observe(&frame);
            let thr = profile.trigger(&obs.trigger).map_or(0.0, |t| t.threshold);
            let mark = if obs.confidence >= thr { "ДА " } else { "   " };
            let curtain = obs.elapsed_frac.map_or(String::new(), |e| format!("  шторка {:.0} %", e * 100.0));
            println!("  {mark}{:<22} {:.3} (порог {:.2}){curtain}", obs.trigger, obs.confidence, thr);
        }
    }
    Ok(())
}

const FIT_MIN_SCORE: f32 = 0.85;

/// `--fit-scale`: подбор масштаба эталонов по одному скриншоту и запись в layout.toml.
fn fit_scale(profile: &mut Profile, png: &std::path::Path) -> Result<()> {
    use gvg_tracker::config::TriggerKind;
    use gvg_tracker::detect::{load_gray, ncc};
    let frame = gvg_tracker::capture::Frame { image: image::open(png)?.into_rgba8(), captured_at: 0.0 };
    let mut found = Vec::new();
    for t in profile.triggers().filter(|t| t.is_detectable() && matches!(t.def.kind, TriggerKind::Alert | TriggerKind::Buff)) {
        let zone = frame.crop_gray(&t.zone.expect("is_detectable").roi);
        let tpl = load_gray(&profile.resolve_path(t.def.template.as_ref().expect("is_detectable")))?;
        let (scale, score) = ncc::best_scale(&zone, &tpl);
        // Плохое совпадение = иконки нет на кадре или она под шторкой: масштаб не трогаем.
        if score < FIT_MIN_SCORE {
            println!("  {:<22} не найден (лучшее {score:.3} при {scale:.2}), масштаб не меняю", t.def.id);
            continue;
        }
        println!("  {:<22} масштаб {scale:.2}, совпадение {score:.3}", t.def.id);
        found.push((t.def.id.clone(), scale));
    }
    for z in &mut profile.layout.zones {
        if let Some((_, s)) = found.iter().find(|(id, _)| *id == z.trigger) {
            z.scale = *s;
        }
    }
    profile.save_layout()?;
    println!("записано в {}", profile.root.join("layout.toml").display());
    Ok(())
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
fn run_ui(
    mut profile: Profile,
    handle: gvg_tracker::runtime::Handle,
    widget: WidgetConfig,
    widget_path: PathBuf,
) -> Result<()> {
    if gvg_tracker::gui::migrate_legacy_widget(&mut profile, &widget_path)? {
        tracing::info!("настройки overlay перенесены в layout.toml");
    }
    let overlay_hotkey = profile.layout.overlay.edit_hotkey.clone();
    let hotkeys = match gvg_tracker::hotkeys::Hotkeys::register_with_overlay(
        &profile,
        &overlay_hotkey,
    ) {
        Ok(h) => Some(h),
        Err(e) => {
            tracing::warn!("хоткеи не зарегистрированы: {e:#}");
            None
        }
    };
    gvg_tracker::gui::run(profile, handle, hotkeys, widget)
}

#[cfg(not(feature = "gui"))]
fn run_ui(
    _profile: Profile,
    _handle: gvg_tracker::runtime::Handle,
    _widget: WidgetConfig,
    _widget_path: PathBuf,
) -> Result<()> {
    anyhow::bail!("собрано без GUI (--no-default-features)")
}
