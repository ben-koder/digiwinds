//! How the console looks: every style in one place. Only the 16 colours that a text console has
//! are used, by what they mean and not by what looks nice somewhere:
//!
//! * brass (yellow) is what is chosen or can be done,
//! * cyan is what is live: breath, notes, a signal,
//! * light red is what needs attention, and recording.
//!
//! The page that shows the console gives these colours the values of its own theme.

use ratatui::style::{Color, Modifier, Style};

/// The characters to draw with, besides ASCII. The consoles of small computers have fonts of 256
/// characters: anything else would show as a question mark there.
#[cfg(test)]
pub(crate) const GLYPHS: &str = "─│┌┐└┘├┤┬┴┼▶◀■·±→←↑↓°♪";

pub(crate) const TEXT: Style = Style::new();
pub(crate) const STRONG: Style = Style::new().add_modifier(Modifier::BOLD);
/// The name of a panel, which stands in its line and must not take that colour.
pub(crate) const TITLE: Style = STRONG.fg(Color::Reset);
/// Words beside the point: units, explanations.
pub(crate) const QUIET: Style = Style::new().fg(Color::Gray);
/// Without effect just now, and the lines around things.
pub(crate) const FAINT: Style = Style::new().fg(Color::DarkGray);
pub(crate) const ACCENT: Style = Style::new().fg(Color::Yellow);
pub(crate) const ACCENT_STRONG: Style = ACCENT.add_modifier(Modifier::BOLD);
/// The one thing the keys act on, or what is chosen in a list.
pub(crate) const CHOSEN: Style = Style::new().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD);
pub(crate) const LIVE: Style = Style::new().fg(Color::Cyan);
pub(crate) const ALERT: Style = Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD);
