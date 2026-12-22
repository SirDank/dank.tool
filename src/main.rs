mod cli;
mod config;
mod elevation;
mod infra;
mod logging;
mod patchers;
mod scanner;
mod state;
mod tui;

use anyhow::Result;
use clap::Parser;
use rust_i18n::t;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

rust_i18n::i18n!("locales", fallback = "en");

#[cfg(any(not(debug_assertions), test))]
fn redact_ipv4(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'.'))
        {
            let mut j = i;
            let mut octets = 0u8;
            let mut valid = true;
            while octets < 4 {
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let seg = &input[start..j];
                if seg.is_empty() || seg.len() > 3 || seg.parse::<u8>().is_err() {
                    valid = false;
                    break;
                }
                octets += 1;
                if octets < 4 {
                    if j < bytes.len() && bytes[j] == b'.' {
                        j += 1;
                    } else {
                        valid = false;
                        break;
                    }
                }
            }
            if valid
                && (j == bytes.len() || (!bytes[j].is_ascii_alphanumeric() && bytes[j] != b'.'))
            {
                out.push_str("<ip>");
                i = j;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(not(debug_assertions))]
fn scrub_sentry_text(s: &mut String, profile: &str, user: &str) {
    if !profile.is_empty() {
        *s = s.replace(profile, "%USERPROFILE%");
    }
    if !user.is_empty() {
        *s = s.replace(user, "<user>");
    }
    *s = redact_ipv4(s);
}

/// Returns a persisted random 128-bit hex install ID (no hardware ID, hostname, or PII)
/// for Sentry Crash-Free Users.
#[cfg(any(not(debug_assertions), test))]
fn load_or_create_anon_id(data_dir: &std::path::Path) -> String {
    let path = data_dir.join("anon_id");
    if let Ok(raw) = std::fs::read_to_string(&path) {
        let trimmed = raw.trim();
        if trimmed.len() == 32 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return trimmed.to_ascii_lowercase();
        }
    }
    let id = format!("{:032x}", rand::random::<u128>());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, &id);
    id
}

#[cfg(not(debug_assertions))]
const DEFAULT_SENTRY_DSN: &str =
    "https://676e58fc2418f12e31b50d19ea15a427@o458165.ingest.us.sentry.io/4512646670516224";

fn init_sentry(data_dir: &std::path::Path) -> Option<sentry::ClientInitGuard> {
    #[cfg(not(debug_assertions))]
    {
        let dsn = option_env!("SENTRY_DSN")
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_SENTRY_DSN);
        let user = std::env::var("USERNAME").unwrap_or_default();
        let profile = std::env::var("USERPROFILE").unwrap_or_default();
        let mut opts = sentry::ClientOptions::default();
        opts.release = Some(format!("dank-tool@{}", env!("CARGO_PKG_VERSION")).into());
        opts.send_default_pii = false;
        opts.auto_session_tracking = true;
        opts.session_mode = sentry::SessionMode::Application;
        opts.before_send = Some(std::sync::Arc::new(move |mut event| {
            if let Some(ref mut msg) = event.message {
                scrub_sentry_text(msg, &profile, &user);
            }
            for exc in &mut event.exception.values {
                if let Some(ref mut val) = exc.value {
                    scrub_sentry_text(val, &profile, &user);
                }
            }
            for bc in &mut event.breadcrumbs.values {
                if let Some(ref mut msg) = bc.message {
                    scrub_sentry_text(msg, &profile, &user);
                }
            }
            event.server_name = None;
            Some(event)
        }));
        let guard = sentry::init((dsn, opts));
        let anon_id = load_or_create_anon_id(data_dir);
        sentry::configure_scope(|scope| {
            scope.set_user(Some(sentry::User {
                id: Some(anon_id),
                ..Default::default()
            }));
        });
        Some(guard)
    }
    #[cfg(debug_assertions)]
    {
        let _ = data_dir;
        None
    }
}

fn is_elevated_child(cli: &cli::Cli) -> bool {
    matches!(
        &cli.command,
        Some(cli::Commands::Patch { elevated: true, .. })
            | Some(cli::Commands::Restore { elevated: true, .. })
    )
}

fn main() -> Result<()> {
    let data_dir = config::data_dir();
    // Sentry MUST initialize before constructing the Tokio runtime.
    let _sentry = init_sentry(&data_dir);

    infra::updater::cleanup_old_exe();
    let settings = config::load_settings(&data_dir);
    rust_i18n::set_locale(&settings.language);

    let parsed = cli::Cli::parse();
    if parsed.command.is_some() {
        logging::init_cli_logging();
    }

    // Elevated child helper invocations skip the single-instance mutex so the parent TUI can wait.
    let _mutex = if is_elevated_child(&parsed) {
        None
    } else {
        match elevation::SingleInstanceMutex::acquire() {
            Ok(m) => Some(m),
            Err(()) => {
                eprintln!("{}", t!("app.already_running"));
                std::process::exit(1);
            }
        }
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    rt.block_on(async_main(parsed, data_dir, settings))
}

async fn async_main(
    parsed: cli::Cli,
    data_dir: std::path::PathBuf,
    mut settings: config::Settings,
) -> Result<()> {
    let client = infra::http::build_client()?;
    match parsed.command {
        None => tui::run_tui(settings, data_dir, parsed.ascii_borders).await?,
        Some(cli::Commands::List { json }) => {
            let metas: Vec<_> = patchers::all_patchers()
                .into_iter()
                .map(|p| p.meta())
                .collect();
            if json {
                let arr: Vec<_> = metas
                    .iter()
                    .map(|m| {
                        serde_json::json!({
                            "id": m.id,
                            "name": m.name,
                            "category": m.category.label(),
                            "needs_admin": m.needs_admin,
                            "forbids_admin": m.forbids_admin,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&arr)?);
            } else {
                for m in metas {
                    println!("{:<12} {:<10} {}", m.id, m.category.label(), m.name);
                }
            }
        }
        Some(cli::Commands::Status { id, json }) => {
            let (log_tx, _) = logging::new_log_channel();
            let ctx = patchers::PatchContext {
                client,
                data_dir,
                settings,
                log_tx,
            };
            let list: Vec<_> = if let Some(target) = id {
                let p = patchers::find_patcher(&target)
                    .ok_or_else(|| anyhow::anyhow!("unknown patcher '{target}'"))?;
                vec![p]
            } else {
                patchers::all_patchers()
            };
            let mut out = Vec::new();
            for p in list {
                let st = p.detect(&ctx).await;
                if json {
                    out.push(serde_json::json!({
                        "id": p.meta().id,
                        "status": st,
                    }));
                } else {
                    println!("{:<12} {}", p.meta().id, st.short_label());
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&out)?);
            }
        }
        Some(cli::Commands::Patch { id, dry_run, .. }) => {
            let p = patchers::find_patcher(&id)
                .ok_or_else(|| anyhow::anyhow!("unknown patcher '{id}'"))?;
            let (log_tx, mut log_rx) = logging::new_log_channel();
            let ctx = patchers::PatchContext {
                client,
                data_dir,
                settings,
                log_tx,
            };
            let report = p.apply(&ctx, dry_run).await?;
            while let Ok(line) = log_rx.try_recv() {
                println!("{line}");
            }
            println!("{}", report.summary);
            for w in report.warnings {
                eprintln!("WARN: {w}");
            }
        }
        Some(cli::Commands::Restore { id, .. }) => {
            let p = patchers::find_patcher(&id)
                .ok_or_else(|| anyhow::anyhow!("unknown patcher '{id}'"))?;
            let (log_tx, mut log_rx) = logging::new_log_channel();
            let ctx = patchers::PatchContext {
                client,
                data_dir,
                settings,
                log_tx,
            };
            let report = p.restore(&ctx).await?;
            while let Ok(line) = log_rx.try_recv() {
                println!("{line}");
            }
            println!("{}", report.summary);
        }
        Some(cli::Commands::Scan {
            r#type,
            mode,
            count,
            concurrency,
            no_geoip,
            export,
        }) => {
            let edition = match r#type {
                cli::ScanEdition::Java => scanner::protocol::Edition::Java,
                cli::ScanEdition::Bedrock => scanner::protocol::Edition::Bedrock,
            };
            let targeted = matches!(mode, cli::ScanMode::Targeted);
            let cfg = scanner::ScanConfig {
                edition,
                targeted,
                count: count as usize,
                concurrency,
                use_geoip: !no_geoip,
                data_dir,
            };
            if matches!(edition, scanner::protocol::Edition::Bedrock) {
                eprintln!(
                    "NOTE: Bedrock UDP scanning may trigger a Windows Firewall inbound prompt."
                );
            }
            let (tx, mut rx) = mpsc::channel(256);
            let cancel = CancellationToken::new();
            let task = tokio::spawn(scanner::run_scan(cfg, client, cancel, tx));
            let mut found = Vec::new();
            while let Some(ev) = rx.recv().await {
                match ev {
                    scanner::ScanEvent::Found(s) => {
                        println!(
                            "{}:{} | {} | {}/{} | {}ms | {}",
                            s.ip,
                            s.port,
                            s.version,
                            s.players_online,
                            s.players_max,
                            s.latency_ms,
                            s.motd
                        );
                        found.push(*s);
                    }
                    scanner::ScanEvent::Done(p) => {
                        println!(
                            "Done: {}/{} scanned, {} found ({:.1} pps)",
                            p.scanned, p.total, p.found, p.pps
                        );
                    }
                    scanner::ScanEvent::Progress(_) => {}
                }
            }
            let _ = task.await;
            if let Some(path) = export {
                let body = format_scan_export(&path, &found)?;
                std::fs::write(&path, body)?;
                println!("Exported {} servers to {path}", found.len());
            }
        }
        Some(cli::Commands::Update { check }) => {
            match infra::updater::check_for_update(&client).await? {
                Some(info) => {
                    println!(
                        "{}",
                        t!("update.available", version = info.version.to_string())
                    );
                    if !check {
                        let msg =
                            infra::updater::apply_update(&client, &info, config::is_portable())
                                .await?;
                        println!("{msg}");
                    }
                }
                None => println!("{}", t!("update.up_to_date")),
            }
        }
        Some(cli::Commands::Settings { action }) => match action {
            None => println!("{}", serde_json::to_string_pretty(&settings)?),
            Some(cli::SettingsAction::Get { key }) => {
                let val = serde_json::to_value(&settings)?;
                println!(
                    "{}",
                    val.get(&key).cloned().unwrap_or(serde_json::Value::Null)
                );
            }
            Some(cli::SettingsAction::Set { key, value }) => {
                match key.as_str() {
                    "language" => settings.language = value,
                    "discord_rpc" => settings.discord_rpc = value.parse()?,
                    "reduced_motion" => settings.reduced_motion = value.parse()?,
                    "no_color" => settings.no_color = value.parse()?,
                    "ascii_borders" => settings.ascii_borders = value.parse()?,
                    other => anyhow::bail!("unknown setting '{other}'"),
                }
                config::save_settings(&data_dir, &settings)?;
                println!("ok");
            }
        },
    }
    Ok(())
}

pub(crate) fn format_scan_export(
    path: &str,
    servers: &[scanner::protocol::McServer],
) -> Result<String> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "csv" => {
            let esc = |s: &str| {
                if s.contains([',', '"', '\n', '\r']) {
                    format!("\"{}\"", s.replace('"', "\"\""))
                } else {
                    s.to_string()
                }
            };
            let mut out = String::from(
                "ip,port,edition,version,players_online,players_max,latency_ms,country,org,motd\n",
            );
            for s in servers {
                out.push_str(&format!(
                    "{},{},{},{},{},{},{},{},{},{}\n",
                    s.ip,
                    s.port,
                    s.edition.as_str(),
                    esc(&s.version),
                    s.players_online,
                    s.players_max,
                    s.latency_ms,
                    esc(s.country.as_deref().unwrap_or("")),
                    esc(s.org.as_deref().unwrap_or("")),
                    esc(&s.motd),
                ));
            }
            Ok(out)
        }
        "txt" => Ok(servers
            .iter()
            .map(|s| {
                format!(
                    "{}:{} | {} | {} | {}/{} | {}ms | {}",
                    s.ip,
                    s.port,
                    s.edition.as_str(),
                    s.version,
                    s.players_online,
                    s.players_max,
                    s.latency_ms,
                    s.motd
                )
            })
            .collect::<Vec<_>>()
            .join("\n")),
        _ => Ok(serde_json::to_string_pretty(servers)?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn scan_export_supports_csv_txt_and_json() {
        let srv = scanner::protocol::McServer {
            ip: "1.2.3.4".into(),
            port: 25565,
            edition: scanner::protocol::Edition::Java,
            version: "26.4.1".into(),
            players_online: 3,
            players_max: 20,
            latency_ms: 40,
            motd: "Hello, \"world\"".into(),
            gamemode: None,
            map_name: None,
            country: Some("US".into()),
            city: None,
            org: None,
            domain: None,
            discovered_at: 0,
        };
        let csv = format_scan_export("out.csv", std::slice::from_ref(&srv)).unwrap();
        assert!(csv.starts_with("ip,port,edition,"));
        assert!(csv.contains("\"Hello, \"\"world\"\"\""));
        let txt = format_scan_export("out.txt", std::slice::from_ref(&srv)).unwrap();
        assert!(txt.contains("1.2.3.4:25565 | java | 26.4.1"));
        let json = format_scan_export("out.json", &[srv]).unwrap();
        assert!(json.contains("\"ip\": \"1.2.3.4\""));
    }

    #[test]
    fn anon_id_persists_as_32_hex_chars() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_anon_id(dir.path());
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        let second = load_or_create_anon_id(dir.path());
        assert_eq!(first, second);
    }

    #[test]
    fn ipv4_redaction_strips_addresses_without_touching_versions() {
        assert_eq!(
            redact_ipv4("timeout connecting to 192.168.1.42:25565 (v4.0.0)"),
            "timeout connecting to <ip>:25565 (v4.0.0)"
        );
        assert_eq!(redact_ipv4("999.1.2.3 stays"), "999.1.2.3 stays");
    }

    #[test]
    fn all_eight_locales_have_key_parity_with_en() {
        let parse_entries = |text: &str| -> BTreeMap<String, BTreeSet<String>> {
            text.lines()
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .filter(|(k, _)| !k.is_empty() && !k.starts_with('#'))
                .map(|(k, v)| {
                    let mut ph = BTreeSet::new();
                    let mut rest = v.as_str();
                    while let Some(start) = rest.find("%{") {
                        if let Some(end) = rest[start + 2..].find('}') {
                            ph.insert(rest[start + 2..start + 2 + end].to_string());
                            rest = &rest[start + 2 + end + 1..];
                        } else {
                            break;
                        }
                    }
                    (k, ph)
                })
                .collect()
        };
        let en = parse_entries(include_str!("../locales/en.yml"));
        for (name, body) in [
            ("es", include_str!("../locales/es.yml")),
            ("pt-BR", include_str!("../locales/pt-BR.yml")),
            ("ru", include_str!("../locales/ru.yml")),
            ("zh-CN", include_str!("../locales/zh-CN.yml")),
            ("de", include_str!("../locales/de.yml")),
            ("fr", include_str!("../locales/fr.yml")),
            ("tr", include_str!("../locales/tr.yml")),
        ] {
            let parsed = parse_entries(body);
            assert_eq!(
                parsed, en,
                "locale '{name}' keys/placeholders diverge from en.yml"
            );
        }
    }
}
