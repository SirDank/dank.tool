mod console;
mod theme;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, List, ListItem, ListState, Paragraph, Row, Sparkline,
    Table, Wrap,
};
use ratatui::{Frame, Terminal};
use rust_i18n::t;
use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tachyonfx::{EffectRenderer, Interpolation, fx};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::{self, Settings};
use crate::elevation;
use crate::infra::{self, github, rpc::RpcHandle};
use crate::patchers::{self, Category, PatchContext, PatchStatus, Patcher};
use crate::scanner::{
    self, ScanConfig, ScanEvent, ScanProgress, protocol::Edition, protocol::McServer,
};
use theme::{Theme, border_set, should_use_ascii_borders};

const LOCALES: &[&str] = &["en", "es", "pt-BR", "ru", "zh-CN", "de", "fr", "tr"];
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
    scan_cancel: Option<CancellationToken>,
    scan_progress: ScanProgress,
    scan_pps_hist: VecDeque<u64>,
    scan_results: Vec<McServer>,
    log_tx: mpsc::Sender<String>,
    log_rx: mpsc::Receiver<String>,
    bg_tx: mpsc::Sender<BgMsg>,
    bg_rx: mpsc::Receiver<BgMsg>,
    rpc: Option<RpcHandle>,
    should_quit: bool,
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
            scan_cancel: None,
            scan_progress: ScanProgress {
                total: 0,
                scanned: 0,
                found: 0,
                pps: 0.0,
            },
            scan_pps_hist: VecDeque::with_capacity(SPARKLINE_CAP),
            scan_results: Vec::new(),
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
                self.tab = t;
                self.trigger_transition(220);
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
                // Emit local detection immediately (~5ms) so home renders populated after intro.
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
            self.push_log(format!("[{id}] launching elevated helper via UAC..."));
            if let Ok(exe) = std::env::current_exe() {
                let verb = if restore { "restore" } else { "patch" };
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
        self.scan_results.clear();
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
        let (stx, mut srx) = mpsc::channel(256);
        tokio::spawn(async move {
            let fwd = tokio::spawn(async move {
                while let Some(ev) = srx.recv().await {
                    let _ = bg_tx.send(BgMsg::Scan(ev)).await;
                }
            });
            let _ = scanner::run_scan(cfg, client, cancel, stx).await;
            let _ = fwd.await;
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
        match self.scan_sort {
            ScanSort::Recent => self
                .scan_results
                .sort_by_key(|a| std::cmp::Reverse(a.discovered_at)),
            ScanSort::Players => self
                .scan_results
                .sort_by_key(|a| std::cmp::Reverse(a.players_online)),
            ScanSort::Ping => self.scan_results.sort_by_key(|a| a.latency_ms),
            ScanSort::Address => self.scan_results.sort_by(|a, b| a.ip.cmp(&b.ip)),
        }
    }

    fn load_recent_from_db(&mut self) {
        let db_path = self.data_dir.join("minecraft_servers.db");
        match scanner::db::ServerDb::open(&db_path)
            .and_then(|db| db.query_recent(Some(self.scan_edition), "", 100))
        {
            Ok(rows) => {
                let n = rows.len();
                self.scan_results = rows;
                self.sort_scan_results();
                self.push_log(format!("[scanner] loaded {n} recent hit(s) from DB"));
                self.push_toast(format!("Loaded {n} saved server(s)"), ToastKind::Ok);
            }
            Err(e) => {
                self.push_log(format!("ERR: failed reading scanner DB: {e}"));
                self.push_toast("Failed reading scanner DB", ToastKind::Err);
            }
        }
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
                    self.scan_results.insert(0, *srv);
                    if self.scan_results.len() > 200 {
                        self.scan_results.pop();
                    }
                    self.sort_scan_results();
                }
                BgMsg::Scan(ScanEvent::Done(p)) => {
                    self.scan_pps_hist.push_back(p.pps.max(0.0).round() as u64);
                    while self.scan_pps_hist.len() > SPARKLINE_CAP {
                        self.scan_pps_hist.pop_front();
                    }
                    self.scan_progress = p;
                    self.scan_running = false;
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
            }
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
            }
            4 => {
                self.settings.ascii_borders = !self.settings.ascii_borders;
                self.ascii_borders = should_use_ascii_borders(self.settings.ascii_borders);
            }
            _ => {}
        }
        let _ = config::save_settings(&self.data_dir, &self.settings);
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
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('1') => {
                self.tab = Tab::Patchers;
                self.trigger_transition(220);
                if let Some(ref r) = self.rpc {
                    r.set_state("browsing patchers");
                }
            }
            KeyCode::Char('2') => {
                self.tab = Tab::Scanner;
                self.trigger_transition(220);
                if let Some(ref r) = self.rpc {
                    r.set_state("scanning minecraft servers");
                }
            }
            KeyCode::Char('3') => {
                self.tab = Tab::Settings;
                self.trigger_transition(220);
            }
            KeyCode::Tab => {
                self.tab = match self.tab {
                    Tab::Patchers => Tab::Scanner,
                    Tab::Scanner => Tab::Settings,
                    Tab::Settings => Tab::Patchers,
                };
                self.trigger_transition(220);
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
                Tab::Settings => {
                    self.selected_setting = self.selected_setting.saturating_sub(1);
                }
                Tab::Scanner => {}
            },
            KeyCode::Down | KeyCode::Char('j') => match self.tab {
                Tab::Patchers => {
                    if self.selected_patcher + 1 < self.rows.len() {
                        self.selected_patcher += 1;
                    }
                }
                Tab::Settings => {
                    if self.selected_setting + 1 < 5 {
                        self.selected_setting += 1;
                    }
                }
                Tab::Scanner => {}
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

    fn spawn_patch_action_direct(&mut self, id: &'static str, restore: bool) {
        if let Some(idx) = self.rows.iter().position(|r| r.patcher.meta().id == id) {
            self.selected_patcher = idx;
        }
        if restore {
            self.spawn_patch_action(true);
            return;
        }
        if !elevation::is_elevated() {
            self.push_log(format!("[{id}] launching elevated helper via UAC..."));
            if let Ok(exe) = std::env::current_exe() {
                let args = format!("patch {id} --yes --elevated");
                let bg_tx = self.bg_tx.clone();
                tokio::task::spawn_blocking(move || {
                    match elevation::run_elevated_and_wait(&exe, &args) {
                        Ok(0) => {
                            let _ = bg_tx.blocking_send(BgMsg::PatchDone(
                                format!("Elevated patch succeeded for {id}"),
                                vec![],
                            ));
                        }
                        Ok(code) => {
                            let _ = bg_tx.blocking_send(BgMsg::PatchErr(format!(
                                "Elevated patch exited with code {code}"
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
            return;
        }
        self.push_log(format!("[{id}] applying selected policies..."));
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
            match p.apply(&ctx, false).await {
                Ok(r) => {
                    let _ = bg_tx.send(BgMsg::PatchDone(r.summary, r.warnings)).await;
                }
                Err(e) => {
                    let _ = bg_tx.send(BgMsg::PatchErr(format!("{e:#}"))).await;
                }
            }
        });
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

    fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        // Paint layered dark studio canvas behind every widget.
        frame.render_widget(
            Block::default().style(Style::default().bg(self.theme.bg_canvas)),
            area,
        );

        if self.intro_until.is_some() {
            let block = self.theme.modal_block("dank-tool", self.ascii_borders);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let lines: Vec<Line> = ASCII_LOGO
                .lines()
                .map(|l| Line::from(Span::styled(l, self.theme.accent_bold())))
                .chain(std::iter::once(Line::from(Span::styled(
                    format!("v{}  ·  SirDank", env!("CARGO_PKG_VERSION")),
                    self.theme.title_style(),
                ))))
                .chain(std::iter::once(Line::from(Span::styled(
                    "Press any key to skip",
                    self.theme.dim_style(),
                ))))
                .collect();
            let top = inner.height.saturating_sub(lines.len() as u16) / 2;
            let logo_area = Rect::new(inner.x, inner.y + top, inner.width, inner.height - top);
            frame.render_widget(
                Paragraph::new(lines).alignment(Alignment::Center),
                logo_area,
            );
            frame.render_effect(
                &mut self.intro_effect,
                area,
                tachyonfx::Duration::from_millis(33),
            );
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
            LogMode::Expanded => Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Min(8),
                    Constraint::Length(1),
                ])
                .split(area),
            LogMode::Hidden => Layout::default()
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
                frame.render_effect(eff, root[1], tachyonfx::Duration::from_millis(33));
            } else {
                self.transition_fx = None;
            }
        }
    }

    fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let priv_label = if elevation::is_elevated() {
            ("ADMIN", self.theme.warn)
        } else {
            ("USER", self.theme.fg_dim)
        };
        let mut spans = vec![
            Span::styled(" ◆ ", self.theme.accent_bold()),
            Span::styled("dank-tool", self.theme.title_style()),
            Span::styled(
                format!(" v{}  ", env!("CARGO_PKG_VERSION")),
                self.theme.dim_style(),
            ),
        ];
        for (i, (tab, label)) in [
            (Tab::Patchers, t!("menu.patchers").to_string()),
            (Tab::Scanner, t!("menu.scanner").to_string()),
            (Tab::Settings, t!("menu.settings").to_string()),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.tab == tab;
            let st = if active {
                if self.theme.no_color {
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(self.theme.fg)
                        .bg(self.theme.bg_sel)
                        .add_modifier(Modifier::BOLD)
                }
            } else {
                self.theme.dim_style()
            };
            spans.push(Span::styled(format!(" {} {label} ", i + 1), st));
            spans.push(Span::raw(" "));
        }
        let bar = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Length(22)])
            .split(area);
        let bg = Style::default().bg(self.theme.bg_surface);
        frame.render_widget(Paragraph::new(Line::from(spans)).style(bg), bar[0]);
        let right = Line::from(vec![
            self.theme.badge(priv_label.0, priv_label.1),
            Span::styled("  Ctrl+P ", self.theme.dim_style()),
        ]);
        frame.render_widget(
            Paragraph::new(right).alignment(Alignment::Right).style(bg),
            bar[1],
        );
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let mut spans = Vec::new();
        let pairs: Vec<(&str, &str)> = match self.log_mode {
            LogMode::Expanded => vec![
                ("l", "Compact Log"),
                ("PgUp/Dn", "Scroll"),
                ("Ctrl+P", "Palette"),
                ("q", "Quit"),
            ],
            _ => match self.tab {
                Tab::Patchers if self.slimbrave_open => vec![
                    ("↑/↓", "Move"),
                    ("Space", "Toggle"),
                    ("b", "Balanced"),
                    ("m", "Max"),
                    ("p", "Apply"),
                    ("r", "Reset"),
                    ("Esc", "Back"),
                ],
                Tab::Patchers => vec![
                    ("a", "Apply"),
                    ("x", "Restore"),
                    ("r", "Refresh"),
                    ("l", self.log_mode.label()),
                    ("Ctrl+P", "Palette"),
                    ("q", "Quit"),
                ],
                Tab::Scanner => vec![
                    ("s", "Scan"),
                    ("t", "Ed."),
                    ("c", "Count"),
                    ("g", "Loc"),
                    ("o", "Sort"),
                    ("e", "Export"),
                    ("d", "DB"),
                    ("l", self.log_mode.label()),
                    ("q", "Quit"),
                ],
                Tab::Settings => vec![
                    ("↑/↓", "Select"),
                    ("Enter", "Cycle"),
                    ("l", self.log_mode.label()),
                    ("Ctrl+P", "Palette"),
                    ("q", "Quit"),
                ],
            },
        };
        for (k, v) in pairs {
            spans.extend(self.theme.keycap(k, v));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(self.theme.bg_canvas)),
            area,
        );
    }

    fn draw_log_drawer(&self, frame: &mut Frame, area: Rect, expanded: bool) {
        let title = if expanded {
            "Live Log · Expanded [l] Cycle  [PgUp/PgDn] Scroll"
        } else {
            "Live Log [l]"
        };
        let block = self
            .theme
            .surface_block(title, expanded, self.ascii_borders);
        let max_lines = block.inner(area).height as usize;
        let end = self.logs.len().saturating_sub(self.log_scroll);
        let start = end.saturating_sub(max_lines);
        let lines: Vec<Line> = self.logs[start..end]
            .iter()
            .map(|l| {
                let st = if l.starts_with("ERR") {
                    self.theme.err_style()
                } else if l.starts_with("WARN") {
                    self.theme.warn_style()
                } else if l.starts_with("OK") {
                    self.theme.ok_style()
                } else {
                    self.theme.dim_style()
                };
                Line::from(Span::styled(l.as_str(), st))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines).block(block), area);
    }

    fn draw_patchers(&self, frame: &mut Frame, area: Rect) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(area);

        // Grouped sidebar with spaced, centered category headers and right-aligned status badges.
        let mut items: Vec<ListItem> = Vec::new();
        let mut last_cat: Option<Category> = None;
        let mut selected_visual_idx = 0usize;
        let inner_w = cols[0].width.saturating_sub(2) as usize;
        let rule_ch = if self.ascii_borders { '-' } else { '─' };
        for (idx, r) in self.rows.iter().enumerate() {
            let cat = r.patcher.meta().category;
            if last_cat != Some(cat) {
                if last_cat.is_some() {
                    items.push(ListItem::new(Line::from("")));
                }
                let title = format!(" {} ", cat.label().to_ascii_uppercase());
                let pad = inner_w.saturating_sub(title.chars().count());
                let left = pad / 2;
                let right = pad - left;
                let rule_l: String = std::iter::repeat_n(rule_ch, left.saturating_sub(1)).collect();
                let rule_r: String =
                    std::iter::repeat_n(rule_ch, right.saturating_sub(1)).collect();
                let hdr = format!(" {rule_l}{title}{rule_r} ");
                items.push(ListItem::new(Line::from(Span::styled(
                    hdr,
                    self.theme.dim_style().add_modifier(Modifier::BOLD),
                ))));
                last_cat = Some(cat);
            }
            if idx == self.selected_patcher {
                selected_visual_idx = items.len();
            }
            let (badge_txt, badge_col) = match r.status {
                PatchStatus::Patched { .. } => ("PATCHED", self.theme.ok),
                PatchStatus::Installed { .. } => ("READY", self.theme.warn),
                PatchStatus::NotInstalled => ("N/A", self.theme.fg_dim),
                PatchStatus::Error(_) => ("ERR", self.theme.err),
            };
            let sel = idx == self.selected_patcher;
            let arrow = if sel { "▸ " } else { "  " };
            let name_w = cols[0].width.saturating_sub(14) as usize;
            let name = r.patcher.meta().name;
            let disp: String = if name.chars().count() > name_w && name_w > 3 {
                format!("{}…", name.chars().take(name_w - 1).collect::<String>())
            } else {
                format!("{name:<name_w$}")
            };
            let line = Line::from(vec![
                Span::styled(
                    arrow,
                    if sel {
                        self.theme.accent_bold()
                    } else {
                        self.theme.dim_style()
                    },
                ),
                Span::styled(
                    disp,
                    if sel {
                        self.theme.title_style()
                    } else {
                        Style::default().fg(self.theme.fg)
                    },
                ),
                self.theme.badge(badge_txt, badge_col),
            ]);
            items.push(ListItem::new(line));
        }

        let list = List::new(items)
            .block(
                self.theme
                    .surface_block("Patchers", true, self.ascii_borders),
            )
            .highlight_style(self.theme.selected_style());
        let mut lstate = ListState::default();
        lstate.select(Some(selected_visual_idx));
        frame.render_stateful_widget(list, cols[0], &mut lstate);

        let row = &self.rows[self.selected_patcher];
        let m = row.patcher.meta();
        let elev = if m.needs_admin {
            "Requires Admin (per-action UAC)"
        } else if m.forbids_admin {
            "Must NOT run elevated"
        } else {
            "Unelevated"
        };
        let path_str = match &row.status {
            PatchStatus::Installed { path: Some(p), .. }
            | PatchStatus::Patched { path: Some(p), .. } => p.display().to_string(),
            _ => "—".into(),
        };
        let (st_txt, st_col) = match row.status {
            PatchStatus::Patched { .. } => ("PATCHED", self.theme.ok),
            PatchStatus::Installed { .. } => ("READY", self.theme.warn),
            PatchStatus::NotInstalled => ("NOT INSTALLED", self.theme.fg_dim),
            PatchStatus::Error(_) => ("ERROR", self.theme.err),
        };
        let mut action_spans = Vec::new();
        if m.id == "slimbrave" {
            action_spans.extend(self.theme.keycap("a", "Configure TUI"));
        } else {
            action_spans.extend(self.theme.keycap("a", "Apply"));
        }
        if m.supports_restore {
            action_spans.extend(self.theme.keycap("x", "Restore"));
        }
        action_spans.extend(self.theme.keycap("r", "Refresh"));

        let lines = vec![
            Line::from(vec![
                Span::styled(m.name, self.theme.title_style()),
                Span::raw("  "),
                self.theme.badge(m.category.label(), self.theme.accent),
            ]),
            Line::from(""),
            Line::from(Span::styled(m.description, self.theme.dim_style())),
            Line::from(""),
            Line::from(vec![
                Span::styled("Status     ", self.theme.dim_style()),
                self.theme.badge(st_txt, st_col),
            ]),
            Line::from(vec![
                Span::styled("Path       ", self.theme.dim_style()),
                Span::styled(path_str, Style::default().fg(self.theme.fg)),
            ]),
            Line::from(vec![
                Span::styled("Elevation  ", self.theme.dim_style()),
                Span::styled(elev, Style::default().fg(self.theme.fg)),
            ]),
            Line::from(vec![
                Span::styled("Upstream   ", self.theme.dim_style()),
                Span::styled(
                    m.upstream_repo.unwrap_or("bundled"),
                    Style::default().fg(self.theme.fg),
                ),
            ]),
            Line::from(vec![
                Span::styled("Updated    ", self.theme.dim_style()),
                Span::styled(
                    row.upstream_date.as_deref().unwrap_or("—"),
                    Style::default().fg(self.theme.fg),
                ),
            ]),
            Line::from(""),
            Line::from(action_spans),
        ];
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: true })
                .block(
                    self.theme
                        .surface_block("Details", false, self.ascii_borders),
                ),
            cols[1],
        );
    }

    fn draw_scanner(&self, frame: &mut Frame, area: Rect) {
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(4),
                Constraint::Min(5),
            ])
            .split(area);

        let ratio = if self.scan_progress.total == 0 {
            0.0
        } else {
            (self.scan_progress.scanned as f64 / self.scan_progress.total as f64).clamp(0.0, 1.0)
        };
        let pct = (ratio * 100.0).round() as u16;
        let spin = if self.scan_running {
            ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"][self.spin_tick % 8]
        } else {
            "·"
        };
        let title = format!(
            "{spin} MC Scanner · {:?} · {} · {} IPs · Loc:{}",
            self.scan_edition,
            if self.scan_targeted {
                "Targeted"
            } else {
                "Random"
            },
            SCAN_COUNTS[self.scan_count_idx],
            if self.scan_geoip { "ON" } else { "OFF" },
        );
        let label = format!(
            "{pct}%  ·  {}/{}  ·  {} found  ·  {:.0} pps",
            self.scan_progress.scanned,
            self.scan_progress.total,
            self.scan_progress.found,
            self.scan_progress.pps
        );
        let gauge_style = if self.theme.no_color {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
                .fg(self.theme.accent_dim)
                .bg(self.theme.bg_elevated)
        };
        let gauge = Gauge::default()
            .block(
                self.theme
                    .surface_block(&title, self.scan_running, self.ascii_borders),
            )
            .gauge_style(gauge_style)
            .use_unicode(true)
            .ratio(ratio)
            .label(Span::styled(label, self.theme.title_style()));
        frame.render_widget(gauge, layout[0]);

        let spark_data: Vec<u64> = self.scan_pps_hist.iter().rev().copied().collect();
        let spark_title = format!(
            "Throughput (PPS) · peak {} pps",
            spark_data.iter().max().copied().unwrap_or(0)
        );
        let spark = Sparkline::default()
            .block(
                self.theme
                    .surface_block(&spark_title, false, self.ascii_borders),
            )
            .direction(ratatui::widgets::RenderDirection::RightToLeft)
            .data(&spark_data)
            .style(if self.theme.no_color {
                Style::default()
            } else {
                Style::default().fg(self.theme.accent)
            });
        frame.render_widget(spark, layout[1]);

        let sort_tag = |s: ScanSort, name: &str| {
            if self.scan_sort == s {
                format!("{name} ▼")
            } else {
                name.to_string()
            }
        };
        let rows: Vec<Row> = self
            .scan_results
            .iter()
            .take(50)
            .map(|s| {
                let loc = match (s.city.as_deref(), s.country.as_deref(), s.org.as_deref()) {
                    (Some(c), _, Some(o)) if !c.is_empty() && !o.is_empty() => format!("{c} · {o}"),
                    (Some(c), _, _) if !c.is_empty() => c.to_string(),
                    (_, Some(cc), Some(o)) if !o.is_empty() => format!("{cc} · {o}"),
                    (_, Some(cc), _) => cc.to_string(),
                    (_, _, Some(o)) if !o.is_empty() => o.to_string(),
                    _ => "—".into(),
                };
                Row::new(vec![
                    Cell::from(format!("{}:{}", s.ip, s.port)),
                    Cell::from(s.edition.as_str()),
                    Cell::from(format!("{}/{}", s.players_online, s.players_max)),
                    Cell::from(format!("{}ms", s.latency_ms)),
                    Cell::from(loc),
                    Cell::from(s.version.as_str()),
                    Cell::from(s.motd.as_str()),
                ])
            })
            .collect();
        let table_title = format!("Discovered Servers · Sort: {} [o]", self.scan_sort.label());
        let table = Table::new(
            rows,
            [
                Constraint::Length(22),
                Constraint::Length(8),
                Constraint::Length(10),
                Constraint::Length(8),
                Constraint::Length(24),
                Constraint::Length(14),
                Constraint::Min(16),
            ],
        )
        .header(
            Row::new([
                sort_tag(ScanSort::Address, "Address"),
                "Ed.".into(),
                sort_tag(ScanSort::Players, "Players"),
                sort_tag(ScanSort::Ping, "Ping"),
                "Location".into(),
                "Version".into(),
                "MOTD".into(),
            ])
            .style(self.theme.accent_bold()),
        )
        .block(
            self.theme
                .surface_block(&table_title, false, self.ascii_borders),
        );
        frame.render_widget(table, layout[2]);
    }

    fn draw_slimbrave(&self, frame: &mut Frame, area: Rect) {
        use patchers::slimbrave::{CATALOG, PolicyGroup};
        let groups = [
            PolicyGroup::Telemetry,
            PolicyGroup::Privacy,
            PolicyGroup::BraveFeatures,
            PolicyGroup::Performance,
        ];
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);
        let left_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(6),
                Constraint::Min(6),
                Constraint::Length(4),
            ])
            .split(cols[0]);
        let right_rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
            .split(cols[1]);

        let render_group = |frame: &mut Frame, grp: PolicyGroup, rect: Rect| {
            let mut lines = Vec::new();
            for (idx, opt) in CATALOG.iter().enumerate() {
                if opt.group != grp {
                    continue;
                }
                let on = self.slimbrave_state.enabled[idx];
                let sel = self.slimbrave_state.cursor == idx;
                let mark = if on { "[x]" } else { "[ ]" };
                let style = if sel {
                    self.theme.selected_style()
                } else if on {
                    self.theme.ok_style()
                } else {
                    Style::default().fg(self.theme.fg)
                };
                lines.push(Line::from(Span::styled(
                    format!(" {mark} {}", opt.label),
                    style,
                )));
            }
            frame.render_widget(
                Paragraph::new(lines).block(self.theme.surface_block(
                    grp.label(),
                    false,
                    self.ascii_borders,
                )),
                rect,
            );
        };

        render_group(frame, groups[0], left_rows[0]);
        render_group(frame, groups[1], left_rows[1]);
        render_group(frame, groups[2], right_rows[0]);
        render_group(frame, groups[3], right_rows[1]);

        let inc_idx = CATALOG.len();
        let doh_idx = CATALOG.len() + 1;
        let mode_lines = vec![
            Line::from(Span::styled(
                format!(
                    " Incognito Mode:  <{}>",
                    self.slimbrave_state.incognito.label()
                ),
                if self.slimbrave_state.cursor == inc_idx {
                    self.theme.selected_style()
                } else {
                    Style::default().fg(self.theme.fg)
                },
            )),
            Line::from(Span::styled(
                format!(" DNS over HTTPS:  <{}>", self.slimbrave_state.doh.label()),
                if self.slimbrave_state.cursor == doh_idx {
                    self.theme.selected_style()
                } else {
                    Style::default().fg(self.theme.fg)
                },
            )),
        ];
        frame.render_widget(
            Paragraph::new(mode_lines).block(self.theme.surface_block(
                "Mode Selectors",
                true,
                self.ascii_borders,
            )),
            left_rows[2],
        );
    }

    fn draw_settings(&self, frame: &mut Frame, area: Rect) {
        let entries = [
            (
                t!("settings.language").to_string(),
                self.settings.language.clone(),
            ),
            (
                t!("settings.discord_rpc").to_string(),
                self.settings.discord_rpc.to_string(),
            ),
            (
                t!("settings.reduced_motion").to_string(),
                self.settings.reduced_motion.to_string(),
            ),
            (
                t!("settings.no_color").to_string(),
                self.settings.no_color.to_string(),
            ),
            (
                "ASCII Borders".into(),
                self.settings.ascii_borders.to_string(),
            ),
        ];
        let items: Vec<ListItem> = entries
            .iter()
            .map(|(k, v)| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!(" {k:<32}"), Style::default().fg(self.theme.fg)),
                    Span::styled(v.as_str(), self.theme.accent_bold()),
                ]))
            })
            .collect();
        let list = List::new(items)
            .block(
                self.theme
                    .surface_block("Settings", true, self.ascii_borders),
            )
            .highlight_style(self.theme.selected_style());
        let mut st = ListState::default();
        st.select(Some(self.selected_setting));
        frame.render_stateful_widget(list, area, &mut st);
    }

    fn draw_toasts(&self, frame: &mut Frame, area: Rect) {
        let w = 44u16.min(area.width.saturating_sub(4));
        let mut y = area.y + 1;
        for toast in self.toasts.iter().rev() {
            if y + 3 > area.y + area.height.saturating_sub(2) {
                break;
            }
            let rect = Rect::new(area.x + area.width.saturating_sub(w + 1), y, w, 3);
            let col = match toast.kind {
                ToastKind::Info => self.theme.fg_dim,
                ToastKind::Ok => self.theme.ok,
                ToastKind::Warn => self.theme.warn,
                ToastKind::Err => self.theme.err,
            };
            frame.render_widget(Clear, rect);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_set(border_set(self.ascii_borders))
                .border_style(Style::default().fg(if self.theme.no_color {
                    Color::Reset
                } else {
                    col
                }))
                .style(
                    Style::default()
                        .bg(self.theme.bg_elevated)
                        .fg(self.theme.fg),
                );
            frame.render_widget(
                Paragraph::new(Span::styled(
                    format!(" {}", toast.text),
                    Style::default().fg(self.theme.fg),
                ))
                .block(block),
                rect,
            );
            y += 3;
        }
    }

    fn draw_palette(&self, frame: &mut Frame, area: Rect) {
        let w = 62u16.min(area.width.saturating_sub(4));
        let h = 16u16.min(area.height.saturating_sub(4));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        frame.render_widget(Clear, rect);
        let block = self
            .theme
            .modal_block("Command Palette", self.ascii_borders);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);

        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(3),
            ])
            .split(inner);

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" > ", self.theme.accent_bold()),
                Span::styled(
                    if self.palette_query.is_empty() {
                        "Type to filter commands..."
                    } else {
                        self.palette_query.as_str()
                    },
                    if self.palette_query.is_empty() {
                        self.theme.dim_style()
                    } else {
                        self.theme.title_style()
                    },
                ),
            ])),
            parts[0],
        );

        let entries = self.palette_entries();
        let items: Vec<ListItem> = entries
            .iter()
            .map(|e| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!(" {:<44}", e.label),
                        Style::default().fg(self.theme.fg),
                    ),
                    Span::styled(e.hint, self.theme.dim_style()),
                ]))
            })
            .collect();
        let mut st = ListState::default();
        if !items.is_empty() {
            st.select(Some(self.palette_cursor.min(items.len() - 1)));
        }
        frame.render_stateful_widget(
            List::new(items).highlight_style(self.theme.selected_style()),
            parts[2],
            &mut st,
        );
    }

    fn draw_export_modal(&self, frame: &mut Frame, area: Rect) {
        let popup_w = 50u16.min(area.width.saturating_sub(4));
        let popup_h = 7u16;
        let rect = Rect::new(
            area.x + area.width.saturating_sub(popup_w) / 2,
            area.y + area.height.saturating_sub(popup_h) / 2,
            popup_w,
            popup_h,
        );
        frame.render_widget(Clear, rect);
        let mut btns = Vec::new();
        btns.extend(self.theme.keycap("1", "JSON"));
        btns.extend(self.theme.keycap("2", "CSV"));
        btns.extend(self.theme.keycap("3", "TXT"));
        btns.extend(self.theme.keycap("Esc", "Cancel"));
        let body = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("Export {} discovered server(s)", self.scan_results.len()),
                self.theme.title_style(),
            )),
            Line::from(Span::styled(
                "Saved to <data>/exports/",
                self.theme.dim_style(),
            )),
            Line::from(""),
            Line::from(btns),
        ];
        frame.render_widget(
            Paragraph::new(body).alignment(Alignment::Center).block(
                self.theme
                    .modal_block("Export Scan Results", self.ascii_borders),
            ),
            rect,
        );
    }

    fn draw_confirm_modal(&self, frame: &mut Frame, area: Rect) {
        let Some((ref prompt, id, restore)) = self.confirm_action else {
            return;
        };
        let popup_w = 54u16.min(area.width.saturating_sub(4));
        let popup_h = 7u16;
        let rect = Rect::new(
            area.x + area.width.saturating_sub(popup_w) / 2,
            area.y + area.height.saturating_sub(popup_h) / 2,
            popup_w,
            popup_h,
        );
        frame.render_widget(Clear, rect);
        let sub = if !restore && matches!(id, "spotify" | "vencord" | "millennium") {
            "Running target app will be closed and restarted."
        } else {
            "Proceed with this action?"
        };
        let mut btns = Vec::new();
        btns.extend(self.theme.keycap("y / Enter", "Confirm"));
        btns.extend(self.theme.keycap("n / Esc", "Cancel"));
        let body = vec![
            Line::from(""),
            Line::from(Span::styled(prompt.as_str(), self.theme.title_style())),
            Line::from(Span::styled(sub, self.theme.dim_style())),
            Line::from(""),
            Line::from(btns),
        ];
        frame.render_widget(
            Paragraph::new(body)
                .alignment(Alignment::Center)
                .block(self.theme.modal_block("Confirm Action", self.ascii_borders)),
            rect,
        );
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
    let res = loop {
        app.drain_messages();
        app.spin_tick = app.spin_tick.wrapping_add(1);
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

        let _ = console::begin_sync(terminal.backend_mut());
        if let Err(e) = terminal.draw(|f| app.draw(f)) {
            break Err(e.into());
        }
        let _ = console::end_sync(terminal.backend_mut());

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
                Event::Mouse(m) => {
                    if let MouseEventKind::ScrollUp = m.kind {
                        app.handle_key(KeyCode::Up, KeyModifiers::empty());
                    } else if let MouseEventKind::ScrollDown = m.kind {
                        app.handle_key(KeyCode::Down, KeyModifiers::empty());
                    } else if let MouseEventKind::Down(_) = m.kind
                        && app.intro_until.is_some()
                    {
                        app.intro_until = None;
                    }
                }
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
