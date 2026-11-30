//! Interactive slash-command input box with autocomplete and history.

use super::theme::ModernTheme;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
    Frame,
};

#[derive(Debug, Clone)]
pub struct CommandSuggestion {
    pub command: String,
    pub description: String,
}

/// Bottom slash-command input bar supporting history and Tab completion.
pub struct CommandInput {
    input: String,
    cursor_position: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    suggestions: Vec<CommandSuggestion>,
    selected_suggestion: Option<usize>,
    is_focused: bool,
}

impl CommandInput {
    /// Creates a focused-off command input bar preloaded with all supported commands.
    #[must_use]
    pub fn new() -> Self {
        let suggestions = vec![
            CommandSuggestion {
                command: "/status".to_string(),
                description: "Refresh migration status from database".to_string(),
            },
            CommandSuggestion {
                command: "/run".to_string(),
                description: "Apply pending migrations (/run [target|--dry])".to_string(),
            },
            CommandSuggestion {
                command: "/rollback".to_string(),
                description: "Rollback to version (/rollback <version> [--dry])".to_string(),
            },
            CommandSuggestion {
                command: "/create".to_string(),
                description: "Create migration (/create <name> [sql|rust])".to_string(),
            },
            CommandSuggestion {
                command: "/lint".to_string(),
                description: "Run DDL safety linter (/lint [postgres|sqlite|generic])".to_string(),
            },
            CommandSuggestion {
                command: "/schema".to_string(),
                description: "Introspect live database schema".to_string(),
            },
            CommandSuggestion {
                command: "/profile".to_string(),
                description: "Switch parsql.toml profile (/profile <name>)".to_string(),
            },
            CommandSuggestion {
                command: "/connect".to_string(),
                description: "Connect to database (/connect <url>)".to_string(),
            },
            CommandSuggestion {
                command: "/refresh".to_string(),
                description: "Reload current view".to_string(),
            },
            CommandSuggestion {
                command: "/clear".to_string(),
                description: "Clear output logs".to_string(),
            },
            CommandSuggestion {
                command: "/help".to_string(),
                description: "Show keyboard shortcuts and commands".to_string(),
            },
            CommandSuggestion {
                command: "/quit".to_string(),
                description: "Exit application".to_string(),
            },
        ];

        Self {
            input: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            suggestions,
            selected_suggestion: None,
            is_focused: false,
        }
    }

    pub fn focus(&mut self) {
        self.is_focused = true;
        self.update_suggestions();
    }

    pub fn unfocus(&mut self) {
        self.is_focused = false;
        self.selected_suggestion = None;
    }

    #[must_use]
    pub const fn is_focused(&self) -> bool {
        self.is_focused
    }

    pub fn push_char(&mut self, c: char) {
        let byte_idx = self
            .input
            .char_indices()
            .nth(self.cursor_position)
            .map_or(self.input.len(), |(idx, _)| idx);
        self.input.insert(byte_idx, c);
        self.cursor_position += 1;
        self.history_index = None;
        self.update_suggestions();
    }

    pub fn pop_char(&mut self) {
        if self.cursor_position > 0 {
            self.cursor_position -= 1;
            if let Some((byte_idx, _)) = self.input.char_indices().nth(self.cursor_position) {
                self.input.remove(byte_idx);
            }
            self.history_index = None;
            self.update_suggestions();
        }
    }

    pub fn move_cursor_left(&mut self) {
        self.cursor_position = self.cursor_position.saturating_sub(1);
    }

    pub fn move_cursor_right(&mut self) {
        let len = self.input.chars().count();
        if self.cursor_position < len {
            self.cursor_position += 1;
        }
    }

    pub fn submit(&mut self) -> Option<String> {
        let trimmed = self.input.trim().to_string();
        if trimmed.is_empty() {
            self.clear();
            return None;
        }

        if self.history.last() != Some(&trimmed) {
            self.history.push(trimmed.clone());
        }
        self.clear();
        Some(trimmed)
    }

    pub fn clear(&mut self) {
        self.input.clear();
        self.cursor_position = 0;
        self.history_index = None;
        self.selected_suggestion = None;
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.history_index {
            None => self.history.len() - 1,
            Some(idx) => idx.saturating_sub(1),
        };
        self.history_index = Some(next);
        self.input = self.history[next].clone();
        self.cursor_position = self.input.chars().count();
        self.update_suggestions();
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_index else {
            return;
        };
        if idx + 1 < self.history.len() {
            let next = idx + 1;
            self.history_index = Some(next);
            self.input = self.history[next].clone();
            self.cursor_position = self.input.chars().count();
        } else {
            self.history_index = None;
            self.input.clear();
            self.cursor_position = 0;
        }
        self.update_suggestions();
    }

    pub fn apply_selected_suggestion(&mut self) {
        let filtered = self.filtered_suggestions();
        if let Some(first) = self
            .selected_suggestion
            .and_then(|idx| filtered.get(idx).copied())
            .or_else(|| filtered.first().copied())
        {
            self.input = format!("{} ", first.command);
            self.cursor_position = self.input.chars().count();
            self.selected_suggestion = None;
        }
    }

    fn update_suggestions(&mut self) {
        let count = self.filtered_suggestions().len();
        self.selected_suggestion = if self.input.starts_with('/') && count > 0 {
            Some(0)
        } else {
            None
        };
    }

    fn filtered_suggestions(&self) -> Vec<&CommandSuggestion> {
        if !self.input.starts_with('/') {
            return Vec::new();
        }
        let needle = self.input.trim();
        self.suggestions
            .iter()
            .filter(|s| s.command.starts_with(needle))
            .collect()
    }

    pub fn render(&self, f: &mut Frame, area: Rect) {
        let border_color = if self.is_focused {
            ModernTheme::BORDER_FOCUSED
        } else {
            ModernTheme::BORDER_PRIMARY
        };

        let display_line = if self.input.is_empty() && !self.is_focused {
            Line::from(Span::styled(
                "Press '/' for commands (/run, /rollback, /lint, /schema, /profile, /connect, /help)",
                Style::default().fg(ModernTheme::TEXT_DIM),
            ))
        } else {
            Line::from(vec![
                Span::styled(
                    "> ",
                    Style::default()
                        .fg(ModernTheme::ACCENT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(&self.input, Style::default().fg(ModernTheme::TEXT_PRIMARY)),
            ])
        };

        let paragraph = Paragraph::new(display_line).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color))
                .title(if self.is_focused {
                    " Command Input (Tab: autocomplete, Esc: cancel) "
                } else {
                    " Command Input "
                })
                .style(Style::default().bg(ModernTheme::COMMAND_BG)),
        );

        f.render_widget(paragraph, area);

        if self.is_focused {
            let cursor_offset = u16::try_from(self.cursor_position).unwrap_or(0);
            let x = area.x.saturating_add(3).saturating_add(cursor_offset);
            let max_x = area.x.saturating_add(area.width.saturating_sub(2));
            f.set_cursor_position((x.min(max_x), area.y.saturating_add(1)));

            let filtered = self.filtered_suggestions();
            if !filtered.is_empty() && !self.input.contains(' ') {
                let popup_h = u16::try_from(filtered.len().min(7)).unwrap_or(5).saturating_add(2);
                if area.y > popup_h {
                    let popup_area = Rect {
                        x: area.x,
                        y: area.y.saturating_sub(popup_h),
                        width: area.width.min(72),
                        height: popup_h,
                    };
                    let items: Vec<ListItem> = filtered
                        .iter()
                        .take(7)
                        .enumerate()
                        .map(|(idx, sug)| {
                            let is_sel = self.selected_suggestion == Some(idx);
                            let style = if is_sel {
                                Style::default()
                                    .bg(ModernTheme::BG_TERTIARY)
                                    .fg(ModernTheme::ACCENT_PRIMARY)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(ModernTheme::TEXT_PRIMARY)
                            };
                            ListItem::new(Line::from(vec![
                                Span::styled(format!("{:<14} ", sug.command), style),
                                Span::styled(
                                    &sug.description,
                                    Style::default().fg(ModernTheme::TEXT_SECONDARY),
                                ),
                            ]))
                        })
                        .collect();

                    f.render_widget(Clear, popup_area);
                    let list = List::new(items).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(ModernTheme::BORDER_FOCUSED))
                            .title(" Commands ")
                            .style(Style::default().bg(ModernTheme::BG_PRIMARY)),
                    );
                    f.render_widget(list, popup_area);
                }
            }
        }
    }
}
