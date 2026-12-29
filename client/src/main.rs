//! Entry point: `gvg-tracker.exe [--config client.toml] [--replay <frames_dir>]`.
#![cfg_attr(
    all(not(debug_assertions), feature = "gui", target_os = "windows"),
    windows_subsystem = "windows"
)]

use anyhow::{Context, Result};
use clap::Parser;
use gvg_tracker::config::{ClientConfig, Profile, WidgetConfig};
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(version, about = "GvG Cooldown Tracker")]
struct Args {
    /// Client settings file (server URL, token, profile directory).
    #[arg(long, default_value = "client.toml")]
    config: PathBuf,
    /// Profile directory (pack.toml + layout.toml); defaults to client.toml value.
    #[arg(long)]
    profile: Option<PathBuf>,
    /// Replay recorded GvG frames through the detection pipeline without GUI or network.
    #[arg(long, value_name = "FRAMES_DIR")]
    replay: Option<PathBuf>,
    /// Frame rate for --replay (e.g. ffmpeg -vf fps=5).
    #[arg(long, default_value_t = 5.0)]
    fps: f64,
    /// Disable screen capture: manual buttons and global hotkeys only.
    #[arg(long)]
    no_capture: bool,
    /// Isolated overlay preview: demo chips and toasts without capture or network.
    #[arg(long, conflicts_with_all = ["headless", "score", "fit_scale", "replay"])]
    preview: bool,
    /// With --replay: play frames in real time through the full runtime and server.
    #[arg(long, requires = "replay")]
    live: bool,
    /// Screenshot (PNG) or directory: print confidence for every trigger on each frame.
    #[arg(long, value_name = "PNG_OR_DIR")]
    score: Option<PathBuf>,
    /// Fit template scale (0.5–1.5) from a reference screenshot and save to layout.toml.
    #[arg(long, value_name = "PNG")]
    fit_scale: Option<PathBuf>,
    /// Headless console mode: print event bus messages as JSON lines.
    #[arg(long)]
    headless: bool,
    /// Check GitHub Releases for a newer version and print the result.
    #[arg(long)]
    check_update: bool,
    #[arg(long, hide = true)]
    overlay_child: bool,
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Resolves a relative config or profile path against CWD first, then the executable directory.
fn resolve_portable_path(path: &Path) -> PathBuf {
    if path.is_absolute() || path.exists() {
        return path.to_path_buf();
    }
    if let Some(dir) = exe_dir() {
        let beside_exe = dir.join(path);
        if beside_exe.exists() {
            return beside_exe;
        }
    }
    path.to_path_buf()
}

/// Loads `client.toml`, auto-creating a ready-to-use local default next to the exe on first run.
fn load_or_init_config(arg_path: &Path) -> Result<(ClientConfig, PathBuf)> {
    let resolved = resolve_portable_path(arg_path);
    if resolved.exists() {
        let cfg = ClientConfig::load(&resolved)
            .with_context(|| format!("failed to load config {}", resolved.display()))?;
        return Ok((cfg, resolved));
    }

    // First-run portable startup: create default client.toml beside the executable (or target path).
    let target_path = if arg_path.is_absolute() {
        arg_path.to_path_buf()
    } else if let Some(dir) = exe_dir() {
        dir.join(arg_path)
    } else {
        arg_path.to_path_buf()
    };
    let profile_dir = find_default_profile_dir(&target_path);
    let cfg = ClientConfig::default_portable(profile_dir);
    if let Err(err) = cfg.save(&target_path) {
        tracing::warn!(
            "could not write default config {}: {err:#}",
            target_path.display()
        );
    } else {
        tracing::info!("created default config at {}", target_path.display());
    }
    Ok((cfg, target_path))
}

fn find_default_profile_dir(config_path: &Path) -> PathBuf {
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    for candidate in ["profiles/default", "profiles/example"] {
        if base.join(candidate).is_dir() {
            return PathBuf::from(candidate);
        }
    }
    PathBuf::from("profiles/default")
}

fn resolve_profile_dir(config_path: &Path, profile_dir: &Path) -> PathBuf {
    if profile_dir.is_absolute() || profile_dir.exists() {
        return profile_dir.to_path_buf();
    }
    if let Some(base) = config_path.parent() {
        let rel = base.join(profile_dir);
        if rel.exists() {
            return rel;
        }
        // Standalone single-exe mode: extract the embedded default profile beside the exe.
        return rel;
    }
    resolve_portable_path(profile_dir)
}

fn load_or_bootstrap_profile(path: &Path) -> Result<Profile> {
    if !path.join("pack.toml").is_file()
        && gvg_tracker::config::embedded::extract_if_missing(path)?
    {
        tracing::info!("extracted embedded default profile to {}", path.display());
    }
    Profile::load(path)
}

fn main() -> Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    // Clean up any leftover `.old` binary from a previous self-update.
    gvg_tracker::updater::cleanup_old_binary();

    if args.overlay_child {
        return run_overlay_child();
    }

    if args.check_update {
        let rt = tokio::runtime::Runtime::new()?;
        let repo = resolve_portable_path(&args.config)
            .exists()
            .then(|| ClientConfig::load(&resolve_portable_path(&args.config)).ok())
            .flatten()
            .map(|c| c.update_repo)
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| gvg_tracker::updater::DEFAULT_UPDATE_REPO.to_string());
        match rt.block_on(gvg_tracker::updater::check_for_updates(&repo))? {
            gvg_tracker::updater::UpdateCheck::UpToDate { current } => {
                println!("Up to date (v{current})");
            }
            gvg_tracker::updater::UpdateCheck::Available(rel) => {
                println!(
                    "Update available: v{} (current v{}) — {}",
                    rel.version,
                    gvg_tracker::updater::CURRENT_VERSION,
                    rel.html_url
                );
            }
        }
        return Ok(());
    }

    if let Some(path) = &args.score {
        let profile =
            Profile::load(&args.profile.clone().context("--score requires --profile")?)?;
        return score_images(&profile, path);
    }
    if let Some(png) = &args.fit_scale {
        let mut profile =
            Profile::load(&args.profile.clone().context("--fit-scale requires --profile")?)?;
        return fit_scale(&mut profile, png);
    }

    if let (Some(frames), true) = (&args.replay, args.live) {
        let (cfg, config_path) = load_or_init_config(&args.config)?;
        let prof_path = args
            .profile
            .clone()
            .unwrap_or_else(|| resolve_profile_dir(&config_path, &cfg.profile_dir));
        let profile = load_or_bootstrap_profile(&prof_path)?;
        let src = gvg_tracker::capture::replay::DirSource::open(frames, args.fps)?;
        let source = Box::new(gvg_tracker::capture::replay::PacedSource::new(src, args.fps));
        let rt = tokio::runtime::Runtime::new()?;
        let handle = if args.preview {
            gvg_tracker::runtime::start_without_network(&rt, cfg, profile.clone(), Some(source))?
        } else {
            gvg_tracker::runtime::start(&rt, cfg, profile.clone(), Some(source))?
        };
        if args.headless {
            return rt.block_on(headless(handle, true));
        }
        let (widget, widget_path) = load_widget(&config_path)?;
        return run_ui(profile, handle, widget, widget_path, config_path, args.preview);
    }

    if let Some(frames) = &args.replay {
        let dir = args
            .profile
            .clone()
            .context("--replay requires --profile")?;
        let profile = Profile::load(&dir)?;
        let r = gvg_tracker::replay::run(&profile, frames, args.fps)?;
        if let Some(expected) = gvg_tracker::replay::load_expected(frames)? {
            println!("threshold margins (weakest hit / strongest miss):");
            for m in gvg_tracker::replay::margins(&profile, &r, &expected) {
                let f = |v: Option<f32>| v.map_or("—".to_string(), |v| format!("{v:.3}"));
                println!(
                    "  {:<22} thr {:.2}  hits >= {}  misses <= {}",
                    m.trigger,
                    m.threshold,
                    f(m.weakest_hit),
                    f(m.strongest_miss)
                );
            }
        }
        println!("frames: {}, events: {}", r.frames, r.fired.len());
        for (t, at) in &r.fired {
            println!("  {at:8.1}s  {t}");
        }
        println!("missed: {}", r.missed.len());
        for m in &r.missed {
            println!("  {:8.1}s  {}", m.at_s, m.trigger);
        }
        println!("false positives: {}", r.false_positives.len());
        for (t, at) in &r.false_positives {
            println!("  {at:8.1}s  {t}");
        }
        std::process::exit(if r.is_clean() { 0 } else { 1 });
    }

    let (cfg, config_path) = load_or_init_config(&args.config)?;
    let prof_path = args
        .profile
        .clone()
        .unwrap_or_else(|| resolve_profile_dir(&config_path, &cfg.profile_dir));
    let profile = load_or_bootstrap_profile(&prof_path)?;
    let rt = tokio::runtime::Runtime::new()?;
    let source = if args.no_capture || args.preview {
        None
    } else {
        capture_source(&cfg)
    };
    let handle = if args.preview {
        gvg_tracker::runtime::start_without_network(&rt, cfg, profile.clone(), source)?
    } else {
        gvg_tracker::runtime::start(&rt, cfg, profile.clone(), source)?
    };
    if args.headless {
        return rt.block_on(headless(handle, false));
    }
    let (widget, widget_path) = load_widget(&config_path)?;
    run_ui(profile, handle, widget, widget_path, config_path, args.preview)
}

#[cfg(feature = "gui")]
fn run_overlay_child() -> Result<()> {
    gvg_tracker::gui::overlay::child::run_child()
}

#[cfg(not(feature = "gui"))]
fn run_overlay_child() -> Result<()> {
    anyhow::bail!("overlay child process requires a GUI build")
}

fn load_widget(config: &Path) -> Result<(WidgetConfig, PathBuf)> {
    let path = config.with_file_name("widget.toml");
    let widget = WidgetConfig::load(&path)
        .with_context(|| format!("failed to load main window settings {}", path.display()))?;
    Ok((widget, path))
}

fn png_files(path: &Path) -> Result<Vec<PathBuf>> {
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

/// `--score`: print every detector's confidence on each screenshot.
fn score_images(profile: &Profile, path: &Path) -> Result<()> {
    let mut detectors = gvg_tracker::detect::build_detectors(profile)?;
    for file in png_files(path)? {
        let frame = gvg_tracker::capture::Frame {
            image: image::open(&file)?.into_rgba8(),
            captured_at: 0.0,
        };
        println!("{}", file.display());
        for d in &mut detectors {
            let (obs, _) = d.observe(&frame);
            let thr = profile.trigger(&obs.trigger).map_or(0.0, |t| t.threshold);
            let mark = if obs.confidence >= thr { "HIT" } else { "   " };
            let curtain = obs
                .elapsed_frac
                .map_or(String::new(), |e| format!("  curtain {:.0}%", e * 100.0));
            println!(
                "  {mark} {:<22} {:.3} (thr {:.2}){curtain}",
                obs.trigger, obs.confidence, thr
            );
        }
    }
    Ok(())
}

const FIT_MIN_SCORE: f32 = 0.85;

/// `--fit-scale`: fit template scale from a single screenshot and save to layout.toml.
fn fit_scale(profile: &mut Profile, png: &Path) -> Result<()> {
    use gvg_tracker::config::TriggerKind;
    use gvg_tracker::detect::{load_gray, ncc};
    let frame = gvg_tracker::capture::Frame {
        image: image::open(png)?.into_rgba8(),
        captured_at: 0.0,
    };
    let mut found = Vec::new();
    for t in profile
        .triggers()
        .filter(|t| t.is_detectable() && matches!(t.def.kind, TriggerKind::Alert | TriggerKind::Buff))
    {
        let zone = frame.crop_gray(&t.zone.expect("is_detectable").roi);
        let tpl = load_gray(&profile.resolve_path(t.def.template.as_ref().expect("is_detectable")))?;
        let (scale, score) = ncc::best_scale(&zone, &tpl);
        if score < FIT_MIN_SCORE {
            println!(
                "  {:<22} not found (best {score:.3} at {scale:.2}), scale unchanged",
                t.def.id
            );
            continue;
        }
        println!("  {:<22} scale {scale:.2}, match {score:.3}", t.def.id);
        found.push((t.def.id.clone(), scale));
    }
    for z in &mut profile.layout.zones {
        if let Some((_, s)) = found.iter().find(|(id, _)| *id == z.trigger) {
            z.scale = *s;
        }
    }
    profile.save_layout()?;
    println!("saved to {}", profile.root.join("layout.toml").display());
    Ok(())
}

/// Prints bus messages to stdout as JSON lines.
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
            Ok(BusMsg::Server {
                connected,
                session_active,
            }) => {
                serde_json::json!({"kind": "server", "connected": connected, "session_active": session_active})
            }
            Ok(BusMsg::Capture {
                running,
                fps,
                black_frame,
            }) => {
                if !running && exit_after_capture {
                    deadline =
                        Some(tokio::time::Instant::now() + std::time::Duration::from_secs(3));
                }
                serde_json::json!({"kind": "capture", "running": running, "fps": fps, "black_frame": black_frame})
            }
            Ok(BusMsg::PackUpdated { version }) => {
                serde_json::json!({"kind": "pack_updated", "version": version})
            }
            Ok(BusMsg::ResetTimer { trigger }) => {
                serde_json::json!({"kind": "reset", "trigger": trigger})
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                serde_json::json!({"kind": "lagged", "n": n})
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
        };
        println!("{line}");
    }
}

#[cfg(windows)]
fn capture_source(cfg: &ClientConfig) -> Option<Box<dyn gvg_tracker::capture::FrameSource>> {
    let interval = std::time::Duration::from_millis(cfg.frame_interval_ms);
    match gvg_tracker::capture::wgc::WgcSource::start_target(
        interval,
        cfg.capture_target.as_deref(),
    ) {
        Ok(s) => Some(Box::new(s)),
        Err(e) => {
            tracing::warn!("screen capture unavailable, manual buttons only: {e:#}");
            None
        }
    }
}

#[cfg(not(windows))]
fn capture_source(_cfg: &ClientConfig) -> Option<Box<dyn gvg_tracker::capture::FrameSource>> {
    tracing::warn!("screen capture is only available on Windows; manual buttons only");
    None
}

#[cfg(feature = "gui")]
fn run_ui(
    mut profile: Profile,
    handle: gvg_tracker::runtime::Handle,
    widget: WidgetConfig,
    widget_path: PathBuf,
    config_path: PathBuf,
    preview: bool,
) -> Result<()> {
    if gvg_tracker::gui::migrate_legacy_widget(&mut profile, &widget_path)? {
        tracing::info!("migrated legacy overlay settings into layout.toml");
    }
    let overlay_hotkey = profile.layout.overlay.edit_hotkey.clone();
    let hotkeys =
        match gvg_tracker::hotkeys::Hotkeys::register_with_overlay(&profile, &overlay_hotkey) {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::warn!("global hotkeys could not be registered: {e:#}");
                None
            }
        };
    gvg_tracker::gui::run(profile, handle, hotkeys, widget, config_path, preview)
}

#[cfg(not(feature = "gui"))]
fn run_ui(
    _profile: Profile,
    _handle: gvg_tracker::runtime::Handle,
    _widget: WidgetConfig,
    _widget_path: PathBuf,
    _config_path: PathBuf,
    _preview: bool,
) -> Result<()> {
    anyhow::bail!("built without GUI (--no-default-features)")
}
