pub mod mas;
pub mod millennium;
pub mod revo;
pub mod slimbrave;
pub mod spotify;
pub mod vencord;
pub mod winrar;

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde::Serialize;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use tokio::sync::mpsc;

use crate::config::Settings;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Category {
    Modding,
    Debloat,
    Activation,
    License,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Modding => "Modding",
            Self::Debloat => "Debloat",
            Self::Activation => "Activation",
            Self::License => "License",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub enum PatchStatus {
    NotInstalled,
    Installed {
        version: Option<String>,
        path: Option<PathBuf>,
    },
    Patched {
        version: Option<String>,
        path: Option<PathBuf>,
    },
    #[allow(dead_code)] // honey: surfaced when per-patcher detect returns errors
    Error(String),
}

impl PatchStatus {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::NotInstalled => "Not installed",
            Self::Installed { .. } => "Installed",
            Self::Patched { .. } => "Patched",
            Self::Error(_) => "Error",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PatcherMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: Category,
    pub upstream_repo: Option<&'static str>,
    pub needs_admin: bool,
    pub forbids_admin: bool,
    pub supports_restore: bool,
}

pub struct PatchContext {
    pub client: Client,
    pub data_dir: PathBuf,
    #[allow(dead_code)] // honey: Phase 5 wires settings-aware patcher options
    pub settings: Settings,
    pub log_tx: mpsc::Sender<String>,
}

impl PatchContext {
    pub fn log(&self, line: impl Into<String>) {
        let _ = self.log_tx.try_send(line.into());
    }
}

#[derive(Debug, Clone, Default)]
pub struct PatchReport {
    pub summary: String,
    pub warnings: Vec<String>,
}

pub trait Patcher: Send + Sync {
    fn meta(&self) -> &'static PatcherMeta;
    fn detect<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus>;
    fn apply<'a>(
        &'a self,
        ctx: &'a PatchContext,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<PatchReport>>;
    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>>;
}

pub fn all_patchers() -> Vec<Box<dyn Patcher>> {
    vec![
        Box::new(spotify::SpotifyPatcher),
        Box::new(vencord::VencordPatcher),
        Box::new(millennium::MillenniumPatcher),
        Box::new(slimbrave::SlimBravePatcher),
        Box::new(mas::MasPatcher),
        Box::new(winrar::WinRarPatcher),
        Box::new(revo::RevoPatcher),
    ]
}

pub fn find_patcher(id: &str) -> Option<Box<dyn Patcher>> {
    all_patchers()
        .into_iter()
        .find(|p| p.meta().id.eq_ignore_ascii_case(id))
}

/// Safely extracts an opened `ZipArchive` into `dest`, rejecting path traversal entries
/// (Zip Slip), optionally stripping a single common root folder, and enforcing a byte cap.
pub fn extract_zip_archive_with_options<R: io::Read + io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    dest: &Path,
    strip_root: bool,
    max_total_bytes: u64,
) -> Result<usize> {
    use std::io::Read;
    std::fs::create_dir_all(dest)?;

    let mut total_written = 0u64;
    let mut count = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel_path) = entry.enclosed_name() else {
            bail!(
                "unsafe ZIP entry path rejected: {}",
                entry.name().unwrap_or_default()
            );
        };
        let target_rel: PathBuf = if strip_root {
            let mut comps = rel_path.components();
            if comps.next().is_none() {
                continue;
            }
            let stripped: PathBuf = comps.collect();
            if stripped.as_os_str().is_empty() {
                continue;
            }
            stripped
        } else {
            rel_path
        };
        let out_path = dest.join(target_rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
        } else {
            let remaining = max_total_bytes.saturating_sub(total_written);
            if remaining == 0 {
                bail!("ZIP archive exceeded {max_total_bytes}-byte extraction limit");
            }
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out_file = std::fs::File::create(&out_path)?;
            let mut limited = (&mut entry).take(remaining.saturating_add(1));
            let written = io::copy(&mut limited, &mut out_file)?;
            total_written = total_written.saturating_add(written);
            if total_written > max_total_bytes {
                let _ = std::fs::remove_file(&out_path);
                bail!("ZIP archive exceeded {max_total_bytes}-byte extraction limit");
            }
            count += 1;
        }
    }
    Ok(count)
}

/// Safely extracts a ZIP archive into `dest`, rejecting path traversal entries (Zip Slip),
/// optionally stripping a single common root folder, and enforcing a total extracted byte cap.
pub fn extract_zip_with_options(
    zip_bytes: &[u8],
    dest: &Path,
    strip_root: bool,
    max_total_bytes: u64,
) -> Result<usize> {
    let mut archive =
        zip::ZipArchive::new(io::Cursor::new(zip_bytes)).context("invalid ZIP archive")?;
    extract_zip_archive_with_options(&mut archive, dest, strip_root, max_total_bytes)
}

/// Safely extracts a ZIP archive into `dest`, rejecting path traversal entries (Zip Slip).
pub fn extract_zip_safe(zip_bytes: &[u8], dest: &Path) -> Result<usize> {
    extract_zip_with_options(zip_bytes, dest, false, 512 * 1024 * 1024)
}

/// Strips ANSI CSI/OSC escape sequences and ASCII control characters without altering `§`
/// or collapsing intentional indentation.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut prev = '\0';
                    for c in chars.by_ref() {
                        if c == '\x07' || (prev == '\x1b' && c == '\\') {
                            break;
                        }
                        prev = c;
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if ch.is_control() && ch != '\t' {
            continue;
        }
        out.push(ch);
    }
    out.trim_end().to_string()
}

#[cfg(windows)]
pub fn read_reg_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    let sub_w: Vec<u16> = OsStr::new(subkey).encode_wide().chain(Some(0)).collect();
    let val_w: Vec<u16> = OsStr::new(value_name)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `sub_w` is NUL-terminated UTF-16 and `hkey` is initialized on success.
    if unsafe { RegOpenKeyExW(root, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let mut ty = 0u32;
    let mut len = 0u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null(),
            &mut ty,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if res != 0 || (ty != REG_SZ && ty != REG_EXPAND_SZ) || len == 0 {
        unsafe { RegCloseKey(hkey) };
        return None;
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2)];
    let res2 = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null(),
            &mut ty,
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if res2 != 0 {
        return None;
    }
    let trimmed_len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..trimmed_len]))
}

#[cfg(windows)]
pub fn read_reg_dword(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
) -> Option<u32> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        HKEY, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    let sub_w: Vec<u16> = OsStr::new(subkey).encode_wide().chain(Some(0)).collect();
    let val_w: Vec<u16> = OsStr::new(value_name)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `sub_w` is NUL-terminated UTF-16 and `hkey` is initialized on success.
    if unsafe { RegOpenKeyExW(root, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return None;
    }
    let mut ty = 0u32;
    let mut data = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null(),
            &mut ty,
            (&mut data as *mut u32).cast(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if res == 0 && ty == REG_DWORD {
        Some(data)
    } else {
        None
    }
}

/// Runs a Tokio child with `kill_on_drop(true)` and an explicit deadline, keeping
/// `Child` outside the timeout future so termination and exit reaping always complete.
/// When `log_tx` is `Some`, stdout/stderr are piped and forwarded ANSI-stripped into the log
/// channel so output never corrupts `ratatui`'s alternate screen.
pub async fn run_child_with_timeout(
    cmd: &mut tokio::process::Command,
    timeout: std::time::Duration,
    label: &str,
    log_tx: Option<&mpsc::Sender<String>>,
) -> Result<std::process::ExitStatus> {
    let (status, _) = run_child_with_timeout_captured(cmd, timeout, label, log_tx).await?;
    Ok(status)
}

/// Same as `run_child_with_timeout`, also returning captured ANSI-stripped stdout/stderr
/// (bounded to 64 KiB) so callers can inspect idempotent tool messages (e.g. OpenAsar).
pub async fn run_child_with_timeout_captured(
    cmd: &mut tokio::process::Command,
    timeout: std::time::Duration,
    label: &str,
    log_tx: Option<&mpsc::Sender<String>>,
) -> Result<(std::process::ExitStatus, String)> {
    const MAX_CAPTURE: usize = 64 * 1024;
    if log_tx.is_some() {
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
    }
    let mut child = cmd
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("failed to spawn {label}"))?;

    let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let mut pipe_tasks = Vec::new();
    if let Some(tx) = log_tx {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let push_cap = |buf: &std::sync::Arc<std::sync::Mutex<String>>, line: &str| {
            if let Ok(mut g) = buf.lock()
                && g.len() < MAX_CAPTURE
            {
                g.push_str(line);
                g.push('\n');
            }
        };
        if let Some(out) = child.stdout.take() {
            let tx_c = tx.clone();
            let cap_c = captured.clone();
            pipe_tasks.push(tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let clean = strip_ansi(&line);
                    if !clean.is_empty() {
                        push_cap(&cap_c, &clean);
                        let _ = tx_c.try_send(clean);
                    }
                }
            }));
        }
        if let Some(err) = child.stderr.take() {
            let tx_c = tx.clone();
            let cap_c = captured.clone();
            pipe_tasks.push(tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let clean = strip_ansi(&line);
                    if !clean.is_empty() {
                        push_cap(&cap_c, &clean);
                        let _ = tx_c.try_send(clean);
                    }
                }
            }));
        }
    }

    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(res) => {
            for t in pipe_tasks {
                let _ = t.await;
            }
            let status = res.with_context(|| format!("failed waiting for {label}"))?;
            let text = captured.lock().map(|g| g.clone()).unwrap_or_default();
            Ok((status, text))
        }
        Err(_) => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait()).await;
            for t in pipe_tasks {
                t.abort();
            }
            bail!(
                "{label} timed out after {}s and was terminated",
                timeout.as_secs()
            );
        }
    }
}

/// Checks if a Windows process image name is currently running via `tasklist`.
#[cfg(windows)]
pub async fn is_process_running(image_name: &str) -> bool {
    let mut cmd = tokio::process::Command::new("tasklist");
    cmd.args([
        "/FI",
        &format!("IMAGENAME eq {image_name}"),
        "/NH",
        "/FO",
        "CSV",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    let Ok(out) = tokio::time::timeout(std::time::Duration::from_secs(5), cmd.output()).await
    else {
        return false;
    };
    let Ok(out) = out else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    text.contains(&image_name.to_ascii_lowercase())
}

/// Relaunches a GUI executable detached without inheriting console stdio.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn relaunch_detached(exe: &Path, args: &[&str]) {
    if !exe.is_file() {
        return;
    }
    let _ = std::process::Command::new(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(windows)]
pub async fn kill_process(image_name: &str) {
    let mut cmd = tokio::process::Command::new("taskkill");
    cmd.args(["/F", "/T", "/IM", image_name])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = run_child_with_timeout(
        &mut cmd,
        std::time::Duration::from_secs(10),
        image_name,
        None,
    )
    .await;
}

/// Checks if a directory is writable by the current user via a collision-safe temp file probe.
pub fn is_dir_writable(dir: &Path) -> bool {
    tempfile::NamedTempFile::new_in(dir).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_seven_expected_patchers() {
        let ids: Vec<&str> = all_patchers().into_iter().map(|p| p.meta().id).collect();
        assert_eq!(
            ids,
            vec![
                "spotify",
                "vencord",
                "millennium",
                "slimbrave",
                "mas",
                "winrar",
                "revo"
            ]
        );
    }

    #[test]
    fn extract_zip_rejects_path_traversal() {
        use std::io::Write;
        let mut buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(io::Cursor::new(&mut buf));
            zw.start_file("../evil.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"boom").unwrap();
            zw.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_zip_safe(&buf, dir.path()).is_err());
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn run_child_with_timeout_kills_and_reports_elapsed() {
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]);
        let err = run_child_with_timeout(
            &mut cmd,
            std::time::Duration::from_millis(250),
            "sleeper",
            None,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }

    #[test]
    fn strip_ansi_preserves_section_sign_and_indentation() {
        let raw = "\x1b[32m  ok\x1b[0m \u{00a7}ahello\x1b]0;title\x07\r\n";
        assert_eq!(strip_ansi(raw), "  ok \u{00a7}ahello");
    }

    #[test]
    fn extract_zip_enforces_total_byte_limit() {
        use std::io::Write;
        let mut buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(io::Cursor::new(&mut buf));
            zw.start_file("root/a.bin", zip::write::SimpleFileOptions::default())
                .unwrap();
            zw.write_all(&[1u8; 64]).unwrap();
            zw.finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(extract_zip_with_options(&buf, dir.path(), true, 32).is_err());
        let ok_dir = tempfile::tempdir().unwrap();
        assert_eq!(
            extract_zip_with_options(&buf, ok_dir.path(), true, 128).unwrap(),
            1
        );
        assert!(ok_dir.path().join("a.bin").is_file());
    }
}
