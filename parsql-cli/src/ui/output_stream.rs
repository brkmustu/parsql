//! Output stream widget for displaying command logs and notifications.

use super::theme::ModernTheme;
use chrono::Local;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState},
    Frame,
};
use std::collections::VecDeque;

/// Entry stored in [`OutputStreamWidget`].
#[derive(Debug, Clone)]
pub struct OutputLine {
    pub timestamp: String,
    pub content: String,
    pub line_type: OutputLineType,
}

/// Severity/category of an output line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputLineType {
    Command,
    Info,
    Success,
    Warning,
    Error,
}

/// Scrollable output log panel.
pub struct OutputStreamWidget {
    lines: VecDeque<OutputLine>,
    max_lines: usize,
    state: ListState,
    auto_scroll: bool,
}

impl OutputStreamWidget {
    /// Creates an [`OutputStreamWidget`] retaining up to `max_lines` entries.
    #[must_use]
    pub fn new(max_lines: usize) -> Self {
        Self {
            lines: VecDeque::with_capacity(max_lines),
            max_lines,
            state: ListState::default(),
            auto_scroll: true,
        }
    }

    pub fn add_command(&mut self, command: String) {
        self.add_line(OutputLine {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            content: format!("> {command}"),
            line_type: OutputLineType::Command,
        });
    }

    pub fn add_info(&mut self, content: String) {
        self.add_line(OutputLine {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            content,
            line_type: OutputLineType::Info,
        });
    }

    pub fn add_success(&mut self, content: String) {
        self.add_line(OutputLine {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            content: format!("✓ {content}"),
            line_type: OutputLineType::Success,
        });
    }

    pub fn add_error(&mut self, content: String) {
        self.add_line(OutputLine {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            content: format!("✗ {content}"),
            line_type: OutputLineType::Error,
        });
    }

    pub fn add_warning(&mut self, content: String) {
        self.add_line(OutputLine {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            content: format!("⚠ {content}"),
            line_type: OutputLineType::Warning,
        });
    }

    fn add_line(&mut self, line: OutputLine) {
        self.lines.push_back(line);
        while self.lines.len() > self.max_lines {
            self.lines.pop_front();
        }
        if self.auto_scroll && !self.lines.is_empty() {
            self.state.select(Some(self.lines.len() - 1));
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.state.select(None);
    }

    pub fn scroll_up(&mut self) {
        if self.lines.is_empty() {
            return;
        }
        self.auto_scroll = false;
        let next = self.state.selected().map_or(0, |i| i.saturating_sub(1));
        self.state.select(Some(next));
    }

    pub fn scroll_down(&mut self) {
        if self.lines.is_empty() {
            return;
        }
        let max_idx = self.lines.len() - 1;
        let next = self
            .state
            .selected()
            .map_or(max_idx, |i| (i + 1).min(max_idx));
        self.state.select(Some(next));
        if next == max_idx {
            self.auto_scroll = true;
        }
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, title: &str) {
        let items: Vec<ListItem> = self
            .lines
            .iter()
            .map(|line| {
                let style = match line.line_type {
                    OutputLineType::Command => Style::default()
                        .fg(ModernTheme::ACCENT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                    OutputLineType::Info => Style::default().fg(ModernTheme::TEXT_PRIMARY),
                    OutputLineType::Success => Style::default().fg(ModernTheme::ACCENT_SUCCESS),
                    OutputLineType::Warning => Style::default().fg(ModernTheme::ACCENT_WARNING),
                    OutputLineType::Error => Style::default().fg(ModernTheme::ACCENT_ERROR),
                };

                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("[{}] ", line.timestamp),
                        Style::default().fg(ModernTheme::TEXT_DIM),
                    ),
                    Span::styled(&line.content, style),
                ]))
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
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
            .highlight_symbol("> ");

        f.render_stateful_widget(list, area, &mut self.state);
    }
}
