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

/// Atomically writes `bytes` to `path` via a temp file in the same directory.
pub fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .context("target path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Copies `target` into `<base>/backups/<patcher_id>/<unique_dir>/<filename>` with SHA-256 tracking.
pub fn backup_file(base: &Path, patcher_id: &str, target: &Path) -> Result<BackupEntry> {
    let ts = Utc::now().timestamp_millis();
    let file_name = target
        .file_name()
        .context("backup target has no filename")?;
    let patch_root = base.join("backups").join(patcher_id);
    let mut dest_dir = patch_root.join(ts.to_string());
    let mut suffix = 0u32;
    while dest_dir.exists() {
        suffix = suffix.saturating_add(1);
        dest_dir = patch_root.join(format!("{ts}_{suffix}"));
    }
    fs::create_dir_all(&dest_dir)?;
    let dest = dest_dir.join(file_name);

    let data = fs::read(target).with_context(|| format!("cannot read {}", target.display()))?;
    let hash = sha256_bytes(&data);
    atomic_write_bytes(&dest, &data)?;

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

/// Restores the latest backup if one exists, returning `Ok(None)` strictly when no backup entry
/// is recorded and `Err(...)` if the backup is missing, corrupted, or fails SHA-256 verification.
pub fn try_restore_latest(base: &Path, patcher_id: &str) -> Result<Option<PathBuf>> {
    let state = load_state(base);
    let Some(entry) = state.backups.get(patcher_id).and_then(|v| v.last()) else {
        return Ok(None);
    };

    let expected_root = base.join("backups").join(patcher_id);
    let canon_root = fs::canonicalize(&expected_root)
        .with_context(|| format!("missing backup root {}", expected_root.display()))?;
    let canon_backup = fs::canonicalize(&entry.backup_path)
        .with_context(|| format!("missing backup {}", entry.backup_path.display()))?;
    if !canon_backup.starts_with(&canon_root) {
        bail!(
            "refusing backup outside {} for '{patcher_id}': {}",
            expected_root.display(),
            entry.backup_path.display()
        );
    }

    let bytes = fs::read(&canon_backup)
        .with_context(|| format!("missing backup {}", entry.backup_path.display()))?;
    let actual = sha256_bytes(&bytes);
    if actual != entry.sha256 {
        bail!(
            "backup integrity mismatch for '{patcher_id}': expected {}, got {actual}",
            entry.sha256
        );
    }

    atomic_write_bytes(&entry.original_path, &bytes)?;
    Ok(Some(entry.original_path.clone()))
}

/// Verifies SHA-256 integrity of the latest backup for `patcher_id` and restores it.
#[cfg_attr(not(test), allow(dead_code))]
pub fn restore_latest(base: &Path, patcher_id: &str) -> Result<PathBuf> {
    try_restore_latest(base, patcher_id)?
        .with_context(|| format!("no backup found for '{patcher_id}'"))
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

    #[test]
    fn backup_restore_rejects_escaped_backup_path() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = dir.path().join("rarreg.key");
        let evil = outside.path().join("evil.key");
        fs::write(&target, b"KEEP-ME").unwrap();
        fs::write(&evil, b"EVIL").unwrap();
        backup_file(dir.path(), "winrar", &target).unwrap();

        let mut st = load_state(dir.path());
        let entry = st.backups.get_mut("winrar").unwrap().last_mut().unwrap();
        entry.backup_path = evil;
        entry.sha256 = sha256_bytes(b"EVIL");
        save_state(dir.path(), &st).unwrap();

        assert!(try_restore_latest(dir.path(), "winrar").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"KEEP-ME");
    }
}
