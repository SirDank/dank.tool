use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};

const SPOTX_RAW_URL: &str =
    "https://raw.githubusercontent.com/SpotX-Official/SpotX/refs/heads/main/run.ps1";
const MIN_SPOTX_BYTES: usize = 10_000; // rejects 1.3 KB retry stub
const MAX_SPOTX_BYTES: usize = 2 * 1024 * 1024;
const MAX_SPICETIFY_ZIP_BYTES: usize = 50 * 1024 * 1024;
const MAX_MARKETPLACE_ZIP_BYTES: usize = 30 * 1024 * 1024;
const MAX_EXTRACTED_BYTES: u64 = 128 * 1024 * 1024;

pub static META: PatcherMeta = PatcherMeta {
    id: "spotify",
    name: "Spotify (SpotX + Spicetify)",
    description: "SpotX (-no_pause -defender_exclusions_off) + Spicetify ZIP + Marketplace.",
    category: Category::Modding,
    upstream_repo: Some("SpotX-Official/SpotX"),
    needs_admin: false,
    forbids_admin: true,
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

fn spotify_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Spotify"))
}

fn spicetify_bin() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("spicetify").join("spicetify.exe"))
}

/// Restores SpotX `.bak` files natively in Rust (`Uninstall.bat` parity).
pub fn restore_spotx_baks(dir: &Path) -> Result<usize> {
    let pairs = [
        ("chrome_elf.dll.bak", "chrome_elf.dll"),
        ("Spotify.dll.bak", "Spotify.dll"),
        ("Spotify.bak", "Spotify.exe"),
        ("Apps/xpui.bak", "Apps/xpui.spa"),
    ];
    let mut restored = 0usize;
    for (bak_rel, orig_rel) in pairs {
        let bak = dir.join(bak_rel);
        if bak.is_file() {
            let orig = dir.join(orig_rel);
            std::fs::copy(&bak, &orig)?;
            std::fs::remove_file(&bak)?;
            restored += 1;
        }
    }
    Ok(restored)
}

async fn install_spicetify_zip(ctx: &PatchContext) -> Result<String> {
    let Some(bin_path) = spicetify_bin() else {
        bail!("LOCALAPPDATA is not set");
    };
    let install_dir = bin_path.parent().context("invalid spicetify dir")?;
    let rel_bytes = crate::infra::http::fetch_bytes_limited(
        &ctx.client,
        "https://api.github.com/repos/spicetify/cli/releases/latest",
        2 * 1024 * 1024,
        true,
    )
    .await?;
    let release: GhRelease =
        serde_json::from_slice(&rel_bytes).context("invalid Spicetify release JSON")?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name.ends_with("-windows-x64.zip"))
        .context("Spicetify release missing windows-x64.zip")?;
    ctx.log(format!(
        "[spotify] downloading {} ({})",
        asset.name, release.tag_name
    ));
    let bytes = crate::infra::http::fetch_bytes_limited(
        &ctx.client,
        &asset.browser_download_url,
        MAX_SPICETIFY_ZIP_BYTES,
        true,
    )
    .await?;
    let install_dir = install_dir.to_path_buf();
    tokio::task::spawn_blocking(move || super::extract_zip_safe(&bytes, &install_dir))
        .await
        .context("spicetify extract panicked")??;
    Ok(release.tag_name)
}

fn spicetify_custom_apps_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("spicetify").join("CustomApps"))
}

/// Safely extracts a ZIP into `dest`, stripping a single top-level wrapper dir if present
/// (handles `marketplace-dist/` vs `marketplace/` release packaging changes).
/// Extracts to a sibling staging directory first so a failed archive never wipes an existing install.
fn extract_zip_strip_root(zip_bytes: &[u8], dest: &Path) -> Result<usize> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).context("invalid ZIP archive")?;
    let mut root_prefix: Option<String> = None;
    let mut uniform_root = true;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let Some(enc) = entry.enclosed_name() else {
            bail!(
                "unsafe ZIP entry path rejected: {}",
                entry.name().unwrap_or_default()
            );
        };
        let mut comps = enc.components();
        if let Some(first) = comps.next() {
            let has_more = comps.next().is_some();
            let first_s = first.as_os_str().to_string_lossy().into_owned();
            if !has_more && entry.is_file() {
                uniform_root = false;
                break;
            }
            match &root_prefix {
                None => root_prefix = Some(first_s),
                Some(p) if p == &first_s => {}
                Some(_) => {
                    uniform_root = false;
                    break;
                }
            }
        }
    }
    let strip_root = uniform_root && root_prefix.is_some();
    let parent = dest.parent().context("invalid destination dir")?;
    std::fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let staged_dir = staging.path().join("pkg");
    let count = super::extract_zip_archive_with_options(
        &mut archive,
        &staged_dir,
        strip_root,
        MAX_EXTRACTED_BYTES,
    )?;

    let backup = parent.join(format!(
        ".{}.bak",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    let had_existing = dest.is_dir();
    if backup.is_dir() {
        let _ = std::fs::remove_dir_all(&backup);
    }
    if had_existing {
        std::fs::rename(dest, &backup)?;
    }
    if let Err(err) = std::fs::rename(&staged_dir, dest) {
        if had_existing {
            let _ = std::fs::rename(&backup, dest);
        }
        return Err(err.into());
    }
    if backup.is_dir() {
        let _ = std::fs::remove_dir_all(&backup);
    }
    Ok(count)
}

async fn install_spicetify_marketplace(ctx: &PatchContext) -> Result<String> {
    let Some(apps_dir) = spicetify_custom_apps_dir() else {
        bail!("APPDATA is not set");
    };
    let rel_bytes = crate::infra::http::fetch_bytes_limited(
        &ctx.client,
        "https://api.github.com/repos/spicetify/marketplace/releases/latest",
        2 * 1024 * 1024,
        true,
    )
    .await?;
    let release: GhRelease =
        serde_json::from_slice(&rel_bytes).context("invalid Marketplace release JSON")?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name.ends_with(".zip"))
        .context("Spicetify Marketplace release missing .zip asset")?;
    ctx.log(format!(
        "[spotify] downloading Marketplace {} ({})",
        asset.name, release.tag_name
    ));
    let bytes = crate::infra::http::fetch_bytes_limited(
        &ctx.client,
        &asset.browser_download_url,
        MAX_MARKETPLACE_ZIP_BYTES,
        true,
    )
    .await?;
    let dest = apps_dir.join("marketplace");
    tokio::task::spawn_blocking(move || extract_zip_strip_root(&bytes, &dest))
        .await
        .context("marketplace extract panicked")??;
    Ok(release.tag_name)
}

pub struct SpotifyPatcher;

impl Patcher for SpotifyPatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            let Some(dir) = spotify_dir() else {
                return PatchStatus::NotInstalled;
            };
            if !dir.join("Spotify.exe").is_file() {
                return PatchStatus::NotInstalled;
            }
            let has_spotx =
                dir.join("Spotify.bak").is_file() || dir.join("chrome_elf.dll.bak").is_file();
            let has_spicetify = spicetify_bin().is_some_and(|p| p.is_file());
            if has_spotx || has_spicetify {
                PatchStatus::Patched {
                    version: None,
                    path: Some(dir),
                }
            } else {
                PatchStatus::Installed {
                    version: None,
                    path: Some(dir),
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
            if crate::elevation::is_elevated() {
                bail!(
                    "Spotify/Spicetify MUST NOT run elevated — relaunch dank-tool without Administrator."
                );
            }
            let warnings = vec![
                "Version skew note: SpotX targets Spotify 1.3.14 while Spicetify supports 1.2.14-1.3.9; always apply SpotX before Spicetify.".into(),
            ];
            if dry_run {
                return Ok(PatchReport {
                    summary: "[dry-run] Would run SpotX (live-fetch, -no_pause -defender_exclusions_off) then install/apply Spicetify ZIP".into(),
                    warnings,
                });
            }

            // 1. Live-fetch SpotX run.ps1 (never touch Defender exclusions).
            ctx.log("[spotify] fetching SpotX run.ps1...");
            let script_bytes = crate::infra::http::fetch_bytes_limited(
                &ctx.client,
                SPOTX_RAW_URL,
                MAX_SPOTX_BYTES,
                true,
            )
            .await?;
            if script_bytes.len() < MIN_SPOTX_BYTES {
                bail!(
                    "SpotX response unexpectedly short ({} B); refusing stub",
                    script_bytes.len()
                );
            }
            let script_path = ctx.data_dir.join("tools").join("spotx").join("run.ps1");
            let write_path = script_path.clone();
            tokio::task::spawn_blocking(move || {
                crate::state::atomic_write_bytes(&write_path, &script_bytes)
            })
            .await
            .context("spotx write panicked")??;

            #[cfg(windows)]
            let was_running = super::is_process_running("Spotify.exe").await;
            #[cfg(windows)]
            if was_running {
                ctx.log("[spotify] stopping Spotify.exe...");
                super::kill_process("Spotify.exe").await;
            }

            let mut spotx_cmd = tokio::process::Command::new("powershell.exe");
            spotx_cmd.args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script_path.to_string_lossy(),
                "-confirm_uninstall_ms_spoti",
                "-confirm_spoti_recomended_over",
                "-podcasts_off",
                "-adsections_off",
                "-block_update_on",
                "-new_theme",
                "-lyrics_stat",
                "spotify",
                "-no_pause",
                "-defender_exclusions_off",
            ]);
            let spotx_status = super::run_child_with_timeout(
                &mut spotx_cmd,
                std::time::Duration::from_secs(600),
                "SpotX",
                Some(&ctx.log_tx),
            )
            .await?;
            if !spotx_status.success() {
                bail!("SpotX exited with {spotx_status}");
            }

            // 2. Native Spicetify ZIP + Marketplace install + unelevated apply.
            let ver = install_spicetify_zip(ctx).await?;
            let mp_ver = install_spicetify_marketplace(ctx).await?;
            if let Some(bin) = spicetify_bin() {
                let mut cfg_cmd = tokio::process::Command::new(&bin);
                cfg_cmd.args(["-q", "config", "custom_apps", "marketplace"]);
                match super::run_child_with_timeout(
                    &mut cfg_cmd,
                    std::time::Duration::from_secs(30),
                    "Spicetify config marketplace",
                    Some(&ctx.log_tx),
                )
                .await
                {
                    Ok(st) if st.success() => {}
                    Ok(st) => {
                        ctx.log(format!(
                            "[spotify] WARN: spicetify config custom_apps marketplace exited with {st}"
                        ));
                    }
                    Err(e) => {
                        ctx.log(format!(
                            "[spotify] WARN: spicetify config custom_apps marketplace failed: {e}"
                        ));
                    }
                }

                let mut sp_cmd = tokio::process::Command::new(bin);
                sp_cmd.args(["-q", "backup", "apply"]);
                let sp_status = super::run_child_with_timeout(
                    &mut sp_cmd,
                    std::time::Duration::from_secs(120),
                    "Spicetify apply",
                    Some(&ctx.log_tx),
                )
                .await?;
                if !sp_status.success() {
                    bail!("Spicetify exited with {sp_status}");
                }
            }
            #[cfg(windows)]
            if was_running && let Some(dir) = spotify_dir() {
                ctx.log("[spotify] restarting Spotify.exe...");
                super::relaunch_detached(&dir.join("Spotify.exe"), &[]);
            }
            Ok(PatchReport {
                summary: format!("Applied SpotX + Spicetify {ver} + Marketplace {mp_ver}"),
                warnings,
            })
        })
    }

    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            if crate::elevation::is_elevated() {
                bail!("Spotify/Spicetify restore MUST NOT run elevated.");
            }
            #[cfg(windows)]
            let was_running = super::is_process_running("Spotify.exe").await;
            #[cfg(windows)]
            if was_running {
                ctx.log("[spotify] stopping Spotify.exe...");
                super::kill_process("Spotify.exe").await;
            }

            if let Some(bin) = spicetify_bin()
                && bin.is_file()
            {
                let mut sp_cmd = tokio::process::Command::new(bin);
                sp_cmd.args(["-q", "restore"]);
                match super::run_child_with_timeout(
                    &mut sp_cmd,
                    std::time::Duration::from_secs(120),
                    "Spicetify restore",
                    Some(&ctx.log_tx),
                )
                .await
                {
                    Ok(st) if st.success() => {}
                    Ok(st) => {
                        ctx.log(format!(
                            "[spotify] WARN: spicetify restore exited with {st}"
                        ));
                    }
                    Err(e) => {
                        ctx.log(format!("[spotify] WARN: spicetify restore failed: {e}"));
                    }
                }
            }
            let Some(dir) = spotify_dir() else {
                bail!("APPDATA is not set");
            };
            let restore_dir = dir.clone();
            let count = tokio::task::spawn_blocking(move || restore_spotx_baks(&restore_dir))
                .await
                .context("spotx restore panicked")??;
            ctx.log(format!("[spotify] restored {count} SpotX backup file(s)"));
            #[cfg(windows)]
            if was_running {
                ctx.log("[spotify] restarting Spotify.exe...");
                super::relaunch_detached(&dir.join("Spotify.exe"), &[]);
            }
            Ok(PatchReport {
                summary: format!("Restored Spicetify & {count} SpotX backup file(s)"),
                warnings: vec![],
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_spotx_baks_moves_files_back() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("Apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(dir.path().join("Spotify.dll.bak"), b"clean-dll").unwrap();
        std::fs::write(dir.path().join("Spotify.dll"), b"patched-dll").unwrap();
        std::fs::write(apps.join("xpui.bak"), b"clean-xpui").unwrap();

        let count = restore_spotx_baks(dir.path()).unwrap();
        assert_eq!(count, 2);
        assert_eq!(
            std::fs::read(dir.path().join("Spotify.dll")).unwrap(),
            b"clean-dll"
        );
        assert!(!dir.path().join("Spotify.dll.bak").exists());
        assert_eq!(std::fs::read(apps.join("xpui.spa")).unwrap(), b"clean-xpui");
    }
}
