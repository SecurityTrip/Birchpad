//! Preferences > Terminal (ADR 0067): the shell of View > Terminal.

use serde::{Deserialize, Serialize};

/// The most lines the scrollback may keep.
pub const MAX_SCROLLBACK: u32 = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct TerminalSettings {
    /// The shell's command line; empty for the system's (`%COMSPEC%` on Windows, `$SHELL`
    /// elsewhere).
    pub shell: String,
    /// The lines kept above the screen, at most [`MAX_SCROLLBACK`].
    pub scrollback: u32,
    /// Empty uses the editor's font family.
    #[serde(deserialize_with = "terminal_font_family")]
    pub font_family: String,
    /// Zero follows the editor's zoomed size; otherwise, a terminal-only size of 4–72 pixels.
    #[serde(deserialize_with = "terminal_font_size")]
    pub font_size: u32,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            shell: String::new(),
            scrollback: 10_000,
            font_family: String::new(),
            font_size: 0,
        }
    }
}

impl TerminalSettings {
    /// The scrollback, at most [`MAX_SCROLLBACK`] lines.
    pub fn scrollback_lines(&self) -> usize {
        self.scrollback.min(MAX_SCROLLBACK) as usize
    }
}

fn terminal_font_family<'de, D: serde::Deserializer<'de>>(value: D) -> Result<String, D::Error> {
    let family = String::deserialize(value)?;
    if family
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(serde::de::Error::custom(
            "the terminal font family must be on one line",
        ));
    }
    Ok(family.trim().to_owned())
}

fn terminal_font_size<'de, D: serde::Deserializer<'de>>(value: D) -> Result<u32, D::Error> {
    let size = u32::deserialize(value)?;
    if size != 0 && !(4..=72).contains(&size) {
        return Err(serde::de::Error::custom(
            "the terminal font size must be 0 (editor size) or 4–72",
        ));
    }
    Ok(size)
}
