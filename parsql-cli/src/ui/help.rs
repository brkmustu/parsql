//! Help modal overlay displaying shortcuts and slash commands.

use super::theme::ModernTheme;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};

/// Popup modal listing keybindings and slash commands.
pub struct HelpDialog {
    scroll: u16,
}

impl HelpDialog {
    #[must_use]
    pub const fn new() -> Self {
        Self { scroll: 0 }
    }

    pub fn scroll_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(2);
    }

    pub fn scroll_down(&mut self) {
        self.scroll = self.scroll.saturating_add(2);
    }

    pub fn render(&self, f: &mut Frame, area: Rect) {
        let popup_area = centered_rect(76, 80, area);
        f.render_widget(Clear, popup_area);

        let lines = vec![
            section("Navigation & Views"),
            row("1 / 2 / 3 / 4", "Switch view: Migrations, Schema Browser, DDL Lint, Output Log"),
            row("Up/Down, j/k", "Move selection in active view"),
            row("u / d", "Switch split SQL preview between UP and DOWN scripts"),
            row("PgUp / PgDn", "Scroll SQL preview or schema table details"),
            row("r", "Refresh active view (Status / Schema / Lint)"),
            row("m", "Run pending migrations"),
            row("e", "Open selected migration .up.sql in $EDITOR"),
            row("/", "Enter command mode (Tab autocompletes)"),
            row("? / F1", "Toggle this help dialog"),
            row("q / Ctrl+C", "Quit"),
            Line::from(""),
            section("Slash Commands"),
            row("/status", "Refresh migration list and DB status"),
            row("/run [ver|--dry]", "Apply pending migrations (up to optional version or dry-run)"),
            row("/rollback <ver>", "Rollback applied migrations down to <ver> (supports --dry)"),
            row("/create <name>", "Create new migration (/create <name> [sql|rust])"),
            row("/lint [dialect]", "Run DDL safety linter (postgres, sqlite, generic)"),
            row("/schema", "Introspect live database schema and open Schema Browser"),
            row("/profile <name>", "Switch active parsql.toml configuration profile"),
            row("/connect <url>", "Connect to a PostgreSQL or SQLite URL"),
            row("/clear", "Clear output log"),
            row("/quit", "Exit TUI"),
        ];

        let help = Paragraph::new(lines)
            .block(
                Block::default()
                    .title(" Parsql TUI v2 Help (Esc / ? / q to close) ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_FOCUSED))
                    .style(Style::default().bg(ModernTheme::BG_PRIMARY)),
            )
            .wrap(Wrap { trim: true })
            .scroll((self.scroll, 0));

        f.render_widget(help, popup_area);
    }
}

fn section(title: &str) -> Line<'_> {
    Line::from(Span::styled(
        title,
        Style::default()
            .fg(ModernTheme::ACCENT_PRIMARY)
            .add_modifier(Modifier::BOLD),
    ))
}

fn row<'a>(key: &'a str, desc: &'a str) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!("  {key:<18} "),
            Style::default()
                .fg(ModernTheme::ACCENT_WARNING)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(desc, Style::default().fg(ModernTheme::TEXT_PRIMARY)),
    ])
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let width = r.width.saturating_mul(percent_x) / 100;
    let height = r.height.saturating_mul(percent_y) / 100;
    let x = r.x.saturating_add(r.width.saturating_sub(width) / 2);
    let y = r.y.saturating_add(r.height.saturating_sub(height) / 2);
    Rect {
        x,
        y,
        width: width.max(20).min(r.width),
        height: height.max(10).min(r.height),
    }
}
