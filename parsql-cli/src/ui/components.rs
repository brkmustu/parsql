//! Shared header and footer components for the TUI.

use super::app::ViewMode;
use super::theme::ModernTheme;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

const SPINNER_FRAMES: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];

/// Renders the top banner with connection status, active profile, view tabs, and busy spinner.
#[allow(clippy::too_many_arguments)]
pub fn render_header(
    f: &mut Frame,
    area: Rect,
    current_view: ViewMode,
    database_url: Option<&str>,
    is_connected: bool,
    active_profile: Option<&str>,
    busy_label: Option<&str>,
    spinner_tick: usize,
) {
    let db_indicator = match (database_url, is_connected) {
        (Some(url), true) => {
            let kind = if url.starts_with("scramdb://") {
                "ScramDB"
            } else if url.starts_with("postgres") {
                "PostgreSQL"
            } else {
                "SQLite"
            };
            Span::styled(
                format!("● {kind}"),
                Style::default()
                    .fg(ModernTheme::ACCENT_SUCCESS)
                    .add_modifier(Modifier::BOLD),
            )
        }
        (Some(_), false) => Span::styled(
            "● Configured",
            Style::default().fg(ModernTheme::ACCENT_WARNING),
        ),
        (None, _) => Span::styled("○ Offline", Style::default().fg(ModernTheme::TEXT_DIM)),
    };

    let tab_span = |mode: ViewMode, label: &str| {
        if current_view == mode {
            Span::styled(
                format!(" [{label}] "),
                Style::default()
                    .bg(ModernTheme::ACCENT_PRIMARY)
                    .fg(ModernTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                format!(" {label} "),
                Style::default().fg(ModernTheme::TEXT_SECONDARY),
            )
        }
    };

    let mut spans = vec![
        Span::styled(
            " parsql ",
            Style::default()
                .fg(ModernTheme::ACCENT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            concat!("v", env!("CARGO_PKG_VERSION"), "  "),
            Style::default().fg(ModernTheme::TEXT_DIM),
        ),
        tab_span(ViewMode::Migrations, "1 Migrations"),
        tab_span(ViewMode::Schema, "2 Schema"),
        tab_span(ViewMode::Lint, "3 Lint"),
        tab_span(ViewMode::Output, "4 Output"),
        Span::raw("  "),
        db_indicator,
    ];

    if let Some(profile) = active_profile {
        spans.push(Span::styled(
            format!("  [profile:{profile}]"),
            Style::default().fg(ModernTheme::ACCENT_INFO),
        ));
    }

    if let Some(label) = busy_label {
        let frame = SPINNER_FRAMES[spinner_tick % SPINNER_FRAMES.len()];
        spans.push(Span::styled(
            format!("  {frame} {label}..."),
            Style::default()
                .fg(ModernTheme::ACCENT_WARNING)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let header = Paragraph::new(Line::from(spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
            .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
    );

    f.render_widget(header, area);
}

/// Renders a single-line status bar with migration counts, lint counts, and quick hints.
pub fn render_status_bar(
    f: &mut Frame,
    area: Rect,
    status_message: Option<&str>,
    counts: (usize, usize, usize),
    lint_counts: (usize, usize, usize),
) {
    let (total, applied, pending) = counts;
    let (errs, warns, _infos) = lint_counts;

    let mut spans = vec![
        Span::styled(
            format!(" {total} migrations ({applied} applied, {pending} pending) "),
            Style::default().fg(ModernTheme::TEXT_SECONDARY),
        ),
        Span::styled("│ ", Style::default().fg(ModernTheme::BORDER_PRIMARY)),
        Span::styled(
            format!("Lint: {errs}E/{warns}W "),
            Style::default().fg(if errs > 0 {
                ModernTheme::ACCENT_ERROR
            } else if warns > 0 {
                ModernTheme::ACCENT_WARNING
            } else {
                ModernTheme::ACCENT_SUCCESS
            }),
        ),
        Span::styled("│ ", Style::default().fg(ModernTheme::BORDER_PRIMARY)),
    ];

    if let Some(msg) = status_message {
        spans.push(Span::styled(msg, Style::default().fg(ModernTheme::ACCENT_INFO)));
    } else {
        spans.push(Span::styled(
            "Keys: [1-4] Views  [u/d] UP/DOWN SQL  [r] Refresh  [m] Run  [e] Edit  [/] Cmd  [?] Help  [q] Quit",
            Style::default().fg(ModernTheme::TEXT_DIM),
        ));
    }

    let bar = Paragraph::new(Line::from(spans))
        .style(Style::default().bg(ModernTheme::BG_PRIMARY));
    f.render_widget(bar, area);
}
