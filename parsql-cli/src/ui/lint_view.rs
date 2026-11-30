//! DDL safety lint report view widget.

use super::theme::ModernTheme;
use parsql_migrations::{LintDialect, LintIssue, LintReport, LintSeverity, SqlFileMigration};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState},
    Frame,
};

#[derive(Debug, Clone)]
struct LintEntry {
    version: i64,
    migration_name: String,
    issue: LintIssue,
}

/// Interactive DDL lint report list showing rule IDs, severities, lines, and hints.
pub struct LintReportWidget {
    entries: Vec<LintEntry>,
    dialect: LintDialect,
    errors: usize,
    warnings: usize,
    infos: usize,
    state: ListState,
    selected: usize,
}

impl LintReportWidget {
    /// Creates an empty lint report widget.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            dialect: LintDialect::Generic,
            errors: 0,
            warnings: 0,
            infos: 0,
            state: ListState::default(),
            selected: 0,
        }
    }

    /// Populates findings from explicit lint results.
    pub fn set_from_results(
        &mut self,
        results: &[(SqlFileMigration, LintReport)],
        dialect: LintDialect,
    ) {
        self.dialect = dialect;
        self.entries.clear();
        self.errors = 0;
        self.warnings = 0;
        self.infos = 0;

        for (mig, report) in results {
            self.errors += report.error_count;
            self.warnings += report.warning_count;
            self.infos += report.info_count;
            for issue in &report.issues {
                self.entries.push(LintEntry {
                    version: mig.version,
                    migration_name: mig.name.clone(),
                    issue: issue.clone(),
                });
            }
        }
        self.reset_selection();
    }

    fn reset_selection(&mut self) {
        if self.entries.is_empty() {
            self.selected = 0;
            self.state.select(None);
        } else {
            self.selected = self.selected.min(self.entries.len() - 1);
            self.state.select(Some(self.selected));
        }
    }

    /// Moves selection down.
    pub fn next(&mut self) {
        if !self.entries.is_empty() {
            self.selected = (self.selected + 1) % self.entries.len();
            self.state.select(Some(self.selected));
        }
    }

    /// Moves selection up.
    pub fn prev(&mut self) {
        if !self.entries.is_empty() {
            self.selected = if self.selected == 0 {
                self.entries.len() - 1
            } else {
                self.selected - 1
            };
            self.state.select(Some(self.selected));
        }
    }

    /// Returns `(errors, warnings, infos)`.
    #[must_use]
    pub const fn counts(&self) -> (usize, usize, usize) {
        (self.errors, self.warnings, self.infos)
    }

    /// Renders the lint report list.
    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        let title = format!(
            " DDL Lint Report ({:?}) - {} Error(s), {} Warning(s), {} Info ",
            self.dialect, self.errors, self.warnings, self.infos
        );

        if self.entries.is_empty() {
            let item = ListItem::new(Line::from(Span::styled(
                "✓ No DDL lint issues found across loaded migrations.",
                Style::default()
                    .fg(ModernTheme::ACCENT_SUCCESS)
                    .add_modifier(Modifier::BOLD),
            )));
            let list = List::new(vec![item]).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
                    .title(title)
                    .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
            );
            f.render_widget(list, area);
            return;
        }

        let items: Vec<ListItem> = self
            .entries
            .iter()
            .map(|entry| {
                let (sev_color, sev_label) = match entry.issue.severity {
                    LintSeverity::Error => (ModernTheme::ACCENT_ERROR, "ERROR"),
                    LintSeverity::Warning => (ModernTheme::ACCENT_WARNING, "WARN "),
                    LintSeverity::Info => (ModernTheme::ACCENT_INFO, "INFO "),
                };

                let mut lines = vec![Line::from(vec![
                    Span::styled(
                        format!("[{}] ", sev_label),
                        Style::default().fg(sev_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{} ", entry.issue.rule_id),
                        Style::default()
                            .fg(ModernTheme::ACCENT_PRIMARY)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("v{}_{} (line {}): ", entry.version, entry.migration_name, entry.issue.line),
                        Style::default().fg(ModernTheme::TEXT_DIM),
                    ),
                    Span::styled(
                        &entry.issue.message,
                        Style::default().fg(ModernTheme::TEXT_PRIMARY),
                    ),
                ])];

                if !entry.issue.statement_preview.is_empty() {
                    lines.push(Line::from(Span::styled(
                        format!("       SQL: {}", entry.issue.statement_preview),
                        Style::default().fg(ModernTheme::TEXT_SECONDARY),
                    )));
                }

                if let Some(ref hint) = entry.issue.suggestion {
                    lines.push(Line::from(Span::styled(
                        format!("       Hint: {hint}"),
                        Style::default().fg(ModernTheme::ACCENT_INFO),
                    )));
                }

                ListItem::new(lines)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_FOCUSED))
                    .title(title)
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
