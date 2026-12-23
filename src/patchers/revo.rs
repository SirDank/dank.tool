use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};
use crate::state::{atomic_write_bytes, backup_file, try_restore_latest};

const LIC_BYTES: &[u8] = include_bytes!("../../assets/revo/revouninstallerpro5.lic");

pub static META: PatcherMeta = PatcherMeta {
    id: "revo",
    name: "Revo Uninstaller Pro",
    description: "Installs bundled revouninstallerpro5.lic into ProgramData with SHA-256 backup/restore.",
    category: Category::License,
    upstream_repo: None,
    needs_admin: true,
    forbids_admin: false,
    supports_restore: true,
};

pub struct RevoPatcher;

fn detect_install_dir() -> Option<PathBuf> {
    let mut cands = Vec::new();
    for env in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(env) {
            cands.push(
                PathBuf::from(base)
                    .join("VS Revo Group")
                    .join("Revo Uninstaller Pro"),
            );
        }
    }
    cands.push(PathBuf::from(
        r"C:\Program Files\VS Revo Group\Revo Uninstaller Pro",
    ));
    cands
        .into_iter()
        .find(|p| p.join("RevoUninPro.exe").is_file())
}

fn license_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("VS Revo Group").join("Revo Uninstaller Pro")
}

fn is_bundled_lic(bytes: &[u8]) -> bool {
    bytes == LIC_BYTES
}

pub fn apply_to_dir(data_dir: &Path, lic_dir: &Path, dry_run: bool) -> Result<PatchReport> {
    let target = lic_dir.join("revouninstallerpro5.lic");
    if let Ok(existing) = std::fs::read(&target)
        && is_bundled_lic(&existing)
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
    std::fs::create_dir_all(lic_dir)?;
    let mut warnings = Vec::new();
    if target.is_file() {
        backup_file(data_dir, META.id, &target)?;
        warnings.push("Backed up existing revouninstallerpro5.lic before replacing.".into());
    }
    atomic_write_bytes(&target, LIC_BYTES)
        .with_context(|| format!("failed writing {} (requires admin)", target.display()))?;
    Ok(PatchReport {
        summary: format!("Installed Revo license to {}", target.display()),
        warnings,
    })
}

pub fn restore_from_dir(data_dir: &Path, lic_dir: &Path) -> Result<PatchReport> {
    match try_restore_latest(data_dir, META.id)? {
        Some(path) => Ok(PatchReport {
            summary: format!("Restored backup to {}", path.display()),
            warnings: vec![],
        }),
        None => {
            let target = lic_dir.join("revouninstallerpro5.lic");
            if target.is_file() {
                std::fs::remove_file(&target)?;
                return Ok(PatchReport {
                    summary: format!("Removed {}", target.display()),
                    warnings: vec![],
                });
            }
            bail!("nothing to restore for revo")
        }
    }
}

impl Patcher for RevoPatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            let install = detect_install_dir();
            let lic_path = license_dir().join("revouninstallerpro5.lic");
            let patched = std::fs::read(&lic_path)
                .ok()
                .is_some_and(|b| is_bundled_lic(&b));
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
                    path: Some(lic_path),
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
            if !dry_run && !crate::elevation::is_elevated() {
                bail!("Revo Uninstaller Pro requires administrator privileges");
            }
            let dir = license_dir();
            ctx.log(format!("[revo] target: {}", dir.display()));
            let data_dir = ctx.data_dir.clone();
            tokio::task::spawn_blocking(move || apply_to_dir(&data_dir, &dir, dry_run))
                .await
                .context("revo apply panicked")?
        })
    }

    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            if !crate::elevation::is_elevated() {
                bail!("Revo Uninstaller Pro restore requires administrator privileges");
            }
            let data_dir = ctx.data_dir.clone();
            let dir = license_dir();
            tokio::task::spawn_blocking(move || restore_from_dir(&data_dir, &dir))
                .await
                .context("revo restore panicked")?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revo_apply_and_restore_fixture() {
        let data = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let target = target_dir.path().join("revouninstallerpro5.lic");
        std::fs::write(&target, b"ORIGINAL-LIC").unwrap();

        apply_to_dir(data.path(), target_dir.path(), false).unwrap();
        assert!(is_bundled_lic(&std::fs::read(&target).unwrap()));
        restore_from_dir(data.path(), target_dir.path()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"ORIGINAL-LIC");
    }

    #[test]
    fn corrupt_backup_refuses_to_delete_existing_license() {
        let data = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let target = target_dir.path().join("revouninstallerpro5.lic");
        std::fs::write(&target, b"ORIGINAL-LIC").unwrap();
        apply_to_dir(data.path(), target_dir.path(), false).unwrap();

        let bdir = data.path().join("backups").join(META.id);
        let run_dir = std::fs::read_dir(&bdir)
            .unwrap()
            .flatten()
            .find(|e| e.path().is_dir())
            .unwrap()
            .path();
        std::fs::write(run_dir.join("revouninstallerpro5.lic"), b"CORRUPTED").unwrap();

        assert!(restore_from_dir(data.path(), target_dir.path()).is_err());
        assert!(target.is_file());
    }
}
