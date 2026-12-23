use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};

const MAS_AIO_URL: &str = "https://raw.githubusercontent.com/massgravel/Microsoft-Activation-Scripts/master/MAS/All-In-One-Version-KL/MAS_AIO.cmd";
const MIN_MAS_BYTES: usize = 50_000;
const MAX_MAS_BYTES: usize = 5 * 1024 * 1024;

pub static META: PatcherMeta = PatcherMeta {
    id: "mas",
    name: "Microsoft Activation Scripts (MAS)",
    description: "Live-fetches MAS_AIO.cmd (inline in TUI when elevated, single cmd window otherwise).",
    category: Category::Activation,
    upstream_repo: Some("massgravel/Microsoft-Activation-Scripts"),
    needs_admin: true,
    forbids_admin: false,
    supports_restore: false,
};

/// Validates that a script path is safe to pass through `cmd.exe /c call "..."`.
fn ensure_safe_cmd_path(cmd_path: &Path) -> Result<String> {
    let raw = cmd_path.to_string_lossy().into_owned();
    if raw.is_empty()
        || raw.chars().any(|c| {
            matches!(
                c,
                '"' | '%' | '!' | '&' | '|' | '<' | '>' | '^' | '\r' | '\n'
            )
        })
    {
        bail!("unsafe characters in MAS script path: {raw}");
    }
    Ok(raw)
}

/// Live-fetches `MAS_AIO.cmd` directly (no PowerShell wrapper window).
/// Writes raw bytes verbatim so CRLF line endings and the trailing empty line stay intact.
pub async fn fetch_mas_cmd(client: &reqwest::Client, data_dir: &Path) -> Result<PathBuf> {
    let bytes =
        crate::infra::http::fetch_bytes_limited(client, MAS_AIO_URL, MAX_MAS_BYTES, true).await?;
    let text = std::str::from_utf8(&bytes).unwrap_or("");
    let has_crlf = bytes.windows(2).any(|w| w == b"\r\n");
    if bytes.len() < MIN_MAS_BYTES
        || !has_crlf
        || !bytes.ends_with(b"\n")
        || (!text.contains("Microsoft_Activation_Scripts") && !text.contains("@set masver="))
    {
        bail!(
            "MAS_AIO.cmd response unexpectedly invalid ({} B); refusing launch",
            bytes.len()
        );
    }
    let path = data_dir.join("tools").join("mas").join("MAS_AIO.cmd");
    let write_path = path.clone();
    tokio::task::spawn_blocking(move || crate::state::atomic_write_bytes(&write_path, &bytes))
        .await
        .context("MAS write panicked")??;
    Ok(path)
}

/// Runs a fetched `MAS_AIO.cmd` in the current elevated console (used inline by CLI and
/// suspended-TUI mode).
pub fn run_mas_inline(cmd_path: &Path) -> Result<()> {
    let safe_path = ensure_safe_cmd_path(cmd_path)?;
    let status = std::process::Command::new("cmd.exe")
        .args(["/c", "call", &safe_path])
        .status()
        .with_context(|| format!("failed running {}", cmd_path.display()))?;
    if !status.success() {
        bail!("MAS exited with {status}");
    }
    Ok(())
}

/// Launches `MAS_AIO.cmd` in a single elevated `cmd.exe` window (no PowerShell wrapper).
pub fn run_mas_elevated_window(cmd_path: &Path) -> Result<()> {
    let safe_path = ensure_safe_cmd_path(cmd_path)?;
    let params = format!("/c call \"{safe_path}\"");
    match crate::elevation::run_elevated_and_wait(Path::new("cmd.exe"), &params) {
        Ok(0) => Ok(()),
        Ok(code) => bail!("MAS exited with code {code}"),
        Err(crate::elevation::ERROR_CANCELLED) => {
            bail!("Administrator prompt cancelled for MAS.")
        }
        Err(e) => bail!("Failed launching elevated MAS window (error {e})"),
    }
}

pub struct MasPatcher;

impl Patcher for MasPatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            PatchStatus::Installed {
                version: Some("Windows".into()),
                path: None,
            }
        })
    }

    fn apply<'a>(
        &'a self,
        ctx: &'a PatchContext,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            let warnings = vec![
                "Smart App Control (on or evaluation mode) breaks Ohook.".into(),
                "MAS_AIO.cmd runs inline when elevated, or in a single elevated cmd.exe window otherwise."
                    .into(),
            ];
            if dry_run {
                return Ok(PatchReport {
                    summary: format!(
                        "[dry-run] Would fetch MAS_AIO.cmd from {MAS_AIO_URL} and run via cmd.exe"
                    ),
                    warnings,
                });
            }
            ctx.log("[mas] fetching MAS_AIO.cmd...");
            let path = fetch_mas_cmd(&ctx.client, &ctx.data_dir).await?;
            if crate::elevation::is_elevated() {
                tokio::task::spawn_blocking(move || run_mas_inline(&path))
                    .await
                    .context("MAS task panicked")??;
            } else {
                tokio::task::spawn_blocking(move || run_mas_elevated_window(&path))
                    .await
                    .context("MAS elevated task panicked")??;
            }
            Ok(PatchReport {
                summary: "MAS session closed".into(),
                warnings,
            })
        })
    }

    fn restore<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            bail!("MAS manages its own uninstall options inside its interactive menu")
        })
    }
}
