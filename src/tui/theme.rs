use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;
use ratatui::text::Span;
use ratatui::widgets::{Block, Borders};

/// Layered dark studio palette (single cool charcoal family + desaturated SirDank crimson
/// ONLY on active focus/CTAs), plus a strict colorless theme preserving `BOLD`/`REVERSED`.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub no_color: bool,
    pub bg_canvas: Color,
    pub bg_surface: Color,
    pub bg_elevated: Color,
    pub bg_sel: Color,
    pub border_idle: Color,
    pub border_active: Color,
    pub accent: Color,
    pub accent_dim: Color,
    pub fg: Color,
    pub fg_dim: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
}

impl Theme {
    pub fn new(no_color: bool) -> Self {
        if no_color {
            Self {
                no_color: true,
                bg_canvas: Color::Reset,
                bg_surface: Color::Reset,
                bg_elevated: Color::Reset,
                bg_sel: Color::Reset,
                border_idle: Color::Reset,
                border_active: Color::Reset,
                accent: Color::Reset,
                accent_dim: Color::Reset,
                fg: Color::Reset,
                fg_dim: Color::Reset,
                ok: Color::Reset,
                warn: Color::Reset,
                err: Color::Reset,
            }
        } else {
            Self {
                no_color: false,
                bg_canvas: Color::Rgb(8, 8, 8),
                bg_surface: Color::Rgb(14, 14, 14),
                bg_elevated: Color::Rgb(22, 22, 22),
                bg_sel: Color::Rgb(42, 16, 19),
                border_idle: Color::Rgb(48, 44, 44),
                border_active: Color::Rgb(220, 48, 56),
                accent: Color::Rgb(220, 48, 56),
                accent_dim: Color::Rgb(118, 26, 32),
                fg: Color::Rgb(238, 236, 236),
                fg_dim: Color::Rgb(138, 134, 134),
                ok: Color::Rgb(70, 200, 130),
                warn: Color::Rgb(235, 180, 75),
                err: Color::Rgb(240, 82, 82),
            }
        }
    }

    pub fn border_style(self, active: bool) -> Style {
        let fg = if active {
            self.border_active
        } else {
            self.border_idle
        };
        let m = if self.no_color && active {
            Modifier::BOLD
        } else {
            Modifier::empty()
        };
        Style::default().fg(fg).add_modifier(m)
    }

    pub fn selected_style(self) -> Style {
        if self.no_color {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default()
                .fg(self.fg)
                .bg(self.bg_sel)
                .add_modifier(Modifier::BOLD)
        }
    }

    pub fn accent_bold(self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    pub fn title_style(self) -> Style {
        Style::default().fg(self.fg).add_modifier(Modifier::BOLD)
    }

    pub fn dim_style(self) -> Style {
        Style::default().fg(self.fg_dim)
    }

    pub fn ok_style(self) -> Style {
        Style::default().fg(self.ok)
    }

    pub fn warn_style(self) -> Style {
        Style::default().fg(self.warn)
    }

    pub fn err_style(self) -> Style {
        Style::default().fg(self.err)
    }

    pub fn surface_block<'a>(self, title: &'a str, active: bool, ascii: bool) -> Block<'a> {
        let title_style = if active {
            self.accent_bold()
        } else {
            self.dim_style()
        };
        Block::default()
            .title(Span::styled(format!(" {title} "), title_style))
            .borders(Borders::ALL)
            .border_set(border_set(ascii))
            .border_style(self.border_style(active))
            .style(Style::default().bg(self.bg_surface).fg(self.fg))
    }

    pub fn modal_block<'a>(self, title: &'a str, ascii: bool) -> Block<'a> {
        Block::default()
            .title(Span::styled(format!(" {title} "), self.accent_bold()))
            .borders(Borders::ALL)
            .border_set(border_set(ascii))
            .border_style(self.border_style(true))
            .style(Style::default().bg(self.bg_elevated).fg(self.fg))
    }

    /// Textual-style keycap chip: bold key on elevated pill + muted action label.
    pub fn keycap<'a>(self, key: &'a str, label: &'a str) -> Vec<Span<'a>> {
        let cap_style = if self.no_color {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default()
                .fg(self.fg)
                .bg(self.bg_elevated)
                .add_modifier(Modifier::BOLD)
        };
        vec![
            Span::styled(format!(" {key} "), cap_style),
            Span::styled(format!(" {label}  "), self.dim_style()),
        ]
    }

    /// Compact square status badge (`PATCHED`, `READY`, `N/A`, `ERR`).
    pub fn badge(self, text: &str, color: Color) -> Span<'static> {
        let st = if self.no_color {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(color).add_modifier(Modifier::BOLD)
        };
        Span::styled(format!("[{text}]"), st)
    }
}

const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

pub fn border_set(ascii: bool) -> border::Set<'static> {
    if ascii { ASCII_BORDER } else { border::ROUNDED }
}

/// Switches to ASCII borders on legacy CJK Windows `conhost.exe` (without `WT_SESSION`)
/// where box-drawing glyphs render double-width (tui-rs#372).
pub fn should_use_ascii_borders(force: bool) -> bool {
    if force {
        return true;
    }
    #[cfg(windows)]
    {
        if std::env::var_os("WT_SESSION").is_none() {
            // SAFETY: Win32 query with no pointer arguments or preconditions.
            let cp = unsafe { windows_sys::Win32::System::Console::GetConsoleOutputCP() };
            return matches!(cp, 932 | 936 | 949 | 950);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_border_uses_only_ascii_glyphs() {
        let s = border_set(true);
        for g in [
            s.top_left,
            s.top_right,
            s.bottom_left,
            s.bottom_right,
            s.vertical_left,
            s.vertical_right,
            s.horizontal_top,
            s.horizontal_bottom,
        ] {
            assert!(g.is_ascii(), "non-ASCII border glyph: {g}");
        }
        assert!(!border_set(false).top_left.is_ascii());
    }

    #[test]
    fn no_color_theme_resets_colors_and_keeps_modifiers() {
        let t = Theme::new(true);
        assert_eq!(t.bg_canvas, Color::Reset);
        assert_eq!(t.bg_surface, Color::Reset);
        assert_eq!(t.accent, Color::Reset);
        assert!(t.selected_style().add_modifier.contains(Modifier::REVERSED));
        assert!(t.border_style(true).add_modifier.contains(Modifier::BOLD));
    }
}
