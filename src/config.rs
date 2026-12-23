use anyhow::{Context, Result};
use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: String,
    pub discord_rpc: bool,
    pub reduced_motion: bool,
    pub no_color: bool,
    pub ascii_borders: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let env_no_color = std::env::var_os("NO_COLOR").is_some();
        Self {
            language: detect_locale(),
            discord_rpc: true,
            reduced_motion: false,
            no_color: env_no_color,
            ascii_borders: false,
        }
    }
}

pub const SUPPORTED_LOCALES: &[&str] = &[
    "en", "es", "pt-BR", "ru", "de", "fr", "tr", "it", "uk", "pl", "vi",
];

/// Maps a locale string to one of `SUPPORTED_LOCALES`, falling back to `"en"`.
pub fn normalize_locale(raw: &str) -> &'static str {
    let trimmed = raw.trim();
    if let Some(exact) = SUPPORTED_LOCALES
        .iter()
        .find(|l| l.eq_ignore_ascii_case(trimmed))
    {
        return exact;
    }
    let prefix = trimmed.split(['-', '_']).next().unwrap_or("en");
    if prefix.eq_ignore_ascii_case("pt") {
        return "pt-BR";
    }
    SUPPORTED_LOCALES
        .iter()
        .find(|l| l.eq_ignore_ascii_case(prefix))
        .copied()
        .unwrap_or("en")
}

pub fn detect_locale() -> String {
    let raw = sys_locale::get_locale().unwrap_or_else(|| "en".into());
    normalize_locale(&raw).into()
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn is_portable() -> bool {
    is_portable_in(&exe_dir())
}

pub fn is_portable_in(dir: &Path) -> bool {
    dir.join("portable.flag").is_file()
}

pub fn data_dir() -> PathBuf {
    if is_portable() {
        return exe_dir().join("data");
    }
    if let Some(dirs) = BaseDirs::new() {
        return dirs.data_local_dir().join("Dankware");
    }
    PathBuf::from("data")
}

pub fn settings_path(base: &Path) -> PathBuf {
    base.join("settings.json")
}

pub fn atomic_write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .context("target path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(value)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn load_settings(base: &Path) -> Settings {
    let path = settings_path(base);
    fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_settings(base: &Path, settings: &Settings) -> Result<()> {
    atomic_write_json(&settings_path(base), settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_flag_switches_mode() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_portable_in(dir.path()));
        fs::write(dir.path().join("portable.flag"), b"").unwrap();
        assert!(is_portable_in(dir.path()));
    }

    #[test]
    fn settings_round_trip_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings {
            language: "ru".into(),
            discord_rpc: false,
            reduced_motion: true,
            no_color: true,
            ascii_borders: true,
        };
        save_settings(dir.path(), &s).unwrap();
        let loaded = load_settings(dir.path());
        assert_eq!(loaded.language, "ru");
        assert!(!loaded.discord_rpc);
        assert!(loaded.reduced_motion);
        assert!(loaded.ascii_borders);
    }

    #[test]
    fn normalize_locale_maps_prefixes_and_falls_back() {
        assert_eq!(normalize_locale("en"), "en");
        assert_eq!(normalize_locale(" DE-at "), "de");
        assert_eq!(normalize_locale("pt_PT"), "pt-BR");
        assert_eq!(normalize_locale("pt-BR"), "pt-BR");
        assert_eq!(normalize_locale("zh_TW"), "en");
        assert_eq!(normalize_locale("ru_RU"), "ru");
        assert_eq!(normalize_locale("fr-CA"), "fr");
        assert_eq!(normalize_locale("tr-TR"), "tr");
        assert_eq!(normalize_locale("it-IT"), "it");
        assert_eq!(normalize_locale("uk_UA"), "uk");
        assert_eq!(normalize_locale("pl-PL"), "pl");
        assert_eq!(normalize_locale("vi_VN"), "vi");
        assert_eq!(normalize_locale("xx-YY"), "en");
        assert_eq!(normalize_locale(""), "en");
    }
}
