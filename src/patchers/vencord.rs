use anyhow::{Context, Result, bail};
use std::path::PathBuf;

use super::{BoxFuture, Category, PatchContext, PatchReport, PatchStatus, Patcher, PatcherMeta};

const CLI_URL: &str =
    "https://github.com/Vencord/Installer/releases/latest/download/VencordInstallerCli.exe";
const MAX_CLI_BYTES: usize = 30 * 1024 * 1024;

fn parse_app_version(name: &str) -> Option<Vec<u64>> {
    let rest = name.strip_prefix("app-")?;
    if rest.is_empty() {
        return None;
    }
    let parts: Option<Vec<u64>> = rest.split('.').map(|p| p.parse::<u64>().ok()).collect();
    parts
}

pub static META: PatcherMeta = PatcherMeta {
    id: "vencord",
    name: "Vencord + OpenAsar (Discord)",
    description: "Downloads VencordInstallerCli.exe and installs/repairs Vencord + OpenAsar unelevated.",
    category: Category::Modding,
    upstream_repo: Some("Vencord/Installer"),
    needs_admin: false,
    forbids_admin: true,
    supports_restore: true,
};

pub struct VencordPatcher;

#[derive(Debug, Clone)]
pub struct DiscordInstall {
    pub channel: &'static str,
    pub root: PathBuf,
    pub patched: bool,
}

pub fn detect_discord_installs() -> Vec<DiscordInstall> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return vec![];
    };
    let channels = [
        ("stable", "Discord"),
        ("ptb", "DiscordPTB"),
        ("canary", "DiscordCanary"),
        ("dev", "DiscordDevelopment"),
    ];
    let mut found = Vec::new();
    for (channel, folder) in channels {
        let root = local.join(folder);
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut best: Option<(Vec<u64>, PathBuf)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(ver) = parse_app_version(&name) {
                let resources = entry.path().join("resources");
                if resources.is_dir() && best.as_ref().is_none_or(|(b, _)| ver > *b) {
                    best = Some((ver, resources));
                }
            }
        }
        if let Some((_, resources)) = best {
            let patched = resources.join("_app.asar").is_file();
            found.push(DiscordInstall {
                channel,
                root,
                patched,
            });
        }
    }
    found
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn channel_process_name(channel: &str) -> &'static str {
    match channel {
        "ptb" => "DiscordPTB.exe",
        "canary" => "DiscordCanary.exe",
        "dev" => "DiscordDevelopment.exe",
        _ => "Discord.exe",
    }
}

/// Builds canonical single-dash VencordInstallerCli v1.6.1 arguments.
/// `-branch dev` is rejected upstream, so `dev` MUST use `-location <path>` exclusively.
pub fn build_cli_args(action: &str, install: &DiscordInstall) -> Vec<String> {
    let mut args = vec![format!("-{action}")];
    if install.channel == "dev" {
        args.push("-location".into());
        args.push(install.root.to_string_lossy().into_owned());
    } else {
        args.push("-branch".into());
        args.push(install.channel.into());
    }
    args
}

async fn ensure_cli(ctx: &PatchContext) -> Result<PathBuf> {
    let exe = ctx.data_dir.join("tools").join("VencordInstallerCli.exe");
    ctx.log("[vencord] fetching VencordInstallerCli.exe...");
    let bytes =
        crate::infra::http::fetch_bytes_limited(&ctx.client, CLI_URL, MAX_CLI_BYTES, true).await?;
    let write_exe = exe.clone();
    tokio::task::spawn_blocking(move || crate::state::atomic_write_bytes(&write_exe, &bytes))
        .await
        .context("vencord CLI write panicked")??;
    Ok(exe)
}

impl Patcher for VencordPatcher {
    fn meta(&self) -> &'static PatcherMeta {
        &META
    }

    fn detect<'a>(&'a self, _ctx: &'a PatchContext) -> BoxFuture<'a, PatchStatus> {
        Box::pin(async move {
            let installs = detect_discord_installs();
            if let Some(p) = installs.iter().find(|i| i.patched) {
                PatchStatus::Patched {
                    version: Some(p.channel.into()),
                    path: Some(p.root.clone()),
                }
            } else if let Some(i) = installs.first() {
                PatchStatus::Installed {
                    version: Some(i.channel.into()),
                    path: Some(i.root.clone()),
                }
            } else {
                PatchStatus::NotInstalled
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
                bail!("Vencord MUST NOT run elevated — relaunch dank-tool without Administrator.");
            }
            let installs = detect_discord_installs();
            let Some(target) = installs.first() else {
                bail!("no Discord installation found under %LOCALAPPDATA%");
            };
            let action = if target.patched { "repair" } else { "install" };
            let args = build_cli_args(action, target);
            if dry_run {
                let oa_args = build_cli_args("install-openasar", target);
                return Ok(PatchReport {
                    summary: format!(
                        "[dry-run] Would run VencordInstallerCli.exe {} then {}",
                        args.join(" "),
                        oa_args.join(" ")
                    ),
                    warnings: vec![],
                });
            }
            #[cfg(windows)]
            let proc_name = channel_process_name(target.channel);
            #[cfg(windows)]
            let was_running = super::is_process_running(proc_name).await;
            #[cfg(windows)]
            if was_running {
                ctx.log(format!("[vencord] stopping {proc_name}..."));
                super::kill_process(proc_name).await;
            }

            let cli = ensure_cli(ctx).await?;
            let mut cmd = tokio::process::Command::new(&cli);
            cmd.args(&args);
            let status = super::run_child_with_timeout(
                &mut cmd,
                std::time::Duration::from_secs(180),
                "VencordInstallerCli",
                Some(&ctx.log_tx),
            )
            .await?;
            if !status.success() {
                bail!("VencordInstallerCli exited with {status}");
            }
            let oa_args = build_cli_args("install-openasar", target);
            let mut oa_cmd = tokio::process::Command::new(&cli);
            oa_cmd.args(&oa_args);
            let (oa_status, oa_out) = super::run_child_with_timeout_captured(
                &mut oa_cmd,
                std::time::Duration::from_secs(180),
                "VencordInstallerCli OpenAsar",
                Some(&ctx.log_tx),
            )
            .await?;
            let already_installed = oa_out.to_ascii_lowercase().contains("already installed");
            if !oa_status.success() && !already_installed {
                bail!("VencordInstallerCli -install-openasar exited with {oa_status}");
            }
            if already_installed {
                ctx.log("[vencord] OpenAsar already installed — skipping.");
            }
            #[cfg(windows)]
            if was_running {
                ctx.log(format!("[vencord] restarting {proc_name}..."));
                super::relaunch_detached(
                    &target.root.join("Update.exe"),
                    &["--processStart", proc_name],
                );
            }
            let oa_note = if already_installed {
                "OpenAsar already installed"
            } else {
                "OpenAsar installed"
            };
            Ok(PatchReport {
                summary: format!(
                    "Vencord {action} + {oa_note} for Discord ({})",
                    target.channel
                ),
                warnings: vec![],
            })
        })
    }

    fn restore<'a>(&'a self, ctx: &'a PatchContext) -> BoxFuture<'a, Result<PatchReport>> {
        Box::pin(async move {
            if crate::elevation::is_elevated() {
                bail!("Vencord uninstall MUST NOT run elevated.");
            }
            let installs = detect_discord_installs();
            let Some(target) = installs.iter().find(|i| i.patched) else {
                bail!("no patched Discord installation found");
            };
            #[cfg(windows)]
            let proc_name = channel_process_name(target.channel);
            #[cfg(windows)]
            let was_running = super::is_process_running(proc_name).await;
            #[cfg(windows)]
            if was_running {
                super::kill_process(proc_name).await;
            }

            let cli = ensure_cli(ctx).await?;
            let oa_args = build_cli_args("uninstall-openasar", target);
            let mut oa_cmd = tokio::process::Command::new(&cli);
            oa_cmd.args(&oa_args);
            match super::run_child_with_timeout(
                &mut oa_cmd,
                std::time::Duration::from_secs(120),
                "VencordInstallerCli uninstall OpenAsar",
                Some(&ctx.log_tx),
            )
            .await
            {
                Ok(st) if st.success() => {}
                Ok(st) => {
                    ctx.log(format!(
                        "[vencord] WARN: uninstall-openasar exited with {st}"
                    ));
                }
                Err(e) => {
                    ctx.log(format!("[vencord] WARN: uninstall-openasar failed: {e}"));
                }
            }

            let args = build_cli_args("uninstall", target);
            let mut cmd = tokio::process::Command::new(&cli);
            cmd.args(&args);
            let status = super::run_child_with_timeout(
                &mut cmd,
                std::time::Duration::from_secs(180),
                "VencordInstallerCli",
                Some(&ctx.log_tx),
            )
            .await?;
            if !status.success() {
                bail!("VencordInstallerCli uninstall exited with {status}");
            }
            #[cfg(windows)]
            if was_running {
                super::relaunch_detached(
                    &target.root.join("Update.exe"),
                    &["--processStart", proc_name],
                );
            }
            Ok(PatchReport {
                summary: format!(
                    "Uninstalled Vencord + OpenAsar from Discord ({})",
                    target.channel
                ),
                warnings: vec![],
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_channel_uses_location_never_branch() {
        let dev = DiscordInstall {
            channel: "dev",
            root: PathBuf::from(r"C:\Users\u\AppData\Local\DiscordDevelopment"),
            patched: false,
        };
        let args = build_cli_args("install", &dev);
        assert_eq!(args[0], "-install");
        assert!(args.contains(&"-location".into()));
        assert!(!args.contains(&"-branch".into()));

        let stable = DiscordInstall {
            channel: "stable",
            ..dev
        };
        let sargs = build_cli_args("repair", &stable);
        assert_eq!(sargs, vec!["-repair", "-branch", "stable"]);
        assert_eq!(channel_process_name("dev"), "DiscordDevelopment.exe");
        assert_eq!(channel_process_name("ptb"), "DiscordPTB.exe");
        assert_eq!(channel_process_name("canary"), "DiscordCanary.exe");
        assert_eq!(channel_process_name("stable"), "Discord.exe");
    }

    #[test]
    fn app_version_sorts_numerically() {
        assert!(parse_app_version("app-1.0.10").unwrap() > parse_app_version("app-1.0.9").unwrap());
        assert_eq!(parse_app_version("app-invalid"), None);
    }
}
