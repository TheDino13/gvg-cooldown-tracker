//! Сквозной прогон трекера на синтетических кадрах HUD (без датасета и без Windows).
//!
//! `cargo test --no-default-features --test synthetic -- --nocapture` печатает таблицу:
//! пропуски/ложные по сценарию и запас по порогу для каждого триггера в разных условиях.
//! Генератор — `tests/support/synth.rs`. Настоящий датасет подставляется без кода:
//! папка PNG + `expected.toml` → `gvg-tracker --profile ... --replay <папка>`.

#[path = "support/mod.rs"]
mod support;

use gvg_tracker::config::Profile;
use gvg_tracker::detect::{build_detectors_with, curtain, load_gray, ncc};
use gvg_tracker::replay::{self, Expected, Report};
use support::harness::{build_profile, write_frames, SynthSource};
use support::synth::{self, Icon, RenderCfg, Renderer, Scenario};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gvg-synth-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn expected(sc: &Scenario) -> Vec<Expected> {
    sc.expected.iter().map(|(t, at)| Expected { trigger: t.clone(), at_s: *at }).collect()
}

fn run(profile: &Profile, cfg: RenderCfg, sc: &Scenario, method: ncc::Method) -> Report {
    let mut src = SynthSource::new(cfg, sc.clone());
    let det = build_detectors_with(profile, method).unwrap();
    replay::run_detectors(profile, det, &mut src, Some(expected(sc))).unwrap()
}

fn describe(profile: &Profile, label: &str, r: &Report, sc: &Scenario) -> String {
    let mut s = format!("\n== {label}: кадров {}, событий {}, пропущено {}, ложных {}\n", r.frames, r.fired.len(), r.missed.len(), r.false_positives.len());
    for m in &r.missed {
        s += &format!("   пропуск  {:>6.1} с  {}\n", m.at_s, m.trigger);
    }
    for (t, at) in &r.false_positives {
        s += &format!("   ложное   {:>6.1} с  {}\n", at, t);
    }
    for m in replay::margins(profile, r, &expected(sc)) {
        let f = |v: Option<f32>| v.map_or("  —  ".to_string(), |v| format!("{v:.3}"));
        s += &format!("   {:<20} порог {:.2}  у событий ≥ {}  вдали ≤ {}\n", m.trigger, m.threshold, f(m.weakest_hit), f(m.strongest_miss));
    }
    s
}

fn first_seconds(sc: &Scenario, secs: f64) -> Scenario {
    Scenario { duration_s: secs, expected: sc.expected.iter().filter(|e| e.1 < secs - 2.0).cloned().collect(), ..sc.clone() }
}

/// Условия прогона: эталоны всегда из 2560×1440, игрок — в своём разрешении и с искажениями.
fn matrix() -> Vec<RenderCfg> {
    let c = |w, h, ui, noise, jpeg| RenderCfg { width: w, height: h, ui_scale: ui, noise, jpeg, seed: 3 };
    vec![
        c(2560, 1440, 1.0, 0.0, None),
        c(2560, 1440, 1.0, 6.0, None),
        c(1920, 1080, 1.0, 6.0, None),
        c(1920, 1080, 1.0, 6.0, Some(70)),
        c(2560, 1440, 1.25, 6.0, None),
        c(1600, 900, 1.0, 6.0, None),
        c(1280, 720, 1.0, 6.0, None),
        c(1920, 1080, 1.0, 14.0, Some(50)),
    ]
}

/// Долгий (минуты): `cargo test --no-default-features --test synthetic -- --ignored --nocapture`.
#[test]
#[ignore]
fn standard_scenario_matrix() {
    let sc = synth::standard();
    let mut out = String::new();
    let mut failures = Vec::new();
    for (i, cfg) in matrix().into_iter().enumerate() {
        let profile = build_profile(&tmp(&format!("m{i}")), &cfg);
        for method in [ncc::Method::Zncc, ncc::Method::Ncc] {
            // Старую NCC (в 30 раз медленнее) гоняем только на 1080p σ6 и первые 60 с, для сравнения.
            if method == ncc::Method::Ncc && i != 2 {
                continue;
            }
            let sc = if method == ncc::Method::Ncc { first_seconds(&sc, 60.0) } else { sc.clone() };
            let t0 = std::time::Instant::now();
            let r = run(&profile, cfg, &sc, method);
            let label = format!("{} {:?} ({:.0} мс/кадр с рендером)", cfg.label(), method, t0.elapsed().as_secs_f64() * 1000.0 / r.frames as f64);
            out += &describe(&profile, &label, &r, &sc);
            // Обязаны проходить: 1440p и 1080p с обычным шумом, с JPEG и без, ZNCC.
            if method == ncc::Method::Zncc && i <= 3 && !r.is_clean() {
                failures.push(cfg.label());
            }
        }
    }
    println!("{out}");
    assert!(failures.is_empty(), "грязный прогон: {failures:?}");
}

/// Тот же сценарий через диск и `--replay`-путь (PNG + expected.toml), как будет с датасетом.
#[test]
fn replay_dir_end_to_end() {
    let cfg = RenderCfg { noise: 5.0, ..RenderCfg::clean(1920, 1080) };
    let sc = first_seconds(&synth::standard(), 50.0);
    let root = tmp("dir");
    let profile = build_profile(&root.join("profile"), &cfg);
    write_frames(&root.join("frames"), cfg, &sc);
    let r = replay::run(&profile, &root.join("frames"), sc.fps).unwrap();
    println!("{}", describe(&profile, "replay из папки", &r, &sc));
    assert!(r.is_clean());
    assert_eq!(r.frames, 250);
}

/// Шторка: прочитанная доля против настоящей на всём времени жизни баффа.
#[test]
fn curtain_reads_elapsed_fraction() {
    for cfg in [RenderCfg { noise: 6.0, ..RenderCfg::clean(2560, 1440) }, RenderCfg { noise: 6.0, ..RenderCfg::clean(1920, 1080) }] {
        let profile = build_profile(&tmp(&format!("c{}", cfg.height)), &cfg);
        let zone = profile.triggers().find(|t| t.def.id == "enemy_heal_cut").unwrap().zone.unwrap().clone();
        let tpl = ncc::rescale(&load_gray(&profile.root.join("templates/heal_cut.png")).unwrap(), zone.scale);
        let r = Renderer::new(cfg);
        let sc = Scenario {
            duration_s: 45.0,
            fps: 1.0,
            buffs: vec![synth::BuffSpan { icon: Icon::HealCut, start: 0.0, duration: 45.0 }],
            ..Default::default()
        };
        let (mut worst, mut sum, mut n, mut lost_at) = (0f32, 0f32, 0, None);
        for i in 0..45 {
            let t = i as f64;
            let frame = gvg_tracker::capture::Frame { image: r.render(&sc, t, i), captured_at: t };
            let z = frame.crop_gray(&zone.roi);
            let (score, loc) = ncc::best_match(&z, &tpl);
            if score < 0.6 && lost_at.is_none() {
                lost_at = Some(t);
            }
            let err = (curtain::read_at(&z, loc, &tpl) - (t / 45.0) as f32).abs();
            worst = worst.max(err);
            sum += err;
            n += 1;
        }
        println!(
            "{}: ошибка шторки средняя {:.3}, худшая {:.3} (шаг 1/36 = 0,028); иконка теряется (счёт < 0,6) с {:?} с",
            cfg.label(),
            sum / n as f32,
            worst,
            lost_at
        );
        assert!(sum / n as f32 <= 0.05);
    }
}

/// Быстродействие детекции (без рендера): клиент должен успевать 5–7 кадров в секунду.
#[test]
#[ignore]
fn detection_speed() {
    let sc = synth::standard();
    for cfg in [RenderCfg::clean(2560, 1440), RenderCfg::clean(1920, 1080)] {
        let profile = build_profile(&tmp(&format!("speed{}", cfg.height)), &cfg);
        let r = Renderer::new(cfg);
        let frames: Vec<_> = (0..10)
            .map(|i| gvg_tracker::capture::Frame { image: r.render(&sc, 40.0 + i as f64, i), captured_at: 0.0 })
            .collect();
        for method in [ncc::Method::Zncc, ncc::Method::Ncc] {
            let mut det = build_detectors_with(&profile, method).unwrap();
            let t0 = std::time::Instant::now();
            for f in &frames {
                for d in &mut det {
                    d.observe(f);
                }
            }
            println!("{}p {:?}: {:.1} мс на кадр (все 6 триггеров)", cfg.height, method, t0.elapsed().as_secs_f64() * 100.0);
        }
    }
}


/// Только обманки: похожие иконки (зелёный крест рядом с heal cut, синий квадрат рядом с
/// защитой города) и чужие строки «USED …». Событий быть не должно; максимум уверенности
/// по каждому триггеру — честный потолок фона, от которого считается порог.
#[test]
fn distractors_only() {
    let mut sc = Scenario { duration_s: 30.0, fps: 5.0, ..Default::default() };
    for (i, icon) in [Icon::Heal, Icon::ArmorUp, Icon::Haste, Icon::Poison].into_iter().enumerate() {
        // каждая обманка проходит всю шторку за 30 с
        sc.buffs.push(synth::BuffSpan { icon, start: -(i as f64) * 7.0, duration: 30.0 });
    }
    for (i, (name, skill)) in [("BOB", "FIRE WALL"), ("ZED", "FROST ARMOR"), ("LI", "STORM"), ("KUROMI", "HEAL")].iter().enumerate() {
        for k in 0..2 {
            sc.alerts.push(synth::used(name, skill, (i * 2 + k * 15) as f64));
        }
    }
    sc.alerts.push(synth::killed("NAGIBATOR", "BOSS", 20.0));
    for cfg in [RenderCfg { noise: 6.0, ..RenderCfg::clean(2560, 1440) }, RenderCfg { noise: 6.0, ..RenderCfg::clean(1920, 1080) }] {
        let profile = build_profile(&tmp(&format!("d{}", cfg.height)), &cfg);
        let r = run(&profile, cfg, &sc, ncc::Method::Zncc);
        let mut line = format!("{} обманки: событий {}", cfg.label(), r.fired.len());
        for def in &profile.pack.triggers {
            let max = r.trace.iter().filter(|o| o.trigger == def.id).map(|o| o.confidence).fold(f32::NAN, f32::max);
            if !max.is_nan() {
                line += &format!(", {} ≤ {max:.3} (порог {:.2})", def.id, def.threshold);
            }
        }
        println!("{line}");
        assert!(r.fired.is_empty(), "ложные: {:?}", r.fired);
    }
}
