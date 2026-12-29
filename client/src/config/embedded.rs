//! Embedded default GvG profile so `gvg-tracker.exe` runs as a single standalone file.
//!
//! On first launch in an empty directory (no `profiles/` folder beside the `.exe`),
//! [`extract_if_missing`] writes `pack.toml`, `layout.toml`, and all bundled templates
//! without overwriting any existing user-edited files.

use anyhow::{Context, Result};
use std::path::Path;

const EMBEDDED_FILES: &[(&str, &[u8])] = &[
    ("pack.toml", include_bytes!("../../profiles/example/pack.toml")),
    ("layout.toml", include_bytes!("../../profiles/example/layout.toml")),
    (
        "templates/alert_city_protection.png",
        include_bytes!("../../profiles/example/templates/alert_city_protection.png"),
    ),
    (
        "templates/alert_desperate_surge.png",
        include_bytes!("../../profiles/example/templates/alert_desperate_surge.png"),
    ),
    (
        "templates/alert_enemy_desperate_surge.png",
        include_bytes!("../../profiles/example/templates/alert_enemy_desperate_surge.png"),
    ),
    (
        "templates/alert_hair_pulling.png",
        include_bytes!("../../profiles/example/templates/alert_hair_pulling.png"),
    ),
    (
        "templates/alert_spawn.png",
        include_bytes!("../../profiles/example/templates/alert_spawn.png"),
    ),
    (
        "templates/alert_you_got_a_problem.png",
        include_bytes!("../../profiles/example/templates/alert_you_got_a_problem.png"),
    ),
    (
        "templates/alert_zeal.png",
        include_bytes!("../../profiles/example/templates/alert_zeal.png"),
    ),
    (
        "templates/icon_city_protection.png",
        include_bytes!("../../profiles/example/templates/icon_city_protection.png"),
    ),
    (
        "templates/icon_city_protection_fresh.png",
        include_bytes!("../../profiles/example/templates/icon_city_protection_fresh.png"),
    ),
];

/// Extracts any missing files of the default profile into `profile_dir`.
/// Existing files are never overwritten.
pub fn extract_if_missing(profile_dir: &Path) -> Result<bool> {
    let mut created_any = false;
    for (rel, bytes) in EMBEDDED_FILES {
        let dest = profile_dir.join(rel);
        if dest.exists() {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }
        std::fs::write(&dest, bytes)
            .with_context(|| format!("failed to extract embedded asset {}", dest.display()))?;
        created_any = true;
    }
    Ok(created_any)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    #[test]
    fn embedded_default_profile_extracts_and_loads_cleanly() {
        let dir = std::env::temp_dir().join(format!("gvg-embedded-test-{}", uuid::Uuid::new_v4()));
        assert!(extract_if_missing(&dir).unwrap());
        // Second call is a no-op and preserves user edits.
        std::fs::write(dir.join("layout.toml"), "# custom\n").unwrap();
        assert!(!extract_if_missing(&dir).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("layout.toml")).unwrap(), "# custom\n");

        // Fresh extraction loads as a completely valid Profile.
        let fresh = std::env::temp_dir().join(format!("gvg-embedded-load-{}", uuid::Uuid::new_v4()));
        extract_if_missing(&fresh).unwrap();
        let profile = Profile::load(&fresh).unwrap();
        assert!(!profile.pack.triggers.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fresh);
    }
}
