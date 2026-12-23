use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Cell, Gauge, List, ListItem, ListState, Paragraph, Row, Sparkline, Table, TableState, Wrap,
};
use rust_i18n::t;

use crate::elevation;
use crate::patchers::{self, Category, PatchStatus};

use super::{App, LogMode, SCAN_COUNTS, ScanSort, Tab};

impl App {
    pub(super) fn draw_header(&mut self, frame: &mut Frame, area: Rect) {
        let priv_label = if elevation::is_elevated() {
            ("ADMIN", self.theme.warn)
        } else {
            ("USER", self.theme.fg_dim)
        };
        let right_w: u16 = if area.width < 76 { 9 } else { 20 };
        let bar = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(20), Constraint::Length(right_w)])
            .split(area);
        let bg = Style::default().bg(self.theme.bg_surface);

        let mut x = bar[0].x;
        let brand_ver = if area.width >= 82 {
            format!(" v{}  ", env!("CARGO_PKG_VERSION"))
        } else {
            " ".into()
        };
        let ver_span = Span::styled(brand_ver, self.theme.dim_style());
        x = x.saturating_add(3 + 9 + ver_span.width() as u16);
        let mut spans = vec![
            Span::styled(" ◆ ", self.theme.accent_bold()),
            Span::styled("dank-tool", self.theme.title_style()),
            ver_span,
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
            let chip = format!(" {} {label} ", i + 1);
            let chip_span = Span::styled(chip, st);
            let chip_w = chip_span.width() as u16;
            self.header_tab_rects[i] = Rect::new(x, area.y, chip_w, 1);
            x = x.saturating_add(chip_w + 1);
            spans.push(chip_span);
            spans.push(Span::raw(" "));
        }

        frame.render_widget(Paragraph::new(Line::from(spans)).style(bg), bar[0]);
        let mut right_spans = vec![self.theme.badge(priv_label.0, priv_label.1)];
        if area.width >= 76 {
            right_spans.push(Span::styled("  Ctrl+P ", self.theme.dim_style()));
        } else {
            right_spans.push(Span::raw(" "));
        }
        frame.render_widget(
            Paragraph::new(Line::from(right_spans))
                .alignment(Alignment::Right)
                .style(bg),
            bar[1],
        );
    }

    pub(super) fn draw_footer(&self, frame: &mut Frame, area: Rect) {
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
                    ("b", "Bal"),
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
                    ("y", "Copy"),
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
        let mut spans = Vec::new();
        let mut used = 0usize;
        let max_w = area.width as usize;
        for (k, v) in pairs {
            let cost = k.chars().count() + v.chars().count() + 5;
            if used + cost > max_w && used > 0 {
                break;
            }
            used += cost;
            spans.extend(self.theme.keycap(k, v));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(self.theme.bg_canvas)),
            area,
        );
    }

    pub(super) fn draw_log_drawer(&self, frame: &mut Frame, area: Rect, expanded: bool) {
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

    pub(super) fn draw_patchers(&self, frame: &mut Frame, area: Rect) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(area);

        // Grouped sidebar with spaced, centered category headers and accurately aligned badges.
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
                let title_w = Span::raw(&title).width();
                let hdr = if inner_w <= title_w {
                    title.trim().to_string()
                } else {
                    let pad = inner_w - title_w;
                    let left = pad / 2;
                    let right = pad - left;
                    let outer_l = usize::from(left > 0);
                    let outer_r = usize::from(right > 0);
                    let rule_l: String =
                        std::iter::repeat_n(rule_ch, left.saturating_sub(outer_l)).collect();
                    let rule_r: String =
                        std::iter::repeat_n(rule_ch, right.saturating_sub(outer_r)).collect();
                    let sp_l = if outer_l == 1 { " " } else { "" };
                    let sp_r = if outer_r == 1 { " " } else { "" };
                    format!("{sp_l}{rule_l}{title}{rule_r}{sp_r}")
                };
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
            let badge_w = badge_txt.len() + 2; // "[TEXT]"
            let sel = idx == self.selected_patcher;
            let arrow = if sel { "▸ " } else { "  " };
            let name_w = inner_w.saturating_sub(2 + 1 + badge_w);
            let name = r.patcher.meta().name;
            let cur_w = Span::raw(name).width();
            let disp: String = if cur_w > name_w && name_w > 1 {
                let mut acc = String::new();
                let mut used = 0usize;
                for ch in name.chars() {
                    let cw = Span::raw(ch.to_string()).width();
                    if used + cw + 1 > name_w {
                        break;
                    }
                    acc.push(ch);
                    used += cw;
                }
                acc.push('…');
                let rem = name_w.saturating_sub(used + 1);
                acc.extend(std::iter::repeat_n(' ', rem));
                acc
            } else {
                let rem = name_w.saturating_sub(cur_w);
                format!("{name}{}", " ".repeat(rem))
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
                    format!("{disp} "),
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

    pub(super) fn draw_scanner(&self, frame: &mut Frame, area: Rect) {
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
        let elapsed = if self.scan_running {
            self.scan_started
                .map(|t| format!(" · {}s", t.elapsed().as_secs()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let title = format!(
            "{spin} MC Scanner · {:?} · {} · {} IPs · Loc:{}{elapsed}",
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
            .use_unicode(!self.ascii_borders)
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
        let wide = layout[2].width >= 100;
        let rows: Vec<Row> = self
            .scan_results
            .iter()
            .map(|s| {
                let addr = format!("{}:{}", s.ip, s.port);
                let players = format!("{}/{}", s.players_online, s.players_max);
                let ping = format!("{}ms", s.latency_ms);
                if wide {
                    let loc = match (s.city.as_deref(), s.country.as_deref(), s.org.as_deref()) {
                        (Some(c), _, Some(o)) if !c.is_empty() && !o.is_empty() => {
                            format!("{c} · {o}")
                        }
                        (Some(c), _, _) if !c.is_empty() => c.to_string(),
                        (_, Some(cc), Some(o)) if !o.is_empty() => format!("{cc} · {o}"),
                        (_, Some(cc), _) => cc.to_string(),
                        (_, _, Some(o)) if !o.is_empty() => o.to_string(),
                        _ => "—".into(),
                    };
                    Row::new(vec![
                        Cell::from(addr),
                        Cell::from(s.edition.as_str()),
                        Cell::from(players),
                        Cell::from(ping),
                        Cell::from(loc),
                        Cell::from(s.version.as_str()),
                        Cell::from(s.motd.as_str()),
                    ])
                } else {
                    Row::new(vec![
                        Cell::from(addr),
                        Cell::from(s.edition.as_str()),
                        Cell::from(players),
                        Cell::from(ping),
                        Cell::from(s.motd.as_str()),
                    ])
                }
            })
            .collect();
        let table_title = format!(
            "Discovered Servers ({}) · Sort: {} [o] · [y] Copy",
            self.scan_results.len(),
            self.scan_sort.label()
        );
        let (widths, header): (Vec<Constraint>, Row<'_>) = if wide {
            (
                vec![
                    Constraint::Length(22),
                    Constraint::Length(8),
                    Constraint::Length(10),
                    Constraint::Length(8),
                    Constraint::Length(24),
                    Constraint::Length(14),
                    Constraint::Min(16),
                ],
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
        } else {
            (
                vec![
                    Constraint::Length(21),
                    Constraint::Length(7),
                    Constraint::Length(9),
                    Constraint::Length(7),
                    Constraint::Min(14),
                ],
                Row::new([
                    sort_tag(ScanSort::Address, "Address"),
                    "Ed.".into(),
                    sort_tag(ScanSort::Players, "Players"),
                    sort_tag(ScanSort::Ping, "Ping"),
                    "MOTD".into(),
                ])
                .style(self.theme.accent_bold()),
            )
        };
        let table = Table::new(rows, widths)
            .header(header)
            .row_highlight_style(self.theme.selected_style())
            .block(
                self.theme
                    .surface_block(&table_title, false, self.ascii_borders),
            );
        let mut tstate = TableState::default();
        if !self.scan_results.is_empty() {
            tstate.select(Some(self.scan_selected.min(self.scan_results.len() - 1)));
        }
        frame.render_stateful_widget(table, layout[2], &mut tstate);
    }

    pub(super) fn draw_slimbrave(&self, frame: &mut Frame, area: Rect) {
        use patchers::slimbrave::{CATALOG, PolicyGroup};
        let groups = [
            PolicyGroup::Telemetry,
            PolicyGroup::Privacy,
            PolicyGroup::BraveFeatures,
            PolicyGroup::Performance,
        ];
        let outer = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(8), Constraint::Length(1)])
            .split(area);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(outer[0]);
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
            let group_items: Vec<(usize, &patchers::slimbrave::PolicyOption)> = CATALOG
                .iter()
                .enumerate()
                .filter(|(_, opt)| opt.group == grp)
                .collect();
            let active = group_items
                .iter()
                .any(|(idx, _)| *idx == self.slimbrave_state.cursor);
            let mut items = Vec::with_capacity(group_items.len());
            let mut sel_pos = None;
            for (pos, (idx, opt)) in group_items.iter().enumerate() {
                let on = self.slimbrave_state.enabled[*idx];
                let sel = self.slimbrave_state.cursor == *idx;
                if sel {
                    sel_pos = Some(pos);
                }
                let mark = if on { "[x]" } else { "[ ]" };
                let style = if sel {
                    self.theme.selected_style()
                } else if on {
                    self.theme.ok_style()
                } else {
                    Style::default().fg(self.theme.fg)
                };
                items.push(ListItem::new(Line::from(Span::styled(
                    format!(" {mark} {}", opt.label),
                    style,
                ))));
            }
            let list = List::new(items)
                .block(
                    self.theme
                        .surface_block(grp.label(), active, self.ascii_borders),
                )
                .highlight_style(self.theme.selected_style());
            let mut lstate = ListState::default();
            lstate.select(sel_pos);
            frame.render_stateful_widget(list, rect, &mut lstate);
        };

        render_group(frame, groups[0], left_rows[0]);
        render_group(frame, groups[1], left_rows[1]);
        render_group(frame, groups[2], right_rows[0]);
        render_group(frame, groups[3], right_rows[1]);

        let inc_idx = CATALOG.len();
        let doh_idx = CATALOG.len() + 1;
        let modes_active = self.slimbrave_state.cursor >= inc_idx;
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
                modes_active,
                self.ascii_borders,
            )),
            left_rows[2],
        );

        let entries = self.slimbrave_state.to_entries();
        let preview = format!(
            " Delta preview: {} policy key(s) to set · Incognito: {} · DoH: {}  [p] Apply  [r] Revert",
            entries.len(),
            self.slimbrave_state.incognito.label(),
            self.slimbrave_state.doh.label(),
        );
        frame.render_widget(
            Paragraph::new(Span::styled(preview, self.theme.dim_style()))
                .style(Style::default().bg(self.theme.bg_surface)),
            outer[1],
        );
    }

    pub(super) fn draw_settings(&self, frame: &mut Frame, area: Rect) {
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
}
