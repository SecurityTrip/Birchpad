use birchpad::large_file::OPENED;
use birchpad_commands::Invocation;
use gpui_kit::{TestAppContext, component::WindowExt as _};
use serde_json::json;

use crate::workspace::{active_text, open_workspace, secondary, tab_names};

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
        workspace.write_snapshot_now(cx);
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
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(&Invocation::new("file.save-all"), window, cx)
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "history");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    assert_eq!(active_text(&workspace, cx), "new original");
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
fn large_file_command_opens_and_finds_text_in_a_tab(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.log");
    let text = format!("start\n{}\nneedle\nneedle\nlast", "x".repeat(16_384));
    std::fs::write(&path, &text).unwrap();

    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.simulate_keystrokes("x");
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
