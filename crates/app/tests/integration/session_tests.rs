//! Tests of sessions: quitting with unsaved documents and getting everything back, periodic
//! backups after a crash, quitting without backups, `-nosession`, and session files.

use std::fs;
use std::path::Path;

use birchpad_commands::Invocation;
use birchpad_config::{ConfigPaths, Session, Settings, Sources, resolve};
use birchpad_core::{Range, Selection};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use serde_json::json;

use crate::workspace::{
    active_text, document_start, pane_views, panes, secondary, toggle_bookmark,
};
use birchpad::app_state::AppState;
use birchpad::editor::EditorView;
use birchpad::workspace::Workspace;

/// The application's globals, with its data in `data`.
fn set_up(cx: &mut TestAppContext, data: &Path, configure: impl FnOnce(&mut Settings)) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        let mut settings = resolve(Sources::default());
        configure(&mut settings.settings);
        let paths = ConfigPaths {
            user_data: Some(data.to_owned()),
            ..ConfigPaths::default()
        };
        cx.set_global(AppState::new(settings, paths));
        birchpad::commands::init(None, cx);
    });
}

/// A window as a launch opens it: with the last session, or "new 1".
fn launch(cx: &mut TestAppContext) -> (Entity<Workspace>, &'static mut VisualTestContext) {
    let opening = cx.update(|cx| {
        let options = gpui_kit::WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(
                gpui_kit::Bounds::maximized(None, cx),
            )),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(window, cx);
                workspace.restore_last_session(window, cx);
                workspace
            })
        })
    });
    let (window, workspace) = cx
        .foreground_executor()
        .block_test(opening)
        .expect("open test window");
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (workspace, cx)
}

fn run(workspace: &Entity<Workspace>, invocation: Invocation, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.dispatch(&invocation, window, cx).unwrap();
    });
    cx.run_until_parked();
}

fn open(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(path, window, cx);
    });
    cx.run_until_parked();
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// Text, modified flag, bookmarks, chosen language and selection of a view.
fn describe(
    view: &Entity<EditorView>,
    cx: &mut VisualTestContext,
) -> (String, bool, Vec<usize>, Option<&'static str>, Range) {
    view.read_with(cx, |view, cx| {
        let buffer = view.buffer.read(cx);
        let language = buffer.language().map(|language| language.id);
        (
            buffer.doc().text().to_string(),
            buffer.is_modified(),
            buffer.bookmark_lines(),
            language,
            view.selection.primary(),
        )
    })
}

fn backup_files(data: &Path) -> Vec<String> {
    let mut files: Vec<String> = fs::read_dir(data.join("backup"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

#[gpui_kit::test]
fn quitting_keeps_unsaved_documents_and_where_they_were(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("main.rs");
    fs::write(&file, "fn main() {\n    let x = 1;\n}\n").unwrap();
    set_up(cx, data.path(), |_| {});
    let (workspace, first) = launch(cx);

    // An untitled draft in Python, and a file with unsaved changes, a bookmark, a collapsed
    // fold and a caret, also shown in the second view.
    first.simulate_input("draft = 1");
    run(
        &workspace,
        Invocation::with_args("language.set", json!({ "language": "python" })),
        first,
    );
    open(&workspace, &file, first);
    first.simulate_keystrokes(document_start());
    first.simulate_input("// edit\n");
    first.simulate_keystrokes(&format!("down {}", toggle_bookmark()));
    run(&workspace, Invocation::new("view.fold-all"), first);
    let edited = pane_views(&workspace, 0, first)[1].clone();
    edited.update(first, |view, cx| {
        view.selection = Selection::single(Range::new(9, 11));
        cx.notify();
    });
    run(
        &workspace,
        Invocation::new("view.clone-to-other-view"),
        first,
    );
    let before = describe(&edited, first);
    let collapsed = edited.read_with(first, |view, cx| view.collapsed_lines(cx));
    assert_eq!(collapsed, [1]);

    // Quitting does not ask: the unsaved text goes to backup copies.
    workspace.update_in(first, |workspace, window, cx| {
        assert!(workspace.can_quit_now(cx));
        drop(workspace.prepare_to_quit(window, cx));
    });
    assert!(!first.has_pending_prompt());
    assert_eq!(backup_files(data.path()).len(), 2);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "fn main() {\n    let x = 1;\n}\n"
    );

    // The next launch puts everything back.
    let (workspace, second) = launch(cx);
    second.run_until_parked();
    assert_eq!(
        panes(&workspace, second),
        ([names(&["new 1", "main.rs"]), names(&["main.rs"])], 1)
    );
    let [draft, restored] = [0, 1].map(|index| pane_views(&workspace, 0, second)[index].clone());
    let (text, modified, _, language, _) = describe(&draft, second);
    assert_eq!(
        (text.as_str(), modified, language),
        ("draft = 1", true, Some("python"))
    );
    assert_eq!(describe(&restored, second), before);
    let collapsed = restored.read_with(second, |view, cx| view.collapsed_lines(cx));
    assert_eq!(collapsed, [1], "the fold stays collapsed once parsed");
    let clone = pane_views(&workspace, 1, second)[0].clone();
    let same_buffer = clone.read_with(second, |clone, cx| clone.buffer == restored.read(cx).buffer);
    assert!(same_buffer, "the clone is a view of the same document");
}

#[gpui_kit::test]
fn backups_after_a_crash_write_only_what_changed(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |_| {});
    let (workspace, first) = launch(cx);
    let snapshot = |cx: &mut VisualTestContext| {
        let writing = workspace.update(cx, |workspace, cx| workspace.write_snapshot_later(cx));
        cx.run_until_parked();
        drop(writing);
        cx.run_until_parked();
    };
    first.simulate_input("one");
    snapshot(first);
    let files = backup_files(data.path());
    assert_eq!(files.len(), 1);
    let backup = data.path().join("backup").join(&files[0]);
    assert_eq!(fs::read_to_string(&backup).unwrap(), "one");

    // Unchanged: nothing is written again.
    fs::remove_file(&backup).unwrap();
    fs::remove_file(data.path().join("session.toml")).unwrap();
    snapshot(first);
    assert!(!backup.exists() && !data.path().join("session.toml").exists());

    first.simulate_input(" two");
    snapshot(first);
    assert_eq!(fs::read_to_string(&backup).unwrap(), "one two");

    // The process dies without quitting: the last backup comes back.
    let (workspace, second) = launch(cx);
    assert_eq!(panes(&workspace, second).0[0], names(&["new 1"]));
    assert_eq!(active_text(&workspace, second), "one two");
}

#[gpui_kit::test]
fn without_backups_quitting_asks_and_remembers_the_files(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("notes.txt");
    fs::write(&file, "notes").unwrap();
    set_up(cx, data.path(), |settings| {
        settings.session.backup_unsaved = false;
    });
    let (workspace, first) = launch(cx);
    first.simulate_input("draft");
    open(&workspace, &file, first);
    first.simulate_keystrokes("end");
    first.simulate_input("!");

    let quitting = workspace.update_in(first, |workspace, window, cx| {
        assert!(!workspace.can_quit_now(cx));
        workspace.prepare_to_quit(window, cx)
    });
    first.run_until_parked();
    for _ in 0..2 {
        assert!(first.has_pending_prompt());
        first.simulate_prompt_answer("Don't Save");
        first.run_until_parked();
    }
    drop(quitting);
    assert!(backup_files(data.path()).is_empty());

    // The file reopens as it is on disk, at the caret; the untitled draft is gone.
    let (workspace, second) = launch(cx);
    assert_eq!(panes(&workspace, second).0[0], names(&["notes.txt"]));
    let view = pane_views(&workspace, 0, second)[0].clone();
    let (text, modified, _, _, caret) = describe(&view, second);
    assert_eq!(
        (text.as_str(), modified, caret),
        ("notes", false, Range::point(5))
    );
}

#[gpui_kit::test]
fn no_session_neither_restores_nor_saves(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("a.txt");
    fs::write(&file, "a").unwrap();
    let mut session = Session::new();
    session.documents.push(birchpad_config::SessionDocument {
        path: Some(file.clone()),
        ..Default::default()
    });
    session
        .main_view
        .tabs
        .push(birchpad_config::SessionTab::default());
    session.save(&data.path().join("session.toml")).unwrap();
    let saved = fs::read_to_string(data.path().join("session.toml")).unwrap();

    set_up(cx, data.path(), |_| {});
    cx.update(|cx| cx.global_mut::<AppState>().no_session = true);
    let (workspace, first) = launch(cx);
    assert_eq!(panes(&workspace, first).0[0], names(&["new 1"]));
    first.simulate_input("text");
    let quitting = workspace.update_in(first, |workspace, window, cx| {
        workspace.prepare_to_quit(window, cx)
    });
    first.run_until_parked();
    assert!(first.has_pending_prompt(), "nothing is backed up");
    first.simulate_prompt_answer("Don't Save");
    first.run_until_parked();
    drop(quitting);
    assert_eq!(
        fs::read_to_string(data.path().join("session.toml")).unwrap(),
        saved
    );
}

#[gpui_kit::test]
fn session_files_open_alongside(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("b.txt");
    fs::write(&file, "line one\nline two\n").unwrap();
    let npp_backup = data.path().join("new 2@2024-01-01_120000");
    fs::write(&npp_backup, "from Notepad++").unwrap();
    let xml = format!(
        r#"<NotepadPlus><Session activeView="0">
            <mainView activeIndex="0">
                <File startPos="9" endPos="13" firstVisibleLine="0" xOffset="0" lang="Normal text" filename="{}" backupFilePath="">
                    <Mark line="1" />
                </File>
                <File startPos="0" endPos="0" lang="Normal text" filename="new 2" backupFilePath="{}" />
            </mainView>
            <subView activeIndex="0" />
        </Session></NotepadPlus>"#,
        file.display(),
        npp_backup.display()
    );
    let npp_session = data.path().join("session.xml");
    fs::write(&npp_session, xml).unwrap();
    set_up(cx, data.path(), |_| {});
    let (workspace, first) = launch(cx);
    workspace.update_in(first, |workspace, window, cx| {
        workspace
            .load_session_file(&npp_session, window, cx)
            .unwrap();
    });
    first.run_until_parked();
    assert_eq!(
        panes(&workspace, first).0[0],
        names(&["new 1", "b.txt", "new 2"])
    );
    let views = pane_views(&workspace, 0, first);
    let (_, _, bookmarks, _, selection) = describe(&views[1], first);
    assert_eq!((bookmarks, selection), (vec![1], Range::new(9, 13)));
    let (text, modified, ..) = describe(&views[2], first);
    assert_eq!((text.as_str(), modified), ("from Notepad++", true));

    // Save Session writes the files only; loading it into the next run opens them.
    let session = workspace.read_with(first, |workspace, cx| workspace.session(false, cx));
    assert_eq!(
        session.documents.len(),
        1,
        "untitled documents are left out"
    );
    let saved = data.path().join("saved.toml");
    birchpad_config::write_private(&saved, session.to_toml().as_bytes()).unwrap();
    first.simulate_keystrokes(&secondary("n"));
    workspace.update_in(first, |workspace, window, cx| {
        workspace.load_session_file(&saved, window, cx).unwrap();
    });
    assert_eq!(
        panes(&workspace, first).0[0].len(),
        4,
        "an open file is not opened twice"
    );
}

#[gpui_kit::test]
fn sessions_that_cannot_be_used_say_why(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let kept = data.path().join("kept.txt");
    fs::write(&kept, "kept").unwrap();
    set_up(cx, data.path(), |_| {});
    let (workspace, cx) = launch(cx);
    let load = |path: &Path, cx: &mut VisualTestContext| {
        let result = workspace.update_in(cx, |workspace, window, cx| {
            workspace.load_session_file(path, window, cx)
        });
        cx.run_until_parked();
        result
    };
    // No file, and a file that is no session.
    assert!(load(&data.path().join("missing.toml"), cx).is_err());
    let garbage = data.path().join("garbage.toml");
    fs::write(&garbage, "documents = [[[").unwrap();
    assert!(load(&garbage, cx).is_err());
    assert_eq!(panes(&workspace, cx).0[0], names(&["new 1"]));

    // A session of files that are gone opens nothing and says so.
    let gone = data.path().join("gone.txt");
    fs::write(&gone, "gone").unwrap();
    open(&workspace, &gone, cx);
    let session = workspace.read_with(cx, |workspace, cx| workspace.session(false, cx));
    let saved = data.path().join("gone.toml");
    birchpad_config::write_private(&saved, session.to_toml().as_bytes()).unwrap();
    run(&workspace, Invocation::new("file.close"), cx);
    fs::remove_file(&gone).unwrap();
    let error = load(&saved, cx).unwrap_err();
    assert!(error.to_string().contains("gone.toml"), "{error}");
    assert_eq!(panes(&workspace, cx).0[0], names(&["new 1"]));

    // One gone and one there: the one there opens.
    fs::write(&gone, "gone").unwrap();
    open(&workspace, &gone, cx);
    open(&workspace, &kept, cx);
    let session = workspace.read_with(cx, |workspace, cx| workspace.session(false, cx));
    birchpad_config::write_private(&saved, session.to_toml().as_bytes()).unwrap();
    run(&workspace, Invocation::new("file.close"), cx);
    run(&workspace, Invocation::new("file.close"), cx);
    fs::remove_file(&gone).unwrap();
    load(&saved, cx).unwrap();
    assert_eq!(panes(&workspace, cx).0[0], names(&["new 1", "kept.txt"]));
}

#[gpui_kit::test]
fn a_lost_backup_falls_back_to_the_file(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("notes.txt");
    fs::write(&file, "on disk").unwrap();
    set_up(cx, data.path(), |_| {});
    let (workspace, first) = launch(cx);
    first.simulate_input("lost draft");
    open(&workspace, &file, first);
    first.simulate_input("unsaved ");
    workspace.update_in(first, |workspace, window, cx| {
        drop(workspace.prepare_to_quit(window, cx));
    });
    first.run_until_parked();
    assert_eq!(backup_files(data.path()).len(), 2);
    // The backups are deleted (cleaned up, or a broken disk) before the next launch.
    fs::remove_dir_all(data.path().join("backup")).unwrap();

    let (workspace, second) = launch(cx);
    let tabs = panes(&workspace, second).0[0].clone();
    assert!(tabs.contains(&"notes.txt".to_owned()), "{tabs:?}");
    let views = pane_views(&workspace, 0, second);
    let notes = views
        .iter()
        .find(|view| {
            view.read_with(second, |view, cx| {
                view.buffer.read(cx).display_name() == "notes.txt"
            })
        })
        .unwrap()
        .clone();
    let (text, modified, ..) = describe(&notes, second);
    assert_eq!(
        (text.as_str(), modified),
        ("on disk", false),
        "the file as it is"
    );
    assert!(
        !views
            .iter()
            .any(|view| describe(view, second).0 == "lost draft"),
        "the draft is gone with its backup"
    );
}

#[gpui_kit::test]
fn backups_are_written_on_their_interval(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |settings| {
        settings.session.backup_interval_seconds = 5;
    });
    let (workspace, first) = launch(cx);
    workspace.update(first, |workspace, cx| workspace.start_backups(cx));
    first.simulate_input("typed");
    first
        .executor()
        .advance_clock(std::time::Duration::from_secs(4));
    first.run_until_parked();
    assert!(backup_files(data.path()).is_empty(), "not yet");
    first
        .executor()
        .advance_clock(std::time::Duration::from_secs(2));
    first.run_until_parked();
    assert_eq!(backup_files(data.path()).len(), 1);

    // Without backups of unsaved changes, there is no timer.
    let other = tempfile::tempdir().unwrap();
    set_up(cx, other.path(), |settings| {
        settings.session.backup_unsaved = false;
    });
    let (workspace, second) = launch(cx);
    workspace.update(second, |workspace, cx| workspace.start_backups(cx));
    second.simulate_input("typed");
    second
        .executor()
        .advance_clock(std::time::Duration::from_secs(60));
    second.run_until_parked();
    assert!(backup_files(other.path()).is_empty());
}

#[gpui_kit::test]
fn a_failed_final_backup_blocks_exit_and_can_be_retried(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |_| {});
    let (workspace, ctx) = launch(cx);
    ctx.simulate_input("must survive");
    let blocker = data.path().join("backup");
    fs::write(&blocker, "file").unwrap();
    let attempt = |ctx: &mut VisualTestContext| {
        let ready = workspace.update_in(ctx, |w, window, cx| w.prepare_to_quit(window, cx));
        ctx.run_until_parked();
        ctx.cx.foreground_executor().block_test(ready)
    };
    assert!(!attempt(ctx));
    assert!(!birchpad_ui::take_errors().is_empty());
    assert_eq!(active_text(&workspace, ctx), "must survive");
    fs::remove_file(blocker).unwrap();
    let temporary = data.path().join("session.toml.tmp");
    fs::create_dir(&temporary).unwrap();
    assert!(!attempt(ctx));
    assert!(!data.path().join("session.toml").exists());
    fs::remove_dir(temporary).unwrap();
    assert!(attempt(ctx));
    assert_eq!(backup_files(data.path()).len(), 1);
}

#[gpui_kit::test]
fn final_flush_orders_a_pending_write_before_new_edits(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |_| {});
    let (w, ctx) = launch(cx);
    ctx.simulate_input("A");
    // Keep the worker from running until the final synchronous flush has
    // completed. The pending snapshot must never publish A after AB.
    let pending = w.update_in(ctx, |w, window, cx| {
        let pending = w.write_snapshot_later(cx);
        w.dispatch(
            &Invocation::with_args("edit.insert-text", json!({"text":"B"})),
            window,
            cx,
        )
        .unwrap();
        w.save_session_for_quit(cx).unwrap();
        pending
    });
    ctx.run_until_parked();
    drop(pending);
    let files = backup_files(data.path());
    assert_eq!(files.len(), 1);
    assert_eq!(
        fs::read_to_string(data.path().join("backup").join(&files[0])).unwrap(),
        "AB"
    );
}

#[gpui_kit::test]
fn continued_work_after_a_prepared_restart_is_saved_again(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |_| {});
    let (w, ctx) = launch(cx);
    ctx.simulate_input("before");
    w.update(ctx, |w, cx| w.save_session_for_quit(cx).unwrap());
    ctx.simulate_input(" after");
    w.update(ctx, |w, cx| w.save_session_for_quit(cx).unwrap());
    let (next, ctx) = launch(cx);
    assert_eq!(active_text(&next, ctx), "before after");
}

#[gpui_kit::test]
fn internal_backups_keep_leading_feff_as_content(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |_| {});
    let (w, ctx) = launch(cx);
    ctx.simulate_input("\u{feff}\u{feff}note");
    w.update(ctx, |w, cx| w.save_session_for_quit(cx).unwrap());
    let (next, ctx) = launch(cx);
    assert_eq!(active_text(&next, ctx), "\u{feff}\u{feff}note");
}

#[gpui_kit::test]
fn backup_preferences_reschedule_the_live_timer(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    set_up(cx, data.path(), |s| s.session.backup_interval_seconds = 60);
    let (w, ctx) = launch(cx);
    w.update(ctx, |w, cx| w.start_backups(cx));
    ctx.simulate_input("draft");
    let change = |ctx: &mut VisualTestContext, on: bool, seconds: u32| {
        ctx.update(|_, cx| {
            let session = &mut cx.global_mut::<AppState>().settings.session;
            session.backup_unsaved = on;
            session.backup_interval_seconds = seconds;
        });
        ctx.run_until_parked();
    };
    change(ctx, false, 60);
    ctx.executor()
        .advance_clock(std::time::Duration::from_secs(61));
    ctx.run_until_parked();
    assert!(backup_files(data.path()).is_empty());
    change(ctx, true, 60);
    change(ctx, true, 1);
    ctx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    ctx.run_until_parked();
    assert_eq!(backup_files(data.path()).len(), 1);
}
