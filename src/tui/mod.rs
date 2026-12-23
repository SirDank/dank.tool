mod console;
mod modals;
mod theme;
mod views;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::widgets::Block;
use ratatui::{Frame, Terminal};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tachyonfx::{EffectRenderer, Interpolation, fx};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::{self, Settings};
use crate::elevation;
use crate::infra::{self, github, rpc::RpcHandle};
use crate::patchers::{self, PatchContext, PatchStatus, Patcher};
use crate::scanner::{
    self, ScanConfig, ScanEvent, ScanProgress, protocol::Edition, protocol::McServer,
};
use theme::{Theme, should_use_ascii_borders};

use crate::config::SUPPORTED_LOCALES as LOCALES;
const SCAN_COUNTS: &[usize] = &[500, 1000, 5000, 10_000];
const TOAST_TTL: Duration = Duration::from_secs(4);
const SPARKLINE_CAP: usize = 60;

const ASCII_LOGO: &str = r#"
     _             _      _              _
  __| | __ _ _ __ | | __ | |_ ___   ___ | |
 / _` |/ _` | '_ \| |/ / | __/ _ \ / _ \| |
| (_| | (_| | | | |   < _| || (_) | (_) | |
 \__,_|\__,_|_| |_|_|\_(_)\__\___/ \___/|_|
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Patchers,
    Scanner,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogMode {
    Compact,
    Expanded,
    Hidden,
}

impl LogMode {
    fn next(self) -> Self {
        match self {
            Self::Compact => Self::Expanded,
            Self::Expanded => Self::Hidden,
            Self::Hidden => Self::Compact,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Expanded => "expanded",
            Self::Hidden => "hidden",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanSort {
    Recent,
    Players,
    Ping,
    Address,
}

impl ScanSort {
    fn next(self) -> Self {
        match self {
            Self::Recent => Self::Players,
            Self::Players => Self::Ping,
            Self::Ping => Self::Address,
            Self::Address => Self::Recent,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Players => "Players",
            Self::Ping => "Ping",
            Self::Address => "Address",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum ToastKind {
    Info,
    Ok,
    Warn,
    Err,
}

struct Toast {
    text: String,
    kind: ToastKind,
    expires: Instant,
}

#[derive(Clone)]
enum PaletteAction {
    SwitchTab(Tab),
    SelectPatcher(&'static str),
    RefreshPatchers,
    CycleLog,
    ToggleScan,
    ToggleEdition,
    LoadDb,
    CycleSort,
    ToggleNoColor,
}

struct PaletteEntry {
    label: String,
    hint: &'static str,
    action: PaletteAction,
}

struct PatcherRow {
    patcher: Box<dyn Patcher>,
    status: PatchStatus,
    upstream_date: Option<String>,
}

enum BgMsg {
    DetectedStatus(usize, PatchStatus),
    DetectedDate(usize, Option<String>),
    PatchDone(String, Vec<String>),
    PatchErr(String),
    MasReady(PathBuf),
    Scan(ScanEvent),
    ScanErr(String),
    DbLoaded(Vec<McServer>),
    DbErr(String),
}

struct App {
    tab: Tab,
    rows: Vec<PatcherRow>,
    selected_patcher: usize,
    selected_setting: usize,
    slimbrave_open: bool,
    slimbrave_state: patchers::slimbrave::SlimBraveState,
    confirm_action: Option<(String, &'static str, bool)>,
    export_open: bool,
    palette_open: bool,
    palette_query: String,
    palette_cursor: usize,
    pending_inline_mas: Option<PathBuf>,
    pending_bg_sync: Option<bool>,
    log_mode: LogMode,
    log_scroll: usize,
    logs: Vec<String>,
    toasts: Vec<Toast>,
    settings: Settings,
    data_dir: PathBuf,
    client: reqwest::Client,
    ascii_borders: bool,
    theme: Theme,
    intro_until: Option<Instant>,
    intro_effect: tachyonfx::Effect,
    transition_fx: Option<(tachyonfx::Effect, Instant)>,
    spin_tick: usize,
    scan_edition: Edition,
    scan_targeted: bool,
    scan_geoip: bool,
    scan_count_idx: usize,
    scan_sort: ScanSort,
    scan_running: bool,
    scan_started: Option<Instant>,
    scan_cancel: Option<CancellationToken>,
    scan_progress: ScanProgress,
    scan_pps_hist: VecDeque<u64>,
    scan_results: Vec<McServer>,
    scan_selected: usize,
    scan_dirty: bool,
    header_tab_rects: [Rect; 3],
    log_tx: mpsc::Sender<String>,
    log_rx: mpsc::Receiver<String>,
    bg_tx: mpsc::Sender<BgMsg>,
    bg_rx: mpsc::Receiver<BgMsg>,
    rpc: Option<RpcHandle>,
    should_quit: bool,
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn write_osc52_clipboard(text: &str) -> io::Result<()> {
    let encoded = encode_base64(text.as_bytes());
    let mut out = io::stdout();
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

impl App {
    fn new(settings: Settings, data_dir: PathBuf, force_ascii: bool) -> Result<Self> {
        let client = infra::http::build_client()?;
        let (log_tx, log_rx) = crate::logging::new_log_channel();
        let (bg_tx, bg_rx) = mpsc::channel(256);
        let theme = Theme::new(settings.no_color);
        let ascii_borders = should_use_ascii_borders(force_ascii || settings.ascii_borders);
        let intro_until = (!settings.reduced_motion && !settings.no_color)
            .then(|| Instant::now() + Duration::from_millis(2800));
        let intro_effect = fx::sequence(&[
            fx::coalesce((1400, Interpolation::QuadOut)),
            fx::sleep(800),
            fx::fade_to(
                theme.bg_canvas,
                theme.bg_canvas,
                (600, Interpolation::QuadIn),
            ),
        ]);
        let rows = patchers::all_patchers()
            .into_iter()
            .map(|patcher| PatcherRow {
                patcher,
                status: PatchStatus::NotInstalled,
                upstream_date: None,
            })
            .collect();
        let rpc = settings.discord_rpc.then(RpcHandle::spawn);

        Ok(Self {
            tab: Tab::Patchers,
            rows,
            selected_patcher: 0,
            selected_setting: 0,
            slimbrave_open: false,
            slimbrave_state: patchers::slimbrave::SlimBraveState::balanced(),
            confirm_action: None,
            export_open: false,
            palette_open: false,
            palette_query: String::new(),
            palette_cursor: 0,
            pending_inline_mas: None,
            pending_bg_sync: None,
            log_mode: LogMode::Compact,
            log_scroll: 0,
            logs: vec![format!("dank-tool v{} ready", env!("CARGO_PKG_VERSION"))],
            toasts: Vec::new(),
            settings,
            data_dir,
            client,
            ascii_borders,
            theme,
            intro_until,
            intro_effect,
            transition_fx: None,
            spin_tick: 0,
            scan_edition: Edition::Java,
            scan_targeted: true,
            scan_geoip: true,
            scan_count_idx: 0,
            scan_sort: ScanSort::Recent,
            scan_running: false,
            scan_started: None,
            scan_cancel: None,
            scan_progress: ScanProgress {
                total: 0,
                scanned: 0,
                found: 0,
                pps: 0.0,
            },
            scan_pps_hist: VecDeque::with_capacity(SPARKLINE_CAP),
            scan_results: Vec::new(),
            scan_selected: 0,
            scan_dirty: false,
            header_tab_rects: [Rect::default(); 3],
            log_tx,
            log_rx,
            bg_tx,
            bg_rx,
            rpc,
            should_quit: false,
        })
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        self.logs.push(msg.into());
        if self.logs.len() > 400 {
            let drain = self.logs.len() - 400;
            self.logs.drain(0..drain);
        }
    }

    fn push_toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toasts.push(Toast {
            text: text.into(),
            kind,
            expires: Instant::now() + TOAST_TTL,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    fn palette_entries(&self) -> Vec<PaletteEntry> {
        let mut all = vec![
            PaletteEntry {
                label: "Go to Patchers".into(),
                hint: "1",
                action: PaletteAction::SwitchTab(Tab::Patchers),
            },
            PaletteEntry {
                label: "Go to MC Scanner".into(),
                hint: "2",
                action: PaletteAction::SwitchTab(Tab::Scanner),
            },
            PaletteEntry {
                label: "Go to Settings".into(),
                hint: "3",
                action: PaletteAction::SwitchTab(Tab::Settings),
            },
            PaletteEntry {
                label: "Refresh all patcher status".into(),
                hint: "r",
                action: PaletteAction::RefreshPatchers,
            },
            PaletteEntry {
                label: "Cycle Live Log (compact / expanded / hidden)".into(),
                hint: "l",
                action: PaletteAction::CycleLog,
            },
            PaletteEntry {
                label: "Start / Stop MC Scan".into(),
                hint: "s",
                action: PaletteAction::ToggleScan,
            },
            PaletteEntry {
                label: "Switch MC Edition (Java / Bedrock)".into(),
                hint: "t",
                action: PaletteAction::ToggleEdition,
            },
            PaletteEntry {
                label: "Load recent MC servers from SQLite DB".into(),
                hint: "d",
                action: PaletteAction::LoadDb,
            },
            PaletteEntry {
                label: "Cycle MC Scanner table sort".into(),
                hint: "o",
                action: PaletteAction::CycleSort,
            },
            PaletteEntry {
                label: "Toggle NO_COLOR monochrome theme".into(),
                hint: "theme",
                action: PaletteAction::ToggleNoColor,
            },
        ];
        for r in &self.rows {
            let m = r.patcher.meta();
            all.push(PaletteEntry {
                label: format!("Patcher: {}", m.name),
                hint: m.category.label(),
                action: PaletteAction::SelectPatcher(m.id),
            });
        }
        let q = self.palette_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            all
        } else {
            all.into_iter()
                .filter(|e| e.label.to_ascii_lowercase().contains(&q))
                .collect()
        }
    }

    fn trigger_transition(&mut self, ms: u32) {
        if self.settings.reduced_motion || self.settings.no_color {
            return;
        }
        self.transition_fx = Some((
            fx::fade_from_fg(self.theme.bg_canvas, (ms, Interpolation::QuadOut)),
            Instant::now() + Duration::from_millis(u64::from(ms) + 60),
        ));
    }

    fn execute_palette(&mut self, action: PaletteAction) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_cursor = 0;
        match action {
            PaletteAction::SwitchTab(t) => {
                self.switch_tab(t);
            }
            PaletteAction::SelectPatcher(id) => {
                self.tab = Tab::Patchers;
                self.slimbrave_open = false;
                if let Some(i) = self.rows.iter().position(|r| r.patcher.meta().id == id) {
                    self.selected_patcher = i;
                }
                self.trigger_transition(200);
            }
            PaletteAction::RefreshPatchers => {
                self.push_toast("Refreshing patcher status...", ToastKind::Info);
                self.spawn_refresh();
            }
            PaletteAction::CycleLog => {
                self.log_mode = self.log_mode.next();
                self.log_scroll = 0;
            }
            PaletteAction::ToggleScan => {
                self.tab = Tab::Scanner;
                self.toggle_scan();
            }
            PaletteAction::ToggleEdition => {
                self.tab = Tab::Scanner;
                self.scan_edition = match self.scan_edition {
                    Edition::Java => Edition::Bedrock,
                    Edition::Bedrock => Edition::Java,
                };
            }
            PaletteAction::LoadDb => {
                self.tab = Tab::Scanner;
                self.load_recent_from_db();
            }
            PaletteAction::CycleSort => {
                self.tab = Tab::Scanner;
                self.scan_sort = self.scan_sort.next();
                self.sort_scan_results();
            }
            PaletteAction::ToggleNoColor => {
                self.settings.no_color = !self.settings.no_color;
                self.theme = Theme::new(self.settings.no_color);
                self.pending_bg_sync = Some(!self.settings.no_color);
                let _ = config::save_settings(&self.data_dir, &self.settings);
            }
        }
    }

    fn spawn_refresh(&self) {
        for (idx, row) in self.rows.iter().enumerate() {
            let id = row.patcher.meta().id;
            let repo = row.patcher.meta().upstream_repo;
            let client = self.client.clone();
            let data_dir = self.data_dir.clone();
            let settings = self.settings.clone();
            let log_tx = self.log_tx.clone();
            let bg_tx = self.bg_tx.clone();
            tokio::spawn(async move {
                let Some(p) = patchers::find_patcher(id) else {
                    return;
                };
                let ctx = PatchContext {
                    client: client.clone(),
                    data_dir: data_dir.clone(),
                    settings,
                    log_tx,
                };
                let status = p.detect(&ctx).await;
                let _ = bg_tx.send(BgMsg::DetectedStatus(idx, status)).await;
                if let Some(r) = repo {
                    let date = github::latest_commit_date(&client, &data_dir, r)
                        .await
                        .ok()
                        .flatten();
                    let _ = bg_tx.send(BgMsg::DetectedDate(idx, date)).await;
                }
            });
        }
    }

    fn request_patch_action(&mut self, restore: bool) {
        let meta = self.rows[self.selected_patcher].patcher.meta();
        if !restore && meta.id == "slimbrave" {
            self.slimbrave_open = true;
            self.trigger_transition(220);
            return;
        }
        // MAS only opens its own interactive menu and does nothing by itself.
        if !restore && meta.id == "mas" {
            self.spawn_patch_action(false);
            return;
        }
        let verb = if restore { "Restore" } else { "Apply" };
        self.confirm_action = Some((format!("{verb} {}?", meta.name), meta.id, restore));
    }

    fn spawn_elevated_helper(&mut self, id: &'static str, restore: bool) {
        let verb = if restore { "restore" } else { "patch" };
        self.push_log(format!("[{id}] launching elevated helper via UAC..."));
        if let Ok(exe) = std::env::current_exe() {
            let args = format!("{verb} {id} --yes --elevated");
            let bg_tx = self.bg_tx.clone();
            tokio::task::spawn_blocking(move || {
                match elevation::run_elevated_and_wait(&exe, &args) {
                    Ok(0) => {
                        let _ = bg_tx.blocking_send(BgMsg::PatchDone(
                            format!("Elevated {verb} succeeded for {id}"),
                            vec![],
                        ));
                    }
                    Ok(code) => {
                        let _ = bg_tx.blocking_send(BgMsg::PatchErr(format!(
                            "Elevated {verb} exited with code {code}"
                        )));
                    }
                    Err(elevation::ERROR_CANCELLED) => {
                        let _ = bg_tx.blocking_send(BgMsg::PatchErr(
                            "Administrator prompt cancelled.".into(),
                        ));
                    }
                    Err(e) => {
                        let _ = bg_tx.blocking_send(BgMsg::PatchErr(format!("UAC error {e}")));
                    }
                }
            });
        }
    }

    fn spawn_patch_action(&mut self, restore: bool) {
        let meta = self.rows[self.selected_patcher].patcher.meta();
        let id = meta.id;
        if meta.forbids_admin && elevation::is_elevated() {
            let msg = format!("[{id}] refuses to run elevated — relaunch as normal user.");
            self.push_log(msg.clone());
            self.push_toast(msg, ToastKind::Warn);
            return;
        }
        if !restore && id == "mas" {
            self.push_log("[mas] fetching MAS_AIO.cmd...");
            self.push_toast("Fetching MAS_AIO.cmd...", ToastKind::Info);
            let client = self.client.clone();
            let data_dir = self.data_dir.clone();
            let bg_tx = self.bg_tx.clone();
            tokio::spawn(async move {
                match patchers::mas::fetch_mas_cmd(&client, &data_dir).await {
                    Ok(path) => {
                        if elevation::is_elevated() {
                            let _ = bg_tx.send(BgMsg::MasReady(path)).await;
                        } else {
                            let res = tokio::task::spawn_blocking(move || {
                                patchers::mas::run_mas_elevated_window(&path)
                            })
                            .await;
                            match res {
                                Ok(Ok(())) => {
                                    let _ = bg_tx
                                        .send(BgMsg::PatchDone("MAS session closed".into(), vec![]))
                                        .await;
                                }
                                Ok(Err(e)) => {
                                    let _ = bg_tx.send(BgMsg::PatchErr(format!("{e:#}"))).await;
                                }
                                Err(e) => {
                                    let _ = bg_tx
                                        .send(BgMsg::PatchErr(format!("MAS task error: {e}")))
                                        .await;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let _ = bg_tx.send(BgMsg::PatchErr(format!("{e:#}"))).await;
                    }
                }
            });
            return;
        }
        if meta.needs_admin && !elevation::is_elevated() {
            self.spawn_elevated_helper(id, restore);
            return;
        }

        let verb = if restore { "restore" } else { "apply" };
        self.push_log(format!("[{id}] starting {verb}..."));
        self.push_toast(format!("Running {id} ({verb})..."), ToastKind::Info);
        let client = self.client.clone();
        let data_dir = self.data_dir.clone();
        let settings = self.settings.clone();
        let log_tx = self.log_tx.clone();
        let bg_tx = self.bg_tx.clone();
        tokio::spawn(async move {
            let Some(p) = patchers::find_patcher(id) else {
                return;
            };
            let ctx = PatchContext {
                client,
                data_dir,
                settings,
                log_tx,
            };
            let res = if restore {
                p.restore(&ctx).await
            } else {
                p.apply(&ctx, false).await
            };
            match res {
                Ok(r) => {
                    let _ = bg_tx.send(BgMsg::PatchDone(r.summary, r.warnings)).await;
                }
                Err(e) => {
                    let _ = bg_tx.send(BgMsg::PatchErr(format!("{e:#}"))).await;
                }
            }
        });
    }

    fn spawn_patch_action_direct(&mut self, id: &'static str, restore: bool) {
        if let Some(idx) = self.rows.iter().position(|r| r.patcher.meta().id == id) {
            self.selected_patcher = idx;
        }
        self.spawn_patch_action(restore);
    }

    fn toggle_scan(&mut self) {
        if self.scan_running {
            if let Some(ref c) = self.scan_cancel {
                c.cancel();
            }
            self.push_log("[scanner] stopping...");
            self.push_toast("Stopping MC scan...", ToastKind::Warn);
            return;
        }
        let count = SCAN_COUNTS[self.scan_count_idx];
        let cancel = CancellationToken::new();
        self.scan_cancel = Some(cancel.clone());
        self.scan_running = true;
        self.scan_started = Some(Instant::now());
        self.scan_results.clear();
        self.scan_selected = 0;
        self.scan_dirty = false;
        self.scan_pps_hist.clear();
        self.scan_progress = ScanProgress {
            total: count,
            scanned: 0,
            found: 0,
            pps: 0.0,
        };
        let cfg = ScanConfig {
            edition: self.scan_edition,
            targeted: self.scan_targeted,
            count,
            concurrency: 512,
            use_geoip: self.scan_geoip,
            data_dir: self.data_dir.clone(),
        };
        let client = self.client.clone();
        let bg_tx = self.bg_tx.clone();
        let bg_err = self.bg_tx.clone();
        let (stx, mut srx) = mpsc::channel(256);
        tokio::spawn(async move {
            let fwd = tokio::spawn(async move {
                while let Some(ev) = srx.recv().await {
                    let _ = bg_tx.send(BgMsg::Scan(ev)).await;
                }
            });
            let res = scanner::run_scan(cfg, client, cancel, stx).await;
            let _ = fwd.await;
            if let Err(e) = res {
                let _ = bg_err.send(BgMsg::ScanErr(format!("{e:#}"))).await;
            }
        });
        if self.scan_edition == Edition::Bedrock {
            self.push_log(
                "[scanner] NOTE: Bedrock UDP may prompt Windows Firewall for inbound traffic.",
            );
        }
        self.push_log(format!("[scanner] started ({count} IPs, pure tokio)"));
        self.push_toast(
            format!("Scanning {count} {:?} targets", self.scan_edition),
            ToastKind::Info,
        );
    }

    fn sort_scan_results(&mut self) {
        let selected_key = self
            .scan_results
            .get(self.scan_selected)
            .map(|s| (s.ip.clone(), s.port));
        match self.scan_sort {
            ScanSort::Recent => self
                .scan_results
                .sort_by_key(|a| std::cmp::Reverse(a.discovered_at)),
            ScanSort::Players => self
                .scan_results
                .sort_by_key(|a| std::cmp::Reverse(a.players_online)),
            ScanSort::Ping => self.scan_results.sort_by_key(|a| a.latency_ms),
            ScanSort::Address => self.scan_results.sort_by(|a, b| {
                match (
                    a.ip.parse::<std::net::Ipv4Addr>(),
                    b.ip.parse::<std::net::Ipv4Addr>(),
                ) {
                    (Ok(ia), Ok(ib)) => ia.cmp(&ib).then_with(|| a.port.cmp(&b.port)),
                    _ => a.ip.cmp(&b.ip).then_with(|| a.port.cmp(&b.port)),
                }
            }),
        }
        if let Some((ip, port)) = selected_key {
            if let Some(new_idx) = self
                .scan_results
                .iter()
                .position(|s| s.ip == ip && s.port == port)
            {
                self.scan_selected = new_idx;
            } else if !self.scan_results.is_empty() {
                self.scan_selected = self.scan_selected.min(self.scan_results.len() - 1);
            } else {
                self.scan_selected = 0;
            }
        }
    }

    fn load_recent_from_db(&mut self) {
        let db_path = self.data_dir.join("minecraft_servers.db");
        let edition = self.scan_edition;
        let bg_tx = self.bg_tx.clone();
        tokio::spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                scanner::db::ServerDb::open(&db_path)
                    .and_then(|db| db.query_recent(Some(edition), "", 200))
            })
            .await;
            match res {
                Ok(Ok(rows)) => {
                    let _ = bg_tx.send(BgMsg::DbLoaded(rows)).await;
                }
                Ok(Err(e)) => {
                    let _ = bg_tx.send(BgMsg::DbErr(format!("{e:#}"))).await;
                }
                Err(e) => {
                    let _ = bg_tx
                        .send(BgMsg::DbErr(format!("DB task panic: {e}")))
                        .await;
                }
            }
        });
    }

    fn drain_messages(&mut self) {
        let now = Instant::now();
        self.toasts.retain(|t| t.expires > now);

        while let Ok(line) = self.log_rx.try_recv() {
            self.push_log(line);
        }
        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BgMsg::DetectedStatus(idx, status) => {
                    if let Some(r) = self.rows.get_mut(idx) {
                        r.status = status;
                    }
                }
                BgMsg::DetectedDate(idx, date) => {
                    if let Some(r) = self.rows.get_mut(idx) {
                        r.upstream_date = date;
                    }
                }
                BgMsg::PatchDone(summary, warnings) => {
                    self.push_log(format!("OK: {summary}"));
                    self.push_toast(summary.clone(), ToastKind::Ok);
                    for w in warnings {
                        self.push_log(format!("WARN: {w}"));
                    }
                    crate::infra::notify::send_toast("dank-tool", &summary);
                    self.spawn_refresh();
                }
                BgMsg::PatchErr(err) => {
                    self.push_log(format!("ERR: {err}"));
                    self.push_toast(err, ToastKind::Err);
                }
                BgMsg::MasReady(path) => {
                    self.pending_inline_mas = Some(path);
                }
                BgMsg::Scan(ScanEvent::Progress(p)) => {
                    self.scan_pps_hist.push_back(p.pps.max(0.0).round() as u64);
                    while self.scan_pps_hist.len() > SPARKLINE_CAP {
                        self.scan_pps_hist.pop_front();
                    }
                    self.scan_progress = p;
                }
                BgMsg::Scan(ScanEvent::Found(srv)) => {
                    self.scan_results.push(*srv);
                    if self.scan_results.len() > 200 {
                        self.scan_dirty = true;
                        self.sort_scan_results();
                        self.scan_results.truncate(200);
                        self.scan_dirty = false;
                    } else {
                        self.scan_dirty = true;
                    }
                }
                BgMsg::Scan(ScanEvent::Done(p)) => {
                    self.scan_pps_hist.push_back(p.pps.max(0.0).round() as u64);
                    while self.scan_pps_hist.len() > SPARKLINE_CAP {
                        self.scan_pps_hist.pop_front();
                    }
                    self.scan_progress = p;
                    self.scan_running = false;
                    self.scan_started = None;
                    self.scan_cancel = None;
                    let summary = format!(
                        "Scan done: {} found ({:.1} pps)",
                        self.scan_progress.found, self.scan_progress.pps
                    );
                    self.push_log(format!(
                        "[scanner] done: {}/{} scanned, {} found ({:.1} pps)",
                        self.scan_progress.scanned,
                        self.scan_progress.total,
                        self.scan_progress.found,
                        self.scan_progress.pps
                    ));
                    self.push_toast(summary, ToastKind::Ok);
                }
                BgMsg::ScanErr(err) => {
                    self.scan_running = false;
                    self.scan_started = None;
                    self.scan_cancel = None;
                    self.push_log(format!("ERR: scanner failed: {err}"));
                    self.push_toast(format!("Scan failed: {err}"), ToastKind::Err);
                }
                BgMsg::DbLoaded(rows) => {
                    let n = rows.len();
                    self.scan_results = rows;
                    self.scan_selected = 0;
                    self.scan_dirty = false;
                    self.sort_scan_results();
                    self.push_log(format!("[scanner] loaded {n} recent hit(s) from DB"));
                    self.push_toast(format!("Loaded {n} saved server(s)"), ToastKind::Ok);
                }
                BgMsg::DbErr(e) => {
                    self.push_log(format!("ERR: failed reading scanner DB: {e}"));
                    self.push_toast("Failed reading scanner DB", ToastKind::Err);
                }
            }
        }
        if self.scan_dirty {
            self.sort_scan_results();
            self.scan_dirty = false;
        }
    }

    fn cycle_setting(&mut self) {
        match self.selected_setting {
            0 => {
                let idx = LOCALES
                    .iter()
                    .position(|&l| l == self.settings.language)
                    .unwrap_or(0);
                self.settings.language = LOCALES[(idx + 1) % LOCALES.len()].into();
                rust_i18n::set_locale(&self.settings.language);
            }
            1 => {
                self.settings.discord_rpc = !self.settings.discord_rpc;
                self.rpc = self.settings.discord_rpc.then(RpcHandle::spawn);
            }
            2 => self.settings.reduced_motion = !self.settings.reduced_motion,
            3 => {
                self.settings.no_color = !self.settings.no_color;
                self.theme = Theme::new(self.settings.no_color);
                self.pending_bg_sync = Some(!self.settings.no_color);
            }
            4 => {
                self.settings.ascii_borders = !self.settings.ascii_borders;
                self.ascii_borders = should_use_ascii_borders(self.settings.ascii_borders);
            }
            _ => {}
        }
        let _ = config::save_settings(&self.data_dir, &self.settings);
    }

    fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.trigger_transition(220);
        if let Some(ref r) = self.rpc {
            match tab {
                Tab::Patchers => r.set_state("browsing patchers"),
                Tab::Scanner => r.set_state("scanning minecraft servers"),
                Tab::Settings => {}
            }
        }
    }

    fn handle_mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        match kind {
            MouseEventKind::Down(_) => {
                if self.intro_until.is_some() {
                    self.intro_until = None;
                    return;
                }
                if self.palette_open || self.export_open || self.confirm_action.is_some() {
                    return;
                }
                for (i, rect) in self.header_tab_rects.iter().enumerate() {
                    if rect_contains(*rect, col, row) {
                        let tab = [Tab::Patchers, Tab::Scanner, Tab::Settings][i];
                        self.switch_tab(tab);
                        return;
                    }
                }
            }
            MouseEventKind::ScrollUp => {
                if self.log_mode == LogMode::Expanded {
                    self.log_scroll = self.log_scroll.saturating_add(3);
                } else {
                    self.handle_key(KeyCode::Up, KeyModifiers::empty());
                }
            }
            MouseEventKind::ScrollDown => {
                if self.log_mode == LogMode::Expanded {
                    self.log_scroll = self.log_scroll.saturating_sub(3);
                } else {
                    self.handle_key(KeyCode::Down, KeyModifiers::empty());
                }
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if self.intro_until.is_some() {
            self.intro_until = None;
            return;
        }
        if self.palette_open {
            let entries = self.palette_entries();
            match code {
                KeyCode::Esc => {
                    self.palette_open = false;
                    self.palette_query.clear();
                    self.palette_cursor = 0;
                }
                KeyCode::Up => self.palette_cursor = self.palette_cursor.saturating_sub(1),
                KeyCode::Down => {
                    if self.palette_cursor + 1 < entries.len() {
                        self.palette_cursor += 1;
                    }
                }
                KeyCode::Backspace => {
                    self.palette_query.pop();
                    self.palette_cursor = 0;
                }
                KeyCode::Enter => {
                    if let Some(e) = entries.get(self.palette_cursor) {
                        self.execute_palette(e.action.clone());
                    }
                }
                KeyCode::Char(ch) if !mods.contains(KeyModifiers::CONTROL) => {
                    self.palette_query.push(ch);
                    self.palette_cursor = 0;
                }
                _ => {}
            }
            return;
        }
        if self.export_open {
            let ext = match code {
                KeyCode::Char('1') | KeyCode::Char('j') | KeyCode::Char('J') => Some("json"),
                KeyCode::Char('2') | KeyCode::Char('c') | KeyCode::Char('C') => Some("csv"),
                KeyCode::Char('3') | KeyCode::Char('t') | KeyCode::Char('T') => Some("txt"),
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.export_open = false;
                    None
                }
                _ => None,
            };
            if let Some(ext) = ext {
                self.export_open = false;
                self.export_scan_results(ext);
            }
            return;
        }
        if let Some((_, id, restore)) = self.confirm_action.clone() {
            match code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    self.confirm_action = None;
                    if let Some(idx) = self.rows.iter().position(|r| r.patcher.meta().id == id) {
                        self.selected_patcher = idx;
                    }
                    self.spawn_patch_action(restore);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Char('q') => {
                    self.confirm_action = None;
                }
                _ => {}
            }
            return;
        }
        // Global Command Palette shortcut (Ctrl+P or '/')
        if (code == KeyCode::Char('p') && mods.contains(KeyModifiers::CONTROL))
            || code == KeyCode::Char('/')
        {
            self.palette_open = true;
            self.palette_query.clear();
            self.palette_cursor = 0;
            self.trigger_transition(160);
            return;
        }
        if self.slimbrave_open {
            match code {
                KeyCode::Esc | KeyCode::Char('q') => self.slimbrave_open = false,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.slimbrave_state.cursor = self.slimbrave_state.cursor.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.slimbrave_state.cursor + 1 < self.slimbrave_state.row_count() {
                        self.slimbrave_state.cursor += 1;
                    }
                }
                KeyCode::Char(' ') | KeyCode::Enter | KeyCode::Left | KeyCode::Right => {
                    self.slimbrave_state.toggle_current();
                }
                KeyCode::Char('b') => {
                    self.slimbrave_state = patchers::slimbrave::SlimBraveState::balanced();
                    self.push_toast("Loaded Balanced Privacy preset", ToastKind::Info);
                }
                KeyCode::Char('m') => {
                    self.slimbrave_state = patchers::slimbrave::SlimBraveState::max_privacy();
                    self.push_toast("Loaded Max Privacy preset", ToastKind::Info);
                }
                KeyCode::Char('c') => {
                    self.slimbrave_state = patchers::slimbrave::SlimBraveState::clear();
                    self.push_toast("Cleared all policy toggles", ToastKind::Warn);
                }
                KeyCode::Char('p') => {
                    let entries = self.slimbrave_state.to_entries();
                    match patchers::slimbrave::save_pending(&self.data_dir, &entries) {
                        Ok(_) => {
                            self.slimbrave_open = false;
                            self.spawn_patch_action_direct("slimbrave", false);
                        }
                        Err(e) => {
                            self.push_log(format!("ERR: {e:#}"));
                            self.push_toast(format!("{e:#}"), ToastKind::Err);
                        }
                    }
                }
                KeyCode::Char('r') => {
                    self.slimbrave_open = false;
                    self.request_patch_action(true);
                }
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => self.should_quit = true,
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('1') => self.switch_tab(Tab::Patchers),
            KeyCode::Char('2') => self.switch_tab(Tab::Scanner),
            KeyCode::Char('3') => self.switch_tab(Tab::Settings),
            KeyCode::Tab => {
                let next = match self.tab {
                    Tab::Patchers => Tab::Scanner,
                    Tab::Scanner => Tab::Settings,
                    Tab::Settings => Tab::Patchers,
                };
                self.switch_tab(next);
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                self.log_mode = self.log_mode.next();
                self.log_scroll = 0;
            }
            KeyCode::PageUp if self.log_mode == LogMode::Expanded => {
                self.log_scroll = self.log_scroll.saturating_add(10);
            }
            KeyCode::PageDown if self.log_mode == LogMode::Expanded => {
                self.log_scroll = self.log_scroll.saturating_sub(10);
            }
            KeyCode::Char('r') => {
                self.push_toast("Refreshing patcher status...", ToastKind::Info);
                self.spawn_refresh();
            }
            KeyCode::Up | KeyCode::Char('k') => match self.tab {
                Tab::Patchers => {
                    self.selected_patcher = self.selected_patcher.saturating_sub(1);
                }
                Tab::Scanner => {
                    self.scan_selected = self.scan_selected.saturating_sub(1);
                }
                Tab::Settings => {
                    self.selected_setting = self.selected_setting.saturating_sub(1);
                }
            },
            KeyCode::Down | KeyCode::Char('j') => match self.tab {
                Tab::Patchers => {
                    if self.selected_patcher + 1 < self.rows.len() {
                        self.selected_patcher += 1;
                    }
                }
                Tab::Scanner => {
                    if self.scan_selected + 1 < self.scan_results.len() {
                        self.scan_selected += 1;
                    }
                }
                Tab::Settings => {
                    if self.selected_setting + 1 < 5 {
                        self.selected_setting += 1;
                    }
                }
            },
            KeyCode::Char('a') | KeyCode::Enter => match self.tab {
                Tab::Patchers => self.request_patch_action(false),
                Tab::Settings => self.cycle_setting(),
                Tab::Scanner => self.toggle_scan(),
            },
            KeyCode::Char('x') if self.tab == Tab::Patchers => self.request_patch_action(true),
            KeyCode::Char('s') if self.tab == Tab::Scanner => self.toggle_scan(),
            KeyCode::Char('t') if self.tab == Tab::Scanner => {
                self.scan_edition = match self.scan_edition {
                    Edition::Java => Edition::Bedrock,
                    Edition::Bedrock => Edition::Java,
                };
            }
            KeyCode::Char('m') if self.tab == Tab::Scanner => {
                self.scan_targeted = !self.scan_targeted;
            }
            KeyCode::Char('g') if self.tab == Tab::Scanner => {
                self.scan_geoip = !self.scan_geoip;
            }
            KeyCode::Char('c') if self.tab == Tab::Scanner => {
                self.scan_count_idx = (self.scan_count_idx + 1) % SCAN_COUNTS.len();
            }
            KeyCode::Char('o') if self.tab == Tab::Scanner => {
                self.scan_sort = self.scan_sort.next();
                self.sort_scan_results();
            }
            KeyCode::Char('y') if self.tab == Tab::Scanner => {
                if let Some(srv) = self.scan_results.get(self.scan_selected) {
                    let addr = format!("{}:{}", srv.ip, srv.port);
                    match write_osc52_clipboard(&addr) {
                        Ok(()) => {
                            self.push_toast(format!("Copied {addr}"), ToastKind::Ok);
                        }
                        Err(e) => {
                            self.push_toast(format!("Copy failed: {e}"), ToastKind::Err);
                        }
                    }
                }
            }
            KeyCode::Char('d') if self.tab == Tab::Scanner && !self.scan_running => {
                self.load_recent_from_db();
            }
            KeyCode::Char('e') if self.tab == Tab::Scanner => {
                if self.scan_results.is_empty() {
                    self.push_toast("No scan results to export yet", ToastKind::Warn);
                } else {
                    self.export_open = true;
                    self.trigger_transition(150);
                }
            }
            _ => {}
        }
    }

    fn export_scan_results(&mut self, ext: &str) {
        let dir = self.data_dir.join("exports");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.push_log(format!("ERR: export mkdir failed: {e}"));
            self.push_toast(format!("Export failed: {e}"), ToastKind::Err);
            return;
        }
        let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let path = dir.join(format!("mc_{}_{ts}.{ext}", self.scan_edition.as_str()));
        let path_str = path.to_string_lossy().into_owned();
        match crate::format_scan_export(&path_str, &self.scan_results)
            .and_then(|body| Ok(std::fs::write(&path, body)?))
        {
            Ok(()) => {
                let n = self.scan_results.len();
                self.push_log(format!("OK: exported {n} server(s) to {path_str}"));
                self.push_toast(format!("Exported {n} to .{ext}"), ToastKind::Ok);
            }
            Err(e) => {
                self.push_log(format!("ERR: export failed: {e:#}"));
                self.push_toast(format!("Export failed: {e:#}"), ToastKind::Err);
            }
        }
    }

    fn draw(&mut self, frame: &mut Frame, dt_ms: u32) {
        let area = frame.area();
        // Paint layered dark studio canvas behind every widget.
        frame.render_widget(
            Block::default().style(Style::default().bg(self.theme.bg_canvas)),
            area,
        );

        if self.intro_until.is_some() {
            self.draw_intro(frame, area, dt_ms);
            return;
        }

        let root = match self.log_mode {
            LogMode::Compact => Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Min(8),
                    Constraint::Length(7),
                    Constraint::Length(1),
                ])
                .split(area),
            LogMode::Expanded | LogMode::Hidden => Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Min(8),
                    Constraint::Length(1),
                ])
                .split(area),
        };

        self.draw_header(frame, root[0]);

        let footer_idx = match self.log_mode {
            LogMode::Compact => {
                match self.tab {
                    Tab::Patchers if self.slimbrave_open => self.draw_slimbrave(frame, root[1]),
                    Tab::Patchers => self.draw_patchers(frame, root[1]),
                    Tab::Scanner => self.draw_scanner(frame, root[1]),
                    Tab::Settings => self.draw_settings(frame, root[1]),
                }
                self.draw_log_drawer(frame, root[2], false);
                3
            }
            LogMode::Expanded => {
                self.draw_log_drawer(frame, root[1], true);
                2
            }
            LogMode::Hidden => {
                match self.tab {
                    Tab::Patchers if self.slimbrave_open => self.draw_slimbrave(frame, root[1]),
                    Tab::Patchers => self.draw_patchers(frame, root[1]),
                    Tab::Scanner => self.draw_scanner(frame, root[1]),
                    Tab::Settings => self.draw_settings(frame, root[1]),
                }
                2
            }
        };

        self.draw_footer(frame, root[footer_idx]);
        self.draw_toasts(frame, area);

        if self.palette_open {
            self.draw_palette(frame, area);
        } else if self.export_open {
            self.draw_export_modal(frame, area);
        } else if self.confirm_action.is_some() {
            self.draw_confirm_modal(frame, area);
        }

        if let Some((ref mut eff, until)) = self.transition_fx {
            if Instant::now() < until {
                frame.render_effect(eff, root[1], tachyonfx::Duration::from_millis(dt_ms));
            } else {
                self.transition_fx = None;
            }
        }
    }
}

pub async fn run_tui(settings: Settings, data_dir: PathBuf, force_ascii: bool) -> Result<()> {
    let console_guard = console::ConsoleGuard::enter();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        crossterm::event::EnableMouseCapture
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(settings, data_dir, force_ascii)?;
    if !app.theme.no_color {
        let _ = console::set_viewport_bg(terminal.backend_mut(), "#080808");
    }
    app.spawn_refresh();

    let mut last_heartbeat = Instant::now();
    let mut last_frame = Instant::now();
    let res = loop {
        app.drain_messages();
        app.spin_tick = app.spin_tick.wrapping_add(1);
        if let Some(use_dark_bg) = app.pending_bg_sync.take() {
            if use_dark_bg {
                let _ = console::set_viewport_bg(terminal.backend_mut(), "#080808");
            } else {
                let _ = console::reset_viewport_bg(terminal.backend_mut());
            }
        }
        if let Some(deadline) = app.intro_until
            && Instant::now() >= deadline
        {
            app.intro_until = None;
            app.trigger_transition(260);
        }
        if last_heartbeat.elapsed() >= Duration::from_secs(30) {
            console_guard.reassert();
            last_heartbeat = Instant::now();
        }

        let now = Instant::now();
        let dt_ms = now.duration_since(last_frame).as_millis().clamp(1, 100) as u32;
        last_frame = now;

        let _ = console::begin_sync(terminal.backend_mut());
        let draw_err = terminal.draw(|f| app.draw(f, dt_ms)).err();
        let _ = console::end_sync(terminal.backend_mut());
        if let Some(e) = draw_err {
            break Err(e.into());
        }

        if let Some(mas_path) = app.pending_inline_mas.take() {
            // Suspend Ratatui cleanly so MAS_AIO.cmd runs inline in this exact console window.
            if !app.theme.no_color {
                let _ = console::reset_viewport_bg(terminal.backend_mut());
            }
            let _ = disable_raw_mode();
            let _ = execute!(
                terminal.backend_mut(),
                LeaveAlternateScreen,
                crossterm::event::DisableMouseCapture
            );
            let _ = terminal.show_cursor();
            let res = patchers::mas::run_mas_inline(&mas_path);
            let _ = enable_raw_mode();
            let _ = execute!(
                terminal.backend_mut(),
                EnterAlternateScreen,
                crossterm::event::EnableMouseCapture
            );
            console_guard.reassert();
            if !app.theme.no_color {
                let _ = console::set_viewport_bg(terminal.backend_mut(), "#080808");
            }
            let _ = terminal.clear();
            match res {
                Ok(()) => {
                    app.push_log("OK: MAS session closed");
                    app.push_toast("MAS session closed", ToastKind::Ok);
                }
                Err(e) => {
                    app.push_log(format!("ERR: {e:#}"));
                    app.push_toast(format!("{e:#}"), ToastKind::Err);
                }
            }
            continue;
        }

        if app.should_quit {
            break Ok(());
        }

        let animating =
            app.intro_until.is_some() || app.transition_fx.is_some() || app.scan_running;
        let tick = if animating {
            Duration::from_millis(33) // 30 FPS cap (avoids conhost#21029)
        } else {
            Duration::from_millis(100)
        };
        if event::poll(tick)? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    app.handle_key(k.code, k.modifiers)
                }
                Event::FocusGained => console_guard.reassert(),
                Event::Mouse(m) => app.handle_mouse(m.kind, m.column, m.row),
                _ => {}
            }
        }
    };

    if !app.theme.no_color {
        let _ = console::reset_viewport_bg(terminal.backend_mut());
    }
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        crossterm::event::DisableMouseCapture
    );
    let _ = terminal.show_cursor();
    drop(console_guard);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_osc52_payloads() {
        assert_eq!(encode_base64(b"1.2.3.4:25565"), "MS4yLjMuNDoyNTU2NQ==");
        assert_eq!(encode_base64(b"a"), "YQ==");
        assert_eq!(encode_base64(b"ab"), "YWI=");
    }

    #[test]
    fn slimbrave_catalog_is_grouped_sequentially_for_cursor() {
        use patchers::slimbrave::{CATALOG, PolicyGroup};
        let order = [
            PolicyGroup::Telemetry,
            PolicyGroup::Privacy,
            PolicyGroup::BraveFeatures,
            PolicyGroup::Performance,
        ];
        let mut last_rank = 0usize;
        for opt in CATALOG {
            let rank = order.iter().position(|g| *g == opt.group).unwrap();
            assert!(rank >= last_rank, "CATALOG group order jumped backwards");
            last_rank = rank;
        }
    }

    fn make_test_app() -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            reduced_motion: true,
            discord_rpc: false,
            ..Settings::default()
        };
        let app = App::new(settings, dir.path().to_path_buf(), false).unwrap();
        (app, dir)
    }

    #[test]
    fn address_sort_orders_ipv4_numerically_and_by_port() {
        let (mut app, _dir) = make_test_app();
        app.scan_sort = ScanSort::Address;
        let mk = |ip: &str, port: u16| McServer {
            ip: ip.into(),
            port,
            edition: Edition::Java,
            version: "1.21".into(),
            players_online: 0,
            players_max: 20,
            latency_ms: 10,
            motd: String::new(),
            gamemode: None,
            map_name: None,
            country: None,
            city: None,
            org: None,
            domain: None,
            discovered_at: 0,
        };
        app.scan_results = vec![
            mk("10.0.0.1", 25565),
            mk("2.0.0.1", 25566),
            mk("2.0.0.1", 25565),
        ];
        app.scan_selected = 0; // 10.0.0.1:25565
        app.sort_scan_results();
        assert_eq!(app.scan_selected, 2);
        let ordered: Vec<(String, u16)> = app
            .scan_results
            .iter()
            .map(|s| (s.ip.clone(), s.port))
            .collect();
        assert_eq!(
            ordered,
            vec![
                ("2.0.0.1".into(), 25565),
                ("2.0.0.1".into(), 25566),
                ("10.0.0.1".into(), 25565),
            ]
        );
    }

    #[test]
    fn ctrl_c_sets_should_quit_even_on_scanner_tab() {
        let (mut app, _dir) = make_test_app();
        app.tab = Tab::Scanner;
        app.scan_count_idx = 1;
        app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.should_quit);
        assert_eq!(app.scan_count_idx, 1);
    }

    #[test]
    fn cjk_tab_width_uses_terminal_columns_not_char_count() {
        let cjk = " 1 补丁 ";
        let span = ratatui::text::Span::raw(cjk);
        assert_eq!(span.width(), 8);
        assert!(span.width() > cjk.chars().count());
    }
}
