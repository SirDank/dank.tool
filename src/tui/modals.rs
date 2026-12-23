use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};
use tachyonfx::EffectRenderer;

use super::theme::border_set;
use super::{ASCII_LOGO, App, ToastKind};

impl App {
    pub(super) fn draw_intro(&mut self, frame: &mut Frame, area: Rect, dt_ms: u32) {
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
        let logo_area = Rect::new(
            inner.x,
            inner.y + top,
            inner.width,
            inner.height.saturating_sub(top),
        );
        frame.render_widget(
            Paragraph::new(lines).alignment(Alignment::Center),
            logo_area,
        );
        frame.render_effect(
            &mut self.intro_effect,
            area,
            tachyonfx::Duration::from_millis(dt_ms),
        );
    }

    pub(super) fn draw_toasts(&self, frame: &mut Frame, area: Rect) {
        let w = 44u16.min(area.width.saturating_sub(4));
        if w < 10 {
            return;
        }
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
            let max_chars = w.saturating_sub(4) as usize;
            let text: String = if toast.text.chars().count() > max_chars && max_chars > 3 {
                format!(
                    "{}…",
                    toast.text.chars().take(max_chars - 1).collect::<String>()
                )
            } else {
                toast.text.clone()
            };
            frame.render_widget(
                Paragraph::new(Span::styled(
                    format!(" {text}"),
                    Style::default().fg(self.theme.fg),
                ))
                .block(block),
                rect,
            );
            y += 3;
        }
    }

    pub(super) fn draw_palette(&self, frame: &mut Frame, area: Rect) {
        let w = 62u16.min(area.width.saturating_sub(4));
        let h = 16u16.min(area.height.saturating_sub(4));
        if w < 20 || h < 6 {
            return;
        }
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

        let label_w = inner.width.saturating_sub(14) as usize;
        let entries = self.palette_entries();
        let items: Vec<ListItem> = entries
            .iter()
            .map(|e| {
                let lbl: String = if e.label.chars().count() > label_w && label_w > 3 {
                    format!("{}…", e.label.chars().take(label_w - 1).collect::<String>())
                } else {
                    format!("{:<label_w$}", e.label)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!(" {lbl} "), Style::default().fg(self.theme.fg)),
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

    pub(super) fn draw_export_modal(&self, frame: &mut Frame, area: Rect) {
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

    pub(super) fn draw_confirm_modal(&self, frame: &mut Frame, area: Rect) {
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
