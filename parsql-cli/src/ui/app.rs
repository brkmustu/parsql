//! Main TUI v2 application state, key handling, and background worker orchestration.

use super::{
    command_input::CommandInput,
    components::{render_header, render_status_bar},
    help::HelpDialog,
    keys::is_force_quit_key,
    lint_view::LintReportWidget,
    migration_detail::{MigrationDetailWidget, SqlPreviewTab},
    migration_list::MigrationListWidget,
    output_stream::OutputStreamWidget,
    schema_view::SchemaBrowserWidget,
    worker::{MigrationWorker, WorkerRequest, WorkerResponse},
};
use crate::config::Config;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use parsql_migrations::{DatabaseKind, LintDialect};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    Frame,
};

/// Active main tab view in TUI v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Migrations,
    Schema,
    Lint,
    Output,
}

/// Interactive TUI application state.
pub struct App {
    pub should_quit: bool,
    pub pending_editor_version: Option<i64>,
    config: Config,
    database_url: Option<String>,
    is_connected: bool,
    current_view: ViewMode,
    show_help: bool,
    busy_label: Option<&'static str>,
    spinner_tick: usize,
    status_message: Option<String>,
    worker: MigrationWorker,
    migration_list: MigrationListWidget,
    migration_detail: MigrationDetailWidget,
    schema_browser: SchemaBrowserWidget,
    lint_report: LintReportWidget,
    command_input: CommandInput,
    output_stream: OutputStreamWidget,
    help_dialog: HelpDialog,
}

impl App {
    /// Creates the TUI application state and triggers the initial non-blocking status load.
    #[must_use]
    pub fn new(database_url: Option<String>, config: Config, _verbose: bool) -> Self {
        let resolved_url = database_url.or_else(|| config.database_url.clone());
        let worker = MigrationWorker::spawn();
        let mut output_stream = OutputStreamWidget::new(500);
        output_stream.add_info("Parsql TUI v2 initialized (non-blocking worker ready)".to_string());

        let mut app = Self {
            should_quit: false,
            pending_editor_version: None,
            config,
            database_url: resolved_url,
            is_connected: false,
            current_view: ViewMode::Migrations,
            show_help: false,
            busy_label: None,
            spinner_tick: 0,
            status_message: None,
            worker,
            migration_list: MigrationListWidget::new(),
            migration_detail: MigrationDetailWidget::new(),
            schema_browser: SchemaBrowserWidget::new(),
            lint_report: LintReportWidget::new(),
            command_input: CommandInput::new(),
            output_stream,
            help_dialog: HelpDialog::new(),
        };

        app.request_status_refresh();
        app
    }

    #[must_use]
    pub fn migrations_dir(&self) -> &str {
        &self.config.migrations.directory
    }

    fn resolved_dialect(&self) -> LintDialect {
        if self
            .database_url
            .as_deref()
            .is_some_and(|u| u.starts_with("scramdb://"))
        {
            return LintDialect::ScramDb;
        }
        self.database_url
            .as_deref()
            .and_then(|u| DatabaseKind::from_url(u).ok())
            .map_or(LintDialect::Generic, DatabaseKind::as_lint_dialect)
    }

    fn dispatch(&mut self, label: &'static str, req: WorkerRequest) {
        if self.worker.send(req) {
            self.busy_label = Some(label);
            self.status_message = Some(format!("{label}..."));
        } else {
            self.output_stream
                .add_error("Background worker channel closed unexpectedly".to_string());
        }
    }

    pub fn request_status_refresh(&mut self) {
        let req = WorkerRequest::LoadStatus {
            migrations_dir: self.config.migrations.directory.clone(),
            migration_config: self.config.to_parsql_migration_config(),
            database_url: self.database_url.clone(),
            dialect: self.resolved_dialect(),
        };
        self.dispatch("Loading migrations", req);
    }

    fn request_schema_refresh(&mut self) {
        let Some(ref url) = self.database_url else {
            self.output_stream
                .add_warning("No database configured. Use '/connect <url>' first.".to_string());
            self.status_message = Some("No database URL configured".to_string());
            return;
        };
        let req = WorkerRequest::IntrospectSchema {
            migrations_dir: self.config.migrations.directory.clone(),
            migration_config: self.config.to_parsql_migration_config(),
            database_url: url.clone(),
        };
        self.dispatch("Introspecting schema", req);
    }

    fn request_lint(&mut self, dialect: LintDialect) {
        let req = WorkerRequest::LintAll {
            migrations_dir: self.config.migrations.directory.clone(),
            migration_config: self.config.to_parsql_migration_config(),
            dialect,
        };
        self.dispatch("Running DDL linter", req);
    }

    fn request_run(&mut self, target: Option<i64>, dry_run: bool) {
        let Some(ref url) = self.database_url else {
            self.output_stream
                .add_error("Cannot run migrations without a database connection".to_string());
            return;
        };
        let req = WorkerRequest::RunMigrations {
            migrations_dir: self.config.migrations.directory.clone(),
            migration_config: self.config.to_parsql_migration_config(),
            database_url: url.clone(),
            target,
            dry_run,
        };
        self.dispatch(if dry_run { "Dry-running migrations" } else { "Applying migrations" }, req);
    }

    fn request_rollback(&mut self, target: i64, dry_run: bool) {
        let Some(ref url) = self.database_url else {
            self.output_stream
                .add_error("Cannot rollback without a database connection".to_string());
            return;
        };
        let req = WorkerRequest::Rollback {
            migrations_dir: self.config.migrations.directory.clone(),
            migration_config: self.config.to_parsql_migration_config(),
            database_url: url.clone(),
            target,
            dry_run,
        };
        self.dispatch(if dry_run { "Dry-running rollback" } else { "Rolling back" }, req);
    }

    /// Polls background worker notifications and updates spinner animation.
    pub fn tick(&mut self) {
        if self.busy_label.is_some() {
            self.spinner_tick = self.spinner_tick.wrapping_add(1);
        }

        while let Some(resp) = self.worker.try_recv() {
            self.busy_label = None;
            match resp {
                WorkerResponse::StatusLoaded {
                    statuses,
                    connected_url,
                    lint_results,
                    dialect,
                    connection_error,
                } => {
                    self.is_connected = connected_url.is_some();
                    self.migration_list.set_migrations(statuses);
                    let count = self.migration_list.items().len();
                    self.migration_detail
                        .sync_preview(self.migration_list.selected(), true);
                    self.lint_report.set_from_results(&lint_results, dialect);
                    if let Some(err) = connection_error {
                        self.output_stream.add_warning(format!(
                            "Database unavailable (showing offline disk migrations): {err}"
                        ));
                        self.status_message = Some(format!(
                            "Offline ({count} local migration(s); DB error: {err})"
                        ));
                    } else {
                        self.status_message = Some(format!("Loaded {count} migration(s)"));
                    }
                }

                WorkerResponse::RunFinished { outcome } => {
                    if outcome.dry_run {
                        self.output_stream.add_info(format!(
                            "Dry-run: {} migration(s) would apply",
                            outcome.planned.len()
                        ));
                        for p in &outcome.planned {
                            self.output_stream
                                .add_info(format!("  + {} - {}", p.version, p.name));
                        }
                    } else if let Some(report) = outcome.report {
                        self.output_stream.add_success(report.summary());
                        for f in &report.failed {
                            self.output_stream.add_error(format!(
                                "Version {}: {}",
                                f.version,
                                f.error.as_deref().unwrap_or("Unknown error")
                            ));
                        }
                        self.request_status_refresh();
                        self.schema_browser.clear();
                    }
                }

                WorkerResponse::RollbackFinished { outcome } => {
                    if outcome.dry_run {
                        self.output_stream.add_info(format!(
                            "Dry-run rollback: {} migration(s)",
                            outcome.planned.len()
                        ));
                    } else if let Some(report) = outcome.report {
                        self.output_stream.add_success(report.summary());
                        self.request_status_refresh();
                        self.schema_browser.clear();
                    }
                }

                WorkerResponse::LintFinished { results, dialect } => {
                    self.lint_report.set_from_results(&results, dialect);
                    let (e, w, i) = self.lint_report.counts();
                    self.output_stream.add_info(format!(
                        "DDL lint ({dialect:?}): {e} error(s), {w} warning(s), {i} info"
                    ));
                    self.status_message = Some(format!("Lint finished: {e}E / {w}W / {i}I"));
                }

                WorkerResponse::SchemaLoaded { schema } => {
                    let count = schema.tables.len();
                    self.schema_browser.set_schema(schema);
                    self.output_stream
                        .add_success(format!("Introspected {count} table(s)"));
                    self.status_message = Some(format!("Schema loaded ({count} tables)"));
                }

                WorkerResponse::ConnectionTested { url, info } => {
                    self.database_url = Some(url);
                    self.is_connected = true;
                    self.schema_browser.clear();
                    self.output_stream.add_success(info);
                    self.request_status_refresh();
                }

                WorkerResponse::MigrationCreated { created } => {
                    self.output_stream.add_success(format!(
                        "Created migration {} ({})",
                        created.version, created.name
                    ));
                    self.request_status_refresh();
                }

                WorkerResponse::Error { operation, message } => {
                    self.output_stream
                        .add_error(format!("Failed to {operation}: {message}"));
                    self.status_message = Some(format!("Error during {operation}"));
                }
            }
        }
    }

    pub fn on_editor_finished(&mut self, msg: String, ok: bool) {
        if ok {
            self.output_stream.add_success(msg);
            self.request_status_refresh();
        } else {
            self.output_stream.add_error(msg);
        }
    }

    /// Processes a single key event; returns `Ok(true)` if the UI should exit immediately.
    pub fn handle_key_event(&mut self, key: KeyEvent) -> Result<bool> {
        if is_force_quit_key(&key) {
            self.should_quit = true;
            return Ok(true);
        }

        if self.show_help {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?' | 'q') | KeyCode::F(1) => {
                    self.show_help = false;
                }
                KeyCode::Up | KeyCode::Char('k') => self.help_dialog.scroll_up(),
                KeyCode::Down | KeyCode::Char('j') => self.help_dialog.scroll_down(),
                _ => {}
            }
            return Ok(false);
        }

        if self.command_input.is_focused() {
            match key.code {
                KeyCode::Esc => self.command_input.unfocus(),
                KeyCode::Enter => {
                    if let Some(cmd) = self.command_input.submit() {
                        self.command_input.unfocus();
                        self.execute_slash_command(&cmd);
                    } else {
                        self.command_input.unfocus();
                    }
                }
                KeyCode::Tab => self.command_input.apply_selected_suggestion(),
                KeyCode::Backspace => self.command_input.pop_char(),
                KeyCode::Left => self.command_input.move_cursor_left(),
                KeyCode::Right => self.command_input.move_cursor_right(),
                KeyCode::Up => self.command_input.history_prev(),
                KeyCode::Down => self.command_input.history_next(),
                KeyCode::Char(c) => self.command_input.push_char(c),
                _ => {}
            }
            return Ok(false);
        }

        match key.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
                return Ok(true);
            }
            KeyCode::Char('?' | 'h') | KeyCode::F(1) => self.show_help = true,
            KeyCode::Char('/') => self.command_input.focus(),
            KeyCode::Char('1') => self.current_view = ViewMode::Migrations,
            KeyCode::Char('2') => {
                self.current_view = ViewMode::Schema;
                if !self.schema_browser.has_schema() && self.database_url.is_some() {
                    self.request_schema_refresh();
                }
            }
            KeyCode::Char('3') => self.current_view = ViewMode::Lint,
            KeyCode::Char('4') => self.current_view = ViewMode::Output,
            KeyCode::Char('u') if self.current_view == ViewMode::Migrations => {
                self.migration_detail
                    .set_tab(SqlPreviewTab::Up, self.migration_list.selected());
            }
            KeyCode::Char('d') if self.current_view == ViewMode::Migrations => {
                self.migration_detail
                    .set_tab(SqlPreviewTab::Down, self.migration_list.selected());
            }
            KeyCode::Char('r') => match self.current_view {
                ViewMode::Schema => self.request_schema_refresh(),
                ViewMode::Lint => self.request_lint(self.resolved_dialect()),
                _ => self.request_status_refresh(),
            },
            KeyCode::Char('m') => self.request_run(None, false),
            KeyCode::Char('e') if self.current_view == ViewMode::Migrations => {
                if let Some(sel) = self.migration_list.selected() {
                    self.pending_editor_version = Some(sel.version);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => match self.current_view {
                ViewMode::Migrations => {
                    self.migration_list.next();
                    self.migration_detail
                        .sync_preview(self.migration_list.selected(), false);
                }
                ViewMode::Schema => self.schema_browser.next_table(),
                ViewMode::Lint => self.lint_report.next(),
                ViewMode::Output => self.output_stream.scroll_down(),
            },
            KeyCode::Up | KeyCode::Char('k') => match self.current_view {
                ViewMode::Migrations => {
                    self.migration_list.previous();
                    self.migration_detail
                        .sync_preview(self.migration_list.selected(), false);
                }
                ViewMode::Schema => self.schema_browser.prev_table(),
                ViewMode::Lint => self.lint_report.prev(),
                ViewMode::Output => self.output_stream.scroll_up(),
            },
            KeyCode::PageDown => match self.current_view {
                ViewMode::Migrations => self.migration_detail.scroll_down(),
                ViewMode::Schema => self.schema_browser.scroll_detail_down(),
                _ => {}
            },
            KeyCode::PageUp => match self.current_view {
                ViewMode::Migrations => self.migration_detail.scroll_up(),
                ViewMode::Schema => self.schema_browser.scroll_detail_up(),
                _ => {}
            },
            _ => {}
        }

        Ok(false)
    }

    fn execute_slash_command(&mut self, raw: &str) {
        self.output_stream.add_command(raw.to_string());
        let parts: Vec<&str> = raw.split_whitespace().collect();
        let cmd = parts.first().copied().unwrap_or_default();

        match cmd {
            "/status" | "/refresh" => self.request_status_refresh(),

            "/run" => {
                let dry_run = parts.contains(&"--dry") || parts.contains(&"--dry-run");
                let target = parts
                    .iter()
                    .skip(1)
                    .find(|arg| !arg.starts_with('-'))
                    .and_then(|s| s.parse::<i64>().ok());
                self.request_run(target, dry_run);
            }

            "/rollback" => {
                let dry_run = parts.contains(&"--dry") || parts.contains(&"--dry-run");
                let target = parts
                    .iter()
                    .skip(1)
                    .find(|arg| !arg.starts_with('-'))
                    .and_then(|s| s.parse::<i64>().ok());
                match target {
                    Some(ver) => self.request_rollback(ver, dry_run),
                    None => self
                        .output_stream
                        .add_error("Usage: /rollback <version> [--dry]".to_string()),
                }
            }

            "/create" => {
                let Some(name) = parts.get(1) else {
                    self.output_stream
                        .add_error("Usage: /create <name> [sql|rust]".to_string());
                    return;
                };
                let kind = parts.get(2).copied().unwrap_or("sql").to_string();
                let req = WorkerRequest::CreateMigration {
                    migrations_dir: self.config.migrations.directory.clone(),
                    migration_config: self.config.to_parsql_migration_config(),
                    name: (*name).to_string(),
                    migration_type: kind,
                };
                self.dispatch("Creating migration", req);
            }

            "/lint" => {
                let dialect = match parts.get(1).copied() {
                    Some("postgres" | "postgresql" | "pg") => LintDialect::Postgres,
                    Some("scramdb") => LintDialect::ScramDb,
                    Some("sqlite") => LintDialect::Sqlite,
                    Some("generic") => LintDialect::Generic,
                    Some(other) => {
                        self.output_stream.add_error(format!(
                            "Unknown dialect '{other}'. Expected postgres, scramdb, sqlite, or generic"
                        ));
                        return;
                    }
                    None => self.resolved_dialect(),
                };
                self.current_view = ViewMode::Lint;
                self.request_lint(dialect);
            }

            "/schema" => {
                self.current_view = ViewMode::Schema;
                self.request_schema_refresh();
            }

            "/profile" => {
                let Some(profile_name) = parts.get(1) else {
                    let available = self.config.profile_names();
                    self.output_stream.add_info(if available.is_empty() {
                        "No profiles defined in parsql.toml".to_string()
                    } else {
                        format!("Available profiles: {}", available.join(", "))
                    });
                    return;
                };
                match self.config.apply_profile(profile_name) {
                    Ok(()) => {
                        self.database_url = self.config.database_url.clone();
                        self.is_connected = false;
                        self.schema_browser.clear();
                        self.output_stream
                            .add_success(format!("Switched to profile '{profile_name}'"));
                        self.request_status_refresh();
                    }
                    Err(err) => self.output_stream.add_error(err.to_string()),
                }
            }

            "/connect" => {
                let Some(url) = parts.get(1) else {
                    self.output_stream
                        .add_error("Usage: /connect <database_url>".to_string());
                    return;
                };
                let req = WorkerRequest::TestConnection {
                    database_url: (*url).to_string(),
                };
                self.dispatch("Connecting", req);
            }

            "/clear" => self.output_stream.clear(),
            "/help" => self.show_help = true,
            "/quit" | "/q" | "/exit" => self.should_quit = true,

            _ => {
                self.output_stream
                    .add_error(format!("Unknown command '{cmd}'. Type /help for options."));
            }
        }
    }

    /// Renders the entire TUI layout.
    pub fn draw(&mut self, f: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(10),
                Constraint::Length(3),
                Constraint::Length(1),
            ])
            .split(f.area());

        render_header(
            f,
            chunks[0],
            self.current_view,
            self.database_url.as_deref(),
            self.is_connected,
            self.config.active_profile.as_deref(),
            self.busy_label,
            self.spinner_tick,
        );

        match self.current_view {
            ViewMode::Migrations => self.render_migrations_view(f, chunks[1]),
            ViewMode::Schema => self.schema_browser.render(f, chunks[1]),
            ViewMode::Lint => self.lint_report.render(f, chunks[1]),
            ViewMode::Output => self.output_stream.render(f, chunks[1], " Output Log "),
        }

        self.command_input.render(f, chunks[2]);
        render_status_bar(
            f,
            chunks[3],
            self.status_message.as_deref(),
            self.migration_list.counts(),
            self.lint_report.counts(),
        );

        if self.show_help {
            self.help_dialog.render(f, f.area());
        }
    }

    fn render_migrations_view(&mut self, f: &mut Frame, area: Rect) {
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
            .split(area);

        self.migration_list
            .render(f, panes[0], !self.command_input.is_focused());
        self.migration_detail
            .render(f, panes[1], self.migration_list.selected());
    }
}
