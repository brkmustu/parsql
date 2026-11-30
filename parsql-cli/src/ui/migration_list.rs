//! Migration list widget with format, checksum, and lint status badges.

use super::theme::ModernTheme;
use parsql_migrations::{DetailedMigrationStatus, MigrationFormat};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState},
    Frame,
};

/// Scrollable list of migrations rendered in the left pane.
pub struct MigrationListWidget {
    migrations: Vec<DetailedMigrationStatus>,
    state: ListState,
    selected_index: usize,
}

impl MigrationListWidget {
    /// Creates an empty migration list widget.
    #[must_use]
    pub fn new() -> Self {
        Self {
            migrations: Vec::new(),
            state: ListState::default(),
            selected_index: 0,
        }
    }

    /// Replaces the displayed migration list while preserving selection when possible.
    pub fn set_migrations(&mut self, migrations: Vec<DetailedMigrationStatus>) {
        self.migrations = migrations;
        if self.migrations.is_empty() {
            self.selected_index = 0;
            self.state.select(None);
        } else {
            self.selected_index = self.selected_index.min(self.migrations.len() - 1);
            self.state.select(Some(self.selected_index));
        }
    }

    pub fn next(&mut self) {
        if !self.migrations.is_empty() {
            self.selected_index = (self.selected_index + 1) % self.migrations.len();
            self.state.select(Some(self.selected_index));
        }
    }

    pub fn previous(&mut self) {
        if !self.migrations.is_empty() {
            self.selected_index = if self.selected_index == 0 {
                self.migrations.len() - 1
            } else {
                self.selected_index - 1
            };
            self.state.select(Some(self.selected_index));
        }
    }

    #[must_use]
    pub fn selected(&self) -> Option<&DetailedMigrationStatus> {
        self.migrations.get(self.selected_index)
    }

    #[must_use]
    pub fn items(&self) -> &[DetailedMigrationStatus] {
        &self.migrations
    }

    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        let total = self.migrations.len();
        let applied = self.migrations.iter().filter(|m| m.applied).count();
        let pending = total.saturating_sub(applied);
        (total, applied, pending)
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, focused: bool) {
        let border_color = if focused {
            ModernTheme::BORDER_FOCUSED
        } else {
            ModernTheme::BORDER_PRIMARY
        };

        if self.migrations.is_empty() {
            let empty_item = ListItem::new(Line::from(Span::styled(
                "No migrations found. Use '/create <name>' to scaffold one.",
                Style::default().fg(ModernTheme::TEXT_DIM),
            )));
            let list = List::new(vec![empty_item]).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(border_color))
                    .title(" Migrations (0) ")
                    .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
            );
            f.render_widget(list, area);
            return;
        }

        let items: Vec<ListItem> = self
            .migrations
            .iter()
            .map(|m| {
                let (state_icon, state_color) = if m.applied {
                    ("✓", ModernTheme::ACCENT_SUCCESS)
                } else {
                    ("○", ModernTheme::ACCENT_WARNING)
                };

                let format_badge = match m.format {
                    MigrationFormat::Parsql => "parsql",
                    MigrationFormat::Sqlx => "sqlx  ",
                    MigrationFormat::Diesel => "diesel",
                };

                let checksum_span = match m.checksum_matches {
                    Some(true) => Span::styled(" [sha:ok]", Style::default().fg(ModernTheme::ACCENT_SUCCESS)),
                    Some(false) => Span::styled(
                        " [sha:MISMATCH]",
                        Style::default()
                            .fg(ModernTheme::ACCENT_ERROR)
                            .add_modifier(Modifier::BOLD),
                    ),
                    None => Span::raw(""),
                };

                let lint_span = if m.lint.error_count > 0 {
                    Span::styled(
                        format!(" [!{}E]", m.lint.error_count),
                        Style::default()
                            .fg(ModernTheme::ACCENT_ERROR)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if m.lint.warning_count > 0 {
                    Span::styled(
                        format!(" [~{}W]", m.lint.warning_count),
                        Style::default().fg(ModernTheme::ACCENT_WARNING),
                    )
                } else {
                    Span::styled(" [ok]", Style::default().fg(ModernTheme::TEXT_DIM))
                };

                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{state_icon} "),
                        Style::default().fg(state_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{} ", m.version),
                        Style::default().fg(ModernTheme::TEXT_DIM),
                    ),
                    Span::styled(&m.name, Style::default().fg(ModernTheme::TEXT_PRIMARY)),
                    Span::styled(
                        format!(" [{format_badge}]"),
                        Style::default().fg(ModernTheme::ACCENT_INFO),
                    ),
                    checksum_span,
                    lint_span,
                ]))
            })
            .collect();

        let (total, applied, pending) = self.counts();
        let title = format!(" Migrations ({total}: {applied} applied, {pending} pending) ");

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(border_color))
                    .title(title)
                    .title_style(
                        Style::default()
                            .fg(ModernTheme::TEXT_PRIMARY)
                            .add_modifier(Modifier::BOLD),
                    )
                    .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
            )
            .highlight_style(
                Style::default()
                    .bg(ModernTheme::BG_TERTIARY)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▶ ");

        f.render_stateful_widget(list, area, &mut self.state);
    }
}
