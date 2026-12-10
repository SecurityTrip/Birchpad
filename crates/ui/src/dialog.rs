//! Shared chrome for Birchpad-owned dialogs; operating-system dialogs keep their own chrome.

use gpui_kit::component::dialog::{Dialog, DialogId};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{App, Window, prelude::*, px};

use crate::AppState;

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
            .rounded(px(9.))
            .border_color(colors.border)
            .bg(colors.background)
            .pt(px(12.))
            .pb(px(10.))
            .gap(px(8.))
    })
}
