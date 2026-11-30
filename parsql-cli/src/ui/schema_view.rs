//! Split-pane database schema browser widget.

use super::theme::ModernTheme;
use parsql_migrations::DatabaseSchema;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

/// Interactive split-pane browser for tables, columns, indexes, and foreign keys.
pub struct SchemaBrowserWidget {
    schema: Option<DatabaseSchema>,
    selected_table: usize,
    table_state: ListState,
    detail_scroll: u16,
}

impl SchemaBrowserWidget {
    /// Creates an empty schema browser.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schema: None,
            selected_table: 0,
            table_state: ListState::default(),
            detail_scroll: 0,
        }
    }

    /// Updates the displayed schema.
    pub fn set_schema(&mut self, schema: DatabaseSchema) {
        let count = schema.tables.len();
        self.schema = Some(schema);
        if count == 0 {
            self.selected_table = 0;
            self.table_state.select(None);
        } else {
            self.selected_table = self.selected_table.min(count - 1);
            self.table_state.select(Some(self.selected_table));
        }
        self.detail_scroll = 0;
    }

    /// Clears cached schema when database connection or profile changes.
    pub fn clear(&mut self) {
        self.schema = None;
        self.selected_table = 0;
        self.table_state.select(None);
        self.detail_scroll = 0;
    }

    /// Returns true if a schema has been loaded.
    #[must_use]
    pub fn has_schema(&self) -> bool {
        self.schema.is_some()
    }

    /// Selects the next table.
    pub fn next_table(&mut self) {
        let count = self.schema.as_ref().map_or(0, |s| s.tables.len());
        if count > 0 {
            self.selected_table = (self.selected_table + 1) % count;
            self.table_state.select(Some(self.selected_table));
            self.detail_scroll = 0;
        }
    }

    /// Selects the previous table.
    pub fn prev_table(&mut self) {
        let count = self.schema.as_ref().map_or(0, |s| s.tables.len());
        if count > 0 {
            self.selected_table = if self.selected_table == 0 {
                count - 1
            } else {
                self.selected_table - 1
            };
            self.table_state.select(Some(self.selected_table));
            self.detail_scroll = 0;
        }
    }

    /// Scrolls table details down.
    pub fn scroll_detail_down(&mut self) {
        self.detail_scroll = self.detail_scroll.saturating_add(3);
    }

    /// Scrolls table details up.
    pub fn scroll_detail_up(&mut self) {
        self.detail_scroll = self.detail_scroll.saturating_sub(3);
    }

    /// Renders the schema browser.
    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        let Some(ref schema) = self.schema else {
            let empty = Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    "  No schema loaded yet.",
                    Style::default()
                        .fg(ModernTheme::TEXT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    "  Press 'r' to introspect the connected database, or use '/connect <url>' then '/schema'.",
                    Style::default().fg(ModernTheme::TEXT_SECONDARY),
                )),
            ])
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
                    .title(" Schema Browser ")
                    .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
            );
            f.render_widget(empty, area);
            return;
        };

        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
            .split(area);

        let table_items: Vec<ListItem> = schema
            .tables
            .iter()
            .map(|t| {
                let display = if !t.schema.is_empty() && t.schema != "main" {
                    format!("{}.{}", t.schema, t.name)
                } else {
                    t.name.clone()
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{} ", display),
                        Style::default().fg(ModernTheme::TEXT_PRIMARY),
                    ),
                    Span::styled(
                        format!("({} cols)", t.columns.len()),
                        Style::default().fg(ModernTheme::TEXT_DIM),
                    ),
                ]))
            })
            .collect();

        let table_title = format!(" Tables ({}, {}) ", schema.dialect, schema.tables.len());
        let list = List::new(table_items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_FOCUSED))
                    .title(table_title)
                    .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
            )
            .highlight_style(
                Style::default()
                    .bg(ModernTheme::BG_TERTIARY)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▶ ");

        f.render_stateful_widget(list, chunks[0], &mut self.table_state);

        let mut detail_lines = Vec::new();
        if let Some(table) = schema.tables.get(self.selected_table) {
            detail_lines.push(Line::from(vec![
                Span::styled(
                    format!("Table: {} ", table.name),
                    Style::default()
                        .fg(ModernTheme::ACCENT_PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("[schema: {}]", table.schema),
                    Style::default().fg(ModernTheme::TEXT_DIM),
                ),
            ]));
            detail_lines.push(Line::from(""));
            detail_lines.push(Line::from(Span::styled(
                "Columns",
                Style::default()
                    .fg(ModernTheme::ACCENT_INFO)
                    .add_modifier(Modifier::BOLD),
            )));

            for col in &table.columns {
                let mut spans = vec![
                    Span::styled(
                        if col.is_primary_key { "  PK " } else { "     " },
                        Style::default()
                            .fg(ModernTheme::ACCENT_WARNING)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:<22} ", col.name),
                        Style::default().fg(ModernTheme::TEXT_PRIMARY),
                    ),
                    Span::styled(
                        format!("{:<16} ", col.data_type),
                        Style::default().fg(ModernTheme::ACCENT_SUCCESS),
                    ),
                    Span::styled(
                        if col.nullable { "NULL" } else { "NOT NULL" },
                        Style::default().fg(if col.nullable {
                            ModernTheme::TEXT_DIM
                        } else {
                            ModernTheme::ACCENT_WARNING
                        }),
                    ),
                ];
                if let Some(ref def) = col.default_value {
                    spans.push(Span::styled(
                        format!("  DEFAULT {def}"),
                        Style::default().fg(ModernTheme::TEXT_SECONDARY),
                    ));
                }
                detail_lines.push(Line::from(spans));
            }

            if !table.indexes.is_empty() {
                detail_lines.push(Line::from(""));
                detail_lines.push(Line::from(Span::styled(
                    "Indexes",
                    Style::default()
                        .fg(ModernTheme::ACCENT_INFO)
                        .add_modifier(Modifier::BOLD),
                )));
                for idx in &table.indexes {
                    detail_lines.push(Line::from(vec![
                        Span::styled(
                            if idx.is_unique { "  UNIQUE " } else { "         " },
                            Style::default().fg(ModernTheme::ACCENT_WARNING),
                        ),
                        Span::styled(
                            format!("{} ", idx.name),
                            Style::default().fg(ModernTheme::TEXT_PRIMARY),
                        ),
                        Span::styled(
                            format!("({})", idx.columns.join(", ")),
                            Style::default().fg(ModernTheme::TEXT_SECONDARY),
                        ),
                    ]));
                }
            }

            if !table.foreign_keys.is_empty() {
                detail_lines.push(Line::from(""));
                detail_lines.push(Line::from(Span::styled(
                    "Foreign Keys",
                    Style::default()
                        .fg(ModernTheme::ACCENT_INFO)
                        .add_modifier(Modifier::BOLD),
                )));
                for fk in &table.foreign_keys {
                    detail_lines.push(Line::from(vec![
                        Span::styled("  → ", Style::default().fg(ModernTheme::ACCENT_PRIMARY)),
                        Span::styled(
                            format!("{} -> {}.{}", fk.column, fk.referenced_table, fk.referenced_column),
                            Style::default().fg(ModernTheme::TEXT_PRIMARY),
                        ),
                    ]));
                }
            }
        } else {
            detail_lines.push(Line::from(Span::styled(
                "No tables found in database.",
                Style::default().fg(ModernTheme::TEXT_SECONDARY),
            )));
        }

        let detail = Paragraph::new(detail_lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(ModernTheme::BORDER_PRIMARY))
                    .title(" Table Details (PgUp/PgDn to scroll) ")
                    .style(Style::default().bg(ModernTheme::BG_SECONDARY)),
            )
            .wrap(Wrap { trim: false })
            .scroll((self.detail_scroll, 0));

        f.render_widget(detail, chunks[1]);
    }
}
