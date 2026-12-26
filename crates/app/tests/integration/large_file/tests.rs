use birchpad::large_file::OPENED;
use birchpad_commands::Invocation;
use gpui_kit::{TestAppContext, component::WindowExt as _};
use serde_json::json;

use crate::workspace::{active_text, open_workspace, secondary, tab_names};

fn open_log(
    workspace: &gpui_kit::Entity<birchpad::workspace::Workspace>,
    path: &std::path::Path,
    cx: &mut gpui_kit::VisualTestContext,
) {
    workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(
            &Invocation::with_args("file.open-large", json!({"path":path})),
            window,
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn save_all_reserves_the_chosen_file_and_its_backup_until_the_write_finishes(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("trace.log");
    let backup = dir.path().join("trace.log.bak");
    let alias = dir.path().join("alias");
    std::fs::write(&target, "original").unwrap();
    std::fs::write(&backup, "previous").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .files
            .backup_on_save = birchpad_config::BackupOnSave::Simple;
    });
    cx.simulate_input("new");
    let release = workspace.update_in(cx, |ws, window, cx| {
        let release = ws.pause_next_save();
        ws.dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
        release
    });
    cx.run_until_parked();
    let chosen = target.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen));
    cx.run_until_parked();
    for path in [&target, &alias, &backup] {
        open_log(&workspace, path, cx);
        assert_eq!(tab_names(&workspace, cx).len(), 1);
        assert_eq!(active_text(&workspace, cx), "new");
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), "previous");
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(target).unwrap(), "new");
    open_log(&workspace, &backup, cx);
    assert_eq!(active_text(&workspace, cx), "original");
}

#[gpui_kit::test]
fn a_save_rechecks_a_backup_relinked_to_a_newly_opened_log(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let edit = dir.path().join("edit.txt");
    let log = dir.path().join("current.log");
    std::fs::write(&edit, "original").unwrap();
    std::fs::write(&log, "protected").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .files
            .backup_on_save = birchpad_config::BackupOnSave::Simple;
    });
    workspace.update_in(cx, |ws, window, cx| ws.open_path(&edit, window, cx));
    cx.run_until_parked();
    cx.simulate_input("new ");
    let release = workspace.update_in(cx, |ws, window, cx| {
        let release = ws.pause_next_save();
        ws.dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
        release
    });
    cx.run_until_parked();
    open_log(&workspace, &log, cx);
    assert_eq!(active_text(&workspace, cx), "protected");
    std::fs::hard_link(&log, dir.path().join("edit.txt.bak")).unwrap();
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "protected");
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "original");
    assert!(workspace.read_with(cx, |ws, cx| ws.has_unsaved_changes(cx)));
}

#[gpui_kit::test]
fn refresh_cannot_adopt_a_pending_save_and_a_rejected_save_releases_the_path(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let edit = dir.path().join("edit.txt");
    let log = dir.path().join("current.log");
    std::fs::write(&edit, "original").unwrap();
    std::fs::write(&log, "old").unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |ws, window, cx| ws.open_path(&edit, window, cx));
    cx.run_until_parked();
    cx.simulate_input("new ");
    open_log(&workspace, &log, cx);
    let viewer = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    let release = workspace.update_in(cx, |ws, window, cx| {
        let release = ws.pause_next_save();
        ws.dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
        release
    });
    cx.run_until_parked();
    std::fs::rename(&log, dir.path().join("old.log")).unwrap();
    std::fs::hard_link(&edit, &log).unwrap();
    viewer.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    assert_eq!(
        viewer.read_with(cx, |v, _| v.notice().map(str::to_owned)),
        Some(birchpad_i18n::t!("large-file.saving"))
    );
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&edit).unwrap(), "original");
    viewer.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    open_log(&workspace, &log, cx);
    assert_eq!(active_text(&workspace, cx), "original");
}

#[gpui_kit::test]
fn log_refresh_protects_a_save_target_even_when_the_editor_opened_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let edit = dir.path().join("edit.txt");
    let log = dir.path().join("current.log");
    std::fs::write(&edit, "original").unwrap();
    std::fs::write(&log, "old").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .files
            .backup_on_save = birchpad_config::BackupOnSave::Simple;
    });
    workspace.update_in(cx, |ws, window, cx| ws.open_path(&edit, window, cx));
    cx.run_until_parked();
    cx.simulate_input("new ");
    open_log(&workspace, &log, cx);
    std::fs::rename(&log, dir.path().join("old.log")).unwrap();
    std::fs::hard_link(&edit, &log).unwrap();
    let viewer = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    viewer.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "original");
    workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(log).unwrap(), "original");
    assert!(!dir.path().join("edit.txt.bak").exists());
    assert_eq!(active_text(&workspace, cx), "new original");
    assert!(workspace.read_with(cx, |ws, cx| ws.has_unsaved_changes(cx)));
}

#[gpui_kit::test]
fn log_export_and_save_copy_from_a_neighbor_cannot_overwrite_the_source_or_an_alias(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.html");
    let alias = dir.path().join("alias.html");
    std::fs::write(&path, "original").unwrap();
    std::fs::hard_link(&path, &alias).unwrap();
    let (workspace, cx) = open_workspace(cx);
    open_log(&workspace, &path, cx);
    workspace.update_in(cx, |ws, window, cx| ws.new_file(window, cx));
    cx.simulate_input("neighbor");
    let export = |target: &std::path::Path, cx: &mut gpui_kit::VisualTestContext| {
        workspace.update_in(cx, |ws, window, cx| {
            ws.dispatch(
                &Invocation::with_args("file.export-html", json!({"path":target})),
                window,
                cx,
            )
            .unwrap();
        });
        cx.run_until_parked();
    };
    for target in [&path, &alias] {
        export(target, cx);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    }
    std::fs::rename(&path, dir.path().join("previous.html")).unwrap();
    std::fs::write(&path, "replacement").unwrap();
    for target in [&path, &alias] {
        export(target, cx);
        let refused = workspace.update_in(cx, |ws, window, cx| {
            let view = ws.active_view(cx).unwrap();
            ws.write_copy(&view, target, window, cx)
        });
        assert!(refused.is_err());
        assert_eq!(std::fs::read_to_string(&alias).unwrap(), "original");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement");
    }
}

#[gpui_kit::test]
fn log_output_requires_a_print_selection_and_rejects_html(cx: &mut TestAppContext) {
    use birchpad::print::{PrintSource, active_html};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.html");
    std::fs::write(&path, format!("{}needle", "line\n".repeat(30_000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    open_log(&workspace, &path, cx);
    workspace.update(cx, |ws, cx| {
        assert!(PrintSource::active(ws, cx).is_err());
        let view = ws.active_view(cx).unwrap();
        view.update(cx, |v, cx| v.select_range(5..9, cx));
        let source = PrintSource::active(ws, cx).unwrap();
        assert_eq!(source.text, "line");
        assert_eq!(source.first_line, Some(2));
        assert!(active_html(ws, false, cx).is_err());
    });
}

#[gpui_kit::test]
fn selection_beyond_the_index_prints_without_inventing_line_numbers(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.log");
    std::fs::write(&path, format!("{}\n", "x".repeat(1023)).repeat(9000)).unwrap();
    let (workspace, cx) = open_workspace(cx);
    let _gate = workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(
            &Invocation::with_args("file.open-large", json!({"path":path})),
            window,
            cx,
        )
        .unwrap();
        let log = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
        log.update(cx, |log, _| log.pause_after_index_prefix())
    });
    cx.run_until_parked();
    workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(&Invocation::new("cursor.document-end"), window, cx)
            .unwrap();
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| {
        ws.active_view(cx)
            .unwrap()
            .update(cx, |v, cx| v.select_range(0..5, cx));
        let source = birchpad::print::PrintSource::active(ws, cx).unwrap();
        assert_eq!(source.text, "xxxxx");
        assert_eq!(source.first_line, None);
        let mut setup = birchpad::print::page_setup(cx);
        setup.line_numbers = true;
        assert_eq!(source.paginate(&setup).number_width, 0);
    });
}

#[gpui_kit::test]
fn log_document_end_reaches_eof_in_one_motion(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (workspace, cx) = open_workspace(cx);
    for (i, text) in [
        "one\ntwo\nlast".to_owned(),
        "one\r\ntwo\r\n".to_owned(),
        format!("{}終", "x".repeat(150_000)),
    ]
    .iter()
    .enumerate()
    {
        let path = dir.path().join(format!("{i}.log"));
        std::fs::write(&path, text).unwrap();
        open_log(&workspace, &path, cx);
        workspace.update_in(cx, |ws, window, cx| {
            ws.dispatch(&Invocation::new("cursor.document-end"), window, cx)
                .unwrap();
        });
        cx.run_until_parked();
        let page = active_text(&workspace, cx);
        assert!(text.ends_with(&page) && !page.is_empty());
        workspace.read_with(cx, |ws, cx| {
            let view = ws.active_view(cx).unwrap();
            let caret = view.read(cx).selection.primary();
            assert!(caret.is_empty());
            assert_eq!(caret.head, page.len());
        });
    }
}

#[gpui_kit::test]
fn opening_another_file_keeps_the_pending_log_out_of_backups(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pending.log");
    let other = directory.path().join("other.txt");
    std::fs::write(&path, "sensitive").unwrap();
    std::fs::write(&other, "ordinary").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        let state = cx.global_mut::<birchpad::app_state::AppState>();
        state.paths.user_data = Some(directory.path().to_owned());
        state.settings.session.remember = true;
    });
    cx.simulate_keystrokes("x");
    let log = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        let log = workspace.active_view(cx).unwrap().read(cx).buffer.clone();
        workspace.open_path(&other, window, cx);
        log
    });
    cx.run_until_parked();
    assert_eq!(
        tab_names(&workspace, cx),
        ["new 1", "pending.log", "other.txt"]
    );
    workspace.update_in(cx, |workspace, _, cx| {
        workspace.write_snapshot_now(cx).unwrap();
        assert!(
            workspace.all_views(cx)[0]
                .read(cx)
                .buffer
                .read(cx)
                .backup
                .is_some()
        );
        assert!(log.read(cx).backup.is_none());
    });
}

#[gpui_kit::test]
fn a_save_during_log_loading_keeps_the_identity_after_rotation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    let log = dir.path().join("history.log");
    let backup = dir.path().join("a.txt.bak");
    std::fs::write(&path, "original").unwrap();
    std::fs::write(&log, "history").unwrap();
    std::fs::hard_link(&log, &backup).unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .files
            .backup_on_save = birchpad_config::BackupOnSave::Simple;
    });
    workspace.update_in(cx, |ws, window, cx| ws.open_path(&path, window, cx));
    cx.run_until_parked();
    cx.simulate_input("new ");
    let (mut ready, deliver) = workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(
            &Invocation::with_args("file.open-large", json!({"path":log})),
            window,
            cx,
        )
        .unwrap();
        let viewer = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
        viewer.update(cx, |v, _| v.hold_next_delivery())
    });
    cx.run_until_parked();
    assert_eq!(ready.try_recv().unwrap(), Some(true));
    let save = workspace.update_in(cx, |ws, window, cx| {
        let save = ws.pause_next_save();
        ws.dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
        save
    });
    cx.run_until_parked();
    deliver.send(()).unwrap();
    cx.run_until_parked();
    std::fs::rename(&log, dir.path().join("old")).unwrap();
    std::fs::write(&log, "replacement").unwrap();
    save.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "history");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
    assert_eq!(active_text(&workspace, cx), "new original");
}

#[gpui_kit::test]
fn save_all_preserves_a_log_at_the_backup_destination(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    let log = directory.path().join("history.log");
    std::fs::write(&path, "original").unwrap();
    std::fs::write(&log, "history").unwrap();
    std::fs::hard_link(&log, directory.path().join("a.txt.bak")).unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .files
            .backup_on_save = birchpad_config::BackupOnSave::Simple;
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&path, window, cx)
    });
    cx.run_until_parked();
    cx.simulate_input("new ");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":log})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    for rotated in [false, true] {
        if rotated {
            std::fs::rename(&log, directory.path().join("previous.log")).unwrap();
            std::fs::write(&log, "replacement").unwrap();
        }
        workspace.update_in(cx, |workspace, window, cx| {
            workspace
                .dispatch(&Invocation::new("file.save-all"), window, cx)
                .unwrap();
        });
        cx.run_until_parked();
        let backup = directory.path().join("a.txt.bak");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), "history");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(active_text(&workspace, cx), "new original");
    }
}

#[gpui_kit::test]
fn save_all_cannot_overwrite_an_open_log_from_another_tab(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("target.log");
    std::fs::write(&path, "original").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("x");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path": path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
    });
    cx.run_until_parked();
    let chosen = directory.path().join("alias.log");
    std::fs::hard_link(&path, &chosen).unwrap();
    cx.simulate_new_path_selection(move |_| Some(chosen));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    assert_eq!(active_text(&workspace, cx), "x");
    workspace.read_with(cx, |workspace, cx| {
        assert!(
            workspace
                .active_view(cx)
                .unwrap()
                .read(cx)
                .buffer
                .read(cx)
                .is_modified()
        );
    });
}

#[gpui_kit::test]
fn the_index_preserves_the_reading_anchor_and_rejects_late_progress(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("numbered.log");
    let row = format!("{}\r\n", "x".repeat(1022));
    std::fs::write(&path, row.repeat(9000)).unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("neighbor");
    let (viewer, view, release) = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        let viewer = OPENED.with(|opened| opened.borrow().as_ref().unwrap().upgrade().unwrap());
        let release = viewer.update(cx, |viewer, _| viewer.pause_after_index_prefix());
        (viewer, workspace.active_view(cx).unwrap(), release)
    });
    cx.run_until_parked();
    let window = |cx: &mut gpui_kit::VisualTestContext| {
        view.read_with(cx, |view, cx| view.buffer.read(cx).log_window().unwrap())
    };
    assert_eq!(window(cx).available, 8193);
    let jump = |cx: &mut gpui_kit::VisualTestContext| {
        cx.simulate_keystrokes(&secondary("g"));
        cx.simulate_input("9000");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    jump(cx);
    assert_eq!(window(cx).first_line, Some(1));
    viewer.read_with(cx, |v, _| {
        assert_eq!(
            v.notice(),
            Some(birchpad_i18n::t!("large-file.not-indexed").as_str())
        )
    });
    view.update(cx, |view, cx| {
        view.select_range(10240..10245, cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| view.scroll_by(7., gpui_kit::px(0.), cx));
    cx.run_until_parked();
    let anchor = |cx: &mut gpui_kit::VisualTestContext| {
        view.read_with(cx, |view, _| (view.scroll_top, view.selection.primary()))
    };
    let before = anchor(cx);
    assert!(before.0 > 0.);
    assert_eq!(before.1.from(), 10240);
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(window(cx).available, 9001);
    assert_eq!(anchor(cx), before);
    jump(cx);
    assert_eq!(window(cx).first_line, Some(9000));
    for cancel in [true, false] {
        let gate = workspace.update_in(cx, |workspace, window, cx| {
            workspace
                .dispatch(&Invocation::new("file.reload"), window, cx)
                .unwrap();
            viewer.update(cx, |viewer, _| viewer.pause_after_index_prefix())
        });
        cx.run_until_parked();
        assert_eq!(window(cx).available, 8193);
        if cancel {
            viewer.update(cx, |viewer, cx| viewer.cancel_index(cx));
        } else {
            std::fs::write(&path, "fresh").unwrap();
            workspace.update_in(cx, |workspace, window, cx| {
                workspace
                    .dispatch(&Invocation::new("file.reload"), window, cx)
                    .unwrap();
            });
        }
        gate.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(window(cx).available, if cancel { 8193 } else { 1 });
    }
    assert_eq!(active_text(&workspace, cx), "fresh");
}

#[gpui_kit::test]
fn wheel_crosses_the_fragment_boundary_and_horizontal_drag_stays_on_the_row(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{
        Modifiers, MouseButton, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px,
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.log");
    let text = format!("{}{}tail", "x\n".repeat(65536), "a".repeat(200000));
    std::fs::write(&path, text).unwrap();
    let (workspace, cx) = open_workspace(cx);
    let view = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        workspace.active_view(cx).unwrap()
    });
    cx.run_until_parked();
    let center = view.read_with(cx, |view, _| view.layout().unwrap().text_bounds.center());
    cx.simulate_event(ScrollEvent {
        position: center,
        delta: ScrollDelta::Lines(point(0., -65536.)),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("aaaa"));
    let (grab, end) = view.read_with(cx, |view, _| {
        let bar = view.layout().unwrap().horizontal_bar.as_ref().unwrap();
        (
            bar.thumb.center(),
            point(bar.track.right() - px(1.), bar.thumb.center().y),
        )
    });
    cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).ends_with("tail"));
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.buffer.read(cx).log_window().unwrap().first_line,
            Some(65537)
        )
    });
}

#[gpui_kit::test]
fn dragging_past_one_huge_middle_row_works_both_ways(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton, point, px};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("middle.log");
    std::fs::write(&path, format!("head\n{}\ntail", "a".repeat(200000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    let view = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        workspace.active_view(cx).unwrap()
    });
    cx.run_until_parked();
    for (down, expected) in [(true, "tail"), (false, "head")] {
        let (grab, end) = view.read_with(cx, |view, _| {
            let bar = view.layout().unwrap().vertical_bar.as_ref().unwrap();
            let y = if down {
                bar.track.bottom() - px(1.)
            } else {
                bar.track.top() + px(1.)
            };
            (bar.thumb.center(), point(bar.thumb.center().x, y))
        });
        cx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(active_text(&workspace, cx), expected);
    }
}

#[gpui_kit::test]
fn closing_an_indexing_tab_drops_its_pending_progress(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pending.log");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(10 << 20)
        .unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("keep");
    let release = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        let viewer = OPENED.with(|opened| opened.borrow().as_ref().unwrap().upgrade().unwrap());
        viewer.update(cx, |viewer, _| viewer.pause_after_index_prefix())
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&secondary("w"));
    cx.run_until_parked();
    release.send(()).unwrap();
    cx.run_until_parked();
    OPENED.with(|opened| assert!(opened.borrow().as_ref().unwrap().upgrade().is_none()));
    assert_eq!(active_text(&workspace, cx), "keep");
}

#[gpui_kit::test]
fn go_to_reaches_a_line_beyond_the_current_fragment(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("numbered.log");
    std::fs::write(&path, format!("{}destination", "example\r\n".repeat(20000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&secondary("g"));
    cx.simulate_input("20001");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("destination"));
}

#[gpui_kit::test]
fn pending_reads_cannot_replace_the_refreshed_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.log");
    std::fs::write(&path, "original").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let published = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let events = published.clone();
    let (_subscription, (mut ready, release)) = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        let buffer = workspace.active_view(cx).unwrap().read(cx).buffer.clone();
        let subscription = cx.subscribe(&buffer, move |_, buffer, event, cx| {
            if matches!(event, birchpad::buffer::BufferEvent::Reloaded { .. }) {
                events
                    .borrow_mut()
                    .push(buffer.read(cx).doc().text().to_string());
            }
        });
        let viewer = OPENED.with(|opened| opened.borrow().as_ref().unwrap().upgrade().unwrap());
        (
            subscription,
            viewer.update(cx, |viewer, _| viewer.hold_next_delivery()),
        )
    });
    cx.run_until_parked();
    assert_eq!(ready.try_recv().unwrap(), Some(true));
    workspace.update_in(cx, |workspace, window, cx| {
        // Hold foreground delivery until both the file and request are superseded.
        std::fs::write(&path, "replacement").unwrap();
        for _ in 0..10 {
            workspace
                .dispatch(&Invocation::new("file.reload"), window, cx)
                .unwrap();
        }
    });
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(*published.borrow(), ["replacement"]);
    assert_eq!(active_text(&workspace, cx), "replacement");
}

#[gpui_kit::test]
fn a_queued_jump_does_not_hide_a_detected_source_error(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.log");
    let away = dir.path().join("away.log");
    std::fs::write(&path, "original").unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    let viewer = OPENED.with(|opened| opened.borrow().as_ref().unwrap().upgrade().unwrap());
    let (mut ready, release) = viewer.update_in(cx, |viewer, window, cx| {
        viewer.jump_field().update(cx, |input, cx| {
            input.set_value("0", window, cx);
            input.focus(window, cx);
        });
        viewer.hold_next_delivery()
    });
    std::fs::rename(&path, &away).unwrap();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(ready.try_recv().unwrap(), Some(false));
    std::fs::rename(away, &path).unwrap();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "");
    viewer.read_with(cx, |viewer, _| assert!(viewer.notice().is_some()));
}

#[gpui_kit::test]
fn changed_log_disables_navigation_until_a_successful_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.log");
    std::fs::write(&path, "old").unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    let viewer = OPENED.with(|opened| opened.borrow().as_ref().unwrap().upgrade().unwrap());
    assert_eq!(active_text(&workspace, cx), "old");
    std::fs::write(&path, "old plus more").unwrap();
    viewer.update_in(cx, |viewer, window, cx| {
        viewer.jump_field().update(cx, |input, cx| {
            input.set_value("0", window, cx);
            input.focus(window, cx);
        });
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "");
    let warning = viewer.read_with(cx, |viewer, _| viewer.notice().unwrap().to_owned());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    viewer.read_with(cx, |viewer, _| {
        assert_eq!(viewer.notice(), Some(warning.as_str()))
    });
    std::fs::remove_file(&path).unwrap();
    for expected in ["", "fresh"] {
        if !expected.is_empty() {
            std::fs::write(&path, expected).unwrap();
        }
        workspace.update_in(cx, |workspace, window, cx| {
            workspace
                .dispatch(&Invocation::new("file.reload"), window, cx)
                .unwrap();
        });
        cx.run_until_parked();
        assert_eq!(tab_names(&workspace, cx), ["new 1", "live.log"]);
        assert_eq!(active_text(&workspace, cx), expected);
        viewer.read_with(cx, |viewer, _| {
            assert_eq!(viewer.notice().is_some(), expected.is_empty())
        });
    }
}

#[gpui_kit::test]
fn failed_open_can_be_closed_without_losing_edits(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("missing.log");
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("x");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    let viewer = OPENED.with(|opened| opened.borrow().as_ref().unwrap().upgrade().unwrap());
    viewer.read_with(cx, |viewer, _| {
        assert!(viewer.preview_text().is_none());
        assert!(viewer.notice().is_some_and(|notice| !notice.is_empty()));
    });
    cx.simulate_keystrokes(&secondary("w"));
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "x");
    assert!(!path.exists());
}

#[gpui_kit::test]
fn log_is_copyable_but_never_writable(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("sample.log");
    let text = "sample 한글";
    std::fs::write(&path, text).unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("x");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&secondary("a"));
    cx.simulate_keystrokes(&secondary("c"));
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .as_deref(),
        Some(text)
    );
    for command in [
        "edit.toggle-read-only",
        "edit.cut",
        "edit.paste",
        "edit.undo",
        "search.replace",
        "file.save",
        "file.save-as",
        "file.save-copy-as",
    ] {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace
                .dispatch(&Invocation::new(command), window, cx)
                .unwrap();
        });
        cx.run_until_parked();
        assert_eq!(active_text(&workspace, cx), text, "{command}");
    }
    cx.simulate_keystrokes("z");
    assert_eq!(active_text(&workspace, cx), text);
    cx.simulate_keystrokes(&secondary("w"));
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "x");
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
}

#[gpui_kit::test]
fn closing_before_first_page_delivery_does_not_reopen_the_tab(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pending.log");
    std::fs::write(&path, "pending").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("x");
    let before = tab_names(&workspace, cx);
    // Keep the foreground executor inside one update until the tab has closed.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        let view = workspace.active_view(cx).unwrap();
        assert_eq!(
            view.read(cx).buffer.read(cx).log_source(),
            Some(path.as_path())
        );
        workspace.close_view(&view, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), before);
    assert_eq!(active_text(&workspace, cx), "x");
    OPENED.with(|opened| assert!(opened.borrow().as_ref().unwrap().upgrade().is_none()));
}

#[gpui_kit::test]
fn explicit_open_preserves_an_already_edited_path(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("edited.log");
    std::fs::write(&path, "disk").unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&path, window, cx)
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&secondary("a"));
    cx.simulate_keystrokes("x");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), ["edited.log"]);
    assert_eq!(active_text(&workspace, cx), "x");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "disk");
}

#[gpui_kit::test]
fn external_drop_after_typing_opens_a_log(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, point, px};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dropped.xyz");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(birchpad_io::MAX_FILE_SIZE + 1)
        .unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("x");
    let position = point(px(300.), px(300.));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths(vec![path.clone()].into()),
    });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), ["new 1", "dropped.xyz"]);
}

#[gpui_kit::test]
fn oversized_open_keeps_the_modified_neighbor(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oversized.xyz");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(birchpad_io::MAX_FILE_SIZE + 1)
        .unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("x");
    let mut expected = tab_names(&workspace, cx);
    expected.push("oversized.xyz".into());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&path, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), expected);
}

#[gpui_kit::test]
fn pending_log_hits_cannot_override_a_new_query_or_revision(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("revision.log");
    std::fs::write(&path, "before hit after").unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let log = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    for replace in [false, true] {
        cx.simulate_keystrokes(&secondary("f"));
        log.update_in(cx, |log, window, cx| {
            log.search_field()
                .update(cx, |input, cx| input.set_value("hit", window, cx))
        });
        cx.run_until_parked();
        let (mut ready, release) = log.update(cx, |v, _| v.hold_next_delivery());
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(ready.try_recv().unwrap(), Some(true));
        if replace {
            std::fs::write(&path, "changed").unwrap();
        } else {
            cx.simulate_input("x");
            cx.run_until_parked();
        }
        release.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(
            active_text(&workspace, cx),
            if replace { "" } else { "before hit after" }
        );
    }
    log.read_with(cx, |log, _| assert!(log.notice().is_some()));
}

#[gpui_kit::test]
fn cloned_log_uses_the_focused_view_and_original_byte_spans(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("raw.log");
    let data = [b"\xef\xbb\xbf\xff".as_slice(), "�한💡�\r\n�".as_bytes()].concat();
    std::fs::write(&path, &data).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(&Invocation::new("view.clone-to-other-view"), window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    let log = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    let positions: Vec<_> = data
        .windows(3)
        .enumerate()
        .filter_map(|(i, b)| (b == "�".as_bytes()).then_some(i))
        .collect();
    let view = workspace.read_with(cx, |w, cx| w.active_view(cx).unwrap());
    for (index, dir) in [(0, "f3"), (1, "f3"), (2, "f3"), (1, "shift-f3")] {
        if index == 0 {
            workspace
                .update_in(cx, |w, window, cx| {
                    w.dispatch(
                        &Invocation::with_args(
                            "search.find-text",
                            json!({"text":"�","match-case":true}),
                        ),
                        window,
                        cx,
                    )
                })
                .unwrap();
        } else {
            cx.simulate_keystrokes(dir);
        }
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |v, cx| v.selected_text(cx)).as_deref(),
            Some("�")
        );
        log.read_with(cx, |log, _| {
            assert_eq!(
                log.notice(),
                Some(birchpad_i18n::t!("large-file.match", offset = positions[index]).as_str())
            )
        });
    }
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args(
                    "search.find-text",
                    json!({"text":"missing","whole-word":true,"match-case":true}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    log.read_with(cx, |log, _| {
        assert_eq!(
            log.notice(),
            Some(birchpad_i18n::t!("large-file.unsupported").as_str())
        )
    });
}

#[gpui_kit::test]
fn log_follows_wrap_and_direction_after_floating_find(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("float.log");
    std::fs::write(&path, "before hit after").unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .searching
            .find_panel_floats = true
    });
    let (editor, view, original) = workspace.update_in(cx, |w, window, cx| {
        let editor = w.active_view(cx).unwrap();
        w.dispatch(
            &Invocation::with_args("file.open-large", json!({"path":path})),
            window,
            cx,
        )
        .unwrap();
        (editor, w.active_view(cx).unwrap(), w.find_bar.clone())
    });
    cx.run_until_parked();
    workspace.update_in(cx, |w, window, cx| w.activate_view(&editor, window, cx));
    cx.simulate_keystrokes(&secondary("f"));
    cx.run_until_parked();
    workspace.update_in(cx, |w, window, cx| {
        assert_ne!(original, w.find_bar);
        w.find_bar.update(cx, |bar, cx| {
            bar.set_options(
                |o| {
                    o.wrap_around = false;
                    o.backward = true;
                },
                cx,
            )
        });
        w.close_find(window, cx);
        w.activate_view(&view, window, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&secondary("f"));
    cx.simulate_input("hit");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let log = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    log.read_with(cx, |log, _| {
        assert_eq!(
            log.notice(),
            Some(birchpad_i18n::t!("large-file.no-match").as_str())
        )
    });
}

#[gpui_kit::test]
fn select_and_find_uses_the_log_selection_in_both_directions(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("selection.log");
    std::fs::write(&path, format!("foo bar\n{}\nfoo last", "x".repeat(200000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-right shift-right shift-right");
    for (cmd, text) in [
        ("search.select-and-find-next", "foo last"),
        ("search.select-and-find-previous", "foo bar"),
        ("search.find-volatile-next", "foo last"),
        ("search.find-volatile-previous", "foo bar"),
    ] {
        if cmd == "search.find-volatile-next" {
            let log = OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
            log.update_in(cx, |v, window, cx| {
                v.search_field()
                    .update(cx, |input, cx| input.set_value("bar", window, cx))
            });
        }
        workspace
            .update_in(cx, |w, window, cx| {
                w.dispatch(&Invocation::new(cmd), window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        assert!(active_text(&workspace, cx).starts_with(text), "{cmd}");
    }
    cx.simulate_keystrokes("f3");
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("bar"));
}

#[gpui_kit::test]
fn backward_log_search_wraps_to_a_distant_utf8_hit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("back.log");
    std::fs::write(
        &path,
        format!("한💡 first\r\n{}\n한💡 last", "x".repeat(200000)),
    )
    .unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("keep");
    let view = workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args("file.open-large", json!({"path":path})),
                window,
                cx,
            )
            .unwrap();
        workspace.active_view(cx).unwrap()
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &Invocation::with_args(
                    "search.find-text",
                    json!({"text":"한💡","match-case":true,"backward":true,"wrap":true}),
                ),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).ends_with("한💡 last"));
    assert_eq!(
        view.read_with(cx, |v, cx| v.selected_text(cx)).as_deref(),
        Some("한💡")
    );
    cx.simulate_keystrokes("shift-f3");
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("한💡 first"));
    assert_eq!(
        view.read_with(cx, |v, cx| v.selected_text(cx)).as_deref(),
        Some("한💡")
    );
}

#[gpui_kit::test]
fn large_file_command_opens_and_finds_text_in_a_tab(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.log");
    let text = format!("start\n{}\nneedle\nneedle\nlast", "x".repeat(16_384));
    std::fs::write(&path, &text).unwrap();

    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_keystrokes("x");
    workspace.update_in(cx, |w, _, cx| {
        w.find_bar
            .update(cx, |bar, cx| bar.set_options(|o| o.wrap_around = false, cx))
    });
    let mut tabs = tab_names(&workspace, cx);
    tabs.push("large.log".into());
    let invocation = Invocation::with_args("file.open-large", json!({ "path": path }));
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.dispatch(&invocation, window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    let weak = OPENED.with(|opened| opened.borrow().clone().unwrap());
    {
        let viewer = weak.upgrade().unwrap();
        cx.update(|_, cx| {
            assert!(viewer.read(cx).preview_text().unwrap().starts_with("start"));
        });
        viewer.update_in(cx, |viewer, window, cx| {
            viewer.search_field().update(cx, |input, cx| {
                input.set_value("needle", window, cx);
                input.focus(window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                viewer.read(cx).preview_text().unwrap(),
                "needle\nneedle\nlast"
            );
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(viewer.read(cx).preview_text().unwrap(), "needle\nlast");
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                viewer.read(cx).notice(),
                Some(birchpad_i18n::t!("large-file.no-match").as_str())
            );
        });
        for (offset, preview) in [
            ("0".to_owned(), "start\n".to_owned()),
            (text.len().to_string(), String::new()),
        ] {
            viewer.update_in(cx, |viewer, window, cx| {
                viewer.jump_field().update(cx, |input, cx| {
                    input.set_value(offset, window, cx);
                    input.focus(window, cx);
                });
            });
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            cx.update(|_, cx| {
                let found = viewer.read(cx).preview_text().unwrap();
                if preview.is_empty() {
                    assert!(found.is_empty());
                } else {
                    assert!(found.starts_with(&preview));
                }
            });
        }
        viewer.update_in(cx, |viewer, window, cx| {
            viewer.jump_field().update(cx, |input, cx| {
                input.set_value("invalid", window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                viewer.read(cx).notice(),
                Some(birchpad_i18n::t!("large-file.invalid-offset").as_str())
            );
        });
        assert_eq!(tab_names(&workspace, cx), tabs);
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
}
