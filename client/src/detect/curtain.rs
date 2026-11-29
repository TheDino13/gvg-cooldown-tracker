//! Остаток баффа по шторке.
//!
//! Шторка идёт по часовой. Найдя иконку, берём яркость в 36 точках на кольце внутри неё
//! (шаг 10°, от 12 часов по часовой) и сравниваем со свежим эталоном. Угол, где затемнение
//! обрывается, делённый на 360°, — прошедшая доля. `timer_s` нужен только чтобы перевести
//! долю в секунды.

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

/// Прошедшая доля отката 0..1.
pub fn elapsed_fraction(icon: &GrayImage, fresh: &GrayImage) -> f32 {
    if icon.dimensions() != fresh.dimensions() {
        return 0.0;
    }
    let pts = ring_points(fresh.width(), fresh.height());
    let dark = |&(x, y): &(u32, u32)| {
        let cur = icon.get_pixel(x, y)[0] as f32;
        let ref_ = fresh.get_pixel(x, y)[0] as f32;
        cur < ref_ * DARK_RATIO
    };
    let run = pts.iter().take_while(|p| dark(p)).count();
    run as f32 / RING_POINTS as f32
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
    fn remaining_seconds() {
        assert_eq!(remaining_s(0.25, 40.0), 30.0);
    }
}
