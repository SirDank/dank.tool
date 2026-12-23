use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};
use crate::infra::updater::verify_sha256;
use crate::state::backup_file;

const MAX_MILLENNIUM_ZIP_BYTES: usize = 80 * 1024 * 1024;
const MAX_SHA256_BYTES: usize = 16 * 1024;

pub static META: PatcherMeta = PatcherMeta {
    id: "millennium",
    name: "Steam Millennium",
    description: "Native ZIP installer for Millennium (wsock32.dll + Lua VM, CEF hook cleanup).",
    category: Category::Modding,
    upstream_repo: Some("SteamClientHomebrew/Millennium"),
    needs_admin: false, // conditional when Steam lives under non-writable Program Files
    forbids_admin: false,
    supports_restore: true,
};

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

pub fn detect_steam_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        // Round-2: prioritize HKCU SteamPath over HKLM InstallPath.
        for (root, sub, val) in [
            (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Valve\Steam",
                "InstallPath",
            ),
        ] {
            if let Some(p) = super::read_reg_string(root, sub, val) {
                let pb = PathBuf::from(p.replace('/', "\\"));
                if pb.join("steam.exe").is_file() {
                    return Some(pb);
                }
            }
        }
    }
    let fallback = PathBuf::from(r"C:\Program Files (x86)\Steam");
    fallback.join("steam.exe").is_file().then_some(fallback)
}

pub fn has_non_ascii_profile() -> bool {
    std::env::var("USERPROFILE").is_ok_and(|p| !p.is_ascii())
}

/// Parses a strict 64-char hex SHA-256 digest from an upstream `.sha256` sidecar file.
pub fn parse_sha256_sidecar(bytes: &[u8]) -> Result<String> {
    let sha_text =
        std::str::from_utf8(bytes).context("Millennium .sha256 asset is not valid UTF-8")?;
    sha_text
        .split_whitespace()
        .next()
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|h| h.to_ascii_lowercase())
        .context("Millennium .sha256 asset missing valid 64-char hex digest")
}

/// Removes Millennium's installed files plus runtime CEF `version.dll` hardlinks.
pub fn cleanup_millennium(steam_dir: &Path) -> Result<()> {
    let wsock = steam_dir.join("wsock32.dll");
    if wsock.is_file() {
        std::fs::remove_file(&wsock)?;
    }
    let dir = steam_dir.join("millennium");
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)?;
    }
    for rel in [
        "bin/cef/cef.win7x64/version.dll",
        "bin/cef/cef.win64/version.dll",
    ] {
        let hook = steam_dir.join(rel);
        if hook.is_file() {
            let _ = std::fs::remove_file(hook);
        }
    }
    Ok(())
}

pub struct MillenniumPatcher;

impl Patcher for MillenniumPatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            let Some(steam) = detect_steam_dir() else {
                return PatchStatus::NotInstalled;
            };
            let patched = steam.join("wsock32.dll").is_file() && steam.join("millennium").is_dir();
            if patched {
                PatchStatus::Patched {
                    version: None,
                    path: Some(steam),
                }
            } else {
                PatchStatus::Installed {
                    version: None,
                    path: Some(steam),
                }
            }
        })
    }

    fn apply<'a>(
        &'a self,
        ctx: &'a PatchContext,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            let Some(steam) = detect_steam_dir() else {
                bail!("Steam installation not found");
            };
            let mut warnings = Vec::new();
            if has_non_ascii_profile() {
                warnings.push(
                    "Non-ASCII characters detected in %USERPROFILE% — Steam Millennium #932 may crash Steam (0xE0000001)."
                        .into(),
                );
            }
            if dry_run {
                return Ok(PatchReport {
                    summary: format!(
                        "[dry-run] Would extract Millennium ZIP into {}",
                        steam.display()
                    ),
                    warnings,
                });
            }
            if !super::is_dir_writable(&steam) && !crate::elevation::is_elevated() {
                bail!(
                    "Steam directory {} is not writable — run elevated",
                    steam.display()
                );
            }

            let rel_bytes = crate::infra::http::fetch_bytes_limited(
                &ctx.client,
                "https://api.github.com/repos/SteamClientHomebrew/Millennium/releases/latest",
                2 * 1024 * 1024,
                true,
            )
            .await?;
            let release: GhRelease =
                serde_json::from_slice(&rel_bytes).context("invalid Millennium release JSON")?;
            let zip_asset = release
                .assets
                .iter()
                .find(|a| a.name.ends_with("-windows-x86_64.zip"))
                .context("Millennium release missing windows-x86_64.zip")?;
            ctx.log(format!(
                "[millennium] downloading {} ({})",
                zip_asset.name, release.tag_name
            ));
            let zip_bytes = crate::infra::http::fetch_bytes_limited(
                &ctx.client,
                &zip_asset.browser_download_url,
                MAX_MILLENNIUM_ZIP_BYTES,
                true,
            )
            .await?;

            if let Some(sha_asset) = release
                .assets
                .iter()
                .find(|a| a.name == format!("{}.sha256", zip_asset.name))
            {
                let sha_bytes = crate::infra::http::fetch_bytes_limited(
                    &ctx.client,
                    &sha_asset.browser_download_url,
                    MAX_SHA256_BYTES,
                    true,
                )
                .await?;
                let expected = parse_sha256_sidecar(&sha_bytes)?;
                verify_sha256(&zip_bytes, &expected)?;
            }

            #[cfg(windows)]
            let was_running = super::is_process_running("steam.exe").await;
            #[cfg(windows)]
            if was_running {
                let mut stop_cmd = tokio::process::Command::new(steam.join("steam.exe"));
                stop_cmd.arg("-shutdown");
                let _ = super::run_child_with_timeout(
                    &mut stop_cmd,
                    std::time::Duration::from_secs(15),
                    "steam -shutdown",
                    Some(&ctx.log_tx),
                )
                .await;
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                super::kill_process("steam.exe").await;
                super::kill_process("steamwebhelper.exe").await;
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            let data_dir = ctx.data_dir.clone();
            let steam_c = steam.clone();
            let count = tokio::task::spawn_blocking(move || -> Result<usize> {
                let wsock = steam_c.join("wsock32.dll");
                if wsock.is_file() {
                    backup_file(&data_dir, META.id, &wsock)?;
                }
                super::extract_zip_safe(&zip_bytes, &steam_c)
            })
            .await
            .context("millennium extract panicked")??;
            #[cfg(windows)]
            if was_running {
                ctx.log("[millennium] restarting steam.exe...");
                super::relaunch_detached(&steam.join("steam.exe"), &[]);
            }
            Ok(PatchReport {
                summary: format!(
                    "Installed Millennium {} ({count} files) to {}",
                    release.tag_name,
                    steam.display()
                ),
                warnings,
            })
        })
    }

    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            let Some(steam) = detect_steam_dir() else {
                bail!("Steam installation not found");
            };
            if !super::is_dir_writable(&steam) && !crate::elevation::is_elevated() {
                bail!(
                    "Steam directory {} is not writable — run elevated",
                    steam.display()
                );
            }
            #[cfg(windows)]
            if super::is_process_running("steam.exe").await {
                let mut stop_cmd = tokio::process::Command::new(steam.join("steam.exe"));
                stop_cmd.arg("-shutdown");
                let _ = super::run_child_with_timeout(
                    &mut stop_cmd,
                    std::time::Duration::from_secs(15),
                    "steam -shutdown",
                    Some(&ctx.log_tx),
                )
                .await;
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                super::kill_process("steam.exe").await;
                super::kill_process("steamwebhelper.exe").await;
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            let steam_c = steam.clone();
            let data_dir = ctx.data_dir.clone();
            let restore_warn = tokio::task::spawn_blocking(move || -> Result<Vec<String>> {
                cleanup_millennium(&steam_c)?;
                let mut warnings = Vec::new();
                match crate::state::try_restore_latest(&data_dir, META.id) {
                    Ok(Some(_)) | Ok(None) => {}
                    Err(e) => warnings.push(format!("Could not restore wsock32.dll backup: {e}")),
                }
                Ok(warnings)
            })
            .await
            .context("millennium restore panicked")??;
            Ok(PatchReport {
                summary: format!(
                    "Removed Millennium and CEF version.dll hooks from {}",
                    steam.display()
                ),
                warnings: restore_warn,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_removes_wsock_dir_and_cef_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let wsock = dir.path().join("wsock32.dll");
        let mill = dir.path().join("millennium").join("lib");
        let hook1 = dir.path().join("bin/cef/cef.win64/version.dll");
        let hook2 = dir.path().join("bin/cef/cef.win7x64/version.dll");
        std::fs::create_dir_all(&mill).unwrap();
        std::fs::create_dir_all(hook1.parent().unwrap()).unwrap();
        std::fs::create_dir_all(hook2.parent().unwrap()).unwrap();
        std::fs::write(&wsock, b"dll").unwrap();
        std::fs::write(&hook1, b"h1").unwrap();
        std::fs::write(&hook2, b"h2").unwrap();

        cleanup_millennium(dir.path()).unwrap();
        assert!(!wsock.exists());
        assert!(!dir.path().join("millennium").exists());
        assert!(!hook1.exists());
        assert!(!hook2.exists());
    }

    #[test]
    fn parse_sha256_sidecar_validates_strictly() {
        let valid =
            "AABBCCDDEEFF00112233445566778899AABBCCDDEEFF00112233445566778899  millennium.zip\n";
        assert_eq!(
            parse_sha256_sidecar(valid.as_bytes()).unwrap(),
            "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899"
        );
        assert!(parse_sha256_sidecar(b"").is_err());
        assert!(parse_sha256_sidecar(b"not-a-hash  file.zip").is_err());
        assert!(parse_sha256_sidecar(&[0xff, 0xfe]).is_err());
    }
}
