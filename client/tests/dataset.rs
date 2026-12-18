//! Прогон настоящего датасета вместо синтетики. Без переменной `GVG_DATASET` тест молча
//! проходит, поэтому CI он не мешает. Порядок папок и разметка — `docs/dataset.md`.
//!
//! ```text
//! GVG_DATASET=../dataset cargo test --no-default-features --release --test dataset -- --nocapture
//! ```
//!
//! `GVG_DATASET_REPORT_ONLY=1` — только печать, без падения на пропусках и ложных
//! (удобно, пока пороги ещё подбираются).

use gvg_tracker::config::Profile;
use gvg_tracker::replay;
use std::path::{Path, PathBuf};

fn subdirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Частота кадров записи: `fps.txt` рядом с кадрами, иначе 5 (`ffmpeg -vf fps=5`).
fn fps_of(rec: &Path) -> f64 {
    std::fs::read_to_string(rec.join("fps.txt")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(5.0)
}

#[test]
fn real_dataset() {
    let Ok(root) = std::env::var("GVG_DATASET") else {
        eprintln!("GVG_DATASET не задан — датасет не прогоняется");
        return;
    };
    let report_only = std::env::var("GVG_DATASET_REPORT_ONLY").is_ok();
    let mut dirty = Vec::new();
    let mut recordings = 0;
    for officer in subdirs(Path::new(&root)) {
        let profile_dir = officer.join("profile");
        if !profile_dir.join("pack.toml").exists() {
            continue;
        }
        let profile = Profile::load(&profile_dir).unwrap_or_else(|e| panic!("{}: {e:#}", profile_dir.display()));
        for rec in subdirs(&officer.join("recordings")) {
            recordings += 1;
            let r = replay::run(&profile, &rec, fps_of(&rec)).unwrap_or_else(|e| panic!("{}: {e:#}", rec.display()));
            let label = format!("{}/{}", officer.file_name().unwrap().to_string_lossy(), rec.file_name().unwrap().to_string_lossy());
            println!("\n== {label}: кадров {}, событий {}, пропущено {}, ложных {}", r.frames, r.fired.len(), r.missed.len(), r.false_positives.len());
            for m in &r.missed {
                println!("   пропуск  {:>7.1} с  {}", m.at_s, m.trigger);
            }
            for (t, at) in &r.false_positives {
                println!("   ложное   {at:>7.1} с  {t}");
            }
            match replay::load_expected(&rec).unwrap() {
                Some(expected) => {
                    for m in replay::margins(&profile, &r, &expected) {
                        let f = |v: Option<f32>| v.map_or("  —  ".to_string(), |v| format!("{v:.3}"));
                        println!("   {:<22} порог {:.2}  у событий ≥ {}  вдали ≤ {}", m.trigger, m.threshold, f(m.weakest_hit), f(m.strongest_miss));
                    }
                    if !r.is_clean() {
                        dirty.push(label);
                    }
                }
                None => println!("   нет expected.toml — только список срабатываний: {:?}", r.fired),
            }
        }
    }
    assert!(recordings > 0, "в {root} нет ни одной записи (<офицер>/recordings/<имя>/)");
    if !report_only {
        assert!(dirty.is_empty(), "пропуски или ложные в: {dirty:?}");
    }
}
