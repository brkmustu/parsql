//! Terminal event loop handler.

use anyhow::Result;
use crossterm::event::{self, Event as CrosstermEvent, KeyEvent, KeyEventKind};
use std::time::{Duration, Instant};

/// Application input and tick events.
#[derive(Clone, Debug)]
pub enum Event {
    /// Periodic tick for polling worker results and animations.
    Tick,
    /// Keyboard press event.
    Key(KeyEvent),
}

/// Polls crossterm terminal events without spawning dead threads.
pub struct EventHandler {
    tick_rate: Duration,
    last_tick: Instant,
}

impl EventHandler {
    /// Creates an [`EventHandler`] with the specified tick interval in milliseconds.
    #[must_use]
    pub fn new(tick_rate_ms: u64) -> Self {
        Self {
            tick_rate: Duration::from_millis(tick_rate_ms),
            last_tick: Instant::now(),
        }
    }

    /// Blocks until the next key press or tick interval expires.
    pub fn next(&mut self) -> Result<Event> {
        let timeout = self
            .tick_rate
            .checked_sub(self.last_tick.elapsed())
            .unwrap_or(Duration::ZERO);

        if event::poll(timeout)? {
            match event::read()? {
                CrosstermEvent::Key(key) if key.kind == KeyEventKind::Press => {
                    return Ok(Event::Key(key));
                }
                _ => {}
            }
        }

        if self.last_tick.elapsed() >= self.tick_rate {
            self.last_tick = Instant::now();
            return Ok(Event::Tick);
        }

        Ok(Event::Tick)
    }
}
