//! Синтетическая запись GvG на диск: профиль (пак + эталоны + раскладка) и папка кадров
//! с `expected.toml`, чтобы гонять настоящий exe:
//!
//! ```text
//! cargo run --example synth -- out/1440 2560 1440 [шум=6] [jpeg=0] [секунд=120]
//! cargo run --release -- --profile out/1440/profile --replay out/1440/frames
//! cargo run --release -- --config client.toml --profile out/1440/profile --replay out/1440/frames --live --headless
//! ```

#[path = "../tests/support/mod.rs"]
mod support;

use support::harness::{build_profile, write_frames};
use support::synth::{self, RenderCfg, Scenario};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize, d: &str| a.get(i).cloned().unwrap_or_else(|| d.to_string());
    let out = std::path::PathBuf::from(arg(0, "synth-out"));
    let cfg = RenderCfg {
        width: arg(1, "2560").parse().unwrap(),
        height: arg(2, "1440").parse().unwrap(),
        ui_scale: 1.0,
        noise: arg(3, "6").parse().unwrap(),
        jpeg: Some(arg(4, "0").parse::<u8>().unwrap()).filter(|q| *q > 0),
        seed: 3,
    };
    let secs: f64 = arg(5, "120").parse().unwrap();
    let full = synth::standard();
    let sc = Scenario {
        duration_s: secs,
        expected: full.expected.iter().filter(|e| e.1 < secs - 2.0).cloned().collect(),
        ..full
    };
    build_profile(&out.join("profile"), &cfg);
    write_frames(&out.join("frames"), cfg, &sc);
    println!("{}: {} кадров, профиль {}", cfg.label(), sc.frames(), out.join("profile").display());
}
