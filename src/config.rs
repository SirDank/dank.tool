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

pub fn detect_locale() -> String {
    const SUPPORTED: &[&str] = &["en", "es", "pt-BR", "ru", "zh-CN", "de", "fr", "tr"];
    let raw = sys_locale::get_locale().unwrap_or_else(|| "en".into());
    if let Some(exact) = SUPPORTED.iter().find(|l| l.eq_ignore_ascii_case(&raw)) {
        return (*exact).into();
    }
    let prefix = raw.split(['-', '_']).next().unwrap_or("en");
    if prefix.eq_ignore_ascii_case("pt") {
        return "pt-BR".into();
    }
    if prefix.eq_ignore_ascii_case("zh") {
        return "zh-CN".into();
    }
    SUPPORTED
        .iter()
        .find(|l| l.eq_ignore_ascii_case(prefix))
        .copied()
        .unwrap_or("en")
        .into()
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
}
