//! Наличие объектов Double Damage в верхнем HUD.
//!
//! Красная сторона может быть слева или справа. Внутренний слот занимает либо гусь,
//! либо первая башня: при появлении гуся все три башни сдвигаются наружу. Поэтому
//! сначала распознаём гуся по форме и цвету, затем выбираем правильный ряд башен.
//! Bulwark считается присутствующим, если хотя бы одна из трёх красных башен залита;
//! три пустые (чёрные внутри) башни и отсутствие самих башен скрывают чип.

use super::ncc::{Matcher, Method};
use crate::capture::Frame;
use crate::config::Roi;
use anyhow::{Context, Result};
use image::{DynamicImage, GrayImage, RgbaImage};

pub const GOOSE_TRIGGER: &str = "hair_pulling";
pub const BULWARK_TRIGGER: &str = "you_got_a_problem";

const REF_W: u32 = 1919;
const REF_H: u32 = 1079;
const GOOSE_MIN_SCORE: f32 = 0.42;
const TOWER_MIN_SCORE: f32 = 0.42;
const GOOSE_MIN_RED_FRAC: f32 = 0.12;
const TOWER_MIN_RED_FRAC: f32 = 0.08;
const MIN_SIDE_COLOR_DELTA: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HudPresence {
    pub goose: bool,
    pub bulwark: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudSide {
    Left,
    Right,
}

/// Диагностические Scores для проверки детектора на записи; в runtime не нужны.
#[derive(Debug, Clone)]
pub struct PresenceReport {
    pub presence: HudPresence,
    pub side: HudSide,
    pub goose_score: f32,
    pub goose_red_frac: f32,
    pub tower_scores: [f32; 3],
    pub tower_red_fracs: [f32; 3],
}

#[derive(Debug, Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

impl Rect {
    const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    fn search_around(self, dx: u32, dy: u32) -> Self {
        Self {
            x: self.x.saturating_sub(dx),
            y: self.y.saturating_sub(dy),
            w: self.w + dx * 2,
            h: self.h + dy * 2,
        }
    }
}

const GOOSE_ZONE_LEFT: Rect = Rect::new(735, 30, 130, 85);
const GOOSE_ZONE_RIGHT: Rect = Rect::new(1055, 30, 130, 85);

// Порядок слотов — от внешнего края панели к центру для левой стороны и наоборот
// для правой. Важно только соответствие слотам на кадре, не направление обхода.
const LEFT_INNER: [Rect; 3] = [
    Rect::new(705, 51, 30, 41),
    Rect::new(746, 51, 30, 41),
    Rect::new(786, 51, 31, 41),
];
const LEFT_OUTER: [Rect; 3] = [
    Rect::new(593, 51, 30, 41),
    Rect::new(634, 51, 30, 41),
    Rect::new(674, 51, 31, 41),
];
const RIGHT_INNER: [Rect; 3] = [
    Rect::new(1103, 51, 31, 41),
    Rect::new(1144, 51, 30, 41),
    Rect::new(1185, 51, 30, 41),
];
const RIGHT_OUTER: [Rect; 3] = [
    Rect::new(1215, 51, 31, 41),
    Rect::new(1256, 51, 30, 41),
    Rect::new(1297, 51, 30, 41),
];

pub struct PresenceEvaluator {
    goose: Matcher,
    tower: Matcher,
}

impl PresenceEvaluator {
    pub fn new() -> Result<Self> {
        let goose = load_embedded(include_bytes!("presence/goose.png"), "goose")?;
        let tower = load_embedded(include_bytes!("presence/tower.png"), "tower")?;
        Ok(Self {
            goose: Matcher::new(goose, Method::default()),
            tower: Matcher::new(tower, Method::default()),
        })
    }

    /// `None` — кадр слишком мал или цвет сторон неоднозначен; прежнее состояние
    /// в этом случае не перезаписывается. Исчезновение объекта на ясном HUD
    /// возвращает `Some` сразу, без debounce.
    pub fn evaluate(&self, frame: &Frame) -> Option<HudPresence> {
        self.evaluate_report(frame).map(|report| report.presence)
    }

    pub fn evaluate_report(&self, frame: &Frame) -> Option<PresenceReport> {
        if frame.width() < 480 || frame.height() < 270 {
            return None;
        }
        let left_color = side_color(frame, Roi([0.35, 0.0, 0.49, 0.04]));
        let right_color = side_color(frame, Roi([0.51, 0.0, 0.65, 0.04]));
        if (left_color - right_color).abs() < MIN_SIDE_COLOR_DELTA {
            return None;
        }
        let side = if left_color > right_color {
            HudSide::Left
        } else {
            HudSide::Right
        };
        Some(self.evaluate_side(frame, side))
    }

    fn evaluate_side(&self, frame: &Frame, side: HudSide) -> PresenceReport {
        let goose_zone_rect = match side {
            HudSide::Left => GOOSE_ZONE_LEFT,
            HudSide::Right => GOOSE_ZONE_RIGHT,
        };
        let goose_zone = crop_reference(frame, goose_zone_rect);
        let goose_gray = into_gray(goose_zone.clone());
        let (goose_score, goose_loc) = self.goose.find(&goose_gray);
        let (goose_w, goose_h) = self.goose.template().dimensions();
        let (goose_red_frac, goose_blue_frac) = color_fractions(
            &goose_zone,
            goose_loc.0,
            goose_loc.1,
            goose_w,
            goose_h,
        );
        let goose = goose_score >= GOOSE_MIN_SCORE
            && goose_red_frac >= GOOSE_MIN_RED_FRAC
            && goose_red_frac > goose_blue_frac;

        let slots = match (side, goose) {
            (HudSide::Left, false) => &LEFT_INNER,
            (HudSide::Left, true) => &LEFT_OUTER,
            (HudSide::Right, false) => &RIGHT_INNER,
            (HudSide::Right, true) => &RIGHT_OUTER,
        };
        let mut tower_scores = [0.0; 3];
        let mut tower_red_fracs = [0.0; 3];
        let mut bulwark = false;
        for (index, slot) in slots.iter().enumerate() {
            let zone = crop_reference(frame, slot.search_around(10, 6));
            let gray = into_gray(zone.clone());
            let (score, loc) = self.tower.find(&gray);
            tower_scores[index] = score;
            if score < TOWER_MIN_SCORE {
                continue;
            }
            // Центральная и нижняя заливка без белого контура и зубцов (HP башни
            // убывает сверху вниз, поэтому при ~10% HP красная полоса остаётся у основания).
            let (red_frac, blue_frac) = color_fractions(&zone, loc.0 + 8, loc.1 + 13, 15, 25);
            tower_red_fracs[index] = red_frac;
            if red_frac >= TOWER_MIN_RED_FRAC && red_frac > blue_frac {
                bulwark = true;
            }
        }

        PresenceReport {
            presence: HudPresence { goose, bulwark },
            side,
            goose_score,
            goose_red_frac,
            tower_scores,
            tower_red_fracs,
        }
    }
}

fn load_embedded(bytes: &[u8], name: &str) -> Result<GrayImage> {
    image::load_from_memory(bytes)
        .with_context(|| format!("встроенный presence-эталон {name}"))
        .map(|image| image.into_luma8())
}

fn into_gray(image: RgbaImage) -> GrayImage {
    DynamicImage::ImageRgba8(image).into_luma8()
}

/// Вырезает прямоугольник, заданный в координатах эталонного кадра 1919×1079,
/// и приводит его к этому же размеру. Так один эталон работает на Full HD, 2K
/// и при небольшом смещении HUD без полного resize всего кадра.
fn crop_reference(frame: &Frame, rect: Rect) -> RgbaImage {
    let roi = Roi([
        rect.x as f32 / REF_W as f32,
        rect.y as f32 / REF_H as f32,
        (rect.x + rect.w) as f32 / REF_W as f32,
        (rect.y + rect.h) as f32 / REF_H as f32,
    ]);
    let crop = frame.crop_rgba(&roi);
    if crop.width() == rect.w && crop.height() == rect.h {
        crop
    } else {
        image::imageops::resize(&crop, rect.w, rect.h, image::imageops::FilterType::Triangle)
    }
}

/// Среднее R−B верхней панели: у красной стороны положительное, у синей отрицательное.
fn side_color(frame: &Frame, roi: Roi) -> f32 {
    let crop = frame.crop_rgba(&roi);
    let mut sum = 0.0_f64;
    let mut count = 0_u64;
    for pixel in crop.pixels() {
        sum += pixel[0] as f64 - pixel[2] as f64;
        count += 1;
    }
    (sum / count.max(1) as f64) as f32
}

fn color_fractions(image: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> (f32, f32) {
    let crop = image::imageops::crop_imm(image, x, y, w, h).to_image();
    let mut red = 0_u32;
    let mut blue = 0_u32;
    let mut count = 0_u32;
    for pixel in crop.pixels() {
        let r = pixel[0] as i32;
        let g = pixel[1] as i32;
        let b = pixel[2] as i32;
        if r > 75 && r - g > 28 && r - b > 18 {
            red += 1;
        }
        if b > 75 && b - r > 25 && b - g > 5 {
            blue += 1;
        }
        count += 1;
    }
    let count = count.max(1) as f32;
    (red as f32 / count, blue as f32 / count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn data_file(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../data")
            .join(name)
    }

    fn frame(name: &str) -> Frame {
        Frame {
            image: image::open(data_file(name)).unwrap().into_rgba8(),
            captured_at: 0.0,
        }
    }

    #[test]
    fn matches_verified_positive_and_negative_hud_frames() {
        let evaluator = PresenceEvaluator::new().unwrap();
        let cases = [
            ("Screenshot_2026-12-16_220425.png", HudSide::Right, false, true),
            ("Screenshot_2026-12-16_220429.png", HudSide::Right, false, true),
            ("Screenshot_2026-12-16_221000.png", HudSide::Right, true, false),
            ("Screenshot_2026-12-16_221015.png", HudSide::Right, true, false),
            ("Screenshot_2026-12-16_221041.png", HudSide::Right, true, false),
            ("Screenshot_2026-12-16_221052.png", HudSide::Right, true, false),
            ("Screenshot_2026-12-16_221550.png", HudSide::Right, true, false),
            ("Screenshot_2026-12-16_222402.png", HudSide::Left, false, false),
            ("Screenshot_2026-12-16_235815.png", HudSide::Left, true, true),
            ("IMG_3086.png", HudSide::Left, true, false),
        ];
        if cases
            .iter()
            .any(|(name, _, _, _)| !data_file(name).exists())
        {
            eprintln!("skip: reference PNG data/ is not included in git");
            return;
        }
        for (name, side, goose, bulwark) in cases {
            let report = evaluator.evaluate_report(&frame(name)).unwrap();
            println!(
                "{name}: side={side:?} goose={} score={:.3} red={:.3} towers={:?} red={:?}",
                report.presence.goose,
                report.goose_score,
                report.goose_red_frac,
                report.tower_scores,
                report.tower_red_fracs,
            );
            assert_eq!(report.side, side, "{name}");
            assert_eq!(report.presence.goose, goose, "{name}");
            assert_eq!(report.presence.bulwark, bulwark, "{name}");
        }
    }

    #[test]
    fn blue_goose_does_not_count_as_red() {
        if !data_file("Screenshot_2026-12-16_221000.png").exists() {
            eprintln!("skip: reference PNG data/ is not included in git");
            return;
        }
        let evaluator = PresenceEvaluator::new().unwrap();
        let frame = frame("Screenshot_2026-12-16_221000.png");
        let blue = evaluator.evaluate_side(&frame, HudSide::Left);
        let red = evaluator.evaluate_side(&frame, HudSide::Right);
        assert!(!blue.presence.goose);
        assert!(red.presence.goose);
    }

    #[test]
    fn ambiguous_or_tiny_frame_keeps_presence_unknown() {
        let evaluator = PresenceEvaluator::new().unwrap();
        let flat = Frame {
            image: RgbaImage::from_pixel(1919, 1079, image::Rgba([80, 80, 80, 255])),
            captured_at: 0.0,
        };
        assert_eq!(evaluator.evaluate(&flat), None);
        let tiny = Frame {
            image: RgbaImage::new(320, 200),
            captured_at: 0.0,
        };
        assert_eq!(evaluator.evaluate(&tiny), None);
    }
}
