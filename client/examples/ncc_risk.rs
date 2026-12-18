//! Эксперимент «главный риск из README»: на скриншотах `data/` сравнить
//! `CrossCorrelationNormalized` (imageproc, без вычитания среднего — сейчас в `best_match`)
//! и zero-mean NCC (`best_match_zero_mean`) и посмотреть, разделяются ли оценки «есть/нет».
//!
//! Полные кадры для скорости считаются в масштабе 0.5 (оба метода масштабируются одинаково,
//! на сравнение raw vs zero-mean это не влияет). Полоски — как есть.
//!
//! Запуск: cargo run --release --no-default-features --example ncc_risk

use gvg_tracker::config::Roi;
use gvg_tracker::detect::ncc::{best_match, best_match_raw, rescale};
use image::{GrayImage, ImageReader};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn load_gray(p: &Path) -> GrayImage {
    ImageReader::open(p).unwrap().decode().unwrap().into_luma8()
}

fn crop_roi(img: &GrayImage, roi: &Roi, w: u32, h: u32) -> GrayImage {
    let (x, y, cw, ch) = roi.to_pixels(w, h);
    image::imageops::crop_imm(img, x, y, cw, ch).to_image()
}

struct Tpl {
    file: &'static str,
    roi: Roi,
    /// файлы, где триггер точно есть (позитивы); остальные — негативы
    positives: &'static [&'static str],
}

fn main() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let data = manifest.join("../data");
    let tpl_dir = manifest.join("profiles/example/templates");

    let roi_alert = Roi([0.15, 0.18, 0.85, 0.27]);
    let roi_row = Roi([0.20, 0.185, 0.60, 0.25]);

    let tpls = vec![
        Tpl { file: "alert_city_protection.png", roi: roi_alert, positives: &["Screenshot_2026-12-03_234930.png", "Screenshot_2026-12-16_220429.png"] },
        Tpl { file: "alert_zeal.png", roi: roi_alert, positives: &["Screenshot_2026-12-03_234949.png", "Screenshot_2026-12-03_235236.png", "Screenshot_2026-12-16_221015.png"] },
        Tpl { file: "alert_desperate_surge.png", roi: roi_alert, positives: &["Screenshot_2026-12-03_235302.png", "Screenshot_2026-12-16_221000.png"] },
        Tpl { file: "alert_hair_pulling.png", roi: roi_alert, positives: &["Screenshot_2026-12-03_235315.png"] },
        Tpl { file: "alert_spawn.png", roi: roi_alert, positives: &["Screenshot_2026-12-04_000028.png", "Screenshot_2026-12-16_221550.png"] },
        Tpl { file: "alert_you_got_a_problem.png", roi: roi_alert, positives: &["Screenshot_2026-12-16_220425.png"] },
        Tpl { file: "icon_city_protection.png", roi: roi_row, positives: &["Screenshot_2026-12-16_221550.png", "Screenshot_2026-12-16_235815.png"] },
    ];

    let mut frames: Vec<(String, GrayImage)> = Vec::new();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&data).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))).collect();
    paths.sort();
    for p in paths {
        let img = load_gray(&p);
        frames.push((p.file_name().unwrap().to_string_lossy().into_owned(), img));
    }

    let mut summary = String::new();
    for t in &tpls {
        let tpl0 = load_gray(&tpl_dir.join(t.file));
        println!("\n=== {}  (tpl {}x{}) positives: {:?}", t.file, tpl0.width(), tpl0.height(), t.positives);
        let mut rows: BTreeMap<String, (f32, f32)> = BTreeMap::new();
        for (name, img) in &frames {
            let full = img.width() >= 1500;
            let (zone, tpl) = if full {
                (crop_roi(img, &t.roi, img.width(), img.height()), rescale(&tpl0, 0.5))
            } else {
                (img.clone(), tpl0.clone())
            };
            let zone = rescale(&zone, if full { 0.5 } else { 1.0 });
            if tpl.width() > zone.width() || tpl.height() > zone.height() {
                rows.insert(name.clone(), (0.0, 0.0));
                continue;
            }
            let (s_raw, _) = best_match_raw(&zone, &tpl);
            let (s_zm, _) = best_match(&zone, &tpl);
            rows.insert(name.clone(), (s_raw, s_zm));
        }
        let mut pos_raw = 1.0f32; let mut neg_raw = 0.0f32;
        let mut pos_zm = 1.0f32; let mut neg_zm = 0.0f32;
        for (name, (r, z)) in &rows {
            let is_pos = t.positives.contains(&name.as_str());
            println!("  {name:42} raw={r:.3}  zero-mean={z:.3}  {}", if is_pos { "POS" } else { "" });
            if is_pos {
                pos_raw = pos_raw.min(*r); pos_zm = pos_zm.min(*z);
            } else {
                neg_raw = neg_raw.max(*r); neg_zm = neg_zm.max(*z);
            }
        }
        println!("  --- min(POS) raw={pos_raw:.3} zm={pos_zm:.3} | max(NEG) raw={neg_raw:.3} zm={neg_zm:.3} | gap raw={:.3} zm={:.3}",
                 pos_raw - neg_raw, pos_zm - neg_zm);
        summary.push_str(&format!(
            "| {} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} |\n",
            t.file, pos_raw, neg_raw, pos_raw - neg_raw, pos_zm, neg_zm, pos_zm - neg_zm
        ));
    }

    println!("\n=== SUMMARY (min positive / max negative / gap) ===");
    println!("| template | raw min-pos | raw max-neg | raw gap | zm min-pos | zm max-neg | zm gap |");
    println!("|---|---|---|---|---|---|---|");
    print!("{summary}");
}
