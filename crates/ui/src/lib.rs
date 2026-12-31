//! What the parts of Birchpad's window share, so that each (the editor, the dialogs, the
//! workspace) needs only this and not the application: the command registry and the keymap, the
//! application's settings and state, dialog buttons, messages to the user and the dialogs that
//! choose files ([`path_dialog`]).

mod app_state;
mod commands;
mod dialog;
mod keymap;
pub mod path_dialog;
mod report;

pub use app_state::{AppState, SessionPaths};
pub use commands::{CommandRegistry, CommandTarget, Handler, RunCommand};
pub use dialog::open_dialog;
pub use keymap::{
    ActiveKeymap, bind_keymap, key_bindings, reload_keymap, replace_command_bindings,
};
pub use report::{
    dialog_action, dialog_close, report_error, report_info, report_success, report_warning,
};
#[cfg(feature = "test-support")]
pub use report::{take_errors, take_info, take_warnings};

/// GPUI's root font size in logical pixels at 100% UI zoom.
pub const BASE_REM: f32 = 16.;

/// Express a control's size at 100% zoom in the same units as GPUI's text and spacing.
/// Document metrics, saved panel widths and hairline borders stay in logical pixels.
pub const fn ui_size(pixels: f32) -> gpui_kit::Rems {
    gpui_kit::rems(pixels / BASE_REM)
}
