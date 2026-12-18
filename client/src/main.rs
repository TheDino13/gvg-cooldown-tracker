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
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args = Args::parse();

    if let Some(frames) = &args.replay {
        let dir = args
            .profile
            .clone()
            .context("для --replay нужен --profile")?;
        let profile = Profile::load(&dir)?;
        let r = gvg_tracker::replay::run(&profile, frames, args.fps)?;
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
    let widget_path = args.config.with_file_name("widget.toml");
    let widget = WidgetConfig::load(&widget_path)
        .with_context(|| format!("настройки виджета {}", widget_path.display()))?;
    let rt = tokio::runtime::Runtime::new()?;
    let source = if args.no_capture {
        None
    } else {
        capture_source(&cfg)
    };
    let handle = gvg_tracker::runtime::start(&rt, cfg, profile.clone(), source)?;
    run_ui(profile, handle, widget, widget_path)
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
    profile: Profile,
    handle: gvg_tracker::runtime::Handle,
    widget: WidgetConfig,
    widget_path: PathBuf,
) -> Result<()> {
    let hotkeys =
        match gvg_tracker::hotkeys::Hotkeys::register_with_widget(&profile, &widget.edit_hotkey) {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::warn!("хоткеи не зарегистрированы: {e:#}");
                None
            }
        };
    gvg_tracker::gui::run(profile, handle, hotkeys, widget, widget_path)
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
