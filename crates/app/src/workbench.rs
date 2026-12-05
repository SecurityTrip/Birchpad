//! Shared geometry for Workbench surfaces. Colors are always supplied by the active theme.

use gpui_kit::{App, Div, div, prelude::*, px};

use crate::app_state::AppState;
use crate::theme::{paint, ui};

#[cfg(target_os = "linux")]
mod linux_prompt;

#[cfg(target_os = "linux")]
pub(crate) fn init_prompt(cx: &mut App) {
    linux_prompt::init(cx);
}

pub(crate) const INSET: f32 = 8.;
pub(crate) const GAP: f32 = 5.;

pub(crate) fn enabled(cx: &App) -> bool {
    AppState::global(cx).settings.appearance.workbench
}

/// A group with a single outline, rather than a border on each item within it.
pub(crate) fn surface() -> Div {
    div()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .rounded(px(9.))
        .border_1()
        .border_color(paint(ui().border))
        .bg(paint(ui().background))
        .overflow_hidden()
}

/// Outlines a related set of controls in a dialog without forcing a fixed size or clipping it.
pub(crate) fn group() -> Div {
    div()
        .min_w(px(0.))
        .rounded(px(7.))
        .border_1()
        .border_color(paint(ui().border))
        .bg(paint(ui().surface))
}
