//! Остаток баффа по шторке.
//!
//! Шторка идёт по часовой. Найдя иконку, берём яркость в 36 точках на кольце внутри неё
//! (шаг 10°, от 12 часов по часовой) и сравниваем со свежим эталоном. Угол, где затемнение
//! обрывается, делённый на 360°, — прошедшая доля. `timer_s` — длительность ЭФФЕКТА,
//! нужная чтобы перевести долю в секунды; `cooldown_s` для этого не используется.

use image::GrayImage;

pub const RING_POINTS: usize = 36;
/// Радиус кольца в долях половины стороны иконки.
pub const RING_RADIUS: f32 = 0.6;
/// Точка считается затемнённой, если она темнее эталона в этой доле.
pub const DARK_RATIO: f32 = 0.75;

/// Точки кольца от 12 часов по часовой (y вниз).
pub fn ring_points(w: u32, h: u32) -> Vec<(u32, u32)> {
    let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
    let r = RING_RADIUS * cx.min(cy);
    (0..RING_POINTS)
        .map(|i| {
            let a = (i as f32 * 360.0 / RING_POINTS as f32).to_radians();
            let x = cx + r * a.sin();
            let y = cy - r * a.cos();
            (x.round() as u32, y.round() as u32)
        })
        .collect()
}

/// Во сколько раз шторка затемняет иконку (измерено на реальных кадрах игры: ~0,50).
pub const CURTAIN_DIM: f32 = 0.50;

/// Средняя яркость 3×3 вокруг точки: сдвиг найденной иконки на пиксель не ломает чтение.
fn mean3(img: &GrayImage, x: u32, y: u32) -> f32 {
    let (mut s, mut n) = (0f32, 0f32);
    for yy in y.saturating_sub(1)..=(y + 1).min(img.height() - 1) {
        for xx in x.saturating_sub(1)..=(x + 1).min(img.width() - 1) {
            s += img.get_pixel(xx, yy)[0] as f32;
            n += 1.0;
        }
    }
    s / n
}

/// Прошедшая доля отката 0..1 (поддерживает шторку как по часовой, так и против часовой).
///
/// Точка затемнена, если она темнее эталона в [`DARK_RATIO`]. Граница шторки — такое `k`, при
/// котором меньше всего несогласных точек (до `k` должны быть тёмные, после — светлые).
/// Перебираем оба направления от 12 часов (по часовой и против часовой) и берём то, где
/// меньше ошибок: в реальной игре бафф-шторка идёт против часовой (12 → 9 → 6 → 3 → 12),
/// а в синтетике — по часовой.
pub fn elapsed_fraction(icon: &GrayImage, fresh: &GrayImage) -> f32 {
    if icon.dimensions() != fresh.dimensions() || fresh.width() < 3 || fresh.height() < 3 {
        return 0.0;
    }
    let pts = ring_points(fresh.width(), fresh.height());
    let dark: Vec<bool> = pts.iter().map(|&(x, y)| mean3(icon, x, y) < mean3(fresh, x, y) * DARK_RATIO).collect();
    let best_for_order = |order: &[usize]| -> (usize, usize) {
        let mut errs = order.iter().filter(|&&idx| dark[idx]).count();
        let (mut best_k, mut best_err) = (0, errs);
        for (k, &idx) in order.iter().enumerate() {
            errs = if dark[idx] { errs - 1 } else { errs + 1 };
            if errs < best_err {
                best_err = errs;
                best_k = k + 1;
            }
        }
        (best_k, best_err)
    };
    let cw_order: Vec<usize> = (0..RING_POINTS).collect();
    let ccw_order: Vec<usize> = std::iter::once(0).chain((1..RING_POINTS).rev()).collect();
    let (cw_k, cw_err) = best_for_order(&cw_order);
    let (ccw_k, ccw_err) = best_for_order(&ccw_order);
    let best_k = if ccw_err < cw_err { ccw_k } else { cw_k };
    best_k as f32 / RING_POINTS as f32
}

/// Чтение шторки у найденной в зоне иконки.
pub fn read_at(zone: &GrayImage, loc: (u32, u32), fresh: &GrayImage) -> f32 {
    if loc.0 + fresh.width() > zone.width() || loc.1 + fresh.height() > zone.height() {
        return 0.0;
    }
    let icon = image::imageops::crop_imm(zone, loc.0, loc.1, fresh.width(), fresh.height()).to_image();
    elapsed_fraction(&icon, fresh)
}

/// Эталон с шторкой по часовой: сектор от 12 часов по часовой до `frac` затемнён в [`CURTAIN_DIM`].
pub fn apply(fresh: &GrayImage, frac: f32) -> GrayImage {
    apply_dir(fresh, frac, false)
}

/// Эталон с шторкой против часовой: сектор от 12 часов против часовой до `frac` затемнён в [`CURTAIN_DIM`].
pub fn apply_ccw(fresh: &GrayImage, frac: f32) -> GrayImage {
    apply_dir(fresh, frac, true)
}

fn apply_dir(fresh: &GrayImage, frac: f32, ccw: bool) -> GrayImage {
    let (cx, cy) = ((fresh.width() as f32 - 1.0) / 2.0, (fresh.height() as f32 - 1.0) / 2.0);
    GrayImage::from_fn(fresh.width(), fresh.height(), |x, y| {
        let dx = x as f32 - cx;
        let dy = cy - y as f32;
        let mut a = if ccw { (-dx).atan2(dy) } else { dx.atan2(dy) };
        if a < 0.0 {
            a += std::f32::consts::TAU;
        }
        let v = fresh.get_pixel(x, y)[0];
        image::Luma([if a / std::f32::consts::TAU < frac { (v as f32 * CURTAIN_DIM) as u8 } else { v }])
    })
}

/// Сколько секунд осталось, по доле со шторки и откату из пака.
pub fn remaining_s(elapsed_frac: f32, timer_s: f32) -> f32 {
    (1.0 - elapsed_frac.clamp(0.0, 1.0)) * timer_s
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    /// Иконка 40×40, где сектор от 12 часов по часовой до угла `deg` затемнён.
    fn icon_with_curtain(deg: f32) -> GrayImage {
        GrayImage::from_fn(40, 40, |x, y| {
            let (dx, dy) = (x as f32 - 19.5, 19.5 - y as f32);
            let mut a = dx.atan2(dy).to_degrees();
            if a < 0.0 {
                a += 360.0;
            }
            Luma([if a < deg { 60 } else { 200 }])
        })
    }

    #[test]
    fn reads_quarter_and_half() {
        let fresh = GrayImage::from_pixel(40, 40, Luma([200]));
        let q = elapsed_fraction(&icon_with_curtain(90.0), &fresh);
        let h = elapsed_fraction(&icon_with_curtain(180.0), &fresh);
        assert!((q - 0.25).abs() <= 1.0 / 36.0 + 1e-6, "q={q}");
        assert!((h - 0.5).abs() <= 1.0 / 36.0 + 1e-6, "h={h}");
        assert_eq!(elapsed_fraction(&fresh, &fresh), 0.0);
    }

    #[test]
    fn one_noisy_point_does_not_reset_reading() {
        let fresh = GrayImage::from_pixel(40, 40, Luma([200]));
        let mut icon = icon_with_curtain(180.0);
        // светлое пятно на 12 часах, где раньше обрывался подсчёт
        let (x, y) = ring_points(40, 40)[0];
        for yy in y - 1..=y + 1 {
            for xx in x - 1..=x + 1 {
                icon.put_pixel(xx, yy, Luma([200]));
            }
        }
        let h = elapsed_fraction(&icon, &fresh);
        assert!((h - 0.5).abs() <= 2.0 / 36.0 + 1e-6, "h={h}");
    }

    #[test]
    fn reads_counter_clockwise_curtain() {
        let fresh = GrayImage::from_pixel(40, 40, Luma([200]));
        let q = elapsed_fraction(&apply_ccw(&fresh, 0.25), &fresh);
        let h = elapsed_fraction(&apply_ccw(&fresh, 0.50), &fresh);
        let tq = elapsed_fraction(&apply_ccw(&fresh, 0.70), &fresh);
        assert!((q - 0.25).abs() <= 1.0 / 36.0 + 1e-6, "q={q}");
        assert!((h - 0.50).abs() <= 1.0 / 36.0 + 1e-6, "h={h}");
        assert!((tq - 0.70).abs() <= 1.0 / 36.0 + 1e-6, "tq={tq}");
    }

    #[test]
    fn remaining_seconds() {
        assert_eq!(remaining_s(0.25, 40.0), 30.0);
    }
}
