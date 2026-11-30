//! Key binding helpers.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Returns `true` when the key triggers application quit (`Ctrl+C` or `Ctrl+Q`).
#[must_use]
pub fn is_force_quit_key(key: &KeyEvent) -> bool {
    matches!(
        key,
        KeyEvent {
            code: KeyCode::Char('c' | 'q'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    )
}
