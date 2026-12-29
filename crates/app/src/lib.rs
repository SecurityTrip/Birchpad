//! Birchpad desktop application: its window, panes, panels, dialogs and menus. The program
//! (`src/main.rs`) calls [`run`]; the tests drive the parts of the window through this library.
//!
//! ```text
//! birchpad [-n<line>] [-c<column>] [-p<position>] [-multiInst] [-ro] [-nosession] [FILE]...
//! birchpad --generate [LINES]   # synthetic multilingual text, 1 000 000 lines by default
//! ```
//!
//! See `birchpad_cli::CommandLine` for every option.

#[macro_use]
extern crate birchpad_i18n;

// Additional translations for the toolkit widgets used by Birchpad.
rust_i18n::i18n!("toolkit-locales");

#[cfg(windows)]
#[doc(hidden)]
pub mod admin_file;
#[cfg(windows)]
#[doc(hidden)]
pub mod admin_session;
mod announcements;
pub mod app_state;
pub mod close_to_tray;
pub mod commands;
pub mod compare;
pub mod context_menu;
mod csv_large;
pub mod date_time;
pub mod default_app;
pub mod disk;
#[cfg(feature = "e2e")]
pub mod e2e;
pub mod edit_extras;
pub mod editor_hooks;
pub mod encoding_ui;
pub mod extensions;
pub mod file_commands;
pub mod file_ops;
mod file_rollback;
pub mod find;
pub mod find_in_files;
pub mod finder;
pub mod git;
pub mod help;
pub mod hex_view;
pub mod hub;
pub mod i18n;
pub mod incremental;
pub mod json_xml;
pub mod language_servers;
pub mod large_file;
pub mod macros;
pub mod menus;
pub mod navigation;
pub mod online;
pub mod palette;
pub mod pane;
pub mod panels;
pub mod plantuml;
pub mod preferences;
pub mod preview;
pub mod print;
mod remote;
pub mod run_menu;
pub mod search_extras;
pub mod session;
pub mod shortcut_mapper;
pub mod spell_check;
pub mod status_bar;
pub mod style_configurator;
pub mod terminal;
pub mod themes;
pub mod toolbar;
pub mod tools;
pub mod updates;
pub mod user_languages;
pub mod view_extras;
pub mod window_menu;
pub mod window_modes;
pub(crate) mod window_placement;
mod workbench;
pub mod workspace;

pub use birchpad_editor::{self as editor, buffer, theme};
pub use birchpad_hex_editor as hex_editor;
pub use birchpad_quick_pick as quick_pick;
pub use birchpad_search_results as search_results;
pub use birchpad_tray as tray;
pub use birchpad_ui::path_dialog;
#[cfg(all(target_os = "linux", feature = "test-support"))]
#[doc(hidden)]
pub fn init_workbench_prompt_for_test(cx: &mut App) {
    workbench::init_prompt(cx);
}

use std::fmt::Write as _;

use birchpad_cli::{Address, CommandLine, Instance};
use futures::StreamExt as _;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Entity};

use crate::app_state::AppState;
use crate::workspace::Workspace;

/// The application's id: the macOS bundle identifier, and the Linux desktop file's name.
pub(crate) const APP_ID: &str = "io.github.securitytrip.birchpad";

pub use birchpad_editor::MONOSPACE;

/// Installed for the user: "Edit with Birchpad" in the Explorer's menu of files.
fn installed() {
    if let Ok(exe) = std::env::current_exe()
        && let Err(error) = birchpad_cli::explorer::add(&exe)
    {
        eprintln!("cannot add Edit with Birchpad to the Explorer: {error}");
    }
}

/// Updated: "Edit with Birchpad" in the Explorer's menu too, unless the user took it away.
fn updated() {
    if let Ok(exe) = std::env::current_exe()
        && let Err(error) = birchpad_cli::explorer::add_unless_removed(&exe)
    {
        eprintln!("cannot add Edit with Birchpad to the Explorer: {error}");
    }
}

/// About to be uninstalled: the Explorer's menu loses it, and the text file types Birchpad
/// registered for go.
fn uninstalling() {
    if let Err(error) = birchpad_cli::explorer::remove_for_uninstall() {
        eprintln!("cannot take Edit with Birchpad from the Explorer: {error}");
    }
    if let Err(error) = birchpad_cli::associations::unregister() {
        eprintln!("cannot take Birchpad's file types away: {error}");
    }
}

/// Runs Birchpad with the process's command line, until its last window closes.
pub fn run() {
    // A restart as administrator can inherit the debug driver's input channel.
    #[cfg(all(windows, debug_assertions, feature = "ui-driver"))]
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() && admin_file::is_admin() {
        eprintln!("birchpad: unset GPUI_KIT_DRIVER before running as administrator");
        return;
    }
    #[cfg(windows)]
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    let mut admin_session = if admin_session::is_request(&args) {
        match admin_session::receive(&args) {
            Ok(session) => Some(session),
            Err(error) => {
                eprintln!("birchpad: cannot receive administrator session: {error:#}");
                return;
            }
        }
    } else {
        None
    };
    #[cfg(windows)]
    let admin_path = admin_file::startup_path(&args);
    #[cfg(not(windows))]
    let admin_path: Option<std::path::PathBuf> = None;
    #[cfg(windows)]
    let admin_path = match admin_path {
        Some(path) => {
            let Some(target) = admin_file::elevated_target(&path) else {
                eprintln!("birchpad: administrator window requires an existing local file");
                return;
            };
            Some(target)
        }
        None => None,
    };
    let admin_editor = admin_path.is_some();
    #[cfg(windows)]
    let admin_editor = admin_editor || admin_session.is_some();
    let command_line = if admin_editor {
        CommandLine {
            no_session: true,
            no_plugins: true,
            multi_instance: true,
            ..CommandLine::default()
        }
    } else {
        birchpad_update::install::run_hooks(installed, updated, uninstalling);
        let cwd = std::env::current_dir().unwrap_or_default();
        CommandLine::parse(std::env::args_os().skip(1), &cwd)
    };
    for warning in &command_line.warnings {
        eprintln!("birchpad: {warning}");
    }
    let paths = if admin_editor {
        // The separate elevated process has no user settings, keymap, plugins, or session
        // files, and no single-instance socket. Windows machine registry policy still applies.
        birchpad_config::ConfigPaths::default()
    } else {
        match &command_line.settings_dir {
            Some(dir) => birchpad_config::ConfigPaths::current().in_folder(dir),
            None => birchpad_config::ConfigPaths::current(),
        }
        .following_cloud()
    };
    let settings = birchpad_config::resolve(birchpad_config::load(&paths));

    // A second launch hands its files to the running instance and exits, unless it asks for
    // an instance of its own or Preferences > Multi-Instance gives it one.
    let own_instance = command_line.multi_instance
        || settings
            .settings
            .instances
            .new_instance(command_line.open_session);
    let server = match (&paths.user_data, own_instance) {
        (Some(data), false) => {
            let address = Address::for_installation(data);
            match birchpad_cli::start(&address, &command_line) {
                Instance::Secondary => {
                    // A forced-new LaunchServices process sends its documents in an Apple
                    // event, even though the initial argv handoff was acknowledged.
                    // Ordinary CLI file launches still exit immediately.
                    #[cfg(target_os = "macos")]
                    if command_line.files.is_empty() {
                        forward_secondary_file_events(address);
                    }
                    return;
                }
                Instance::Primary(server) => Some(server),
                Instance::Standalone(error) => {
                    eprintln!("birchpad: running without single-instance support: {error}");
                    None
                }
            }
        }
        _ => None,
    };

    let application = gpui_kit::application();
    let (open_sender, open_requests) = futures::channel::mpsc::unbounded::<CommandLine>();
    // LaunchServices sends file-open events rather than argv. Register before run(), since
    // even the first event can arrive before the asynchronously opened Workspace exists.
    #[cfg(target_os = "macos")]
    {
        let sender = open_sender.clone();
        application.on_open_urls(move |urls| {
            if let Some(request) = CommandLine::from_file_urls(&urls) {
                let _ = sender.unbounded_send(request);
            }
        });
    }
    application
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            for diagnostic in &settings.diagnostics {
                eprintln!("settings ({}): {}", diagnostic.layer, diagnostic.message);
            }
            let user_keymap = paths
                .user_config_dir()
                .and_then(|dir| std::fs::read_to_string(dir.join("keymap.toml")).ok());
            let mut app_state = AppState::new(settings, paths);
            // Printing files at once (`-quickPrint`) leaves the session as it was.
            app_state.no_session = command_line.no_session || command_line.quick_print;
            app_state.full_read_only = command_line.full_read_only;
            app_state.saving_forbidden = command_line.saving_forbidden;
            cx.set_global(app_state);
            #[cfg(target_os = "linux")]
            workbench::init_prompt(cx);
            themes::init(cx);
            i18n::apply(cx);
            // `-L<code>`: the interface's language this time.
            if let Some(code) = &command_line.interface_language {
                i18n::set_language(i18n::for_this_run(code));
            }
            macros::init(cx);
            run_menu::init(cx);
            user_languages::init(cx);
            // An earlier PlantUML left behind by an installation while it ran (roadmap 7.4ae).
            if !admin_editor {
                plantuml::remove_earlier(cx);
            }
            let proxy = AppState::global(cx).settings.updates.proxy.clone();
            updates::Updates::install(
                updates::Updates::http(&proxy),
                updates::trusted_keys(),
                birchpad_update::install::detect(),
                cx,
            );
            // Statistics turned off by a policy since the last run (ADR 0064).
            updates::forget_install_id_when_off(cx);
            commands::init(user_keymap.as_deref(), cx);
            cx.on_window_closed(|cx, _| {
                let windows = cx.windows();
                if windows
                    .iter()
                    .all(|window| find::is_find_window(*window, cx))
                {
                    cx.quit();
                }
            })
            .detach();

            let remember_window = !admin_editor && !command_line.quick_print;
            let saved = remember_window
                .then(|| AppState::global(cx).state.main_window)
                .flatten();
            let options = window_placement::startup_options(saved, &command_line, cx);
            // Launch-only coordinates do not replace the ordinary placement on disk.
            let track_window =
                remember_window && command_line.x.is_none() && command_line.y.is_none();
            let initial_placement = options
                .window_bounds
                .expect("main window options have bounds");
            let startup_command_line = command_line.clone();
            #[cfg(windows)]
            let admin_handoff = admin_session
                .as_ref()
                .map(|session| session.handoff.clone());
            let opened = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    let mut workspace = Workspace::new(window, cx);
                    if track_window {
                        workspace.track_window_placement(initial_placement, window, cx);
                    }
                    workspace.admin_editor = admin_editor;
                    workspace.title_add = if admin_editor {
                        Some(t!("file-ops.administrator-window"))
                    } else {
                        startup_command_line.title_add.clone()
                    };
                    workspace.modes.no_tab_bar = startup_command_line.no_tab_bar;
                    workspace.restore_last_session(window, cx);
                    workspace.restore_panels(window, cx);
                    workspace.show_tabs(cx);
                    if !startup_command_line.no_plugins {
                        workspace.load_plugins(window, cx);
                    }
                    #[cfg(windows)]
                    if let Some(handoff) = &admin_handoff {
                        workspace.restore_admin_session(handoff, window, cx);
                    }
                    if let Some(path) = &admin_path {
                        workspace.open_path_with(path, false, window, cx);
                    } else {
                        workspace.open_command_line(&startup_command_line, window, cx);
                    }
                    workspace.open_startup_document(window, cx);
                    workspace.apply_full_read_only(cx);
                    workspace.report_pending_recoveries(window, cx);
                    workspace.start_backups(cx);
                    workspace.start_watching(window, cx);
                    workspace
                })
            });
            let finish = move |opened: anyhow::Result<(AnyWindowHandle, Entity<Workspace>)>,
                               cx: &mut App| {
                let (window, workspace) = match opened {
                    Ok(opened) => opened,
                    Err(error) => {
                        eprintln!("failed to open the main window: {error:#}");
                        cx.quit();
                        return;
                    }
                };
                #[cfg(windows)]
                if let Some(mut session) = admin_session.take() {
                    let expected = session
                        .handoff
                        .session
                        .views()
                        .into_iter()
                        .map(|view| view.tabs.len())
                        .sum::<usize>();
                    let child = workspace.clone();
                    cx.spawn(async move |cx| {
                    let poll = std::time::Duration::from_millis(50);
                    // Do not release the original if a file failed to load into the new editor.
                    for _ in 0..500 {
                        let ready = cx.update(|cx| {
                            let views = child.read(cx).all_views(cx);
                            let loading = views.iter().any(|view| {
                                view.read(cx).buffer.read(cx).read_only()
                                    == Some(crate::buffer::ReadOnly::Loading)
                            });
                            (!loading).then_some(expected == 0 || views.len() == expected)
                        });
                        if let Some(ready) = ready {
                            if ready && let Err(error) = session.acknowledge() {
                                eprintln!(
                                    "birchpad: could not acknowledge administrator session: {error}"
                                );
                            }
                            return;
                        }
                        cx.background_executor().timer(poll).await;
                    }
                })
                .detach();
                }
                // Quitting from the macOS Dock, logging out: no chance to ask, but the session (with
                // backups, the unsaved changes too) is saved.
                let quitting = workspace.downgrade();
                cx.on_app_quit(move |cx| {
                    if let Ok(Err(error)) =
                        quitting.update(cx, |workspace, cx| workspace.save_session_for_quit(cx))
                    {
                        eprintln!("session: {error:#}");
                    }
                    // Language servers are processes of their own: they stop with Birchpad.
                    language_servers::stop_all_now(cx);
                    async {}
                })
                .detach();
                if !admin_editor {
                    updates::start_background_checks(window, workspace.downgrade(), cx);
                    announcements::start(window, cx);
                }
                window
                    .update(cx, |_, window, cx| {
                        if command_line.always_on_top {
                            let invocation =
                                birchpad_commands::Invocation::new("view.always-on-top");
                            workspace
                                .update(cx, |workspace, cx| workspace.run(&invocation, window, cx));
                        }
                        // Preferences > MISC > Minimize to system tray, on Windows and macOS.
                        tray::apply(AppState::global(cx).settings.misc.minimize_to_tray);
                        if tray::SUPPORTED
                            && let Err(error) = tray::watch(window)
                        {
                            eprintln!("tray: {error:#}");
                        }
                        // `-systemtray`: in the tray, or minimized where there is none.
                        match tray::start(command_line.minimized, tray::SUPPORTED) {
                            tray::Start::Normal => {}
                            tray::Start::Minimized => window.minimize_window(),
                            tray::Start::InTray => {
                                if let Err(error) = tray::send(window) {
                                    eprintln!("tray: {error:#}");
                                    window.minimize_window();
                                }
                            }
                        }
                    })
                    .ok();
                if !admin_editor && !command_line.quick_print {
                    window
                        .update(cx, |_, window, cx| {
                            hub::startup(workspace.downgrade(), window, cx)
                        })
                        .ok();
                }
                if command_line.quick_print {
                    let printing = workspace.update(cx, |workspace, _| {
                        std::mem::take(&mut workspace.quick_prints)
                    });
                    cx.spawn(async move |cx| {
                        for print in printing {
                            print.await;
                        }
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                }
                // Both early and later macOS events use the same request path as IPC.
                // Start consuming only now, after session restoration and window setup.
                if let Some(server) = server {
                    server.serve(move |request| {
                        let _ = open_sender.unbounded_send(request);
                    });
                }
                #[cfg(feature = "e2e")]
                if !admin_editor {
                    e2e::run_script(window, workspace.clone(), cx);
                }
                serve_open_requests(open_requests, window, workspace, cx);
                cx.activate(true);
            };
            cx.spawn(async move |cx| {
                let opened = opened.await;
                cx.update(move |cx| finish(opened, cx));
            })
            .detach();
        });
}

/// A secondary macOS launch has no workspace of its own. Run the native event loop long
/// enough to receive the initial document-open events, forwarding each batch to the primary.
#[cfg(target_os = "macos")]
fn forward_secondary_file_events(address: Address) {
    use futures::future::{Either, select};
    use std::time::{Duration, Instant};

    let application = gpui_kit::application();
    let (sender, mut requests) = futures::channel::mpsc::unbounded::<CommandLine>();
    application.on_open_urls(move |urls| {
        if let Some(request) = CommandLine::from_file_urls(&urls) {
            let _ = sender.unbounded_send(request);
        }
    });
    application.run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            // LaunchServices may deliver the event just before or just after didFinishLaunching.
            // A bounded grace period also lets a document-free secondary launch exit.
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let delay = cx
                    .background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()));
                futures::pin_mut!(delay);
                let Either::Left((Some(request), _)) = select(requests.next(), delay).await else {
                    break;
                };
                let address = address.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { birchpad_cli::hand_off(&address, &request) })
                    .await;
                if let Err(error) = result {
                    eprintln!("birchpad: cannot forward macOS file-open event: {error}");
                }
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

/// Opens queued file events and later launches in this window and brings it to the front.
pub fn serve_open_requests(
    mut requests: futures::channel::mpsc::UnboundedReceiver<CommandLine>,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        while let Some(request) = requests.next().await {
            let opened = cx.update_window(window, |_, window, cx| {
                workspace.update(cx, |workspace, cx| {
                    workspace.open_command_line(&request, window, cx);
                    for print in std::mem::take(&mut workspace.quick_prints) {
                        print.detach();
                    }
                });
                #[cfg(windows)]
                {
                    // Even GPUI activation can unminimize a window for a background request.
                    if request.minimized || request.quick_print {
                        return;
                    }
                    if !request.files.is_empty()
                        && let Err(error) = tray::restore(window)
                    {
                        eprintln!("tray: {error:#}");
                    }
                }
                window.activate_window();
            });
            if opened.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Multilingual text for stress-testing scrolling and shaping (`--generate N`), at most
/// 5 000 000 lines (about 350 MB), so that a typo in N cannot take the running instance down.
pub fn generate(lines: usize) -> String {
    let lines = lines.min(5_000_000);
    const SAMPLES: [&str; 4] = [
        "The quick brown fox jumps over the lazy dog.",
        "Съешь же ещё этих мягких французских булок, да выпей чаю.",
        "\tfn main() { println!(\"héllo, wörld\"); } // 😀 ✓",
        "日本語のテキストと English mixed together.",
    ];
    let mut text = String::with_capacity(lines * 72);
    for i in 0..lines {
        let _ = write!(text, "{:>8}  {}\r\n", i + 1, SAMPLES[i % SAMPLES.len()]);
    }
    text
}
