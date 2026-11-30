//! Interactive TUI v2 module for parsql CLI.

mod app;
mod command_input;
mod components;
mod event;
mod help;
mod keys;
mod lint_view;
mod migration_content_view;
mod migration_detail;
mod migration_list;
mod migration_viewer;
mod output_stream;
mod schema_view;
mod theme;
mod worker;

use anyhow::Result;
pub use app::App;
use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use event::{Event, EventHandler};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io;

/// Launches the interactive TUI v2 interface.
pub fn run_tui(
    database_url: Option<String>,
    config: crate::config::Config,
    verbose: bool,
) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(database_url, config, verbose);
    let event_handler = EventHandler::new(150);

    let res = run_app(&mut terminal, &mut app, event_handler);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(err) = res {
        eprintln!("TUI error: {err:?}");
    }

    Ok(())
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    mut event_handler: EventHandler,
) -> Result<()> {
    loop {
        if let Some(version) = app.pending_editor_version.take() {
            disable_raw_mode()?;
            execute!(
                terminal.backend_mut(),
                LeaveAlternateScreen,
                DisableMouseCapture
            )?;
            terminal.show_cursor()?;

            let edit_res = migration_viewer::edit_migration_file(app.migrations_dir(), version);

            enable_raw_mode()?;
            execute!(
                terminal.backend_mut(),
                EnterAlternateScreen,
                EnableMouseCapture
            )?;
            terminal.clear()?;

            match edit_res {
                Ok(path) => {
                    app.on_editor_finished(format!("Edited {}", path.display()), true);
                }
                Err(err) => app.on_editor_finished(err.to_string(), false),
            }
        }

        terminal.draw(|f| app.draw(f))?;

        match event_handler.next()? {
            Event::Tick => app.tick(),
            Event::Key(key_event) => {
                if app.handle_key_event(key_event)? || app.should_quit {
                    return Ok(());
                }
            }
        }
    }
}
