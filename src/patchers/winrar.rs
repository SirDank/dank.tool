use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};
use crate::state::{atomic_write_bytes, backup_file, try_restore_latest};

const KEY_1: &[u8] = include_bytes!("../../assets/winrar/rarreg_1.key");
const KEY_2: &[u8] = include_bytes!("../../assets/winrar/rarreg_2.key");

pub static META: PatcherMeta = PatcherMeta {
    id: "winrar",
    name: "WinRAR",
    description: "Installs bundled rarreg.key into %APPDATA%\\WinRAR with SHA-256 backup/restore.",
    category: Category::License,
    upstream_repo: None,
    needs_admin: false,
    forbids_admin: false,
    supports_restore: true,
};

pub struct WinRarPatcher;

fn detect_install_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;
        if let Some(p) = super::read_reg_string(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\WinRAR.exe",
            "Path",
        ) {
            let pb = PathBuf::from(p.trim());
            if pb.join("WinRAR.exe").is_file() {
                return Some(pb);
            }
        }
    }
    let mut cands = Vec::new();
    for env in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(env) {
            cands.push(PathBuf::from(base).join("WinRAR"));
        }
    }
    cands.push(PathBuf::from(r"C:\Program Files\WinRAR"));
    cands.push(PathBuf::from(r"C:\Program Files (x86)\WinRAR"));
    cands.into_iter().find(|p| p.join("WinRAR.exe").is_file())
}

fn appdata_key_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;
        if let Some(override_dir) =
            super::read_reg_string(HKEY_CURRENT_USER, r"Software\WinRAR\Paths", "AppData")
            && !override_dir.trim().is_empty()
        {
            return Some(PathBuf::from(override_dir.trim()));
        }
    }
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("WinRAR"))
}

fn is_bundled_key(bytes: &[u8]) -> bool {
    bytes == KEY_1 || bytes == KEY_2
}

pub fn apply_to_dir(data_dir: &Path, key_dir: &Path, dry_run: bool) -> Result<PatchReport> {
    let target = key_dir.join("rarreg.key");
    if let Ok(existing) = std::fs::read(&target)
        && is_bundled_key(&existing)
    {
        return Ok(PatchReport {
            summary: format!("Already patched at {}", target.display()),
            warnings: vec![],
        });
    }
    if dry_run {
        return Ok(PatchReport {
            summary: format!("[dry-run] Would write {}", target.display()),
            warnings: vec![],
        });
    }
    std::fs::create_dir_all(key_dir)?;
    let mut warnings = Vec::new();
    if target.is_file() {
        backup_file(data_dir, META.id, &target)?;
        warnings.push("Backed up existing rarreg.key before replacing.".into());
    }
    atomic_write_bytes(&target, KEY_1)
        .with_context(|| format!("failed writing {}", target.display()))?;
    Ok(PatchReport {
        summary: format!("Installed WinRAR key to {}", target.display()),
        warnings,
    })
}

pub fn restore_from_dir(data_dir: &Path, key_dir: Option<&Path>) -> Result<PatchReport> {
    match try_restore_latest(data_dir, META.id)? {
        Some(path) => Ok(PatchReport {
            summary: format!("Restored backup to {}", path.display()),
            warnings: vec![],
        }),
        None => {
            if let Some(dir) = key_dir {
                let target = dir.join("rarreg.key");
                if target.is_file() {
                    std::fs::remove_file(&target)?;
                    return Ok(PatchReport {
                        summary: format!("Removed {}", target.display()),
                        warnings: vec![],
                    });
                }
            }
            bail!("nothing to restore for winrar")
        }
    }
}

impl Patcher for WinRarPatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            let install = detect_install_dir();
            let key_dir = appdata_key_dir();
            let patched = key_dir
                .as_ref()
                .and_then(|d| std::fs::read(d.join("rarreg.key")).ok())
                .is_some_and(|b| is_bundled_key(&b))
                || install
                    .as_ref()
                    .and_then(|d| std::fs::read(d.join("rarreg.key")).ok())
                    .is_some_and(|b| is_bundled_key(&b));

            match (install, patched) {
                (Some(path), true) => PatchStatus::Patched {
                    version: None,
                    path: Some(path),
                },
                (Some(path), false) => PatchStatus::Installed {
                    version: None,
                    path: Some(path),
                },
                (None, true) => PatchStatus::Patched {
                    version: None,
                    path: key_dir,
                },
                (None, false) => PatchStatus::NotInstalled,
            }
        })
    }

    fn apply<'a>(
        &'a self,
        ctx: &'a PatchContext,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            let Some(key_dir) = appdata_key_dir() else {
                bail!("APPDATA is not set");
            };
            ctx.log(format!("[winrar] target: {}", key_dir.display()));
            let data_dir = ctx.data_dir.clone();
            tokio::task::spawn_blocking(move || apply_to_dir(&data_dir, &key_dir, dry_run))
                .await
                .context("winrar apply panicked")?
        })
    }

    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            let data_dir = ctx.data_dir.clone();
            let key_dir = appdata_key_dir();
            tokio::task::spawn_blocking(move || restore_from_dir(&data_dir, key_dir.as_deref()))
                .await
                .context("winrar restore panicked")?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winrar_apply_idempotent_and_backup_restore() {
        let data = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let target = target_dir.path().join("rarreg.key");
        std::fs::write(&target, b"PAID-USER-KEY").unwrap();

        let report = apply_to_dir(data.path(), target_dir.path(), false).unwrap();
        assert_eq!(report.warnings.len(), 1);
        assert!(is_bundled_key(&std::fs::read(&target).unwrap()));

        // Idempotent second call.
        let r2 = apply_to_dir(data.path(), target_dir.path(), false).unwrap();
        assert!(r2.summary.contains("Already patched"));

        // Restore brings back original paid key.
        restore_from_dir(data.path(), Some(target_dir.path())).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"PAID-USER-KEY");
    }

    #[test]
    fn corrupt_backup_refuses_to_delete_existing_key() {
        let data = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let target = target_dir.path().join("rarreg.key");
        std::fs::write(&target, b"USER-KEY").unwrap();
        apply_to_dir(data.path(), target_dir.path(), false).unwrap();

        // Corrupt the latest backed-up file.
        let bdir = data.path().join("backups").join(META.id);
        let run_dir = std::fs::read_dir(&bdir)
            .unwrap()
            .flatten()
            .find(|e| e.path().is_dir())
            .unwrap()
            .path();
        std::fs::write(run_dir.join("rarreg.key"), b"CORRUPTED").unwrap();

        assert!(restore_from_dir(data.path(), Some(target_dir.path())).is_err());
        assert!(target.is_file());
    }
}
