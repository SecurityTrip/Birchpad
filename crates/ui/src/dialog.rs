//! Shared chrome for Birchpad-owned dialogs; operating-system dialogs keep their own chrome.

use gpui_kit::component::dialog::{Dialog, DialogId};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{App, Window, prelude::*};

use crate::{AppState, ui_size};

/// Opens a dialog with the active layout's frame, leaving its behavior to the caller.
pub fn open_dialog(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) -> DialogId {
    window.open_dialog(cx, move |dialog, window, cx| {
        let dialog = build(dialog, window, cx);
        if !cx
            .try_global::<AppState>()
            .is_some_and(|app| app.settings.appearance.workbench)
        {
            return dialog;
        }
        let colors = cx.theme().semantic_tokens().colors;
        dialog
            .rounded(ui_size(9.))
            .border_color(colors.border)
            .bg(colors.background)
            .pt(ui_size(12.))
            .pb(ui_size(10.))
            .gap(ui_size(8.))
    })
}
