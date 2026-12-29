//! Безопасный экспорт и импорт профиля/пака (`.gvgpack` JSON + base64 PNG, этап M3).
//!
//! Защита при импорте:
//! - лимит размера файла бандла (`MAX_BUNDLE_BYTES` = 16 МБ);
//! - лимит числа эталонов (`MAX_TEMPLATES` = 64) и размера каждого PNG (`MAX_TEMPLATE_BYTES` = 2 МБ);
//! - строгая проверка относительных путей (`templates/<name>.png`, без `..` и абсолютных путей);
//! - проверка сигнатуры PNG (`\x89PNG\r\n\x1a\n`) до записи на диск;
//! - валидация `pack.toml` и `layout.toml` до перезаписи файлов профиля.

use super::profile::validate_relative_asset_path;
use super::{Layout, Pack, Profile};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const BUNDLE_FORMAT_VERSION: u32 = 1;
pub const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_TEMPLATES: usize = 64;
pub const MAX_TEMPLATE_BYTES: usize = 2 * 1024 * 1024;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileBundle {
    pub format_version: u32,
    pub pack_toml: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_toml: Option<String>,
    /// Относительный путь (`templates/<file>.png`) -> base64-кодированный PNG.
    #[serde(default)]
    pub templates: BTreeMap<String, String>,
}

/// Экспортирует профиль (`pack.toml`, опционально `layout.toml`, и все PNG-эталоны/иконки)
/// в один переносимый файл `.gvgpack`.
pub fn export_profile(profile: &Profile, out_path: &Path, include_layout: bool) -> Result<usize> {
    profile.validate()?;
    let pack_toml = toml::to_string_pretty(&profile.pack)?;
    let layout_toml = if include_layout {
        Some(toml::to_string_pretty(&profile.layout)?)
    } else {
        None
    };

    let mut asset_paths = Vec::new();
    for t in &profile.pack.triggers {
        if let Some(p) = &t.template {
            asset_paths.push(p.clone());
        }
        if let Some(p) = &t.icon {
            asset_paths.push(p.clone());
        }
    }
    if include_layout {
        for z in &profile.layout.zones {
            if let Some(p) = &z.fresh_template {
                asset_paths.push(p.clone());
            }
        }
    }

    let mut templates = BTreeMap::new();
    for rel in asset_paths {
        validate_relative_asset_path(&rel)?;
        let normalized = normalize_rel_key(&rel)?;
        if templates.contains_key(&normalized) {
            continue;
        }
        let full = profile.safe_resolve_path(&rel)?;
        if !full.is_file() {
            continue;
        }
        let bytes = std::fs::read(&full)
            .with_context(|| format!("чтение эталона {}", full.display()))?;
        if bytes.len() > MAX_TEMPLATE_BYTES {
            bail!(
                "файл {} превышает лимит {} байт",
                rel.display(),
                MAX_TEMPLATE_BYTES
            );
        }
        templates.insert(normalized, encode_base64(&bytes));
    }

    let bundle = ProfileBundle {
        format_version: BUNDLE_FORMAT_VERSION,
        pack_toml,
        layout_toml,
        templates,
    };
    let count = bundle.templates.len();
    let json = serde_json::to_vec_pretty(&bundle)?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out_path, json).with_context(|| format!("запись {}", out_path.display()))?;
    Ok(count)
}

/// Импортирует `.gvgpack` в папку профиля `dest_dir`.
/// Если `import_layout == false` (или `layout_toml` отсутствует), личные зоны и настройки
/// overlay пользователя в `dest_dir/layout.toml` сохраняются нетронутыми.
pub fn import_profile(bundle_path: &Path, dest_dir: &Path, import_layout: bool) -> Result<Profile> {
    let meta = std::fs::metadata(bundle_path)
        .with_context(|| format!("файл {}", bundle_path.display()))?;
    if meta.len() > MAX_BUNDLE_BYTES {
        bail!(
            "файл профиля слишком большой ({} байт, лимит {})",
            meta.len(),
            MAX_BUNDLE_BYTES
        );
    }
    let text = std::fs::read_to_string(bundle_path)
        .with_context(|| format!("чтение {}", bundle_path.display()))?;
    let bundle: ProfileBundle =
        serde_json::from_str(&text).with_context(|| "разбор JSON-бандла .gvgpack")?;

    if bundle.format_version != BUNDLE_FORMAT_VERSION {
        bail!("неподдерживаемая версия формата бандла: {}", bundle.format_version);
    }
    if bundle.templates.len() > MAX_TEMPLATES {
        bail!(
            "слишком много эталонов в бандле ({}, лимит {})",
            bundle.templates.len(),
            MAX_TEMPLATES
        );
    }

    let pack: Pack = toml::from_str(&bundle.pack_toml).context("разбор pack.toml из бандла")?;
    let existing_layout = dest_dir.join("layout.toml");
    let layout: Layout = if import_layout {
        match &bundle.layout_toml {
            Some(raw) => toml::from_str::<Layout>(raw)
                .context("разбор layout.toml из бандла")?
                .sanitized(),
            None if existing_layout.is_file() => {
                toml::from_str::<Layout>(&std::fs::read_to_string(&existing_layout)?)?
                    .sanitized()
            }
            None => Layout::default(),
        }
    } else if existing_layout.is_file() {
        let mut prev =
            toml::from_str::<Layout>(&std::fs::read_to_string(&existing_layout)?)?.sanitized();
        // Удаляем зоны, ссылающиеся на триггеры, которых больше нет в новом паке.
        let valid_ids: std::collections::HashSet<&str> =
            pack.triggers.iter().map(|t| t.id.as_str()).collect();
        prev.zones.retain(|z| valid_ids.contains(z.trigger.as_str()));
        prev
    } else {
        Layout::default()
    };

    // Декодируем и валидируем все PNG до любых записей на диск.
    let mut decoded_files: Vec<(String, Vec<u8>)> = Vec::with_capacity(bundle.templates.len());
    for (rel_key, b64) in &bundle.templates {
        let rel = Path::new(rel_key);
        validate_relative_asset_path(rel)?;
        let normalized = normalize_rel_key(rel)?;
        if !normalized.starts_with("templates/") || !normalized.ends_with(".png") {
            bail!("разрешены только PNG-файлы внутри templates/: {rel_key}");
        }
        let bytes = decode_base64(b64)
            .with_context(|| format!("ошибка base64 для {rel_key}"))?;
        if bytes.len() > MAX_TEMPLATE_BYTES {
            bail!("эталон {rel_key} превышает лимит {MAX_TEMPLATE_BYTES} байт");
        }
        if bytes.len() < PNG_MAGIC.len() || &bytes[..PNG_MAGIC.len()] != PNG_MAGIC {
            bail!("файл {rel_key} не является валидным PNG");
        }
        decoded_files.push((normalized, bytes));
    }

    let candidate = Profile {
        root: dest_dir.to_path_buf(),
        pack,
        layout,
    };
    candidate.validate()?;

    // Все проверки пройдены — записываем файлы профиля.
    std::fs::create_dir_all(dest_dir.join("templates"))?;
    for (rel_key, bytes) in decoded_files {
        let target = candidate.safe_resolve_path(Path::new(&rel_key))?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(target, bytes)?;
    }
    candidate.save_pack()?;
    candidate.save_layout()?;
    Ok(candidate)
}

fn normalize_rel_key(path: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            std::path::Component::Normal(s) => {
                let s = s.to_str().ok_or_else(|| anyhow::anyhow!("не-UTF8 путь"))?;
                parts.push(s);
            }
            std::path::Component::CurDir => {}
            _ => bail!("недопустимый путь в бандле: {}", path.display()),
        }
    }
    if parts.is_empty() {
        bail!("пустой путь в бандле");
    }
    Ok(parts.join("/"))
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let filtered: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if !filtered.len().is_multiple_of(4) {
        bail!("неверная длина base64");
    }
    let val = |b: u8| -> Result<u8> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => bail!("недопустимый символ base64: {b}"),
        }
    };
    let mut out = Vec::with_capacity((filtered.len() / 4) * 3);
    for chunk in filtered.as_chunks::<4>().0 {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gvg-bundle-{tag}-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn base64_roundtrips_binary_png_header() {
        let sample = b"\x89PNG\r\n\x1a\nhello-world-12345";
        let enc = encode_base64(sample);
        assert_eq!(decode_base64(&enc).unwrap(), sample);
    }

    #[test]
    fn export_and_import_roundtrip_and_reject_traversal_and_non_png() {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles/example");
        let profile = Profile::load(&example).unwrap();

        let dir = temp_dir("roundtrip");
        let bundle_file = dir.join("guild.gvgpack");
        let count = export_profile(&profile, &bundle_file, true).unwrap();
        assert!(count >= 1);

        let dest = dir.join("imported");
        let imported = import_profile(&bundle_file, &dest, true).unwrap();
        assert_eq!(imported.pack.triggers.len(), profile.pack.triggers.len());
        assert_eq!(imported.layout.zones.len(), profile.layout.zones.len());

        // Подмена пути (Zip-Slip / traversal) и не-PNG должны отклоняться.
        let mut bad: ProfileBundle =
            serde_json::from_str(&std::fs::read_to_string(&bundle_file).unwrap()).unwrap();
        bad.templates
            .insert("../evil.png".into(), encode_base64(PNG_MAGIC));
        let bad_file = dir.join("bad_traversal.gvgpack");
        std::fs::write(&bad_file, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(import_profile(&bad_file, &dir.join("out1"), false).is_err());

        let mut bad2: ProfileBundle =
            serde_json::from_str(&std::fs::read_to_string(&bundle_file).unwrap()).unwrap();
        bad2.templates
            .insert("templates/fake.png".into(), encode_base64(b"NOT A PNG"));
        let bad_file2 = dir.join("bad_png.gvgpack");
        std::fs::write(&bad_file2, serde_json::to_vec(&bad2).unwrap()).unwrap();
        assert!(import_profile(&bad_file2, &dir.join("out2"), false).is_err());

        let _ = std::fs::remove_dir_all(dir);
    }
}
