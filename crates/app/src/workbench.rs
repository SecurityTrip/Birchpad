//! Shared geometry for Workbench surfaces. Colors are always supplied by the active theme.

use gpui_kit::{App, Div, div, prelude::*, px};

use crate::app_state::AppState;
use crate::theme::{paint, ui};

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
