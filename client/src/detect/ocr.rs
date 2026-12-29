//! Встроенный Windows OCR (`Windows.Media.Ocr`) для полупрозрачных текстовых алертов HUD.
//!
//! Текстовые баннеры («City Protection», «Desperate Surge», «Morale», «You Got a Problem»,
//! «has appeared! Rush to battle») рисуются поверх движущегося 3D-мира, поэтому ZNCC по
//! сырым пикселям проседает на чужих разрешениях и при смене фона. Встроенный OCR Windows
//! работает за ~20–30 мс без внешних моделей и независимо от масштаба HUD.
//!
//! Общий кэш (`SharedOcrCache`) гарантирует, что для всех алертов с одной ROI OCR вызывается
//! ровно один раз на кадр.

use super::{Detection, Detector};
use crate::config::BannerTint;
use image::{GrayImage, RgbaImage};
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;

/// Кэш результата OCR на один кадр/зону, чтобы 6–7 алертов в одной полосе не гоняли OCR повторно.
#[derive(Default)]
pub struct SharedOcrCache {
    #[cfg(windows)]
    inner: Mutex<Option<CachedRead>>,
}

#[cfg(windows)]
struct CachedRead {
    fingerprint: u64,
    text: String,
    red_banner: bool,
}

impl SharedOcrCache {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

/// Нормализация текста OCR: нижний регистр, удаление лишней пунктуации и двойных пробелов.
pub fn normalize_ocr_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = match ch {
            '’' | '‘' | '`' => '\'',
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            c if c.is_alphanumeric() => c.to_lowercase().next().unwrap_or(c),
            _ => ' ',
        };
        if mapped == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

/// Проверяет совпадение текста OCR с одним из шаблонов.
/// Устойчиво к артефактам OCR (слипшиеся/разорванные пробелы вроде `invinci ble`
/// или `reduct jon` вместо `reduction` на сжатых 504p/720p видео):
/// 1) точный substring по нормализованным словам;
/// 2) точный substring в безпробельной форме;
/// 3) нечёткое совпадение (расстояние Левенштейна по скользящему окну, до 1–2 опечаток).
pub fn matches_any_pattern(ocr_text: &str, patterns: &[String]) -> bool {
    if ocr_text.is_empty() || patterns.is_empty() {
        return false;
    }
    let norm = normalize_ocr_text(ocr_text);
    if norm.is_empty() {
        return false;
    }
    let compact: Vec<char> = norm.chars().filter(|c| !c.is_whitespace()).collect();
    for pat in patterns {
        let p_norm = normalize_ocr_text(pat);
        if p_norm.is_empty() {
            continue;
        }
        if norm.contains(&p_norm) {
            return true;
        }
        let p_compact: Vec<char> = p_norm.chars().filter(|c| !c.is_whitespace()).collect();
        if p_compact.len() < 8 {
            continue;
        }
        if contains_slice(&compact, &p_compact) {
            return true;
        }
        let max_edits = if p_compact.len() >= 11 { 2 } else { 1 };
        if fuzzy_substring_match(&compact, &p_compact, max_edits) {
            return true;
        }
    }
    false
}

fn contains_slice(haystack: &[char], needle: &[char]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Полуглобальное расстояние Левенштейна: ищет, встречается ли `needle` внутри `haystack`
/// с числом вставок/удалений/замен не больше `max_edits`.
fn fuzzy_substring_match(haystack: &[char], needle: &[char], max_edits: usize) -> bool {
    let m = needle.len();
    let n = haystack.len();
    if m == 0 || n + max_edits < m {
        return false;
    }
    let mut prev: Vec<usize> = vec![0; n + 1];
    let mut curr: Vec<usize> = vec![0; n + 1];
    for i in 1..=m {
        curr[0] = i;
        let nc = needle[i - 1];
        for j in 1..=n {
            let cost = usize::from(nc != haystack[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev.into_iter().any(|d| d <= max_edits)
}

/// Определяет, имеет ли полоса баннера в зоне заметный красный оттенок (вражеский баннер
/// вроде `Enemy Desperate Surge` против нейтрального/сине-серого союзного баннера).
/// Анализирует не-текстовые пиксели (яркость < 160) в центральной полосе зоны.
pub fn is_red_banner_strip(zone: &RgbaImage) -> bool {
    let (w, h) = zone.dimensions();
    if w == 0 || h == 0 {
        return false;
    }
    // Средняя горизонтальная полоса, где лежит сам баннер.
    let y0 = h / 4;
    let y1 = (h * 3 / 4).max(y0 + 1);
    let x0 = w / 5;
    let x1 = (w * 4 / 5).max(x0 + 1);

    let mut sum_rg = 0.0_f64;
    let mut sum_rb = 0.0_f64;
    let mut red_px = 0_u64;
    let mut count = 0_u64;

    for y in (y0..y1).step_by(2) {
        for x in (x0..x1).step_by(2) {
            let p = zone.get_pixel(x, y);
            let r = p[0] as f64;
            let g = p[1] as f64;
            let b = p[2] as f64;
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            if luma < 160.0 {
                sum_rg += r - g;
                sum_rb += r - b;
                if p[0] > p[2].saturating_add(24) && p[0] > p[1].saturating_add(18) {
                    red_px += 1;
                }
                count += 1;
            }
        }
    }
    if count == 0 {
        return false;
    }
    let mean_rg = sum_rg / count as f64;
    let mean_rb = sum_rb / count as f64;
    let red_frac = red_px as f64 / count as f64;
    (mean_rg >= 8.0 && mean_rb >= 4.0) || red_frac >= 0.18
}

/// Инвертирует и растягивает зелёный канал для OCR по красным вражеским баннерам:
/// у красной подложки высокий R и низкий G, а у белого и золотого текста высокий G,
/// поэтому в зелёном канале буквы становятся чёткими тёмными на светлом фоне.
pub fn green_contrast_rgba(zone: &RgbaImage) -> RgbaImage {
    let (w, h) = zone.dimensions();
    let mut out = RgbaImage::new(w, h);
    for (x, y, p) in zone.enumerate_pixels() {
        let g = p[1] as i32;
        let v = (255 - ((g - 70) * 255 / 150)).clamp(0, 255) as u8;
        out.put_pixel(x, y, image::Rgba([v, v, v, 255]));
    }
    out
}

/// Быстрый отпечаток зоны (FNV-1a по 256 точкам) для кэширования OCR в пределах одного кадра.
#[cfg(windows)]
fn zone_fingerprint(zone: &RgbaImage) -> u64 {
    let (w, h) = zone.dimensions();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ ((w as u64) << 32) ^ (h as u64);
    let sx = (w / 16).max(1);
    let sy = (h / 16).max(1);
    for y in (0..h).step_by(sy as usize) {
        for x in (0..w).step_by(sx as usize) {
            let p = zone.get_pixel(x, y);
            let v = u32::from_le_bytes(p.0) as u64;
            hash ^= v;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

#[cfg(windows)]
mod win_ocr {
    use image::imageops::FilterType;
    use image::RgbaImage;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;

    pub fn is_available() -> bool {
        create_engine().is_ok()
    }

    fn create_engine() -> windows::core::Result<OcrEngine> {
        if let Ok(lang) = Language::CreateLanguage(&HSTRING::from("en-US")) {
            if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                return Ok(engine);
            }
        }
        OcrEngine::TryCreateFromUserProfileLanguages()
    }

    /// Распознаёт текст на RGBA-вырезке зоны баннера (с 2× апскейлом для мелкого HUD-шрифта).
    pub fn recognize_rgba(zone: &RgbaImage) -> Option<String> {
        let engine = create_engine().ok()?;
        let (w, h) = zone.dimensions();
        if w < 16 || h < 8 {
            return None;
        }
        // Мелкий шрифт 1080p (~16–22 px) распознаётся гораздо точнее после 2× увеличения.
        let upscaled = if h < 200 {
            image::imageops::resize(zone, w * 2, h * 2, FilterType::CatmullRom)
        } else {
            zone.clone()
        };
        let (uw, uh) = upscaled.dimensions();
        let ibuf = CryptographicBuffer::CreateFromByteArray(upscaled.as_raw()).ok()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &ibuf,
            BitmapPixelFormat::Rgba8,
            uw as i32,
            uh as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .ok()?;
        let result = engine.RecognizeAsync(&bitmap).ok()?.get().ok()?;
        let text = result.Text().ok()?.to_string();
        Some(text)
    }
}

/// Доступен ли нативный OCR на этой системе.
pub fn is_available() -> bool {
    #[cfg(windows)]
    {
        win_ocr::is_available()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Детектор текстовых алертов на базе встроенного OCR с общим кэшем на кадр
/// и запасным ZNCC-детектором на случай недоступности OCR.
pub struct OcrAlertDetector {
    id: String,
    patterns: Vec<String>,
    exclude_patterns: Vec<String>,
    banner_tint: Option<BannerTint>,
    cache: Arc<SharedOcrCache>,
    fallback: Box<dyn Detector>,
}

impl OcrAlertDetector {
    pub fn new(
        id: impl Into<String>,
        patterns: Vec<String>,
        exclude_patterns: Vec<String>,
        banner_tint: Option<BannerTint>,
        cache: Arc<SharedOcrCache>,
        fallback: Box<dyn Detector>,
    ) -> Self {
        Self {
            id: id.into(),
            patterns,
            exclude_patterns,
            banner_tint,
            cache,
            fallback,
        }
    }

    fn read_cached(&self, zone: &RgbaImage) -> Option<(String, bool)> {
        #[cfg(not(windows))]
        {
            let _ = zone;
            None
        }
        #[cfg(windows)]
        {
            let fp = zone_fingerprint(zone);
            if let Ok(guard) = self.cache.inner.lock() {
                if let Some(hit) = guard.as_ref() {
                    if hit.fingerprint == fp {
                        return Some((hit.text.clone(), hit.red_banner));
                    }
                }
            }
            let red_banner = is_red_banner_strip(zone);
            let mut text = win_ocr::recognize_rgba(zone)?;
            // На красной подложке или при плотном боевом шуме (метки/эффекты поверх баннера)
            // доп. проход по зелёному каналу резко повышает контраст белого и золотого текста.
            // На пустых кадрах без текста и без красного баннера второй проход пропускается.
            if red_banner || !text.trim().is_empty() {
                let enhanced = green_contrast_rgba(zone);
                if let Some(alt) = win_ocr::recognize_rgba(&enhanced) {
                    if !alt.trim().is_empty() {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(&alt);
                    }
                }
            }
            tracing::debug!(red_banner, text = %text, "ocr alert zone");
            if let Ok(mut guard) = self.cache.inner.lock() {
                *guard = Some(CachedRead {
                    fingerprint: fp,
                    text: text.clone(),
                    red_banner,
                });
            }
            Some((text, red_banner))
        }
    }
}

impl Detector for OcrAlertDetector {
    fn trigger_id(&self) -> &str {
        &self.id
    }

    fn detect(&mut self, zone: &GrayImage) -> Detection {
        self.fallback.detect(zone)
    }

    fn detect_rgba(&mut self, zone: &RgbaImage) -> Detection {
        if let Some((text, red_banner)) = self.read_cached(zone) {
            if matches_any_pattern(&text, &self.patterns)
                && !matches_any_pattern(&text, &self.exclude_patterns)
            {
                let tint_ok = match self.banner_tint {
                    None => true,
                    Some(BannerTint::Red) => red_banner,
                    Some(BannerTint::Neutral) => !red_banner,
                };
                if tint_ok {
                    return Detection {
                        confidence: 0.98,
                        location: None,
                        elapsed_frac: None,
                    };
                }
            }
            return Detection::default();
        }
        self.fallback.detect_rgba(zone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn pattern_matching_handles_real_ocr_glitches_and_avoids_false_positives() {
        let zeal = vec![
            "morale is full".into(),
            "boosts entire faction".into(),
            "faction's morale".into(),
        ];
        assert!(matches_any_pattern(
            "'4• Shu • Morale is full of fighting spirit",
            &zeal
        ));
        assert!(matches_any_pattern(
            "• Shu • boosts entire faction's morale. Morale are J nvincible.",
            &zeal
        ));
        assert!(!matches_any_pattern("Dölo dominates the match!", &zeal));

        let cp = vec!["city protection".into(), "invincible for 20".into()];
        assert!(matches_any_pattern(
            "ZhenZhu has triggered command skill City Protection. Bulwark and Goose are invinci ble for 20s.",
            &cp
        ));
        assert!(!matches_any_pattern(
            "Zhuxie Gule will appearin 1 minute, defeat him to gain bonus.",
            &cp
        ));

        let ds = vec!["desperate surge".into(), "healing reduction".into()];
        assert!(matches_any_pattern(
            "• Shu • has triggered commandskill Desperate Surge. All enemies suffera 60% healing reduction for 15s.",
            &ds
        ));
        // Реальный шум OCR на сжатом 504p кадре YouTube (Pawster vs Elysium 7:43).
        assert!(matches_any_pattern(
            "All healing reduct jon for ? 56. Pigeonwarrioc'ha",
            &ds
        ));
        // Реальный шум OCR на красном баннере после зелёного канала (Pawster vs Trinity 4:24).
        assert!(matches_any_pattern(
            "has tr:ggpred command skill nesperate Sarge. Alt enemies suffer a 60%: hea ng reducttnn for t",
            &ds
        ));
        assert!(!matches_any_pattern(
            "Fierce and unstoppable, Illeina is on a killing spree!",
            &ds
        ));

        let bulwark = vec!["you got a problem".into(), "bulwark takes double".into()];
        assert!(matches_any_pattern(
            "• Shus. has giggered command skill You Cota Problem?. Enemy Bulwark takes double damage for IOS.",
            &bulwark
        ));
        assert!(matches_any_pattern("You Cota Problem?", &bulwark));

        // Реальный шум OCR поверх ряда иконок баффов (Pawster vs WhereTurksMeet Attack 6:15).
        let hp = vec!["hair pulling".into(), "goose takes double".into()];
        assert!(matches_any_pattern(
            "t s BiggV8c%nYndiklliHair pull! né. 51c damage for Os.",
            &hp
        ));
        assert!(!matches_any_pattern(
            "Jummyy finished off Guardian Goose.",
            &hp
        ));
        // Реальный шум OCR поверх боевых меток (Pawster vs ChineseName 7:20, green-contrast pass).
        assert!(matches_any_pattern("and.c Invinci bJc for 20s.", &cp));

        // Исключение аутпостов (`ocr_exclude`) из `boss_spawn`.
        let boss = vec!["rush to battle".into(), "has appeared".into()];
        let boss_excl = vec!["outpost".into(), "xuanyuan cult".into()];
        let outpost_msg =
            "Xuanyuan Cult Outpost (Lower Way) has appeared! Rush to battle immediately!";
        let outpost_noisy =
            "Xuanyuan Cu1t 0utpost (Lower Way) has appeared! Rush to battle immediately!";
        let real_boss = "13BUM Bao has appeared! Rush to battle immediately!";
        assert!(matches_any_pattern(outpost_msg, &boss));
        assert!(matches_any_pattern(outpost_msg, &boss_excl));
        assert!(matches_any_pattern(outpost_noisy, &boss_excl));
        assert!(matches_any_pattern(real_boss, &boss));
        assert!(!matches_any_pattern(real_boss, &boss_excl));
    }

    #[test]
    fn green_contrast_separates_gold_text_from_red_banner() {
        let mut img = RgbaImage::from_pixel(4, 2, Rgba([150, 50, 55, 255])); // красный фон
        img.put_pixel(1, 0, Rgba([235, 200, 90, 255])); // золотой текст
        let out = green_contrast_rgba(&img);
        assert_eq!(out.get_pixel(0, 0)[0], 255); // фон стал белым
        assert!(out.get_pixel(1, 0)[0] < 40); // золотой текст стал чёрным
    }

    #[test]
    fn banner_tint_distinguishes_red_enemy_vs_neutral_ally_strip() {
        let red_strip = RgbaImage::from_pixel(120, 40, Rgba([100, 68, 72, 255]));
        let neutral_strip = RgbaImage::from_pixel(120, 40, Rgba([88, 92, 104, 255]));
        assert!(is_red_banner_strip(&red_strip));
        assert!(!is_red_banner_strip(&neutral_strip));
    }
}
