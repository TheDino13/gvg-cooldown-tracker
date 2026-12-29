//! Поиск эталона скольжением по зоне.
//!
//! Иконка баффа может встать в любую позицию ряда, а «использовал X» сдвигается по строке
//! из-за разной длины имени, поэтому эталон ищется по всей зоне, а не в одной точке.
//!
//! Два счёта:
//! - [`Method::Zncc`] (по умолчанию) — NCC с вычитанием среднего, аналог `TM_CCOEFF_NORMED`.
//!   Не зависит ни от яркости, ни от контраста окна, а на «пустом» фоне даёт около нуля.
//! - [`Method::Ncc`] — `CrossCorrelationNormalized` из imageproc, без вычитания среднего.
//!   Прогон на синтетике (tests/synthetic.rs) показал, что на тёмном HUD она даёт 0,90–0,96
//!   на чужих иконках и строках, то есть порог ничего не отделяет: 4 пропуска и 6 ложных
//!   за минуту. У ZNCC фон и чужое ≤ 0,6 (у похожих иконок до 0,83).
//!
//! Большие эталоны (строка оповещения) ищутся пирамидой: грубый проход по уменьшенной
//! зоне, затем уточнение лучших мест в полном разрешении. 1440p, 6 триггеров: ~50 мс на
//! кадр против ~1,4 с у прямого перебора imageproc.

use super::{curtain, Detection, Detector};
use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, RgbaImage};
use imageproc::template_matching::{find_extremes, match_template, MatchTemplateMethod};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    Ncc,
    #[default]
    Zncc,
}

/// Лучшее совпадение эталона в зоне: (счёт 0..1, левый верхний угол).
pub fn best_match(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    best_match_with(zone, tpl, Method::default())
}

pub fn best_match_with(zone: &GrayImage, tpl: &GrayImage, method: Method) -> (f32, (u32, u32)) {
    Matcher::new(tpl.clone(), method).find(zone)
}

/// Сырая NCC без вычитания среднего. Оставлена для эксперимента `examples/ncc_risk.rs`,
/// который сравнивал её с zero-mean NCC на реальных скриншотах из `data/`.
pub fn best_match_raw(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    best_match_with(zone, tpl, Method::Ncc)
}

/// Zero-mean NCC (аналог OpenCV `TM_CCOEFF_NORMED`), используется по умолчанию.
pub fn best_match_zero_mean(zone: &GrayImage, tpl: &GrayImage) -> (f32, (u32, u32)) {
    best_match_with(zone, tpl, Method::Zncc)
}

/// Эталон, подготовленный один раз: среднее вычтено, грубая копия для пирамиды посчитана.
pub struct Matcher {
    tpl: GrayImage,
    method: Method,
    full: Prepared,
    /// Во сколько раз уменьшены зона и эталон на грубом проходе (1 — без пирамиды).
    factor: u32,
    coarse: Option<Prepared>,
    /// Три вертикальные полосы эталона для проверки найденного места (см. [`Matcher::find`]).
    strips: Vec<(usize, Prepared)>,
}

/// На сколько вертикальных полос режется эталон при проверке.
pub const STRIPS: usize = 3;

/// Минимальная сторона эталона на грубом проходе: мельче узор разваливается.
const COARSE_MIN_SIDE: u32 = 6;
/// Сколько лучших мест грубого прохода уточнять в полном разрешении.
const COARSE_CANDIDATES: usize = 6;

impl Matcher {
    pub fn new(tpl: GrayImage, method: Method) -> Self {
        let factor = (tpl.width().min(tpl.height()) / COARSE_MIN_SIDE).clamp(1, 4);
        let coarse = (factor > 1).then(|| Prepared::new(&shrink(&tpl, factor)));
        let strips = if tpl.width() as usize >= STRIPS * 4 {
            let w = tpl.width() as usize / STRIPS;
            (0..STRIPS)
                .map(|i| {
                    let x = i * w;
                    let sw = if i == STRIPS - 1 { tpl.width() as usize - x } else { w };
                    (x, Prepared::new(&image::imageops::crop_imm(&tpl, x as u32, 0, sw as u32, tpl.height()).to_image()))
                })
                .collect()
        } else {
            Vec::new()
        };
        Self { full: Prepared::new(&tpl), tpl, method, factor, coarse, strips }
    }

    pub fn template(&self) -> &GrayImage {
        &self.tpl
    }

    pub fn find(&self, zone: &GrayImage) -> (f32, (u32, u32)) {
        let tpl = &self.tpl;
        if tpl.width() > zone.width() || tpl.height() > zone.height() || tpl.width() == 0 || tpl.height() == 0 {
            return (0.0, (0, 0));
        }
        match self.method {
            Method::Ncc => {
                let scores = match_template(zone, tpl, MatchTemplateMethod::CrossCorrelationNormalized);
                let ext = find_extremes(&scores);
                (ext.max_value.clamp(0.0, 1.0), ext.max_value_location)
            }
            Method::Zncc => {
                let (score, loc) = self.find_zncc(zone);
                (self.verify(zone, score, loc), loc)
            }
        }
    }

    /// Счёт места = худший из общего и трёх полос. Строка «ZED USED FROST ARMOR» совпадает
    /// с эталоном «USED FROST NOVA» целиком на 0,87 (11 из 15 знаков общие), но правая треть
    /// («NOVA» против «ARMO») — нет. Так же иконка, похожая только частью, не проходит.
    fn verify(&self, zone: &GrayImage, score: f32, loc: (u32, u32)) -> f32 {
        if self.strips.is_empty() || score <= 0.0 {
            return score;
        }
        let z = Integral::new(&image::imageops::crop_imm(zone, loc.0, loc.1, self.tpl.width(), self.tpl.height()).to_image());
        self.strips.iter().map(|(x, p)| z.best(p, *x..=*x, 0..=0).0).fold(score, f32::min)
    }

    fn find_zncc(&self, zone: &GrayImage) -> (f32, (u32, u32)) {
        let z = Integral::new(zone);
        let (zw, zh) = (zone.width() as usize, zone.height() as usize);
        let (tw, th) = (self.full.w, self.full.h);
        let Some(coarse) = &self.coarse else {
            return z.best(&self.full, 0..=zw - tw, 0..=zh - th);
        };
        // Грубый проход по уменьшенной зоне: кандидаты — локальные максимумы.
        let f = self.factor as usize;
        let small = shrink(zone, self.factor);
        if coarse.w > small.width() as usize || coarse.h > small.height() as usize {
            return z.best(&self.full, 0..=zw - tw, 0..=zh - th);
        }
        let zs = Integral::new(&small);
        let (sw, sh) = (small.width() as usize - coarse.w + 1, small.height() as usize - coarse.h + 1);
        let mut map = vec![0f32; sw * sh];
        zs.scan(coarse, 0..=sw - 1, 0..=sh - 1, |x, y, v| map[y * sw + x] = v);
        let mut cands: Vec<(f32, usize, usize)> = Vec::new();
        let r = (coarse.w.min(coarse.h) / 2).max(1);
        for y in 0..sh {
            for x in 0..sw {
                let v = map[y * sw + x];
                if v <= 0.0 {
                    continue;
                }
                let is_peak = (y.saturating_sub(r)..(y + r + 1).min(sh))
                    .all(|yy| (x.saturating_sub(r)..(x + r + 1).min(sw)).all(|xx| map[yy * sw + xx] <= v));
                if is_peak {
                    cands.push((v, x, y));
                }
            }
        }
        cands.sort_by(|a, b| b.0.total_cmp(&a.0));
        cands.truncate(COARSE_CANDIDATES);
        // Уточнение в полном разрешении вокруг каждого кандидата.
        let mut best = (0f32, (0u32, 0u32));
        for (_, cx, cy) in cands {
            let (x0, y0) = ((cx * f).saturating_sub(f), (cy * f).saturating_sub(f));
            let (x1, y1) = ((cx * f + f).min(zw - tw), (cy * f + f).min(zh - th));
            if x0 > x1 || y0 > y1 {
                continue;
            }
            let b = z.best(&self.full, x0..=x1, y0..=y1);
            if b.0 > best.0 {
                best = b;
            }
        }
        best
    }
}

/// Уменьшение в `f` раз усреднением.
fn shrink(img: &GrayImage, f: u32) -> GrayImage {
    let (w, h) = ((img.width() / f).max(1), (img.height() / f).max(1));
    GrayImage::from_fn(w, h, |x, y| {
        let mut s = 0u32;
        for j in 0..f {
            for i in 0..f {
                s += img.get_pixel((x * f + i).min(img.width() - 1), (y * f + j).min(img.height() - 1))[0] as u32;
            }
        }
        image::Luma([(s / (f * f)) as u8])
    })
}

/// Эталон минус среднее и его норма.
struct Prepared {
    w: usize,
    h: usize,
    n: f64,
    t: Vec<f32>,
    norm: f64,
}

impl Prepared {
    fn new(tpl: &GrayImage) -> Self {
        let (w, h) = (tpl.width() as usize, tpl.height() as usize);
        let n = (w * h) as f64;
        let mean = tpl.pixels().map(|p| p[0] as f64).sum::<f64>() / n.max(1.0);
        let t: Vec<f32> = tpl.pixels().map(|p| (p[0] as f64 - mean) as f32).collect();
        let norm = t.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>().sqrt();
        Self { w, h, n, t, norm }
    }
}

/// Зона во float с интегральными изображениями суммы и суммы квадратов.
struct Integral {
    w: usize,
    z: Vec<f32>,
    s1: Vec<f64>,
    s2: Vec<f64>,
}

impl Integral {
    fn new(zone: &GrayImage) -> Self {
        let (zw, zh) = (zone.width() as usize, zone.height() as usize);
        let z: Vec<f32> = zone.pixels().map(|p| p[0] as f32).collect();
        let iw = zw + 1;
        let mut s1 = vec![0f64; iw * (zh + 1)];
        let mut s2 = vec![0f64; iw * (zh + 1)];
        for y in 0..zh {
            let (mut r1, mut r2) = (0f64, 0f64);
            for x in 0..zw {
                let v = z[y * zw + x] as f64;
                r1 += v;
                r2 += v * v;
                s1[(y + 1) * iw + x + 1] = s1[y * iw + x + 1] + r1;
                s2[(y + 1) * iw + x + 1] = s2[y * iw + x + 1] + r2;
            }
        }
        Self { w: zw, z, s1, s2 }
    }

    /// ZNCC во всех позициях диапазона; плоское окно (однотонная подложка) пропускается.
    fn scan(
        &self,
        t: &Prepared,
        xs: std::ops::RangeInclusive<usize>,
        ys: std::ops::RangeInclusive<usize>,
        mut visit: impl FnMut(usize, usize, f32),
    ) {
        if t.norm < 1e-3 {
            return;
        }
        let iw = self.w + 1;
        let rect = |s: &[f64], x: usize, y: usize| {
            s[(y + t.h) * iw + x + t.w] - s[y * iw + x + t.w] - s[(y + t.h) * iw + x] + s[y * iw + x]
        };
        for y in ys {
            for x in xs.clone() {
                let sum = rect(&self.s1, x, y);
                let var = rect(&self.s2, x, y) - sum * sum / t.n;
                if var <= 1e-6 * t.n {
                    continue;
                }
                let mut num = 0f32;
                for j in 0..t.h {
                    let row = (y + j) * self.w + x;
                    let zr = &self.z[row..row + t.w];
                    let tr = &t.t[j * t.w..(j + 1) * t.w];
                    num += zr.iter().zip(tr).map(|(a, b)| a * b).sum::<f32>();
                }
                visit(x, y, (num as f64 / (var.sqrt() * t.norm)) as f32);
            }
        }
    }

    fn best(&self, t: &Prepared, xs: std::ops::RangeInclusive<usize>, ys: std::ops::RangeInclusive<usize>) -> (f32, (u32, u32)) {
        let mut best = (0f32, (0u32, 0u32));
        self.scan(t, xs, ys, |x, y, v| {
            if v > best.0 {
                best = (v.min(1.0), (x as u32, y as u32));
            }
        });
        best
    }
}

pub fn rescale(img: &GrayImage, scale: f32) -> GrayImage {
    if (scale - 1.0).abs() < 1e-3 {
        return img.clone();
    }
    let w = ((img.width() as f32 * scale).round() as u32).max(1);
    let h = ((img.height() as f32 * scale).round() as u32).max(1);
    image::imageops::resize(img, w, h, FilterType::Triangle)
}

pub fn rescale_rgba(img: &RgbaImage, scale: f32) -> RgbaImage {
    if (scale - 1.0).abs() < 1e-3 {
        return img.clone();
    }
    let w = ((img.width() as f32 * scale).round() as u32).max(1);
    let h = ((img.height() as f32 * scale).round() as u32).max(1);
    image::imageops::resize(img, w, h, FilterType::Triangle)
}

/// Нормированное сходство цветности (chroma cosine similarity) между найденным участком
/// и цветным эталоном. Инвариантно к затемнению (шторке), но уверенно различает иконки
/// с одинаковой формой и разным цветом (например, зелёный крест vs красный heal cut,
/// золотой vs красный баннер Desperate Surge).
///
/// Возвращает `None`, если сам эталон почти бесцветный (серый/чёрно-белый).
pub fn chroma_similarity(zone: &RgbaImage, loc: (u32, u32), tpl: &RgbaImage) -> Option<f32> {
    let (tw, th) = tpl.dimensions();
    if tw == 0 || th == 0 || loc.0 + tw > zone.width() || loc.1 + th > zone.height() {
        return None;
    }
    let mut dot = 0.0_f64;
    let mut norm_t = 0.0_f64;
    let mut norm_z = 0.0_f64;
    let mut colorful_pixels = 0_u64;
    let total = (tw as u64) * (th as u64);

    for y in 0..th {
        for x in 0..tw {
            let tp = tpl.get_pixel(x, y);
            let zp = zone.get_pixel(loc.0 + x, loc.1 + y);
            let t_max = tp[0].max(tp[1]).max(tp[2]);
            let t_min = tp[0].min(tp[1]).min(tp[2]);
            if t_max - t_min >= 18 {
                colorful_pixels += 1;
            }
            let t_mean = (tp[0] as f64 + tp[1] as f64 + tp[2] as f64) / 3.0;
            let z_mean = (zp[0] as f64 + zp[1] as f64 + zp[2] as f64) / 3.0;
            let (tr, tg, tb) = (tp[0] as f64 - t_mean, tp[1] as f64 - t_mean, tp[2] as f64 - t_mean);
            let (zr, zg, zb) = (zp[0] as f64 - z_mean, zp[1] as f64 - z_mean, zp[2] as f64 - z_mean);
            dot += tr * zr + tg * zg + tb * zb;
            norm_t += tr * tr + tg * tg + tb * tb;
            norm_z += zr * zr + zg * zg + zb * zb;
        }
    }
    // Если цветных пикселей в эталоне < 5% (например, синтетический серый шаблон),
    // цветовую проверку не применяем.
    if colorful_pixels * 20 < total || norm_t < 1e-3 {
        return None;
    }
    if norm_z < 1e-3 {
        return Some(0.0);
    }
    Some((dot / (norm_t.sqrt() * norm_z.sqrt())).clamp(-1.0, 1.0) as f32)
}

/// Подбор масштаба при калибровке: 0,5–1,5 с шагом 0,05. Результат пишется в раскладку,
/// на каждом кадре не перебирается. Диапазон шире, чем 0,8–1,25 из документа: пак общий
/// на гильдию, и эталон, снятый в 1440p, у офицера с 1080p ложится на масштаб 0,75.
pub fn best_scale(zone: &GrayImage, tpl: &GrayImage) -> (f32, f32) {
    let mut best = (1.0, 0.0);
    for i in 0..=20 {
        let s = 0.50 + 0.05 * i as f32;
        let (score, _) = best_match(zone, &rescale(tpl, s));
        if score > best.1 {
            best = (s, score);
        }
    }
    best
}

pub struct NccDetector {
    id: String,
    method: Method,
    /// Основной эталон, а для баффа ещё и копии со шторкой 1/16 … 15/16.
    matchers: Vec<Matcher>,
    /// Для баффа: «свежая» иконка без шторки, для чтения остатка.
    fresh: Option<GrayImage>,
    /// Опциональный цветной эталон для проверки цветности (отсекает похожие серые иконки).
    color_tpl: Option<RgbaImage>,
}

/// Шагов шторки в наборе эталонов баффа (генерируются оба направления: CW и CCW).
pub const CURTAIN_VARIANTS: u32 = 12;
/// Минимальное косинусное сходство цветности, ниже которого итоговый счёт штрафуется.
pub const MIN_CHROMA_SIMILARITY: f32 = 0.50;

impl NccDetector {
    pub fn new(id: &str, tpl: GrayImage) -> Self {
        Self {
            id: id.to_string(),
            method: Method::default(),
            matchers: vec![Matcher::new(tpl, Method::default())],
            fresh: None,
            color_tpl: None,
        }
    }

    pub fn with_color_template(mut self, tpl: RgbaImage) -> Self {
        self.color_tpl = Some(tpl);
        self
    }

    pub fn with_method(mut self, method: Method) -> Self {
        self.method = method;
        self.matchers = self.matchers.iter().map(|m| Matcher::new(m.template().clone(), method)).collect();
        self
    }

    /// Бафф: читать остаток по шторке и искать иконку с учётом шторки.
    ///
    /// Прогон на синтетике показал: иконка под шторкой на 40–80 % совпадает с чистым эталоном
    /// только на 0,75–0,80, то есть трекер, запущенный посреди баффа, его не видит, а под конец
    /// (иконка темнеет почти целиком, ZNCC к этому нечувствительна) ловит его заново. Поэтому
    /// к эталону добавляются копии с затемнённым сектором 1/16 … 15/16, счёт — лучший из них.
    pub fn with_curtain(mut self, fresh: GrayImage) -> Self {
        let base = self.matchers[0].template().clone();
        for k in 1..CURTAIN_VARIANTS {
            let frac = k as f32 / CURTAIN_VARIANTS as f32;
            self.matchers.push(Matcher::new(curtain::apply(&base, frac), self.method));
            self.matchers.push(Matcher::new(curtain::apply_ccw(&base, frac), self.method));
        }
        self.fresh = Some(fresh);
        self
    }
}

impl Detector for NccDetector {
    fn trigger_id(&self) -> &str {
        &self.id
    }

    fn detect(&mut self, zone: &GrayImage) -> Detection {
        let (confidence, loc) =
            self.matchers.iter().map(|m| m.find(zone)).fold((0.0, (0, 0)), |best, m| if m.0 > best.0 { m } else { best });
        let elapsed_frac = self.fresh.as_ref().map(|fresh| curtain::read_at(zone, loc, fresh));
        Detection { confidence, location: Some(loc), elapsed_frac }
    }

    fn detect_rgba(&mut self, zone: &RgbaImage) -> Detection {
        let gray = DynamicImage::ImageRgba8(zone.clone()).into_luma8();
        let mut det = self.detect(&gray);
        if det.confidence > 0.0 {
            if let (Some(loc), Some(color_tpl)) = (det.location, &self.color_tpl) {
                if let Some(chroma) = chroma_similarity(zone, loc, color_tpl) {
                    if chroma < MIN_CHROMA_SIMILARITY {
                        det.confidence *= chroma.max(0.0);
                    }
                }
            }
        }
        det
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    /// Синтетическая «иконка»: шахматка 8×8, чтобы у NCC был узор.
    fn icon() -> GrayImage {
        GrayImage::from_fn(16, 16, |x, y| Luma([if (x / 4 + y / 4) % 2 == 0 { 230 } else { 40 }]))
    }

    #[test]
    fn finds_icon_anywhere_in_row() {
        let tpl = icon();
        let mut zone = GrayImage::from_pixel(120, 24, Luma([20]));
        image::imageops::overlay(&mut zone, &tpl, 77, 4);
        let (score, loc) = best_match(&zone, &tpl);
        assert!(score > 0.99, "score={score}");
        assert_eq!(loc, (77, 4));
    }

    #[test]
    fn zncc_ignores_flat_and_dark_zones() {
        let tpl = icon();
        // Тёмная однотонная зона: у старой NCC счёт высокий, у ZNCC ноль.
        let flat = GrayImage::from_pixel(60, 24, Luma([30]));
        assert_eq!(best_match_with(&flat, &tpl, Method::Zncc).0, 0.0);
        assert!(best_match_raw(&flat, &tpl).0 > 0.7, "сырая NCC на плоской зоне");
        // Иконка, затемнённая вдвое, находится так же уверенно.
        let mut zone = GrayImage::from_pixel(60, 24, Luma([10]));
        let dim = GrayImage::from_fn(16, 16, |x, y| Luma([tpl.get_pixel(x, y)[0] / 2]));
        image::imageops::overlay(&mut zone, &dim, 30, 3);
        let (s, loc) = best_match_with(&zone, &tpl, Method::Zncc);
        assert!(s > 0.99, "s={s}");
        assert_eq!(loc, (30, 3));
    }

    #[test]
    fn template_bigger_than_zone_is_zero() {
        let (s, _) = best_match(&GrayImage::new(8, 8), &icon());
        assert_eq!(s, 0.0);
    }

    #[test]
    fn chroma_verification_separates_red_and_green_lookalike_icons() {
        use image::Rgba;
        // Две иконки с одинаковым рисунком (одинаковая яркость), но разного цвета:
        // красный крест vs зелёный крест.
        let red_cross = RgbaImage::from_fn(20, 20, |x, y| {
            if (7..13).contains(&x) || (7..13).contains(&y) {
                Rgba([220, 40, 40, 255])
            } else {
                Rgba([24, 24, 28, 255])
            }
        });
        let green_cross = RgbaImage::from_fn(20, 20, |x, y| {
            if (7..13).contains(&x) || (7..13).contains(&y) {
                Rgba([40, 200, 50, 255])
            } else {
                Rgba([24, 24, 28, 255])
            }
        });
        let dim_red_cross = RgbaImage::from_fn(20, 20, |x, y| {
            let p = red_cross.get_pixel(x, y);
            Rgba([p[0] / 2, p[1] / 2, p[2] / 2, 255])
        });

        let tpl_gray = DynamicImage::ImageRgba8(red_cross.clone()).into_luma8();
        let mut det = NccDetector::new("heal_cut", tpl_gray).with_color_template(red_cross.clone());

        let hit = det.detect_rgba(&red_cross);
        let dim_hit = det.detect_rgba(&dim_red_cross);
        let miss = det.detect_rgba(&green_cross);

        assert!(hit.confidence > 0.95, "hit={}", hit.confidence);
        assert!(dim_hit.confidence > 0.95, "dim_hit={}", dim_hit.confidence);
        assert!(miss.confidence < 0.20, "green lookalike must be rejected, got {}", miss.confidence);
    }
}
