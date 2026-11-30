//! Syntax-highlighted SQL preview widget for migration files.

use super::theme::ModernTheme;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState},
    Frame,
};

/// Scrollable syntax-highlighted SQL content widget used inside the detail split pane.
pub struct MigrationContentView {
    lines: Vec<String>,
    scroll_offset: u16,
    scroll_state: ScrollbarState,
    title: String,
}

impl MigrationContentView {
    /// Creates an empty SQL preview widget.
    #[must_use]
    pub fn new() -> Self {
        Self {
            lines: Vec::new(),
            scroll_offset: 0,
            scroll_state: ScrollbarState::new(0),
            title: " SQL Preview ".to_string(),
        }
    }

    /// Updates displayed SQL text and resets scroll position.
    pub fn set_content(&mut self, title: String, content: &str) {
        self.title = title;
        self.lines = content.lines().map(ToString::to_string).collect();
        self.scroll_offset = 0;
        self.scroll_state = ScrollbarState::new(self.lines.len());
    }

    pub fn scroll_page_up(&mut self, amount: u16) {
        self.scroll_offset = self.scroll_offset.saturating_sub(amount);
        self.scroll_state = self.scroll_state.position(usize::from(self.scroll_offset));
    }

    pub fn scroll_page_down(&mut self, amount: u16) {
        let max_scroll = u16::try_from(self.lines.len().saturating_sub(1)).unwrap_or(u16::MAX);
        self.scroll_offset = self.scroll_offset.saturating_add(amount).min(max_scroll);
        self.scroll_state = self.scroll_state.position(usize::from(self.scroll_offset));
    }

    /// Renders the SQL preview pane inside `area`.
    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        let viewport_height = usize::from(area.height.saturating_sub(2));
        let start = usize::from(self.scroll_offset).min(self.lines.len());
        let end = (start + viewport_height).min(self.lines.len());

        let styled_lines: Vec<Line<'_>> = if self.lines.is_empty() {
            vec![Line::from(Span::styled(
                "  (empty)",
                Style::default().fg(ModernTheme::TEXT_DIM),
            ))]
        } else {
            self.lines[start..end]
                .iter()
                .enumerate()
                .map(|(i, line)| highlight_sql_line(line, start + i + 1))
                .collect()
        };

        let block = Block::default()
            .title(format!(" {} ", self.title))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
            .title_style(
                Style::default()
                    .fg(ModernTheme::TEXT_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            )
            .style(Style::default().bg(ModernTheme::BG_SECONDARY));

        let paragraph = Paragraph::new(styled_lines).block(block);
        f.render_widget(paragraph, area);

        if self.lines.len() > viewport_height && area.height > 2 && area.width > 1 {
            let scrollbar_area = Rect {
                x: area.x + area.width - 1,
                y: area.y + 1,
                width: 1,
                height: area.height - 2,
            };
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼"));
            f.render_stateful_widget(scrollbar, scrollbar_area, &mut self.scroll_state);
        }
    }
}

fn highlight_sql_line(line: &str, line_number: usize) -> Line<'_> {
    let mut spans = vec![Span::styled(
        format!("{line_number:4} │ "),
        Style::default().fg(ModernTheme::TEXT_DIM),
    )];

    let trimmed = line.trim_start();
    if trimmed.starts_with("--") {
        spans.push(Span::styled(
            line,
            Style::default().fg(ModernTheme::ACCENT_SUCCESS),
        ));
        return Line::from(spans);
    }

    if trimmed.is_empty() {
        spans.push(Span::raw(line));
        return Line::from(spans);
    }

    let mut current_pos = 0;
    for word in line.split_whitespace() {
        if let Some(rel) = line[current_pos..].find(word) {
            if rel > 0 {
                spans.push(Span::raw(&line[current_pos..current_pos + rel]));
            }
            current_pos += rel;
        }

        let clean_upper = word
            .trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';'))
            .to_ascii_uppercase();

        let style = if is_sql_keyword(&clean_upper) {
            Style::default()
                .fg(ModernTheme::ACCENT_PRIMARY)
                .add_modifier(Modifier::BOLD)
        } else if is_sql_type(&clean_upper) {
            Style::default().fg(ModernTheme::ACCENT_WARNING)
        } else if word.starts_with('\'') || word.starts_with('"') {
            Style::default().fg(ModernTheme::ACCENT_SUCCESS)
        } else {
            Style::default().fg(ModernTheme::TEXT_PRIMARY)
        };

        spans.push(Span::styled(word, style));
        current_pos += word.len();
    }

    if current_pos < line.len() {
        spans.push(Span::raw(&line[current_pos..]));
    }

    Line::from(spans)
}

fn is_sql_keyword(word: &str) -> bool {
    matches!(
        word,
        "CREATE"
            | "TABLE"
            | "DROP"
            | "ALTER"
            | "ADD"
            | "COLUMN"
            | "RENAME"
            | "TRUNCATE"
            | "INSERT"
            | "INTO"
            | "VALUES"
            | "UPDATE"
            | "SET"
            | "DELETE"
            | "SELECT"
            | "FROM"
            | "WHERE"
            | "JOIN"
            | "ON"
            | "AS"
            | "IN"
            | "EXISTS"
            | "NOT"
            | "NULL"
            | "AND"
            | "OR"
            | "PRIMARY"
            | "KEY"
            | "FOREIGN"
            | "REFERENCES"
            | "CONSTRAINT"
            | "UNIQUE"
            | "INDEX"
            | "CONCURRENTLY"
            | "DEFAULT"
            | "IF"
            | "CASCADE"
            | "BEGIN"
            | "COMMIT"
            | "ROLLBACK"
    )
}

fn is_sql_type(word: &str) -> bool {
    matches!(
        word,
        "INTEGER"
            | "INT"
            | "BIGINT"
            | "SMALLINT"
            | "NUMERIC"
            | "DECIMAL"
            | "REAL"
            | "VARCHAR"
            | "CHAR"
            | "TEXT"
            | "BLOB"
            | "DATE"
            | "TIME"
            | "TIMESTAMP"
            | "TIMESTAMPTZ"
            | "DATETIME"
            | "BOOLEAN"
            | "BOOL"
            | "SERIAL"
            | "BIGSERIAL"
            | "UUID"
            | "JSON"
            | "JSONB"
    )
}
