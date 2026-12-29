//! CSV-отчёт presence Goose/Bulwark для папки PNG или одного PNG.
//!
//! Запуск из client/:
//! cargo run --no-default-features --example presence_report -- ../frames 5 > presence.csv

use anyhow::{bail, Context, Result};
use gvg_tracker::capture::Frame;
use gvg_tracker::detect::presence::{HudSide, PresenceEvaluator};
use std::path::{Path, PathBuf};

fn png_files(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
            bail!("нужен PNG: {}", path.display());
        }
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files: Vec<_> = std::fs::read_dir(path)
        .with_context(|| format!("открыть папку {}", path.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")))
        .collect();
    files.sort();
    Ok(files)
}

fn csv_field(value: &str) -> String {
    if value.chars().any(|c| matches!(c, ',' | '"' | '\n' | '\r')) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn join3(values: [f32; 3]) -> String {
    format!("{:.4};{:.4};{:.4}", values[0], values[1], values[2])
}

fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let input = args
        .next()
        .context("usage: presence_report <PNG или папка PNG> [FPS]")?;
    let fps = args
        .next()
        .map(|value| value.parse::<f64>())
        .transpose()
        .context("FPS должен быть числом")?
        .unwrap_or(5.0);
    if args.next().is_some() {
        bail!("usage: presence_report <PNG или папка PNG> [FPS]");
    }
    if !fps.is_finite() || fps <= 0.0 {
        bail!("FPS должен быть больше нуля");
    }

    let files = png_files(Path::new(&input))?;
    if files.is_empty() {
        bail!("в {} нет PNG-кадров", input);
    }
    let evaluator = PresenceEvaluator::new()?;
    println!("frame,time_s,status,side,goose,bulwark,goose_score,goose_red_frac,tower_scores,tower_red_fracs");

    let mut ok = 0_usize;
    let mut unknown = 0_usize;
    let mut goose_frames = 0_usize;
    let mut bulwark_frames = 0_usize;
    for (index, path) in files.iter().enumerate() {
        let at = index as f64 / fps;
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let image = image::open(path)
            .with_context(|| format!("прочитать кадр {}", path.display()))?
            .into_rgba8();
        let frame = Frame {
            image,
            captured_at: at,
        };
        if let Some(report) = evaluator.evaluate_report(&frame) {
            ok += 1;
            goose_frames += usize::from(report.presence.goose);
            bulwark_frames += usize::from(report.presence.bulwark);
            let side = match report.side {
                HudSide::Left => "left",
                HudSide::Right => "right",
            };
            println!(
                "{},{:.3},ok,{},{},{},{:.4},{:.4},{},{}",
                csv_field(&name),
                at,
                side,
                flag(report.presence.goose),
                flag(report.presence.bulwark),
                report.goose_score,
                report.goose_red_frac,
                join3(report.tower_scores),
                join3(report.tower_red_fracs),
            );
        } else {
            unknown += 1;
            println!("{},{:.3},unknown,,,,,,,", csv_field(&name), at);
        }
    }
    eprintln!(
        "summary: frames={} ok={} unknown={} goose={} bulwark={}",
        files.len(),
        ok,
        unknown,
        goose_frames,
        bulwark_frames,
    );
    Ok(())
}
