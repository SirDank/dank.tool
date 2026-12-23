use anyhow::{Context, Result, bail};
use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::Client;
use semver::Version;
use serde::Deserialize;
use std::fs;
use std::path::Path;

use crate::infra::http::{fetch_bytes_limited, is_https_url, is_safe_asset_name};
use crate::state::sha256_bytes;

const REPO: &str = "SirDank/dank.tool";
const MAX_SUMS_BYTES: usize = 64 * 1024;
const MAX_SIG_BYTES: usize = 1024;
const MAX_UPDATE_BYTES: usize = 150 * 1024 * 1024;
const DEFAULT_UPDATE_PUBKEY_HEX: &str =
    "4b8635ff195f40230bd9fab89fb866108d860e426840cb9fffc62a5101125ff7";
const UPDATE_PUBKEY_HEX: Option<&str> = match option_env!("UPDATE_PUBKEY_HEX") {
    Some(s) if !s.is_empty() => Some(s),
    _ => Some(DEFAULT_UPDATE_PUBKEY_HEX),
};

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: Version,
    pub installer_name: Option<String>,
    pub installer_url: Option<String>,
    pub portable_name: Option<String>,
    pub portable_url: Option<String>,
    pub checksums_url: String,
    pub signature_url: Option<String>,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

pub fn parse_version(tag: &str) -> Result<Version> {
    let trimmed = tag.trim().trim_start_matches('v');
    Version::parse(trimmed).with_context(|| format!("invalid semver tag '{tag}'"))
}

pub fn is_newer(current: &str, candidate: &str) -> Result<bool> {
    Ok(parse_version(candidate)? > parse_version(current)?)
}

/// Checks GitHub Releases for a newer version than `CARGO_PKG_VERSION`.
pub async fn check_for_update(client: &Client) -> Result<Option<UpdateInfo>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let raw = fetch_bytes_limited(client, &url, 2 * 1024 * 1024, true).await?;
    let release: GhRelease = serde_json::from_slice(&raw).context("invalid GitHub release JSON")?;
    if !is_newer(env!("CARGO_PKG_VERSION"), &release.tag_name)? {
        return Ok(None);
    }

    let find = |pred: &dyn Fn(&str) -> bool| {
        release
            .assets
            .iter()
            .find(|a| pred(&a.name))
            .map(|a| (a.name.clone(), a.browser_download_url.clone()))
    };
    let installer = find(&|n| n.ends_with(".exe") && n.contains("setup"));
    let portable = find(&|n| n.ends_with(".exe") && n.contains("portable"));
    let (_, checksums_url) =
        find(&|n| n == "SHA256SUMS.txt").context("release missing SHA256SUMS.txt")?;
    let signature_url = find(&|n| n == "SHA256SUMS.txt.sig").map(|(_, u)| u);

    if installer.is_none() && portable.is_none() {
        bail!("release missing both setup .exe and portable .exe assets");
    }
    if let Some((ref name, ref url)) = installer
        && (!is_safe_asset_name(name) || !is_https_url(url))
    {
        bail!("release contains unsafe setup asset filename or URL");
    }
    if let Some((ref name, ref url)) = portable
        && (!is_safe_asset_name(name) || !is_https_url(url))
    {
        bail!("release contains unsafe portable asset filename or URL");
    }
    if !is_https_url(&checksums_url) || signature_url.as_deref().is_some_and(|u| !is_https_url(u)) {
        bail!("release contains non-HTTPS checksum/signature URL");
    }

    let (installer_name, installer_url) = match installer {
        Some((n, u)) => (Some(n), Some(u)),
        None => (None, None),
    };
    let (portable_name, portable_url) = match portable {
        Some((n, u)) => (Some(n), Some(u)),
        None => (None, None),
    };

    Ok(Some(UpdateInfo {
        version: parse_version(&release.tag_name)?,
        installer_name,
        installer_url,
        portable_name,
        portable_url,
        checksums_url,
        signature_url,
    }))
}

/// Extracts expected SHA-256 hex digest for `asset_name` from a `SHA256SUMS.txt` body.
pub fn find_checksum(sums_body: &str, asset_name: &str) -> Option<String> {
    sums_body.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset_name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(hash.to_ascii_lowercase())
        } else {
            None
        }
    })
}

pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<()> {
    let actual = sha256_bytes(bytes);
    if !actual.eq_ignore_ascii_case(expected_hex) {
        bail!("SHA-256 mismatch: expected {expected_hex}, got {actual}");
    }
    Ok(())
}

/// Verifies detached Ed25519 signature over `sums_bytes` when `UPDATE_PUBKEY_HEX` is compiled in.
pub fn verify_sums_signature(sums_bytes: &[u8], sig_bytes: &[u8]) -> Result<()> {
    let Some(pubkey_hex) = UPDATE_PUBKEY_HEX.filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let pub_raw: [u8; 32] = hex::decode(pubkey_hex)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("UPDATE_PUBKEY_HEX must be 32 bytes"))?;
    let sig_raw: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("signature must be 64 bytes"))?;
    let key = VerifyingKey::from_bytes(&pub_raw)?;
    let sig = Signature::from_bytes(&sig_raw);
    key.verify_strict(sums_bytes, &sig)
        .context("Ed25519 signature verification failed")
}

/// Portable Rename-Swap is disabled under Program Files, OneDrive-synced paths, or read-only dirs.
pub fn is_portable_update_allowed(dir: &Path) -> bool {
    let normalized = dir
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    if normalized.contains("\\program files") || normalized.contains("\\onedrive") {
        return false;
    }
    tempfile::NamedTempFile::new_in(dir).is_ok()
}

/// Downloads, verifies (mandatory Ed25519 + mandatory SHA-256), and applies `info`.
/// Portable builds perform a same-volume Rename-Swap; installer builds launch setup `.exe`.
pub async fn apply_update(client: &Client, info: &UpdateInfo, portable: bool) -> Result<String> {
    let exe_path = std::env::current_exe()?;
    let exe_dir = exe_path
        .parent()
        .context("cannot resolve executable directory")?;
    if portable && !is_portable_update_allowed(exe_dir) {
        bail!("portable self-update disabled in {}", exe_dir.display());
    }

    let sums_bytes = fetch_bytes_limited(client, &info.checksums_url, MAX_SUMS_BYTES, true).await?;
    if UPDATE_PUBKEY_HEX.is_some_and(|s| !s.is_empty()) {
        let sig_url = info
            .signature_url
            .as_deref()
            .context("release missing SHA256SUMS.txt.sig required by UPDATE_PUBKEY_HEX")?;
        let sig_bytes = fetch_bytes_limited(client, sig_url, MAX_SIG_BYTES, true).await?;
        verify_sums_signature(&sums_bytes, &sig_bytes)?;
    }
    let sums_text = std::str::from_utf8(&sums_bytes).context("SHA256SUMS.txt is not UTF-8")?;

    let (asset_name, asset_url) = if portable {
        (
            info.portable_name
                .as_deref()
                .context("release missing portable .exe asset")?,
            info.portable_url
                .as_deref()
                .context("release missing portable .exe URL")?,
        )
    } else {
        (
            info.installer_name
                .as_deref()
                .context("release missing setup .exe asset")?,
            info.installer_url
                .as_deref()
                .context("release missing setup .exe URL")?,
        )
    };
    if !is_safe_asset_name(asset_name) {
        bail!("unsafe update asset filename: {asset_name}");
    }
    let expected = find_checksum(sums_text, asset_name)
        .with_context(|| format!("SHA256SUMS.txt missing entry for {asset_name}"))?;
    let payload = fetch_bytes_limited(client, asset_url, MAX_UPDATE_BYTES, true).await?;
    verify_sha256(&payload, &expected)?;

    if portable {
        let staged = exe_path.with_extension("exe.new");
        let backup = exe_path.with_extension("exe.old");
        crate::state::atomic_write_bytes(&staged, &payload)?;
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        fs::rename(&exe_path, &backup)?;
        if let Err(e) = fs::rename(&staged, &exe_path) {
            let _ = fs::rename(&backup, &exe_path);
            return Err(e.into());
        }
        Ok(format!(
            "Updated portable binary to {}. Restart dank-tool to use it.",
            info.version
        ))
    } else {
        let setup_path = std::env::temp_dir().join(asset_name);
        crate::state::atomic_write_bytes(&setup_path, &payload)?;
        std::process::Command::new(&setup_path)
            .args(["/SILENT", "/NORESTART", "/CLOSEAPPLICATIONS"])
            .spawn()
            .with_context(|| format!("failed launching {}", setup_path.display()))?;
        Ok(format!(
            "Verified and launched {} — exiting to complete install.",
            asset_name
        ))
    }
}

/// Cleans up leftover `dank-tool.exe.old` created by a previous portable Rename-Swap.
pub fn cleanup_old_exe() {
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("exe.old");
        if old.exists() {
            let _ = fs::remove_file(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn semver_and_checksum_parsing() {
        assert!(is_newer("3.2.9", "v4.0.0").unwrap());
        assert!(!is_newer("4.0.0", "4.0.0").unwrap());
        let body = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  dank-tool-setup-4.0.0.exe\n";
        assert_eq!(
            find_checksum(body, "dank-tool-setup-4.0.0.exe").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        let bad = "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz  dank-tool-setup-4.0.0.exe\n";
        assert!(find_checksum(bad, "dank-tool-setup-4.0.0.exe").is_none());
        assert!(verify_sha256(b"hello", &sha256_bytes(b"hello")).is_ok());
        assert!(verify_sha256(b"hello", "00").is_err());
    }

    #[test]
    fn ed25519_signature_round_trip() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let vk = sk.verifying_key();
        let msg = b"sha256sums-body";
        let sig = sk.sign(msg);
        assert!(vk.verify_strict(msg, &sig).is_ok());
        assert!(vk.verify_strict(b"tampered", &sig).is_err());
    }

    #[test]
    fn portable_gate_blocks_program_files_and_onedrive() {
        assert!(!is_portable_update_allowed(Path::new(
            r"C:\Program Files\dank-tool"
        )));
        assert!(!is_portable_update_allowed(Path::new(
            "C:/Users/u/OneDrive/dank-tool"
        )));
        let tmp = tempfile::tempdir().unwrap();
        assert!(is_portable_update_allowed(tmp.path()));
    }
}
