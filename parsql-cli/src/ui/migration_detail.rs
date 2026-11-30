//! Right-hand split-pane migration detail and live SQL/lint preview widget.

use super::migration_content_view::MigrationContentView;
use super::theme::ModernTheme;
use parsql_migrations::{DetailedMigrationStatus, LintSeverity};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

/// Which SQL script is shown in the right split pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlPreviewTab {
    Up,
    Down,
}

/// Renders metadata, lint warnings, and scrollable SQL preview for the selected migration.
pub struct MigrationDetailWidget {
    preview: MigrationContentView,
    tab: SqlPreviewTab,
    last_version: Option<i64>,
}

impl MigrationDetailWidget {
    /// Creates a new detail widget defaulting to `UP` SQL preview.
    #[must_use]
    pub fn new() -> Self {
        Self {
            preview: MigrationContentView::new(),
            tab: SqlPreviewTab::Up,
            last_version: None,
        }
    }

    /// Switches preview to UP or DOWN SQL.
    pub fn set_tab(&mut self, tab: SqlPreviewTab, selected: Option<&DetailedMigrationStatus>) {
        self.tab = tab;
        self.sync_preview(selected, true);
    }

    pub fn scroll_up(&mut self) {
        self.preview.scroll_page_up(5);
    }

    pub fn scroll_down(&mut self) {
        self.preview.scroll_page_down(5);
    }

    /// Ensures the SQL preview tracks the currently selected migration.
    pub fn sync_preview(&mut self, selected: Option<&DetailedMigrationStatus>, force: bool) {
        let ver = selected.map(|m| m.version);
        if !force && ver == self.last_version {
            return;
        }
        self.last_version = ver;

        match selected {
            Some(m) => {
                let (title, body) = match self.tab {
                    SqlPreviewTab::Up => (
                        format!("UP SQL — v{}_{} (press 'd' for DOWN)", m.version, m.name),
                        m.up_sql.as_str(),
                    ),
                    SqlPreviewTab::Down => (
                        format!("DOWN SQL — v{}_{} (press 'u' for UP)", m.version, m.name),
                        m.down_sql
                            .as_deref()
                            .unwrap_or("-- No rollback (.down.sql) script found for this migration"),
                    ),
                };
                self.preview.set_content(title, body);
            }
            None => {
                self.preview
                    .set_content("SQL Preview".to_string(), "-- Select a migration to inspect SQL");
            }
        }
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, migration: Option<&DetailedMigrationStatus>) {
        self.sync_preview(migration, false);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(10), Constraint::Min(6)])
            .split(area);

        render_metadata_and_lint(f, chunks[0], migration);
        self.preview.render(f, chunks[1]);
    }
}

fn render_metadata_and_lint(
    f: &mut Frame,
    area: Rect,
    migration: Option<&DetailedMigrationStatus>,
) {
    let content = match migration {
        Some(m) => {
            let checksum_short: String = m.local_checksum.chars().take(16).collect();
            let checksum_state = match m.checksum_matches {
                Some(true) => ("matches DB", ModernTheme::ACCENT_SUCCESS),
                Some(false) => ("MISMATCH with DB!", ModernTheme::ACCENT_ERROR),
                None => ("not checked", ModernTheme::TEXT_DIM),
            };

            let mut lines = vec![
                Line::from(vec![
                    Span::styled("Version: ", Style::default().fg(ModernTheme::TEXT_SECONDARY)),
                    Span::styled(
                        format!("{}", m.version),
                        Style::default()
                            .fg(ModernTheme::TEXT_PRIMARY)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("   Format: ", Style::default().fg(ModernTheme::TEXT_SECONDARY)),
                    Span::styled(
                        format!("{:?}", m.format),
                        Style::default().fg(ModernTheme::ACCENT_INFO),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("Status : ", Style::default().fg(ModernTheme::TEXT_SECONDARY)),
                    if m.applied {
                        Span::styled(
                            "Applied",
                            Style::default()
                                .fg(ModernTheme::ACCENT_SUCCESS)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else {
                        Span::styled(
                            "Pending",
                            Style::default()
                                .fg(ModernTheme::ACCENT_WARNING)
                                .add_modifier(Modifier::BOLD),
                        )
                    },
                    Span::styled(
                        m.applied_at
                            .map(|ts| format!(" at {}", ts.format("%Y-%m-%d %H:%M:%S")))
                            .unwrap_or_default(),
                        Style::default().fg(ModernTheme::TEXT_DIM),
                    ),
                    Span::styled(
                        m.execution_time_ms
                            .map(|ms| format!(" ({ms}ms)"))
                            .unwrap_or_default(),
                        Style::default().fg(ModernTheme::ACCENT_INFO),
                    ),
                ]),
                Line::from(vec![
                    Span::styled("SHA-256: ", Style::default().fg(ModernTheme::TEXT_SECONDARY)),
                    Span::styled(checksum_short, Style::default().fg(ModernTheme::TEXT_PRIMARY)),
                    Span::styled(
                        format!(" ({})", checksum_state.0),
                        Style::default().fg(checksum_state.1),
                    ),
                ]),
            ];

            if m.lint.issues.is_empty() {
                lines.push(Line::from(vec![
                    Span::styled("DDL    : ", Style::default().fg(ModernTheme::TEXT_SECONDARY)),
                    Span::styled("✓ Clean (0 issues)", Style::default().fg(ModernTheme::ACCENT_SUCCESS)),
                ]));
            } else {
                lines.push(Line::from(vec![
                    Span::styled("DDL    : ", Style::default().fg(ModernTheme::TEXT_SECONDARY)),
                    Span::styled(
                        format!(
                            "{} error(s), {} warning(s), {} info (press '3' for full report)",
                            m.lint.error_count, m.lint.warning_count, m.lint.info_count
                        ),
                        Style::default().fg(if m.lint.error_count > 0 {
                            ModernTheme::ACCENT_ERROR
                        } else {
                            ModernTheme::ACCENT_WARNING
                        }),
                    ),
                ]));
                for issue in m.lint.issues.iter().take(3) {
                    let color = match issue.severity {
                        LintSeverity::Error => ModernTheme::ACCENT_ERROR,
                        LintSeverity::Warning => ModernTheme::ACCENT_WARNING,
                        LintSeverity::Info => ModernTheme::ACCENT_INFO,
                    };
                    lines.push(Line::from(Span::styled(
                        format!("  • {} (L{}): {}", issue.rule_id, issue.line, issue.message),
                        Style::default().fg(color),
                    )));
                }
            }

            lines
        }
        None => vec![
            Line::from(""),
            Line::from(Span::styled(
                "No migration selected.",
                Style::default().fg(ModernTheme::TEXT_DIM),
            )),
        ],
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
        .title(" Migration Details & DDL Checks ")
        .title_style(
            Style::default()
                .fg(ModernTheme::TEXT_PRIMARY)
                .add_modifier(Modifier::BOLD),
        )
        .style(Style::default().bg(ModernTheme::BG_SECONDARY));

    let paragraph = Paragraph::new(content)
        .block(block)
        .wrap(Wrap { trim: true });
    f.render_widget(paragraph, area);
}
