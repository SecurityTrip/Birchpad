//! Starting Birchpad: the command line, compatible with Notepad++'s options, handing it to an
//! already running instance, and the Windows Explorer's "Edit with Birchpad". No UI
//! dependencies.

mod args;
pub mod associations;
pub mod explorer;
mod instance;
mod open_urls;

pub use args::{CaretTarget, CliOption, CommandLine, Ghost, OPTIONS, wildcard_match};
pub use instance::{
    Address, Instance, MAX_MESSAGE, MAX_SOCKET_PATH, Server, hand_off, socket_path, start,
};
