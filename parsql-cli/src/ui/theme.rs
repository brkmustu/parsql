//! Modern terminal theme colors.

use ratatui::style::Color;

/// Color palette for the Parsql interactive TUI.
pub struct ModernTheme;

impl ModernTheme {
    // Background colors
    pub const BG_PRIMARY: Color = Color::Rgb(24, 24, 27);
    pub const BG_SECONDARY: Color = Color::Rgb(39, 39, 42);
    pub const BG_TERTIARY: Color = Color::Rgb(63, 63, 70);

    // Text colors
    pub const TEXT_PRIMARY: Color = Color::Rgb(244, 244, 245);
    pub const TEXT_SECONDARY: Color = Color::Rgb(161, 161, 170);
    pub const TEXT_DIM: Color = Color::Rgb(113, 113, 122);

    // Accent colors
    pub const ACCENT_PRIMARY: Color = Color::Rgb(59, 130, 246);
    pub const ACCENT_SUCCESS: Color = Color::Rgb(34, 197, 94);
    pub const ACCENT_WARNING: Color = Color::Rgb(250, 204, 21);
    pub const ACCENT_ERROR: Color = Color::Rgb(239, 68, 68);
    pub const ACCENT_INFO: Color = Color::Rgb(14, 165, 233);

    // Border colors
    pub const BORDER_PRIMARY: Color = Color::Rgb(63, 63, 70);
    pub const BORDER_FOCUSED: Color = Color::Rgb(59, 130, 246);

    // Special UI elements
    pub const COMMAND_BG: Color = Color::Rgb(30, 30, 35);
}
