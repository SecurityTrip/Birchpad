//! What a command line asks besides files and carets: Notepad++'s options of the window, of the
//! files and ghost typing.

use birchpad::workspace::Workspace;
use birchpad_cli::CommandLine;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use crate::workspace::{active_text, open_workspace, tab_names};

fn open(
    workspace: &Entity<Workspace>,
    dir: &std::path::Path,
    args: &[&str],
    cx: &mut VisualTestContext,
) -> usize {
    let args = args.iter().map(std::ffi::OsString::from);
    let command_line = CommandLine::parse(args, dir);
    assert!(
        command_line.warnings.is_empty(),
        "{:?}",
        command_line.warnings
    );
    let views = workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_command_line(&command_line, window, cx).len()
    });
    cx.run_until_parked();
    views
}

#[gpui_kit::test]
fn wildcards_open_every_match(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a").unwrap();
    std::fs::write(dir.path().join("b.txt"), "b").unwrap();
    std::fs::write(dir.path().join("c.md"), "c").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub").join("d.txt"), "d").unwrap();
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(open(&workspace, dir.path(), &["*.txt"], cx), 2);
    assert_eq!(tab_names(&workspace, cx), ["a.txt", "b.txt"]);
    // -r: the folders below too.
    assert_eq!(open(&workspace, dir.path(), &["-r", "*.txt"], cx), 3);
    assert!(tab_names(&workspace, cx).contains(&"d.txt".to_owned()));
}

#[gpui_kit::test]
fn files_open_in_a_user_defined_language_and_monitored(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log.txt");
    std::fs::write(&file, "start\n").unwrap();
    let (workspace, cx) = open_workspace(cx);
    open(&workspace, dir.path(), &["-monitor", "log.txt"], cx);
    let monitoring = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).buffer.read(cx).is_monitoring()
    });
    assert!(monitoring);
    // Opened again with -monitor: it stays on.
    open(&workspace, dir.path(), &["-monitor", "log.txt"], cx);
    let still = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).buffer.read(cx).is_monitoring()
    });
    assert!(still);
    // A user defined language the user does not have: said, and the file opens as it is.
    birchpad_ui::take_warnings();
    open(
        &workspace,
        dir.path(),
        &["-udl=Nothing Such", "log.txt"],
        cx,
    );
    let warnings = birchpad_ui::take_warnings();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("Nothing Such")),
        "{warnings:?}"
    );
}

#[gpui_kit::test]
fn loading_time_is_said_when_asked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a").unwrap();
    let (workspace, cx) = open_workspace(cx);
    birchpad_ui::take_info();
    open(&workspace, dir.path(), &["a.txt"], cx);
    assert!(birchpad_ui::take_info().is_empty());
    open(&workspace, dir.path(), &["-loadingTime", "a.txt"], cx);
    let info = birchpad_ui::take_info();
    assert!(
        info.iter()
            .any(|message| message.starts_with("The files opened in ")),
        "{info:?}"
    );
    // Nothing opened: nothing to say.
    open(&workspace, dir.path(), &["-loadingTime"], cx);
    assert!(birchpad_ui::take_info().is_empty());
}

#[gpui_kit::test]
fn ghost_typing_types_the_text_or_the_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("quote.txt"), "from a file").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let tabs = tab_names(&workspace, cx).len();
    open(
        &workspace,
        dir.path(),
        &["-qt=Hello, Birchpad", "-qSpeed3"],
        cx,
    );
    assert_eq!(tab_names(&workspace, cx).len(), tabs + 1);
    assert_eq!(active_text(&workspace, cx), "Hello, Birchpad");
    open(&workspace, dir.path(), &["-qf=quote.txt", "-qSpeed3"], cx);
    assert_eq!(active_text(&workspace, cx), "from a file");
    // A slow speed types it all the same, in time.
    open(&workspace, dir.path(), &["-qt=ab", "-qSpeed1"], cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "ab");
    // Notepad++'s easter eggs are its own: said, and nothing typed.
    let before = tab_names(&workspace, cx).len();
    birchpad_ui::take_warnings();
    open(&workspace, dir.path(), &["-qn=Joel Spolsky"], cx);
    assert_eq!(tab_names(&workspace, cx).len(), before);
    assert_eq!(birchpad_ui::take_warnings().len(), 1);
    // A file that cannot be read: nothing typed either.
    open(&workspace, dir.path(), &["-qf=missing.txt"], cx);
    assert_eq!(tab_names(&workspace, cx).len(), before);
}

#[gpui_kit::test]
fn oversized_log_honors_byte_and_indexed_column_targets_without_quick_print(
    cx: &mut TestAppContext,
) {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.log");
    let mut file = std::fs::File::create(&path).unwrap();
    file.set_len(birchpad_io::MAX_FILE_SIZE + 1).unwrap();
    file.write_all("한".as_bytes()).unwrap();
    file.write_all(&vec![b'x'; 149_997]).unwrap();
    file.seek(SeekFrom::Start(150_000)).unwrap();
    file.write_all(b"byte\n").unwrap();
    file.seek(SeekFrom::Start(9 * 1024 * 1024)).unwrap();
    file.write_all("\r\n한abc\n".as_bytes()).unwrap();
    drop(file);
    let (workspace, cx) = open_workspace(cx);
    birchpad::print::PRINTED.with(|printed| printed.borrow_mut().clear());
    let args = ["-quickPrint", "-p150000", "long.log"].map(std::ffi::OsString::from);
    let command = CommandLine::parse(args, dir.path());
    let (viewer, release) = workspace.update_in(cx, |ws, window, cx| {
        ws.open_command_line(&command, window, cx);
        let viewer =
            birchpad::large_file::OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
        let release = viewer.update(cx, |v, _| v.pause_after_index_prefix());
        (viewer, release)
    });
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("byte"));
    birchpad::print::PRINTED.with(|printed| assert!(printed.borrow().is_empty()));
    // One wide scalar occupies three bytes and two columns. Carry that
    // difference to the first byte beyond the 128 KiB viewport.
    for column in [131_072, 131_073] {
        open(
            &workspace,
            dir.path(),
            &["-n1", &format!("-c{column}"), "long.log"],
            cx,
        );
        workspace.read_with(cx, |ws, cx| {
            let view = ws.active_view(cx).unwrap();
            let view = view.read(cx);
            let row = view.buffer.read(cx).log_window().unwrap().long_row.unwrap();
            assert_eq!(row.displayed + view.selection.primary().head as u64, column);
        });
    }
    open(&workspace, dir.path(), &["-p150000", "long.log"], cx);
    open(&workspace, dir.path(), &["-n3", "-c4", "long.log"], cx);
    assert!(active_text(&workspace, cx).starts_with("byte"));
    let next = viewer.update(cx, |v, _| v.pause_after_index_prefix());
    release.send(()).unwrap();
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("한abc"));
    workspace.read_with(cx, |ws, cx| {
        let view = ws.active_view(cx).unwrap();
        assert_eq!(view.read(cx).selection.primary().head, "한a".len());
    });
    workspace.update(cx, |ws, cx| {
        ws.active_view(cx)
            .unwrap()
            .update(cx, |v, cx| v.select_range(0..3, cx));
    });
    open(&workspace, dir.path(), &["-quickPrint", "long.log"], cx);
    birchpad::print::PRINTED.with(|printed| assert!(printed.borrow().is_empty()));
    std::fs::write(dir.path().join("small.txt"), "small").unwrap();
    open(
        &workspace,
        dir.path(),
        &["-quickPrint", "long.log", "small.txt"],
        cx,
    );
    birchpad::print::PRINTED.with(|printed| {
        assert_eq!(*printed.borrow(), [("small.txt".to_owned(), 1, false)]);
    });
    viewer.update(cx, |v, cx| v.cancel_index(cx));
    drop(next);
}

#[gpui_kit::test]
fn quick_print_prints_each_file_without_asking(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a").unwrap();
    std::fs::write(dir.path().join("b.txt"), "b").unwrap();
    let (workspace, cx) = open_workspace(cx);
    birchpad::print::PRINTED.with(|printed| printed.borrow_mut().clear());
    open(
        &workspace,
        dir.path(),
        &["-quickPrint", "a.txt", "b.txt"],
        cx,
    );
    let printed = birchpad::print::PRINTED.with(|printed| printed.borrow().clone());
    assert_eq!(
        printed,
        [
            ("a.txt".to_owned(), 1, false),
            ("b.txt".to_owned(), 1, false)
        ]
    );
    let pending = workspace.update(cx, |workspace, _| {
        std::mem::take(&mut workspace.quick_prints).len()
    });
    assert_eq!(pending, 2, "a launch for it waits for them before quitting");
}

#[gpui_kit::test]
fn the_title_and_the_tab_bar(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.title_add = Some("Work".into());
        assert_eq!(workspace.window_title(cx), "new 1 - Birchpad - Work");
        workspace.title_add = Some(String::new());
        assert_eq!(workspace.window_title(cx), "new 1 - Birchpad");
        workspace.modes.no_tab_bar = true;
        workspace.show_tabs(cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("pane-0-tab-bar").is_none(),
        "-notabbar hides the tabs"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.modes.no_tab_bar = false;
        workspace.show_tabs(cx);
    });
}

#[gpui_kit::test]
fn a_message_for_plugins_is_accepted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(
        open(&workspace, dir.path(), &["-pluginMessage=hello"], cx),
        0
    );
}

#[gpui_kit::test]
fn help_shows_the_options(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let dir = tempfile::tempdir().unwrap();
    let (workspace, cx) = open_workspace(cx);
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
    open(&workspace, dir.path(), &["--help"], cx);
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[test]
fn the_interface_language_for_this_run() {
    use birchpad::i18n::for_this_run;
    assert_eq!(for_this_run("ru"), "ru");
    assert_eq!(for_this_run("de-AT"), "de");
    assert_eq!(for_this_run("RU"), "ru");
    assert_eq!(for_this_run("fr"), "fr");
    assert_eq!(for_this_run("fr-CA"), "fr");
    // A translation Birchpad does not have: English, as Notepad++ does.
    assert_eq!(for_this_run("ja"), "en");
    assert_eq!(for_this_run("-"), "en");
}

#[gpui_kit::test]
fn full_read_only_keeps_every_document_read_only(cx: &mut TestAppContext) {
    use birchpad::app_state::AppState;
    use birchpad_commands::Invocation;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "text").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        let app = cx.global_mut::<AppState>();
        app.full_read_only = true;
        app.saving_forbidden = true;
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&path, window, cx);
        workspace.apply_full_read_only(cx);
    });
    cx.run_until_parked();
    let read_only = workspace.read_with(cx, |workspace, cx| {
        workspace
            .all_views(cx)
            .iter()
            .all(|view| view.read(cx).buffer.read(cx).requested_read_only())
    });
    assert!(read_only);
    let run = |id: &str, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.dispatch(&Invocation::new(id), window, cx)
        })
    };
    // Read-Only cannot be turned off, and nothing is saved.
    for id in [
        "edit.toggle-read-only",
        "edit.clear-read-only-all",
        "file.save",
        "file.save-as",
        "file.save-all",
        "file.save-copy-as",
    ] {
        assert!(run(id, cx).is_err(), "{id}");
    }
    // Without the options, as usual.
    cx.update(|_, cx| {
        let app = cx.global_mut::<AppState>();
        app.full_read_only = false;
        app.saving_forbidden = false;
    });
    assert!(run("edit.toggle-read-only", cx).is_ok());
}

#[gpui_kit::test]
fn full_read_only_covers_late_tabs_without_persisting_the_flag(cx: &mut TestAppContext) {
    use birchpad::app_state::AppState;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    std::fs::write(&path, "original").unwrap();
    let (w, cx) = open_workspace(cx);
    cx.update(|_, cx| cx.global_mut::<AppState>().full_read_only = true);
    w.update_in(cx, |w, window, cx| w.new_file(window, cx));
    cx.simulate_input("edit");
    w.read_with(cx, |w, cx| {
        let view = w.active_view(cx).unwrap();
        assert!(!view.read(cx).is_editable(cx));
        assert_eq!(view.read(cx).text(cx).len(), 0);
    });
    let mut s = birchpad_config::Session::new();
    s.documents.push(birchpad_config::SessionDocument {
        path: Some(path),
        ..Default::default()
    });
    s.main_view.tabs.push(Default::default());
    w.update_in(cx, |w, window, cx| w.restore_session(&s, None, window, cx));
    cx.run_until_parked();
    w.read_with(cx, |w, cx| {
        assert!(!w.active_view(cx).unwrap().read(cx).is_editable(cx));
        assert!(!w.session(false, cx).documents[0].read_only);
    });
}
