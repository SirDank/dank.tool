use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::atomic_write_json;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub original_path: PathBuf,
    pub backup_path: PathBuf,
    pub sha256: String,
    pub timestamp: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub backups: BTreeMap<String, Vec<BackupEntry>>,
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn state_path(base: &Path) -> PathBuf {
    base.join("state.json")
}

pub fn load_state(base: &Path) -> AppState {
    fs::read(state_path(base))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_state(base: &Path, state: &AppState) -> Result<()> {
    atomic_write_json(&state_path(base), state)
}

/// Copies `target` into `<base>/backups/<patcher_id>/<ts>/<filename>` with SHA-256 tracking.
pub fn backup_file(base: &Path, patcher_id: &str, target: &Path) -> Result<BackupEntry> {
    let ts = Utc::now().timestamp_millis();
    let file_name = target
        .file_name()
        .context("backup target has no filename")?;
    let dest_dir = base.join("backups").join(patcher_id).join(ts.to_string());
    fs::create_dir_all(&dest_dir)?;
    let dest = dest_dir.join(file_name);

    let data = fs::read(target).with_context(|| format!("cannot read {}", target.display()))?;
    let hash = sha256_bytes(&data);
    fs::write(&dest, &data)?;

    let entry = BackupEntry {
        original_path: target.to_path_buf(),
        backup_path: dest,
        sha256: hash,
        timestamp: ts,
    };
    let mut state = load_state(base);
    state
        .backups
        .entry(patcher_id.into())
        .or_default()
        .push(entry.clone());
    save_state(base, &state)?;
    Ok(entry)
}

/// Verifies SHA-256 integrity of the latest backup for `patcher_id` and restores it.
pub fn restore_latest(base: &Path, patcher_id: &str) -> Result<PathBuf> {
    let state = load_state(base);
    let entry = state
        .backups
        .get(patcher_id)
        .and_then(|v| v.last())
        .with_context(|| format!("no backup found for '{patcher_id}'"))?;

    let bytes = fs::read(&entry.backup_path)
        .with_context(|| format!("missing backup {}", entry.backup_path.display()))?;
    let actual = sha256_bytes(&bytes);
    if actual != entry.sha256 {
        bail!(
            "backup integrity mismatch for '{patcher_id}': expected {}, got {actual}",
            entry.sha256
        );
    }

    if let Some(parent) = entry.original_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&entry.original_path, bytes)?;
    Ok(entry.original_path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_restore_and_corrupt_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("rarreg.key");
        fs::write(&target, b"ORIGINAL-KEY").unwrap();

        let entry = backup_file(dir.path(), "winrar", &target).unwrap();
        fs::write(&target, b"MODIFIED").unwrap();
        let restored = restore_latest(dir.path(), "winrar").unwrap();
        assert_eq!(restored, target);
        assert_eq!(fs::read(&target).unwrap(), b"ORIGINAL-KEY");

        // Corrupt backup must fail checksum check without overwriting target.
        fs::write(&entry.backup_path, b"TAMPERED").unwrap();
        fs::write(&target, b"KEEP-ME").unwrap();
        assert!(restore_latest(dir.path(), "winrar").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"KEEP-ME");
    }
}
