//! Генератор синтетических кадров HUD для прогона трекера без реального датасета.
//!
//! Рисует то, что трекер должен видеть в игре, процедурно и в любом разрешении:
//! - ленту оповещений («<Имя> USED <SKILL>», «WORLD BOSS HAS APPEARED») поверх полупрозрачной
//!   подложки, через которую видно движущийся мир;
//! - ряд баффов: иконки с общей рамкой и шторкой по часовой (прошедшая доля темнее), иконки
//!   переезжают по ряду, когда баффы появляются и пропадают; есть похожие иконки-обманки;
//! - панель своих скиллов: ячейка темнеет на откате, тень уходит по часовой, поверх цифры отката.
//!
//! Искажения: разрешение и ui_scale (эталоны сняты в 2560×1440), гауссов шум, JPEG.
//!
//! Эталоны (`templates/*.png`) снимаются с чистого опорного кадра 2560×1440, как это сделал бы
//! офицер калибровкой, а зоны раскладки считаются из геометрии конкретного разрешения.
//! Когда появится настоящий датасет, всё это заменяется папкой кадров + `expected.toml`.

#![allow(dead_code)]

use image::{GrayImage, Rgb, RgbImage, RgbaImage};
use std::path::Path;

// ---------------------------------------------------------------- случайные числа

#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Таблица нормального распределения, чтобы шум на весь кадр стоил копейки.
fn gauss_table() -> Vec<f32> {
    let mut r = Rng::new(7);
    (0..8192)
        .map(|_| {
            let (u1, u2) = (r.f32().max(1e-7), r.f32());
            (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
        })
        .collect()
}

// ---------------------------------------------------------------- шрифт 5×7

fn glyph(c: char) -> [u8; 7] {
    let rows: [&str; 7] = match c.to_ascii_uppercase() {
        'A' => ["01110", "10001", "10001", "11111", "10001", "10001", "10001"],
        'B' => ["11110", "10001", "10001", "11110", "10001", "10001", "11110"],
        'C' => ["01110", "10001", "10000", "10000", "10000", "10001", "01110"],
        'D' => ["11110", "10001", "10001", "10001", "10001", "10001", "11110"],
        'E' => ["11111", "10000", "10000", "11110", "10000", "10000", "11111"],
        'F' => ["11111", "10000", "10000", "11110", "10000", "10000", "10000"],
        'G' => ["01110", "10001", "10000", "10111", "10001", "10001", "01111"],
        'H' => ["10001", "10001", "10001", "11111", "10001", "10001", "10001"],
        'I' => ["01110", "00100", "00100", "00100", "00100", "00100", "01110"],
        'J' => ["00111", "00010", "00010", "00010", "00010", "10010", "01100"],
        'K' => ["10001", "10010", "10100", "11000", "10100", "10010", "10001"],
        'L' => ["10000", "10000", "10000", "10000", "10000", "10000", "11111"],
        'M' => ["10001", "11011", "10101", "10101", "10001", "10001", "10001"],
        'N' => ["10001", "10001", "11001", "10101", "10011", "10001", "10001"],
        'O' => ["01110", "10001", "10001", "10001", "10001", "10001", "01110"],
        'P' => ["11110", "10001", "10001", "11110", "10000", "10000", "10000"],
        'Q' => ["01110", "10001", "10001", "10001", "10101", "10010", "01101"],
        'R' => ["11110", "10001", "10001", "11110", "10100", "10010", "10001"],
        'S' => ["01111", "10000", "10000", "01110", "00001", "00001", "11110"],
        'T' => ["11111", "00100", "00100", "00100", "00100", "00100", "00100"],
        'U' => ["10001", "10001", "10001", "10001", "10001", "10001", "01110"],
        'V' => ["10001", "10001", "10001", "10001", "10001", "01010", "00100"],
        'W' => ["10001", "10001", "10001", "10101", "10101", "10101", "01010"],
        'X' => ["10001", "10001", "01010", "00100", "01010", "10001", "10001"],
        'Y' => ["10001", "10001", "01010", "00100", "00100", "00100", "00100"],
        'Z' => ["11111", "00001", "00010", "00100", "01000", "10000", "11111"],
        '0' => ["01110", "10001", "10011", "10101", "11001", "10001", "01110"],
        '1' => ["00100", "01100", "00100", "00100", "00100", "00100", "01110"],
        '2' => ["01110", "10001", "00001", "00010", "00100", "01000", "11111"],
        '3' => ["11111", "00010", "00100", "00010", "00001", "10001", "01110"],
        '4' => ["00010", "00110", "01010", "10010", "11111", "00010", "00010"],
        '5' => ["11111", "10000", "11110", "00001", "00001", "10001", "01110"],
        '6' => ["00110", "01000", "10000", "11110", "10001", "10001", "01110"],
        '7' => ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
        '8' => ["01110", "10001", "10001", "01110", "10001", "10001", "01110"],
        '9' => ["01110", "10001", "10001", "01111", "00001", "00010", "01100"],
        _ => ["00000"; 7],
    };
    let mut out = [0u8; 7];
    for (i, r) in rows.iter().enumerate() {
        out[i] = u8::from_str_radix(r, 2).unwrap();
    }
    out
}

fn glyph_on(g: &[u8; 7], gx: f32, gy: f32) -> bool {
    if !(0.0..5.0).contains(&gx) || !(0.0..7.0).contains(&gy) {
        return false;
    }
    (g[gy as usize] >> (4 - gx as usize)) & 1 == 1
}

// ---------------------------------------------------------------- иконки

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    // отслеживаемые баффы
    HealCut,
    DoubleDamage,
    CityShield,
    // обманки в том же ряду
    Heal,
    ArmorUp,
    Haste,
    Poison,
    // свои скиллы
    Skill(u8),
}

type Px = [f32; 3];

fn mix(a: Px, b: Px, t: f32) -> Px {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Цвет иконки в точке (u, v) ∈ [0,1]².
fn icon_px(icon: Icon, u: f32, v: f32) -> Px {
    let (x, y) = (u - 0.5, v - 0.5);
    let border = !(0.07..=0.93).contains(&u) || !(0.07..=0.93).contains(&v);
    if border {
        return [182.0, 176.0, 150.0];
    }
    let cross = |w: f32| (x.abs() < w && y.abs() < 0.32) || (y.abs() < w && x.abs() < 0.32);
    match icon {
        Icon::HealCut => {
            let slash = ((x + y).abs() / std::f32::consts::SQRT_2) < 0.06;
            if slash {
                [20.0, 10.0, 10.0]
            } else if cross(0.1) {
                [235.0, 225.0, 220.0]
            } else {
                [110.0, 22.0, 22.0]
            }
        }
        Icon::Heal => {
            if cross(0.1) {
                [235.0, 240.0, 230.0]
            } else {
                [24.0, 100.0, 30.0]
            }
        }
        Icon::DoubleDamage => {
            let d1 = ((x - y).abs() / std::f32::consts::SQRT_2) < 0.07;
            let d2 = ((x + y).abs() / std::f32::consts::SQRT_2) < 0.07;
            if (d1 || d2) && x.abs() < 0.33 {
                [250.0, 220.0, 70.0]
            } else {
                [160.0, 80.0, 12.0]
            }
        }
        Icon::CityShield | Icon::ArmorUp => {
            let top = y > -0.3 && y < 0.05 && x.abs() < 0.28;
            let tip = (0.05..0.36).contains(&y) && x.abs() < 0.28 * (0.36 - y) / 0.31;
            let shape = if icon == Icon::CityShield { top || tip } else { x.abs() < 0.25 && y.abs() < 0.25 };
            let emblem = icon == Icon::CityShield && x.abs() < 0.05 && y > -0.2 && y < 0.2;
            if emblem {
                [30.0, 40.0, 90.0]
            } else if shape {
                [150.0, 190.0, 240.0]
            } else {
                [25.0, 45.0, 125.0]
            }
        }
        Icon::Haste => {
            let ch = |cx: f32| ((x - cx) - (0.25 - y.abs()) * 0.6).abs() < 0.06;
            if (ch(-0.12) || ch(0.12)) && y.abs() < 0.28 {
                [240.0, 200.0, 250.0]
            } else {
                [90.0, 30.0, 120.0]
            }
        }
        Icon::Poison => {
            let r = (x * x + y * y).sqrt();
            if (r - 0.22).abs() < 0.07 {
                [170.0, 240.0, 60.0]
            } else {
                [40.0, 70.0, 20.0]
            }
        }
        Icon::Skill(k) => {
            let base: Px = match k % 4 {
                0 => [200.0, 120.0, 40.0],
                1 => [60.0, 160.0, 220.0],
                2 => [220.0, 70.0, 160.0],
                _ => [120.0, 200.0, 90.0],
            };
            let r = (x * x + y * y).sqrt();
            let star = r < 0.18 + 0.12 * ((y.atan2(x) * (3.0 + k as f32)).cos()).abs();
            if star {
                mix(base, [255.0, 250.0, 235.0], 0.6)
            } else {
                mix(base, [20.0, 20.0, 30.0], (r * 1.6).min(0.8))
            }
        }
    }
}

/// Угол от 12 часов по часовой, 0..1.
fn clock_frac(u: f32, v: f32) -> f32 {
    let (dx, dy) = (u - 0.5, 0.5 - v);
    let mut a = dx.atan2(dy);
    if a < 0.0 {
        a += std::f32::consts::TAU;
    }
    a / std::f32::consts::TAU
}

// ---------------------------------------------------------------- сценарий

pub const FEED_LINE_S: f64 = 5.0;
pub const FEED_MAX_LINES: usize = 5;

#[derive(Debug, Clone)]
pub struct BuffSpan {
    pub icon: Icon,
    /// Момент наложения (может быть < 0: бафф уже висит, когда трекер запустили).
    pub start: f64,
    pub duration: f64,
}

#[derive(Debug, Clone)]
pub struct AlertLine {
    pub start: f64,
    /// Куски строки с цветом.
    pub parts: Vec<(String, Px)>,
}

#[derive(Debug, Clone)]
pub struct SkillUse {
    pub cell: u8,
    pub start: f64,
    pub cooldown: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Scenario {
    pub duration_s: f64,
    pub fps: f64,
    pub buffs: Vec<BuffSpan>,
    pub alerts: Vec<AlertLine>,
    pub skills: Vec<SkillUse>,
    /// Разметка: (триггер, секунда). Пишется в `expected.toml`.
    pub expected: Vec<(String, f64)>,
}

const NAME: Px = [250.0, 170.0, 70.0];
const WHITE: Px = [235.0, 235.0, 235.0];
const SKILL: Px = [250.0, 230.0, 90.0];
const RED: Px = [250.0, 80.0, 70.0];

pub fn used(name: &str, skill: &str, at: f64) -> AlertLine {
    AlertLine { start: at, parts: vec![(format!("{name} "), NAME), ("USED ".into(), WHITE), (skill.into(), SKILL)] }
}

pub fn boss(at: f64) -> AlertLine {
    AlertLine { start: at, parts: vec![("WORLD BOSS HAS APPEARED".into(), RED)] }
}

pub fn killed(a: &str, b: &str, at: f64) -> AlertLine {
    AlertLine { start: at, parts: vec![(format!("{a} "), NAME), ("KILLED ".into(), WHITE), (b.into(), NAME)] }
}

/// Отслеживаемая фраза для `enemy_used_x`.
pub const TRACKED_SKILL: &str = "FROST NOVA";

/// Две минуты GvG: всё, что трекер должен поймать, плюс обманки и случаи для локаута.
pub fn standard() -> Scenario {
    let mut s = Scenario { duration_s: 120.0, fps: 5.0, ..Default::default() };
    let e = |t: &str, at: f64| (t.to_string(), at);

    // Обманки в ряду баффов: висят почти всё время и переезжают.
    s.buffs.push(BuffSpan { icon: Icon::Haste, start: -10.0, duration: 200.0 });
    s.buffs.push(BuffSpan { icon: Icon::Heal, start: 2.0, duration: 30.0 });
    s.buffs.push(BuffSpan { icon: Icon::Poison, start: 15.0, duration: 12.0 });
    s.buffs.push(BuffSpan { icon: Icon::ArmorUp, start: 33.0, duration: 50.0 });
    s.buffs.push(BuffSpan { icon: Icon::Heal, start: 90.0, duration: 25.0 });

    // Отслеживаемые баффы.
    s.buffs.push(BuffSpan { icon: Icon::CityShield, start: -36.0, duration: 90.0 }); // уже висит на 40 %
    s.expected.push(e("city_shield", 0.0));
    s.buffs.push(BuffSpan { icon: Icon::HealCut, start: 6.0, duration: 45.0 });
    s.expected.push(e("enemy_heal_cut", 6.0));
    s.buffs.push(BuffSpan { icon: Icon::DoubleDamage, start: 22.0, duration: 60.0 });
    s.expected.push(e("enemy_double_damage", 22.0));
    s.buffs.push(BuffSpan { icon: Icon::HealCut, start: 70.0, duration: 45.0 });
    s.expected.push(e("enemy_heal_cut", 70.0));

    // Лента оповещений.
    s.alerts.push(killed("NAGIBATOR", "KUROMI", 3.0));
    s.alerts.push(used("KUROMI", TRACKED_SKILL, 12.0));
    s.expected.push(e("enemy_used_x", 12.0));
    s.alerts.push(used("BOB", "FIRE WALL", 14.0)); // тот же «USED», другой скилл
    s.alerts.push(used("ALEKSANDROVICH", TRACKED_SKILL, 25.0)); // внутри локаута 30 с: молчим
    s.alerts.push(used("ZED", "FROST ARMOR", 33.0)); // начинается так же, как «FROST NOVA»
    s.alerts.push(boss(40.0));
    s.expected.push(e("boss_spawn", 40.0));
    s.alerts.push(killed("ZED", "BOB", 41.0));
    s.alerts.push(used("LI", TRACKED_SKILL, 58.0));
    s.expected.push(e("enemy_used_x", 58.0));
    s.alerts.push(used("KUROMI", "FIRE WALL", 59.0));
    s.alerts.push(used("NAGIBATOR", "STORM", 60.0));
    s.alerts.push(killed("LI", "ZED", 61.0));
    s.alerts.push(used("BOB", "HEAL", 62.0));
    s.alerts.push(boss(100.0)); // внутри локаута 120 с
    s.alerts.push(used("VERYLONGNICKNAME", TRACKED_SKILL, 105.0));
    s.expected.push(e("enemy_used_x", 105.0));

    // Свои скиллы: ячейка 2 = my_skill_1, остальные ячейки тоже жмутся.
    for (cell, at, cd) in [(2, 30.0, 20.0), (0, 31.0, 8.0), (2, 55.0, 20.0), (4, 56.0, 30.0), (2, 95.0, 20.0)] {
        s.skills.push(SkillUse { cell, start: at, cooldown: cd });
    }
    s.expected.push(e("my_skill_1", 30.0));
    s.expected.push(e("my_skill_1", 55.0));
    s.expected.push(e("my_skill_1", 95.0));
    s
}

impl Scenario {
    pub fn frames(&self) -> usize {
        (self.duration_s * self.fps).round() as usize
    }

    pub fn expected_toml(&self) -> String {
        let mut out = String::from("# Разметка синтетического сценария: когда каждое событие появилось на экране.\n");
        for (t, at) in &self.expected {
            out.push_str(&format!("\n[[event]]\ntrigger = \"{t}\"\nat_s = {at:.1}\n"));
        }
        out
    }

    fn active_buffs(&self, t: f64) -> Vec<(&BuffSpan, f32)> {
        let mut v: Vec<_> = self
            .buffs
            .iter()
            .filter(|b| t >= b.start && t < b.start + b.duration)
            .map(|b| (b, ((t - b.start) / b.duration) as f32))
            .collect();
        v.sort_by(|a, b| a.0.start.total_cmp(&b.0.start));
        v
    }

    /// Строки ленты снизу вверх (новая внизу).
    fn feed(&self, t: f64) -> Vec<&AlertLine> {
        let mut v: Vec<_> = self.alerts.iter().filter(|a| t >= a.start && t < a.start + FEED_LINE_S).collect();
        v.sort_by(|a, b| b.start.total_cmp(&a.start));
        v.truncate(FEED_MAX_LINES);
        v
    }

    /// Доля оставшегося отката ячейки (0 — готова).
    fn skill_remaining(&self, cell: u8, t: f64) -> Option<(f32, f64)> {
        self.skills
            .iter()
            .filter(|s| s.cell == cell && t >= s.start && t < s.start + s.cooldown)
            .map(|s| (1.0 - ((t - s.start) / s.cooldown) as f32, s.start + s.cooldown - t))
            .next()
    }
}

// ---------------------------------------------------------------- рендер

#[derive(Debug, Clone, Copy)]
pub struct RenderCfg {
    pub width: u32,
    pub height: u32,
    pub ui_scale: f32,
    /// σ гауссова шума в единицах яркости 0..255.
    pub noise: f32,
    pub jpeg: Option<u8>,
    pub seed: u64,
}

impl RenderCfg {
    pub fn clean(width: u32, height: u32) -> Self {
        Self { width, height, ui_scale: 1.0, noise: 0.0, jpeg: None, seed: 1 }
    }
    /// Опорный кадр, с которого снимаются эталоны.
    pub fn reference() -> Self {
        Self::clean(2560, 1440)
    }
    /// Пиксели на «пиксель» HUD в 1440p.
    fn k(&self) -> f32 {
        self.height as f32 / 1440.0 * self.ui_scale
    }
    pub fn label(&self) -> String {
        let mut s = format!("{}p", self.height);
        if (self.ui_scale - 1.0).abs() > 1e-3 {
            s += &format!(" ui×{}", self.ui_scale);
        }
        if self.noise > 0.0 {
            s += &format!(" σ{}", self.noise);
        }
        if let Some(q) = self.jpeg {
            s += &format!(" jpeg{q}");
        }
        s
    }
}

/// Прямоугольник в пикселях кадра (float).
#[derive(Debug, Clone, Copy, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn roi(&self, cfg: &RenderCfg) -> [f32; 4] {
        let (w, h) = (cfg.width as f32, cfg.height as f32);
        [self.x / w, self.y / h, (self.x + self.w) / w, (self.y + self.h) / h]
    }
    fn pad(&self, p: f32) -> Rect {
        Rect { x: self.x - p, y: self.y - p, w: self.w + 2.0 * p, h: self.h + 2.0 * p }
    }
}

pub struct Geometry {
    pub feed_box: Rect,
    pub buff_row: Rect,
    pub icon: f32,
    pub icon_gap: f32,
    pub cell: f32,
    pub cell_gap: f32,
    pub skill_bar: Rect,
    pub glyph: f32,
}

impl Geometry {
    pub fn new(cfg: &RenderCfg) -> Self {
        let (w, h, k) = (cfg.width as f32, cfg.height as f32, cfg.k());
        let cell = 52.0 * k;
        let cell_gap = 8.0 * k;
        Self {
            feed_box: Rect { x: 0.02 * w, y: 0.62 * h, w: 0.28 * w, h: 0.16 * h },
            buff_row: Rect { x: 0.40 * w, y: 0.80 * h, w: 0.20 * w, h: 0.06 * h },
            icon: 36.0 * k,
            icon_gap: 6.0 * k,
            cell,
            cell_gap,
            skill_bar: Rect { x: 0.40 * w - 6.0 * k, y: 0.92 * h - 6.0 * k, w: 6.0 * (cell + cell_gap) + 4.0 * k, h: cell + 12.0 * k },
            glyph: 2.0 * k,
        }
    }

    pub fn icon_rect(&self, slot: usize) -> Rect {
        let x = self.buff_row.x + 0.025 * self.buff_row.w + slot as f32 * (self.icon + self.icon_gap);
        let y = self.buff_row.y + (self.buff_row.h - self.icon) / 2.0;
        Rect { x, y, w: self.icon, h: self.icon }
    }

    pub fn cell_rect(&self, cell: u8) -> Rect {
        Rect {
            x: self.skill_bar.x + 6.0 * self.glyph / 2.0 + cell as f32 * (self.cell + self.cell_gap),
            y: self.skill_bar.y + 6.0 * self.glyph / 2.0,
            w: self.cell,
            h: self.cell,
        }
    }

    /// Левый верх строки ленты `slot` (0 — нижняя).
    fn line_origin(&self, slot: usize) -> (f32, f32) {
        let lh = 11.0 * self.glyph;
        let x = self.feed_box.x + 0.02 * self.feed_box.w;
        let y = self.feed_box.y + self.feed_box.h - 0.06 * self.feed_box.h - (slot as f32 + 1.0) * lh;
        (x, y)
    }
}

/// Фон «мира»: текстура из value noise, камера по ней ездит.
struct World {
    w: u32,
    h: u32,
    px: Vec<[u8; 3]>,
}

impl World {
    const PAD_X: u32 = 600;
    const PAD_Y: u32 = 300;

    fn new(cfg: &RenderCfg) -> Self {
        let (w, h) = (cfg.width + Self::PAD_X, cfg.height + Self::PAD_Y);
        let mut rng = Rng::new(cfg.seed ^ 0xBEEF);
        let cell = (cfg.height as f32 / 12.0).max(8.0);
        let gw = (w as f32 / cell) as usize + 2;
        let gh = (h as f32 / cell) as usize + 2;
        let grid: Vec<[f32; 3]> = (0..gw * gh)
            .map(|_| {
                let l = 30.0 + 110.0 * rng.f32();
                [l * (0.7 + 0.5 * rng.f32()), l * (0.8 + 0.4 * rng.f32()), l * (0.6 + 0.4 * rng.f32())]
            })
            .collect();
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / cell, y as f32 / cell);
                let (ix, iy) = (fx as usize, fy as usize);
                let (tx, ty) = (fx - ix as f32, fy - iy as f32);
                let g = |a: usize, b: usize| grid[b * gw + a];
                let top = mix(g(ix, iy), g(ix + 1, iy), tx);
                let bot = mix(g(ix, iy + 1), g(ix + 1, iy + 1), tx);
                let c = mix(top, bot, ty);
                px.push([c[0] as u8, c[1] as u8, c[2] as u8]);
            }
        }
        Self { w, h, px }
    }
}

pub struct Renderer {
    pub cfg: RenderCfg,
    pub geo: Geometry,
    world: World,
    gauss: Vec<f32>,
}

/// Буфер кадра во float, чтобы смешивать без потерь.
struct Canvas {
    w: u32,
    h: u32,
    px: Vec<Px>,
}

impl Canvas {
    fn blend(&mut self, x: u32, y: u32, c: Px, a: f32) {
        if x < self.w && y < self.h && a > 0.0 {
            let p = &mut self.px[(y * self.w + x) as usize];
            *p = mix(*p, c, a.min(1.0));
        }
    }

    /// Процедурная заливка прямоугольника с суперсэмплингом `ss`×`ss`.
    /// `f(u, v)` возвращает цвет и непрозрачность в точке (u, v) ∈ [0,1]².
    fn draw(&mut self, r: Rect, ss: u32, f: impl Fn(f32, f32) -> Option<(Px, f32)>) {
        let (x0, y0) = (r.x.floor().max(0.0) as u32, r.y.floor().max(0.0) as u32);
        let (x1, y1) = ((r.x + r.w).ceil().min(self.w as f32) as u32, (r.y + r.h).ceil().min(self.h as f32) as u32);
        let n = (ss * ss) as f32;
        for py in y0..y1 {
            for px in x0..x1 {
                let (mut acc, mut alpha) = ([0.0f32; 3], 0.0f32);
                for sy in 0..ss {
                    for sx in 0..ss {
                        let fx = px as f32 + (sx as f32 + 0.5) / ss as f32;
                        let fy = py as f32 + (sy as f32 + 0.5) / ss as f32;
                        let (u, v) = ((fx - r.x) / r.w, (fy - r.y) / r.h);
                        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                            continue;
                        }
                        if let Some((c, a)) = f(u, v) {
                            for i in 0..3 {
                                acc[i] += c[i] * a;
                            }
                            alpha += a;
                        }
                    }
                }
                if alpha > 0.0 {
                    let c = [acc[0] / alpha, acc[1] / alpha, acc[2] / alpha];
                    self.blend(px, py, c, alpha / n);
                }
            }
        }
    }

    /// Текст шрифтом 5×7 с тенью; возвращает рамку каждого куска.
    fn text(&mut self, x: f32, y: f32, g: f32, parts: &[(String, Px)]) -> Vec<Rect> {
        let mut rects = Vec::new();
        let mut cx = x;
        for (s, color) in parts {
            let start = cx;
            for ch in s.chars() {
                let gl = glyph(ch);
                let cell = Rect { x: cx, y, w: 5.0 * g, h: 7.0 * g };
                if ch != ' ' {
                    // тень на g вправо-вниз
                    let sh = Rect { x: cx + g * 0.7, y: y + g * 0.7, ..cell };
                    self.draw(sh, 3, |u, v| glyph_on(&gl, u * 5.0, v * 7.0).then_some(([0.0; 3], 0.7)));
                    self.draw(cell, 3, |u, v| glyph_on(&gl, u * 5.0, v * 7.0).then_some((*color, 1.0)));
                }
                cx += 6.0 * g;
            }
            // пробел в конце куска в рамку не входит
            let trimmed = s.trim_end().chars().count() as f32;
            rects.push(Rect { x: start, y, w: trimmed * 6.0 * g - g, h: 7.0 * g });
        }
        rects
    }
}

impl Renderer {
    pub fn new(cfg: RenderCfg) -> Self {
        Self { geo: Geometry::new(&cfg), world: World::new(&cfg), gauss: gauss_table(), cfg }
    }

    fn canvas(&self, t: f64) -> Canvas {
        let (w, h) = (self.cfg.width, self.cfg.height);
        // камера: едет вправо и качается по вертикали
        let ox = ((t * 37.0) as u32) % World::PAD_X;
        let oy = ((t * 0.4).sin() * 0.5 + 0.5) as f32 * (World::PAD_Y - 1) as f32;
        let oy = oy as u32;
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            let row = ((y + oy) * self.world.w + ox) as usize;
            for x in 0..w as usize {
                let c = self.world.px[row + x];
                px.push([c[0] as f32, c[1] as f32, c[2] as f32]);
            }
        }
        Canvas { w, h, px }
    }

    /// Чистый кадр сценария в момент `t` (без шума и сжатия).
    fn draw_hud(&self, c: &mut Canvas, sc: &Scenario, t: f64) -> Vec<(String, Rect)> {
        let geo = &self.geo;
        let mut marks = Vec::new();

        // Лента оповещений: полупрозрачная подложка, сквозь неё видно мир.
        c.draw(geo.feed_box, 1, |_, _| Some(([8.0, 8.0, 14.0], 0.55)));
        for (slot, line) in sc.feed(t).into_iter().enumerate() {
            let (x, y) = geo.line_origin(slot);
            let age = t - line.start;
            // последние полсекунды строка гаснет
            let fade = if age > FEED_LINE_S - 0.5 { ((FEED_LINE_S - age) / 0.5) as f32 } else { 1.0 };
            let parts: Vec<(String, Px)> =
                line.parts.iter().map(|(s, col)| (s.clone(), mix([20.0, 20.0, 26.0], *col, fade))).collect();
            let rects = c.text(x, y, geo.glyph, &parts);
            for (i, (s, _)) in line.parts.iter().enumerate() {
                marks.push((s.trim().to_string(), rects[i]));
            }
            // «USED FROST NOVA» целиком — постоянная часть фразы
            if line.parts.len() == 3 {
                let (a, b) = (rects[1], rects[2]);
                marks.push((format!("{} {}", line.parts[1].0.trim(), line.parts[2].0.trim()), Rect { w: b.x + b.w - a.x, ..a }));
            }
        }

        // Ряд баффов поверх мира.
        for (slot, (b, elapsed)) in sc.active_buffs(t).into_iter().enumerate() {
            let r = geo.icon_rect(slot);
            c.draw(r, 3, |u, v| {
                let mut p = icon_px(b.icon, u, v);
                if clock_frac(u, v) < elapsed {
                    p = [p[0] * 0.38, p[1] * 0.38, p[2] * 0.38];
                }
                Some((p, 1.0))
            });
            marks.push((format!("{:?}", b.icon), r));
        }

        // Панель скиллов.
        c.draw(geo.skill_bar, 1, |_, _| Some(([18.0, 18.0, 22.0], 0.92)));
        for cell in 0..6u8 {
            let r = geo.cell_rect(cell);
            let cd = sc.skill_remaining(cell, t);
            c.draw(r, 2, |u, v| {
                let mut p = icon_px(Icon::Skill(cell), u, v);
                if let Some((rem, _)) = cd {
                    // тень отката: оставшаяся доля, уходит по часовой
                    if clock_frac(u, v) >= 1.0 - rem {
                        p = [p[0] * 0.33, p[1] * 0.33, p[2] * 0.33];
                    }
                }
                Some((p, 1.0))
            });
            if let Some((_, left)) = cd {
                let txt = format!("{}", left.ceil() as u32);
                let g = geo.glyph * 1.2;
                let tw = txt.len() as f32 * 6.0 * g - g;
                c.text(r.x + (r.w - tw) / 2.0, r.y + (r.h - 7.0 * g) / 2.0, g, &[(txt, [255.0, 255.0, 255.0])]);
            }
            marks.push((format!("cell{cell}"), r));
        }
        marks
    }

    pub fn render(&self, sc: &Scenario, t: f64, frame_no: u64) -> RgbaImage {
        let mut c = self.canvas(t);
        self.draw_hud(&mut c, sc, t);
        self.finish(c, frame_no)
    }

    fn finish(&self, c: Canvas, frame_no: u64) -> RgbaImage {
        let mut rng = Rng::new(self.cfg.seed.wrapping_add(frame_no.wrapping_mul(7919)));
        let sigma = self.cfg.noise;
        let mask = self.gauss.len() - 1;
        let mut rgb = RgbImage::new(c.w, c.h);
        for (i, p) in rgb.pixels_mut().enumerate() {
            let s = c.px[i];
            if sigma > 0.0 {
                let r = rng.next_u64();
                let n = |sh: u32| self.gauss[((r >> sh) as usize) & mask] * sigma;
                *p = Rgb([(s[0] + n(0)).clamp(0.0, 255.0) as u8, (s[1] + n(16)).clamp(0.0, 255.0) as u8, (s[2] + n(32)).clamp(0.0, 255.0) as u8]);
            } else {
                *p = Rgb([s[0] as u8, s[1] as u8, s[2] as u8]);
            }
        }
        if let Some(q) = self.cfg.jpeg {
            let mut buf = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, q).encode_image(&rgb).unwrap();
            rgb = image::load_from_memory(&buf).unwrap().into_rgb8();
        }
        image::DynamicImage::ImageRgb8(rgb).into_rgba8()
    }

    /// Чистый кадр и рамки нарисованного — для снятия эталонов и подсчёта зон.
    pub fn render_marked(&self, sc: &Scenario, t: f64) -> (RgbaImage, Vec<(String, Rect)>) {
        let mut c = self.canvas(t);
        let marks = self.draw_hud(&mut c, sc, t);
        (self.finish(c, 0), marks)
    }
}

// ---------------------------------------------------------------- профиль

/// Сцена для калибровки: всё отслеживаемое видно одновременно.
pub fn calibration_scene() -> Scenario {
    Scenario {
        duration_s: 1.0,
        fps: 1.0,
        buffs: vec![
            BuffSpan { icon: Icon::Haste, start: -1.0, duration: 10.0 },
            BuffSpan { icon: Icon::HealCut, start: 0.0, duration: 1000.0 },
            BuffSpan { icon: Icon::DoubleDamage, start: 0.0, duration: 1000.0 },
            BuffSpan { icon: Icon::CityShield, start: 0.0, duration: 1000.0 },
        ],
        alerts: vec![boss(0.0), used("KUROMI", TRACKED_SKILL, 0.0)],
        skills: vec![],
        expected: vec![],
    }
}

fn crop(img: &RgbaImage, r: Rect) -> GrayImage {
    let (x, y) = (r.x.floor().max(0.0) as u32, r.y.floor().max(0.0) as u32);
    let (x2, y2) = ((r.x + r.w).ceil() as u32, (r.y + r.h).ceil() as u32);
    let sub = image::imageops::crop_imm(img, x, y, x2 - x, y2 - y).to_image();
    image::DynamicImage::ImageRgba8(sub).into_luma8()
}

fn find(marks: &[(String, Rect)], name: &str) -> Rect {
    marks.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("на кадре нет {name}")).1
}

/// Снимает эталоны с опорного кадра 2560×1440 в `dir/templates/` под именами из примера пака.
/// Иконки баффов режутся без рамки (внутренняя часть), фраза — «USED FROST NOVA» целиком.
pub fn write_templates(dir: &Path) {
    let r = Renderer::new(RenderCfg::reference());
    let (img, marks) = r.render_marked(&calibration_scene(), 0.0);
    let tdir = dir.join("templates");
    std::fs::create_dir_all(&tdir).unwrap();
    let inner = |r: Rect| r.pad(-0.1 * r.w);
    let save = |name: &str, g: GrayImage| g.save(tdir.join(name)).unwrap();
    save("heal_cut.png", crop(&img, inner(find(&marks, "HealCut"))));
    save("double_damage.png", crop(&img, inner(find(&marks, "DoubleDamage"))));
    save("city_shield.png", crop(&img, inner(find(&marks, "CityShield"))));
    save("boss_spawn.png", crop(&img, find(&marks, "WORLD BOSS HAS APPEARED").pad(1.0)));
    save("used_x.png", crop(&img, find(&marks, &format!("USED {TRACKED_SKILL}")).pad(1.0)));
    save("my_skill_1_ready.png", crop(&img, find(&marks, "cell2")));
}

/// Раскладка под конкретное разрешение: зоны из геометрии, масштаб — подбором, как в калибровке.
pub fn layout_toml(cfg: &RenderCfg, scales: &[(&str, f32)]) -> String {
    let g = Geometry::new(cfg);
    let feed = g.feed_box.roi(cfg);
    let row = g.buff_row.roi(cfg);
    let cell = g.cell_rect(2).roi(cfg);
    let sc = |id: &str| scales.iter().find(|(t, _)| *t == id).map(|s| s.1).unwrap_or(1.0);
    let f = |r: [f32; 4]| format!("[{:.5}, {:.5}, {:.5}, {:.5}]", r[0], r[1], r[2], r[3]);
    let mut s = format!("[layout]\nresolution = [{}, {}]\nui_scale = {}\n", cfg.width, cfg.height, cfg.ui_scale);
    for (id, roi) in [
        ("boss_spawn", feed),
        ("enemy_used_x", feed),
        ("enemy_heal_cut", row),
        ("enemy_double_damage", row),
        ("city_shield", row),
        ("my_skill_1", cell),
    ] {
        s += &format!("\n[[zone]]\ntrigger = \"{id}\"\nroi = {}\nscale = {:.3}\n", f(roi), sc(id));
    }
    s
}
