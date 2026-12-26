//! End-to-end scripts (the `e2e` feature, for `crates/app/tests/e2e.rs`): the built application,
//! in a real window, follows the steps of the TOML file named by `BIRCHPAD_E2E_SCRIPT` once it
//! has started, and writes what its window shows to a report.
//!
//! ```toml
//! [[step]]
//! keys = "down end"              # keystrokes, as in keymap.toml; mind each platform's keys
//! [[step]]
//! text = "hello\nworld"          # typed, a key per character
//! [[step]]
//! command = "file.save"          # a command of the registry, with optional args
//! [[step]]
//! wait_for_log_index = true     # require a complete active log index before this step
//! log_line = 3
//! [[step]]
//! wait = 2000                    # milliseconds, for what happens outside: another launch
//! [[step]]
//! files = { pattern = "x", folder = ".", filters = "*.txt" }       # Find in Files
//! [[step]]
//! find_all = "x"                 # Find All in Current Document
//! report = "submitted.json"      # optional report before returning to the event loop
//! [[step]]
//! click_result = [80, 50]        # logical pixels from the top left of the results list
//! [[step]]
//! files = { pattern = "x", folder = ".", replace = "y" }           # Replace in Files
//! [[step]]
//! window_size = [640, 480]        # resize the normal window (logical pixels)
//! maximize = true           # maximize the window on Windows
//! report = "after-save.json"     # the tabs, their texts, the caret, Find in Files' results
//! ```
//!
//! Replace in Files does not ask first here: its question is the system's dialog.
//!
//! A step that fails is recorded in the next report. Quitting is a step like any other
//! (`command = "file.exit"`); a script that does not quit leaves the application running.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use birchpad_commands::{Invocation, Keystroke as KeymapKeystroke};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, InputEvent as _, Keystroke, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, Window, point, px, size,
};
use serde::{Deserialize, Serialize};

use crate::workspace::Workspace;

pub const SCRIPT_VARIABLE: &str = "BIRCHPAD_E2E_SCRIPT";

/// How long a step waits for the application to settle: a frame drawn, a file read.
const SETTLE: Duration = Duration::from_millis(150);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    step: Vec<Step>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Step {
    keys: Option<String>,
    expect_clipboard: Option<String>,
    text: Option<String>,
    command: Option<String>,
    args: Option<serde_json::Value>,
    wait: Option<u64>,
    wait_for_file: Option<PathBuf>,
    log_offset: Option<u64>,
    wait_for_log_index: bool,
    log_line: Option<u64>,
    files: Option<FilesStep>,
    find_all: Option<String>,
    #[serde(default)]
    log_regex: bool,
    #[serde(default)]
    stop_results: bool,
    click_result: Option<[f32; 2]>,
    report: Option<PathBuf>,
    window_size: Option<[u32; 2]>,
    maximize: bool,
}

/// Find in Files, or Replace in Files with `replace`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilesStep {
    pattern: String,
    folder: PathBuf,
    #[serde(default)]
    filters: String,
    replace: Option<String>,
}

/// What the window shows, for the test to check.
#[derive(Debug, Serialize)]
struct Report {
    window_size: [f32; 2],
    maximized: bool,
    tabs: Vec<Tab>,
    /// The index in `tabs` of the active one.
    active: Option<usize>,
    /// The steps that failed since the last report.
    errors: Vec<String>,
    /// The rows of the search results panel, and the find panel's message.
    results: Vec<String>,
    results_visible: bool,
    result_width: f32,
    status: Option<String>,
    log_notice: Option<String>,
    log_line: Option<u64>,
    log_lines: Option<u64>,
}

#[derive(Debug, Serialize)]
struct Tab {
    name: String,
    path: Option<PathBuf>,
    text: String,
    modified: bool,
    /// Why the document cannot be edited, if it cannot.
    read_only: Option<String>,
    /// The primary caret, as a byte offset.
    caret: usize,
}

/// Runs the script named by [`SCRIPT_VARIABLE`], if any, in `window`.
pub fn run_script(window: AnyWindowHandle, workspace: Entity<Workspace>, cx: &mut App) {
    let Some(path) = std::env::var_os(SCRIPT_VARIABLE).map(PathBuf::from) else {
        return;
    };
    cx.spawn(async move |cx| {
        if let Err(error) = run(&path, window, &workspace, cx).await {
            eprintln!("e2e: {}: {error:#}", path.display());
        }
    })
    .detach();
}

async fn run(
    path: &Path,
    window: AnyWindowHandle,
    workspace: &Entity<Workspace>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let text = std::fs::read_to_string(path).context("reading the script")?;
    let script: Script = toml::from_str(&text).context("parsing the script")?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut errors = Vec::new();
    for (index, step) in script.step.into_iter().enumerate() {
        if step.wait_for_log_index {
            if let Err(error) = wait_for_log_index(window, workspace, cx).await {
                let message = format!("step {}: {error:#}", index + 1);
                eprintln!("e2e: {message}");
                errors.push(message);
                continue;
            }
        } else {
            settle(window, workspace, cx).await;
        }
        if let Some(marker) = &step.wait_for_file {
            let marker = dir.join(marker);
            for _ in 0..400 {
                if marker.is_file() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            if !marker.is_file() {
                errors.push("fixture barrier timed out".to_owned());
            }
            continue;
        }
        if let Some(wait) = step.wait {
            cx.background_executor()
                .timer(Duration::from_millis(wait))
                .await;
            continue;
        }
        if let Some(report_path) = &step.report {
            let errors = std::mem::take(&mut errors);
            let report = cx.update_window(window, |_, window, cx| {
                if let Some(pattern) = &step.find_all {
                    find_all(workspace, pattern, step.log_regex, window, cx);
                }
                report(workspace, errors, window, cx)
            })?;
            let json = serde_json::to_string_pretty(&report)?;
            std::fs::write(dir.join(report_path), json).context("writing the report")?;
            continue;
        }
        let done = cx.update_window(window, |_, window, cx| {
            perform(&step, dir, workspace, window, cx)
        })?;
        if let Err(error) = done {
            errors.push(format!("step {}: {error:#}", index + 1));
        }
    }
    Ok(())
}

/// A distant jump needs the whole index. A cancelled index is idle but incomplete.
async fn wait_for_log_index(
    window: AnyWindowHandle,
    workspace: &Entity<Workspace>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    cx.background_executor().timer(SETTLE).await;
    loop {
        let (busy, progress) = cx.update_window(window, |_, _, cx| {
            let log = workspace.read(cx).active_log(cx).context("no active log")?;
            let log = log.read(cx);
            Ok::<_, anyhow::Error>((log.busy(), log.indexed_bytes()))
        })??;
        let timed_out = std::time::Instant::now() >= deadline;
        if !busy || timed_out {
            if !busy && progress.is_some_and(|(scanned, total)| scanned == total) {
                return Ok(());
            }
            let state = if busy { "timed out" } else { "stopped" };
            let detail = match progress {
                Some((scanned, total)) => format!("{scanned}/{total} bytes indexed"),
                None => "no source loaded".to_owned(),
            };
            bail!("log index {state}: {detail}");
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
}

/// Waits for a frame or two, then for document I/O and background searches to settle
/// (at most ten seconds). A report in the submission step precedes this wait.
async fn settle(window: AnyWindowHandle, workspace: &Entity<Workspace>, cx: &mut AsyncApp) {
    cx.background_executor().timer(SETTLE).await;
    for _ in 0..200 {
        let busy = cx.update_window(window, |_, _, cx| {
            let workspace = workspace.read(cx);
            workspace.logs.values().any(|log| log.read(cx).busy())
                || workspace.files_running(cx)
                || workspace.search_results.read(cx).running()
                || workspace.all_views(cx).iter().any(|view| {
                    let buffer = view.read(cx).buffer.read(cx);
                    buffer.loading_progress().is_some() || buffer.is_saving()
                })
        });
        if !matches!(busy, Ok(true)) {
            return;
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
}

fn find_all(
    workspace: &Entity<Workspace>,
    pattern: &str,
    regex: bool,
    window: &mut Window,
    cx: &mut App,
) {
    workspace.update(cx, |workspace, cx| {
        if workspace.log_active(cx) {
            workspace.find_all_log(
                birchpad_core::search::Query {
                    pattern: pattern.to_owned(),
                    match_case: true,
                    mode: if regex {
                        birchpad_core::search::SearchMode::Regex
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                },
                window,
                cx,
            );
            return;
        }
        let bar = workspace.find_bar.clone();
        bar.update(cx, |bar, cx| {
            bar.show(
                crate::find::FindTab::Find,
                Some(pattern.to_owned()),
                None,
                window,
                cx,
            );
        });
        let event = crate::find::FindBarEvent::FindAll {
            all_documents: false,
        };
        workspace.on_find_bar_event(&bar, &event, window, cx);
    });
}

fn perform(
    step: &Step,
    dir: &Path,
    workspace: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    if step.log_offset.is_some() || step.log_line.is_some() {
        let state = workspace.read(cx);
        let view = state.active_view(cx).context("no active view")?;
        let log = state
            .logs
            .get(&view.read(cx).buffer.entity_id())
            .context("not a log")?
            .clone();
        log.update(cx, |log, cx| {
            if let Some(line) = step.log_line {
                log.go_to_line(line, cx);
            }
            if let Some(offset) = step.log_offset {
                log.go_to(offset, cx);
            }
        });
    }
    if let Some([width, height]) = step.window_size {
        window.resize(size(px(width as f32), px(height as f32)));
    }
    if step.maximize {
        window.zoom_window();
    }
    if let Some([x, y]) = step.click_result {
        let panel = workspace.read(cx).search_results.read(cx);
        let bounds = panel.viewport();
        let position = bounds.origin + point(px(x), px(y));
        if !panel.visible || !bounds.contains(&position) {
            bail!("click outside the results list: {position:?} in {bounds:?}");
        }
        window.dispatch_event(
            MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    }
    if let Some(keys) = &step.keys {
        let platform = birchpad_commands::Platform::current();
        for keystroke in KeymapKeystroke::parse_sequence(keys, platform)? {
            let keystroke = Keystroke::parse_with_os(&keystroke.to_string(), cx.platform_info().os)
                .with_context(|| format!("GPUI does not read {keystroke}"))?;
            window.dispatch_keystroke(keystroke, cx);
        }
    }
    if let Some(text) = &step.text {
        for character in text.chars() {
            let keystroke = match character {
                '\n' => Keystroke::parse("enter")?,
                '\t' => Keystroke::parse("tab")?,
                character => Keystroke {
                    modifiers: Modifiers::default(),
                    key: character.to_lowercase().to_string(),
                    key_char: Some(character.to_string()),
                },
            };
            if !window.dispatch_keystroke(keystroke, cx) {
                bail!("{character:?} was not typed: nothing has the focus");
            }
        }
    }
    if let Some(command) = &step.command {
        let invocation = match &step.args {
            Some(args) => Invocation::with_args(command, args.clone()),
            None => Invocation::new(command),
        };
        workspace.update(cx, |workspace, cx| {
            workspace.dispatch(&invocation, window, cx)
        })?;
    }
    if let Some(expected) = &step.expect_clipboard
        && cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_ref()
            != Some(expected)
    {
        bail!("clipboard did not contain the expected selection");
    }
    if let Some(pattern) = &step.find_all {
        find_all(workspace, pattern, step.log_regex, window, cx);
        if step.stop_results {
            workspace
                .read(cx)
                .search_results
                .clone()
                .update(cx, |panel, cx| panel.stop(cx));
        }
    }
    if let Some(files) = &step.files {
        let folder = dir.join(&files.folder);
        workspace.update(cx, |workspace, cx| {
            workspace.find_bar.update(cx, |bar, cx| {
                bar.show(
                    crate::find::FindTab::FindInFiles,
                    Some(files.pattern.clone()),
                    None,
                    window,
                    cx,
                );
                bar.folder.follow_current_document = false;
                bar.set_directory(&folder, window, cx);
                bar.set_filters(&files.filters, window, cx);
                if let Some(replace) = &files.replace {
                    bar.replace_input_for_tests(replace, window, cx);
                }
            });
            match files.replace {
                Some(_) => workspace.replace_in_files_without_asking(window, cx),
                None => {
                    let bar = workspace.find_bar.clone();
                    let event = crate::find::FindBarEvent::FindInFiles;
                    workspace.on_find_bar_event(&bar, &event, window, cx);
                }
            }
        });
    }
    Ok(())
}

fn report(workspace: &Entity<Workspace>, errors: Vec<String>, window: &Window, cx: &App) -> Report {
    let workspace = workspace.read(cx);
    let active = workspace.active_view(cx);
    let coordinates = active
        .as_ref()
        .and_then(|view| view.read(cx).buffer.read(cx).log_window());
    let views = workspace.all_views(cx);
    let tabs = views
        .iter()
        .map(|view| {
            let view = view.read(cx);
            let buffer = view.buffer.read(cx);
            Tab {
                name: buffer.display_name(),
                path: buffer.path().map(Path::to_owned),
                text: buffer.doc().text().to_string(),
                modified: buffer.is_modified(),
                read_only: buffer.read_only().map(|why| format!("{why:?}")),
                caret: view.selection.primary().head,
            }
        })
        .collect();
    let size = if cfg!(target_os = "macos") {
        window.viewport_size()
    } else {
        window.window_bounds().get_bounds().size
    };
    Report {
        window_size: [size.width.into(), size.height.into()],
        maximized: window.is_maximized(),
        tabs,
        log_line: coordinates.and_then(|window| window.first_line),
        log_lines: coordinates.map(|window| window.available),
        log_notice: active.as_ref().and_then(|view| {
            workspace
                .logs
                .get(&view.read(cx).buffer.entity_id())?
                .read(cx)
                .notice()
                .map(str::to_owned)
        }),
        active: active.and_then(|active| views.iter().position(|view| *view == active)),
        errors,
        result_width: workspace.search_results.read(cx).horizontal_range(),
        results: workspace.search_results.read(cx).rows_text(),
        results_visible: workspace.search_results.read(cx).visible,
        status: workspace.find_bar.read(cx).status_text(),
    }
}
