use birchpad_core::{Range, Selection};
use gpui_kit::{TestAppContext, VisualTestContext};

use crate::workspace::{active_text, document_start, open_workspace, secondary};
use birchpad::find::*;
use birchpad::workspace::Workspace;
use birchpad_core::search::SearchMode;
use gpui_kit::Entity;

fn search_for(
    workspace: &Entity<Workspace>,
    pattern: &str,
    options: FindOptions,
    cx: &mut VisualTestContext,
) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.show(FindTab::Replace, Some(pattern.to_owned()), None, window, cx);
            bar.options = options;
        });
    });
}

fn set_replacement(workspace: &Entity<Workspace>, text: &str, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.replace_input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        });
    });
}

fn act(
    workspace: &Entity<Workspace>,
    event: FindBarEvent,
    cx: &mut VisualTestContext,
) -> Option<String> {
    workspace.update_in(cx, |workspace, window, cx| {
        let bar = workspace.find_bar.clone();
        workspace.on_find_bar_event(&bar, &event, window, cx);
        bar.read(cx).status.clone().map(|(message, _)| message)
    })
}

fn selection(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> (usize, usize) {
    workspace.read_with(cx, |workspace, cx| {
        let range = workspace
            .active_view(cx)
            .unwrap()
            .read(cx)
            .selection
            .primary();
        (range.anchor, range.head)
    })
}

fn select(workspace: &Entity<Workspace>, anchor: usize, head: usize, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, _, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.update(cx, |view, cx| {
            view.selection = Selection::single(Range::new(anchor, head));
            cx.notify();
        });
    });
}

fn regex() -> FindOptions {
    FindOptions {
        mode: SearchMode::Regex,
        match_case: true,
        ..FindOptions::default()
    }
}

#[gpui_kit::test]
fn f3_finds_next_and_wraps(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("cat Cat category cat");
    cx.simulate_keystrokes(document_start());
    let options = FindOptions {
        whole_word: true,
        ..FindOptions::default()
    };
    search_for(&workspace, "cat", options, cx);
    cx.simulate_keystrokes("f3");
    assert_eq!(selection(&workspace, cx), (0, 3));
    cx.simulate_keystrokes("f3");
    assert_eq!(selection(&workspace, cx), (4, 7), "case-insensitive");
    cx.simulate_keystrokes("f3");
    assert_eq!(
        selection(&workspace, cx),
        (17, 20),
        "whole word skips category"
    );
    cx.simulate_keystrokes("f3");
    assert_eq!(selection(&workspace, cx), (0, 3), "wrapped around");
    cx.simulate_keystrokes("shift-f3");
    assert_eq!(selection(&workspace, cx), (17, 20), "backward wraps too");
}

#[gpui_kit::test]
fn replace_all_is_one_undo_step(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("a-b-c-d");
    search_for(&workspace, "-", FindOptions::default(), cx);
    set_replacement(&workspace, "+", cx);
    let status = act(&workspace, FindBarEvent::ReplaceAll, cx);
    assert_eq!(active_text(&workspace, cx), "a+b+c+d");
    assert_eq!(
        status.as_deref(),
        Some("Replace All: 3 occurrences replaced in entire file")
    );
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_find(window, cx);
    });
    cx.simulate_keystrokes(&secondary("z"));
    assert_eq!(active_text(&workspace, cx), "a-b-c-d");
}

#[gpui_kit::test]
fn regular_expressions_replace_with_groups(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("a=1, b=22");
    search_for(&workspace, r"(\w)=(\d+)", regex(), cx);
    set_replacement(&workspace, r"$2:\U$1", cx);
    act(&workspace, FindBarEvent::ReplaceAll, cx);
    assert_eq!(active_text(&workspace, cx), "1:A, 22:B");

    // Replace replaces the selected match with its own groups, then finds the next one.
    cx.simulate_keystrokes(document_start());
    search_for(&workspace, r"(\d+):(\w)", regex(), cx);
    set_replacement(&workspace, "$2", cx);
    cx.simulate_keystrokes("f3");
    assert_eq!(selection(&workspace, cx), (0, 3));
    act(&workspace, FindBarEvent::Replace, cx);
    assert_eq!(active_text(&workspace, cx), "A, 22:B");
    assert_eq!(selection(&workspace, cx), (3, 7), "the next match");
}

#[gpui_kit::test]
fn in_selection_limits_replace_all_and_count(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("x x x\nx x x");
    let in_selection = FindOptions {
        in_selection: true,
        ..FindOptions::default()
    };
    search_for(&workspace, "x", in_selection, cx);
    select(&workspace, 6, 11, cx);
    let status = act(&workspace, FindBarEvent::Count, cx);
    assert_eq!(status.as_deref(), Some("Count: 3 matches in selection"));
    set_replacement(&workspace, "y", cx);
    act(&workspace, FindBarEvent::ReplaceAll, cx);
    assert_eq!(active_text(&workspace, cx), "x x x\ny y y");

    // Opening the panel with a selection over several lines turns In selection on.
    select(&workspace, 0, 11, cx);
    cx.simulate_keystrokes(&secondary("h"));
    let options = workspace.read_with(cx, |workspace, cx| workspace.find_bar.read(cx).options);
    assert!(options.in_selection);
}

#[gpui_kit::test]
fn find_next_steps_over_empty_matches(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("x\ny\nz");
    cx.simulate_keystrokes(document_start());
    search_for(&workspace, "^", regex(), cx);
    let mut starts = Vec::new();
    for _ in 0..4 {
        cx.simulate_keystrokes("f3");
        starts.push(selection(&workspace, cx).0);
    }
    assert_eq!(starts, [2, 4, 0, 2], "line starts, wrapping around");
    let status = act(&workspace, FindBarEvent::Count, cx);
    assert_eq!(status.as_deref(), Some("Count: 3 matches in entire file"));
}

#[gpui_kit::test]
fn extended_mode_finds_line_breaks(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("a\tb");
    cx.simulate_keystrokes(document_start());
    let extended = FindOptions {
        mode: SearchMode::Extended,
        ..FindOptions::default()
    };
    search_for(&workspace, r"a\tb", extended, cx);
    cx.simulate_keystrokes("f3");
    assert_eq!(selection(&workspace, cx), (0, 3));
    search_for(&workspace, "(", regex(), cx);
    let status = act(&workspace, FindBarEvent::Count, cx);
    assert!(
        status
            .as_deref()
            .is_some_and(|status| status.starts_with("Find: invalid regular expression")),
        "{status:?}"
    );
}

#[gpui_kit::test]
fn mark_all_marks_bookmarks_purges_and_copies(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo bar\nbaz foo\nqux");
    let marking = FindOptions {
        bookmark_line: true,
        ..FindOptions::default()
    };
    search_for(&workspace, "foo", marking, cx);
    let status = act(&workspace, FindBarEvent::MarkAll, cx);
    assert_eq!(status.as_deref(), Some("Mark: 2 matches in entire file"));
    let marks = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let view = workspace.active_view(cx).unwrap();
            let buffer = view.read(cx).buffer.read(cx);
            let found: Vec<_> = buffer.marks().found.iter().map(|(r, _)| r).collect();
            (found, buffer.bookmark_lines())
        })
    };
    assert_eq!(marks(cx), (vec![0..3, 12..15], vec![0, 1]));

    let line_ending = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).buffer.read(cx).doc().line_ending().as_str()
    });
    act(&workspace, FindBarEvent::CopyMarked, cx);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied, Some(format!("foo{line_ending}foo{line_ending}")));

    // Purge for each search: the next Mark All replaces the marks.
    let purging = FindOptions {
        purge: true,
        ..FindOptions::default()
    };
    search_for(&workspace, "ba", purging, cx);
    act(&workspace, FindBarEvent::MarkAll, cx);
    assert_eq!(marks(cx).0, [4..6, 8..10]);
    act(&workspace, FindBarEvent::ClearMarks, cx);
    assert!(marks(cx).0.is_empty());
}

#[gpui_kit::test]
fn replace_all_in_all_opened_documents(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("a a");
    cx.simulate_keystrokes(&secondary("n"));
    cx.simulate_input("a");
    search_for(&workspace, "a", FindOptions::default(), cx);
    set_replacement(&workspace, "b", cx);
    // Preferences > Searching confirm it first.
    act(&workspace, FindBarEvent::ReplaceAllInAll, cx);
    cx.simulate_prompt_answer("Replace All");
    cx.run_until_parked();
    let status = workspace.read_with(cx, |workspace, cx| {
        workspace
            .find_bar
            .read(cx)
            .status
            .clone()
            .map(|(message, _)| message)
    });
    assert_eq!(
        status.as_deref(),
        Some("Replace All in all opened documents: 3 occurrences replaced in 2 documents")
    );
    let texts = workspace.read_with(cx, |workspace, cx| {
        workspace
            .all_views(cx)
            .iter()
            .map(|view| view.read(cx).text(cx).to_string())
            .collect::<Vec<_>>()
    });
    assert_eq!(texts, ["b b", "b"]);
}

#[gpui_kit::test]
fn select_and_find_next_takes_the_word_at_the_caret(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo bar foo");
    cx.simulate_keystrokes(document_start());
    cx.simulate_keystrokes("right");
    cx.simulate_keystrokes(&secondary("f3"));
    assert_eq!(selection(&workspace, cx), (8, 11));
    cx.simulate_keystrokes(&secondary("shift-f3"));
    assert_eq!(selection(&workspace, cx), (0, 3));
}

#[gpui_kit::test]
fn current_document_returns_before_publishing_matches(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("한글 foo\nfoo foo\nfoo");
    search_for(&workspace, "foo", regex(), cx);
    let status = act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    assert_eq!(status.as_deref(), Some("Find All: …"));
    cx.run_until_parked();
    let rows = workspace.read_with(cx, |workspace, cx| {
        workspace.search_results.read(cx).rows_text()
    });
    assert_eq!(
        rows,
        [
            "Search \"foo\" (4 hits in 1 file of 1 searched)",
            "  new 1 (4)",
            "    Line 1: 한글 foo",
            "    Line 2: foo foo",
            "    Line 3: foo",
        ]
    );
}

#[gpui_kit::test]
fn a_full_delivery_budget_waits_for_a_frame_or_minimized_window_timeout(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input(&"x\n".repeat(17));
    for minimized in [false, true] {
        search_for(&workspace, "x", FindOptions::default(), cx);
        let frame = workspace.update(cx, |ws, _| ws.withhold_search_frame());
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
        let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
        assert!(panel.read_with(cx, |p, _| p.running()));
        assert_eq!(panel.read_with(cx, |p, _| p.line_hit(17).unwrap().line), 15);
        assert!(panel.read_with(cx, |p, _| p.line_hit(18).is_none()));
        if minimized {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(100));
        } else {
            frame.send(()).unwrap();
        }
        cx.run_until_parked();
        assert!(!panel.read_with(cx, |p, _| p.running()));
        assert_eq!(panel.read_with(cx, |p, _| p.line_hit(18).unwrap().line), 16);
    }
}

#[gpui_kit::test]
fn an_empty_document_finishes_without_a_file(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    search_for(&workspace, "foo", regex(), cx);
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    workspace.read_with(cx, |ws, cx| {
        assert_eq!(ws.search_results.read(cx).rows_text().len(), 1);
        assert_eq!(
            ws.find_bar.read(cx).status,
            Some(("Find All: 0 hits".into(), true))
        );
    });
}

#[gpui_kit::test]
fn switching_language_does_not_leave_find_all_pending(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo foo");
    search_for(&workspace, "foo", regex(), cx);
    let resume = workspace.update(cx, |ws, _| ws.pause_after_first_result());
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    birchpad_i18n::set_language("ru");
    resume.send(()).unwrap();
    cx.run_until_parked();
    let title = birchpad_i18n::t!("find.find-all");
    birchpad_i18n::set_language("en");
    let status = workspace.read_with(cx, |ws, cx| ws.find_bar.read(cx).status.clone());
    let (message, failed) = status.unwrap();
    assert!(
        !failed && message.starts_with(&title) && message.contains('2'),
        "{message}"
    );
}

#[gpui_kit::test]
fn replacing_a_log_search_with_a_full_queue_discards_the_delayed_first_block(
    cx: &mut TestAppContext,
) {
    replace_queued_log(cx, SearchMode::Normal);
}

#[gpui_kit::test]
fn replacing_a_log_regex_cancels_queued_rows(cx: &mut TestAppContext) {
    replace_queued_log(cx, SearchMode::Regex);
}

fn replace_queued_log(cx: &mut TestAppContext, mode: SearchMode) {
    use birchpad_commands::Invocation;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.log");
    std::fs::write(&path, format!("{}last", "red red\r\n".repeat(20000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args("file.open-large", serde_json::json!({"path":path})),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |w, _| w.search_results.clone());
    let first = workspace.update(cx, |w, _| w.hold_first_delivery());
    for pattern in [
        if mode == SearchMode::Regex {
            "re[d]"
        } else {
            "red"
        },
        "last",
    ] {
        search_for(
            &workspace,
            pattern,
            FindOptions {
                mode,
                match_case: true,
                ..Default::default()
            },
            cx,
        );
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
        panel.read_with(cx, |p, _| {
            assert!(p.running());
            assert!(p.line_hit(2).is_none());
        });
    }
    first.send(()).unwrap();
    cx.run_until_parked();
    panel.read_with(cx, |p, _| {
        assert!(!p.running());
        assert_eq!(p.line_hit(2).unwrap().line, 20000);
        assert!(p.line_hit(3).is_none());
    });
}

#[gpui_kit::test]
fn changed_log_fails_a_running_scan_and_retires_history_after_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("changing.log");
    std::fs::write(
        &path,
        format!("first red\n{}\nlate red", "x".repeat(2 << 20)),
    )
    .unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "file.open-large",
                    serde_json::json!({"path":path}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |w, _| w.search_results.clone());
    let resume = workspace.update(cx, |ws, _| ws.pause_after_first_result());
    search_for(
        &workspace,
        "red",
        FindOptions {
            match_case: true,
            ..Default::default()
        },
        cx,
    );
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    std::fs::write(&path, "replaced red").unwrap();
    resume.send(()).unwrap();
    cx.run_until_parked();
    panel.read_with(cx, |p, _| {
        assert!(!p.running());
        assert!(p.rows_text()[0].contains(&birchpad_i18n::t!("io.log-source-changed")));
        assert!(p.line_hit(3).is_none());
    });
    assert_eq!(active_text(&workspace, cx), "");
    let viewer =
        birchpad::large_file::OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    viewer.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "replaced red");
    assert_eq!(selection(&workspace, cx), (0, 0));
}

#[gpui_kit::test]
fn late_log_results_do_not_navigate_or_replace_a_new_group(cx: &mut TestAppContext) {
    use birchpad_commands::Invocation;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stream.log");
    std::fs::write(
        &path,
        format!("first red blue\n{}\nlate red", "x".repeat(2 << 20)),
    )
    .unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("neighbor");
    let editor = workspace.read_with(cx, |w, cx| w.active_view(cx).unwrap());
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args("file.open-large", serde_json::json!({"path":path})),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |w, _| w.search_results.clone());
    let view = workspace.read_with(cx, |w, cx| w.active_view(cx).unwrap());
    let submit = |pattern: &str, cx: &mut VisualTestContext| {
        search_for(
            &workspace,
            pattern,
            FindOptions {
                match_case: true,
                ..Default::default()
            },
            cx,
        );
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
    };
    submit("absent", cx);
    assert!(panel.read_with(cx, |p, _| p.rows_text()[0].contains("0 hits")));
    for action in ["replace", "hide", "delete", "stop", "close"] {
        let resume = workspace.update(cx, |ws, _| ws.pause_after_first_result());
        submit("red", cx);
        assert!(panel.read_with(cx, |p, _| p.running()));
        match action {
            "replace" => submit("blue", cx),
            "hide" => {
                panel.update(cx, |p, cx| {
                    p.visible = false;
                    cx.notify();
                });
                workspace.update_in(cx, |w, window, cx| w.activate_view(&editor, window, cx));
                cx.simulate_input("!");
            }
            "delete" => panel.update(cx, |p, cx| p.remove(0, cx)),
            "stop" => panel.update(cx, |p, cx| p.stop(cx)),
            _ => workspace.update_in(cx, |w, window, cx| w.close_view(&view, window, cx)),
        }
        cx.run_until_parked();
        let before = panel.read_with(cx, |p, _| p.rows_text());
        resume.send(()).unwrap();
        cx.run_until_parked();
        let after = panel.read_with(cx, |p, _| p.rows_text());
        assert!(!panel.read_with(cx, |p, _| p.running()));
        match action {
            "replace" => assert!(after[0].contains("blue") && after[0].contains("1 hit")),
            "hide" => {
                assert!(!panel.read_with(cx, |p, _| p.visible));
                assert!(active_text(&workspace, cx).contains('!'));
                assert!(after[0].contains("2 hits"));
                workspace.update_in(cx, |w, window, cx| w.activate_view(&view, window, cx));
            }
            "stop" => {
                assert_eq!(after, before);
                cx.simulate_keystrokes("f4");
                cx.run_until_parked();
                assert!(active_text(&workspace, cx).starts_with("first"));
            }
            _ => assert_eq!(after, before),
        }
    }
}

#[gpui_kit::test]
fn a_log_row_keeps_both_highlights_after_a_lossy_block_boundary(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("split.log");
    let boundary = 1 << 20;
    let mut data = vec![b'x'; boundary + 100];
    data[boundary - 140] = 0xff;
    data[boundary - 16] = b'a';
    data[boundary - 3..boundary].copy_from_slice("한".as_bytes());
    data[boundary] = b'a';
    std::fs::write(&path, data).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "file.open-large",
                    serde_json::json!({"path":path}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    search_for(
        &workspace,
        "a",
        FindOptions {
            match_case: true,
            ..Default::default()
        },
        cx,
    );
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    workspace.read_with(cx, |w, cx| {
        let row = w.search_results.read(cx).line_hit(2).unwrap();
        assert_eq!(row.matches, 2);
        assert_eq!(row.highlights, [130..131, 146..147]);
        assert_eq!(row.target, boundary - 16..boundary - 15);
    });
}

#[gpui_kit::test]
fn log_regex_matches_are_ordered_and_actionable(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.log");
    std::fs::write(&path, "한 RNTI=0xABcd DRX\r\nother\nRNTI=0x0001 DRX").unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "file.open-large",
                    serde_json::json!({"path":path}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let log =
        birchpad::large_file::OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    for p in [
        r"R(?=N)", r"(R)\1", r"^R", r"[\r\n]", r"(?s).", r"(?i)r", r"R*",
    ] {
        search_for(
            &workspace,
            p,
            FindOptions {
                mode: SearchMode::Regex,
                match_case: true,
                ..Default::default()
            },
            cx,
        );
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
        log.read_with(cx, |v, _| {
            assert_eq!(
                v.notice(),
                Some(birchpad_i18n::t!("large-file.regex-unsupported").as_str())
            )
        });
    }
    search_for(
        &workspace,
        "RNTI.",
        FindOptions {
            mode: SearchMode::Regex,
            match_case: true,
            dot_matches_newline: true,
            ..Default::default()
        },
        cx,
    );
    act(
        &workspace,
        FindBarEvent::Find(birchpad_core::search::Direction::Forward),
        cx,
    );
    cx.run_until_parked();
    log.read_with(cx, |v, _| {
        assert_eq!(
            v.notice(),
            Some(birchpad_i18n::t!("large-file.regex-unsupported").as_str())
        )
    });
    cx.simulate_keystrokes(&secondary("f"));
    cx.simulate_keystrokes(&secondary("a"));
    cx.simulate_input("RNT[I]");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 4));
    let pattern = r"RNTI=0x[0-9A-Fa-f]{4}.*\bDRX\b";
    search_for(
        &workspace,
        pattern,
        FindOptions {
            mode: SearchMode::Regex,
            whole_word: true,
            match_case: true,
            ..Default::default()
        },
        cx,
    );
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |w, _| w.search_results.clone());
    panel.read_with(cx, |p, _| {
        assert_eq!(p.line_hit(2).unwrap().target, 4..19);
        assert_eq!(p.line_hit(3).unwrap().line, 2);
    });
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 15));
    assert!(active_text(&workspace, cx).starts_with("RNTI=0xABcd DRX"));
}

#[gpui_kit::test]
fn log_results_are_actionable_before_the_scan_finishes(cx: &mut TestAppContext) {
    use birchpad_commands::Invocation;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("find.log");
    let prefix = "early foo foo\r\n";
    let later = format!("{prefix}{}\nlate foo", "x".repeat(2 << 20));
    std::fs::write(&path, &later).unwrap();
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("unsaved foo");
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &Invocation::with_args("file.open-large", serde_json::json!({"path":path})),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    search_for(
        &workspace,
        "foo",
        FindOptions {
            match_case: true,
            ..Default::default()
        },
        cx,
    );
    let resume = workspace.update(cx, |w, _| w.pause_after_first_result());
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |w, _| w.search_results.clone());
    panel.read_with(cx, |p, _| {
        assert!(p.running());
        assert_eq!(p.line_hit(2).unwrap().highlights, [6..9, 10..13]);
    });
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 3));
    assert!(active_text(&workspace, cx).starts_with("foo foo"));
    let anchor = cx.debug_bounds("search-result-2").unwrap();
    resume.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("search-result-2"), Some(anchor));
    panel.read_with(cx, |p, _| {
        assert!(!p.running());
        assert_eq!(p.selected, Some(2));
        assert_eq!(p.line_hit(3).unwrap().target, later.len() - 3..later.len());
        assert!(p.rows_text()[0].contains("3 hits"));
    });
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "foo");
    cx.simulate_keystrokes("shift-f4");
    cx.run_until_parked();
    assert!(active_text(&workspace, cx).starts_with("foo foo"));
}

#[gpui_kit::test]
fn navigate_the_first_hit_before_later_hits_arrive(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("x foo foo\nfoo\noutside foo");
    select(&workspace, 2, 13, cx);
    search_for(
        &workspace,
        "foo",
        FindOptions {
            in_selection: true,
            ..regex()
        },
        cx,
    );
    let resume = workspace.update(cx, |ws, _| ws.pause_after_first_result());
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
    assert!(panel.read_with(cx, |panel, _| panel.running()));
    assert_eq!(panel.read_with(cx, |p, _| p.rows_text().len()), 3);
    cx.simulate_keystrokes("f4");
    assert_eq!(selection(&workspace, cx), (2, 5));
    let before = cx.debug_bounds("search-result-2").unwrap();
    resume.send(()).unwrap();
    cx.run_until_parked();
    panel.read_with(cx, |panel, _| {
        assert_eq!(panel.selected, Some(2));
        let line = panel.line_hit(2).unwrap();
        assert_eq!(line.highlights, [2..5, 6..9]);
        assert_eq!(line.target, 2..5);
        assert_eq!(line.matches, 2);
        assert_eq!(
            panel.rows_text(),
            [
                "Search \"foo\" (3 hits in 1 file of 1 searched)",
                "  new 1 (3)",
                "    Line 1: x foo foo",
                "    Line 2: foo",
            ]
        );
        assert!(!panel.running());
    });
    assert_eq!(cx.debug_bounds("search-result-2"), Some(before));
    cx.simulate_keystrokes("f4");
    assert_eq!(selection(&workspace, cx), (10, 13));
    cx.simulate_keystrokes("shift-f4");
    assert_eq!(selection(&workspace, cx), (2, 5));
}

#[gpui_kit::test]
fn per_match_navigation_is_independent_of_batch_boundaries(cx: &mut TestAppContext) {
    use birchpad::search_results::{FileResults, ResultLocation};
    use birchpad_core::Rope;
    use birchpad_core::search::match_hits;

    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .searching
            .one_entry_per_line = false;
    });
    let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
    let text = Rope::from_str(&format!("xx{}x", "a".repeat(19998)));
    let hits = [0..1, 1..2, 20000..20001];
    for ends in [&[1, 3][..], &[1, 2, 3], &[3]] {
        panel.update(cx, |p, cx| {
            p.purge = true;
            let file =
                FileResults::new(ResultLocation::File("log".into()), "log".into(), vec![], 0);
            let token = p.begin("x", file, cx);
            let mut start = 0;
            for &end in ends {
                p.append(&token, match_hits(&text, &hits[start..end]), cx);
                start = end;
            }
            assert_eq!(p.finish(&token, None, cx), Some(3));
            for (i, expected) in hits.iter().enumerate() {
                let row = p.line_hit(i + 2).expect("one row per match");
                assert_eq!(&row.target, expected, "partition {ends:?}");
                assert_eq!(row.matches, 1);
                assert_eq!(&row.text[row.highlights[0].clone()], "x");
            }
            assert!(p.line_hit(5).is_none());
        });
    }
}

#[gpui_kit::test]
fn deleting_a_single_match_keeps_later_matches_on_its_line(cx: &mut TestAppContext) {
    use birchpad::search_results::{FileResults, ResultLocation};
    use birchpad_core::Rope;
    use birchpad_core::search::line_hits;
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .searching
            .one_entry_per_line = false
    });
    let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
    panel.update(cx, |p, cx| {
        let text = Rope::from_str("xxxxx");
        let token = p.begin(
            "x",
            FileResults::new(ResultLocation::File("log".into()), "log".into(), vec![], 0),
            cx,
        );
        let hits = (0..5).map(|i| i..i + 1).collect::<Vec<_>>();
        p.append(&token, line_hits(&text, &hits[..1]), cx);
        p.append(&token, line_hits(&text, &hits[1..3]), cx);
        p.remove(4, cx);
        p.append(&token, line_hits(&text, &hits[3..]), cx);
        assert_eq!(p.finish(&token, None, cx), Some(4));
        assert_eq!(
            (2..6)
                .map(|i| p.line_hit(i).unwrap().target.clone())
                .collect::<Vec<_>>(),
            [0..1, 1..2, 3..4, 4..5]
        );
    });
}

#[gpui_kit::test]
fn a_streaming_error_is_reported_instead_of_zero_hits(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input(&format!("{}!", "a".repeat(64)));
    search_for(&workspace, r"^(a|a)*\1b", regex(), cx);
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    workspace.read_with(cx, |ws, cx| {
        let panel = ws.search_results.read(cx);
        assert!(!panel.running());
        let (message, failed) = ws.find_bar.read(cx).status.as_ref().unwrap();
        assert!(*failed);
        let error = message.strip_prefix("Find All: ").unwrap();
        assert_ne!(error, "0 hits");
        assert!(panel.rows_text()[0].ends_with(error));
    });
}

#[gpui_kit::test]
fn late_results_cannot_restore_a_cancelled_group(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let text = format!("red blue\n{}red\nred", "padding\n".repeat(132000));
    workspace
        .update_in(cx, |ws, window, cx| {
            ws.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "edit.insert-text",
                    serde_json::json!({"text":text}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
    let start = |cx: &mut VisualTestContext| {
        search_for(&workspace, "red", regex(), cx);
        let resume = workspace.update(cx, |ws, _| ws.pause_after_first_result());
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
        assert!(panel.read_with(cx, |p, _| p.running()));
        resume
    };
    for reason in ["stop", "delete", "replace", "edit", "close"] {
        let resume = start(cx);
        match reason {
            "stop" => panel.update(cx, |p, cx| p.stop(cx)),
            "delete" => panel.update(cx, |p, cx| p.remove(0, cx)),
            "replace" => {
                search_for(&workspace, "blue", regex(), cx);
                act(
                    &workspace,
                    FindBarEvent::FindAll {
                        all_documents: false,
                    },
                    cx,
                );
            }
            "edit" => {
                cx.simulate_keystrokes("escape");
                cx.simulate_input("!");
            }
            _ => workspace.update_in(cx, |ws, window, cx| {
                let view = ws.active_view(cx).unwrap();
                ws.close_view(&view, window, cx);
            }),
        }
        cx.run_until_parked();
        let partial = panel.read_with(cx, |p, _| p.rows_text());
        resume.send(()).unwrap();
        cx.run_until_parked();
        let done = panel.read_with(cx, |p, _| p.rows_text());
        if reason == "replace" {
            assert_eq!(done[0], "Search \"blue\" (1 hit in 1 file of 1 searched)");
            assert_eq!(done[2], "    Line 1: red blue");
        } else {
            assert_eq!(done, partial, "{reason}");
        }
        assert!(!panel.read_with(cx, |p, _| p.running()));
        assert!(!done.iter().any(|s| s.contains("Line 132002: red")));
    }
}

#[gpui_kit::test]
fn hiding_results_and_switching_tabs_keep_the_original_source(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("red\nx red");
    search_for(&workspace, "red", regex(), cx);
    let resume = workspace.update(cx, |ws, _| ws.pause_after_first_result());
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    cx.simulate_keystrokes("escape f7");
    cx.simulate_keystrokes(&secondary("n"));
    cx.simulate_input("other");
    resume.send(()).unwrap();
    cx.run_until_parked();
    workspace.read_with(cx, |ws, cx| {
        let p = ws.search_results.read(cx);
        assert!(!p.visible);
        assert_eq!(p.rows_text()[3], "    Line 2: x red");
    });
    cx.simulate_keystrokes("f4 f4");
    assert_eq!(selection(&workspace, cx), (6, 9));
}

#[gpui_kit::test]
fn log_fragments_are_skipped_and_counted_in_all_open_documents(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.log");
    std::fs::write(&path, format!("needle\n{}needle", "line\n".repeat(30_000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(
            &birchpad_commands::Invocation::with_args(
                "file.open-large",
                serde_json::json!({"path":path}),
            ),
            window,
            cx,
        )
        .unwrap();
        ws.new_file(window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("unsaved needle");
    search_for(&workspace, "needle", FindOptions::default(), cx);
    let status = act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: true,
        },
        cx,
    );
    assert_eq!(
        status.as_deref(),
        Some("Find All: 1 hit; 1 read-only file skipped")
    );
    workspace.read_with(cx, |ws, cx| {
        let rows = ws.search_results.read(cx).rows_text();
        assert!(rows[0].ends_with("1 read-only file skipped"));
        assert!(rows.last().unwrap().contains("unsaved needle"));
        assert!(!rows.iter().any(|row| row.contains("events.log")));
    });
}

#[gpui_kit::test]
fn find_all_lists_lines_and_f4_walks_them(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo\nbar foo\nfoo foo");
    cx.simulate_keystrokes(&secondary("n"));
    cx.simulate_input("no match\nfoo");
    search_for(&workspace, "foo", FindOptions::default(), cx);
    let status = act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: true,
        },
        cx,
    );
    assert_eq!(status.as_deref(), Some("Find All: 5 hits"));
    let rows = workspace.read_with(cx, |workspace, cx| {
        workspace.search_results.read(cx).rows_text()
    });
    assert_eq!(
        rows,
        [
            "Search \"foo\" (5 hits in 2 files of 2 searched)",
            "  new 2 (1)",
            "    Line 2: foo",
            "  new 1 (4)",
            "    Line 1: foo",
            "    Line 2: bar foo",
            "    Line 3: foo foo",
        ],
        "the active document first, one row per line"
    );
    let active = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let view = workspace.active_view(cx).unwrap();
            let view = view.read(cx);
            let range = view.selection.primary();
            (
                view.buffer.read(cx).display_name(),
                range.anchor,
                range.head,
            )
        })
    };
    cx.simulate_keystrokes("f4");
    assert_eq!(active(cx), ("new 2".to_owned(), 9, 12));
    cx.simulate_keystrokes("f4");
    assert_eq!(active(cx), ("new 1".to_owned(), 0, 3), "into the other tab");
    cx.simulate_keystrokes("f4 f4");
    assert_eq!(
        active(cx),
        ("new 1".to_owned(), 12, 15),
        "the first match of the line"
    );
    cx.simulate_keystrokes("shift-f4");
    assert_eq!(active(cx), ("new 1".to_owned(), 8, 11));
}

#[gpui_kit::test]
fn escape_only_hides_focused_results_and_returns_to_the_editor(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
    cx.simulate_keystrokes("f7 escape");
    assert!(
        panel.read_with(cx, |p, _| p.visible),
        "Escape in the editor"
    );
    panel.update_in(cx, |p, window, cx| window.focus(&p.focus_handle, cx));
    cx.simulate_keystrokes("shift-escape");
    assert!(panel.read_with(cx, |p, _| p.visible));
    cx.simulate_keystrokes("escape");
    assert!(!panel.read_with(cx, |p, _| p.visible));
    cx.simulate_input("back");
    assert_eq!(active_text(&workspace, cx), "back");

    cx.simulate_keystrokes("f7");
    panel.update_in(cx, |p, window, cx| window.focus(&p.focus_handle, cx));
    cx.simulate_keystrokes("tab");
    panel.update_in(cx, |p, window, cx| {
        assert!(p.focus_handle.contains_focused(window, cx));
        assert!(!p.focus_handle.is_focused(window));
    });
    cx.simulate_keystrokes("escape");
    assert!(!panel.read_with(cx, |p, _| p.visible));
    cx.simulate_input(" again");
    assert_eq!(active_text(&workspace, cx), "back again");
}

#[gpui_kit::test]
fn enter_on_a_heading_button_does_not_open_the_selected_line(cx: &mut TestAppContext) {
    use gpui_kit::{KeyDownEvent, KeyUpEvent, Keystroke};
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("first second");
    for pattern in ["first", "second"] {
        search_for(&workspace, pattern, FindOptions::default(), cx);
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
    }
    let panel = workspace.read_with(cx, |ws, _| ws.search_results.clone());
    panel.update_in(cx, |p, window, cx| window.focus(&p.focus_handle, cx));
    // Select the first match, then tab past Clear and Close to the first ×.
    cx.simulate_keystrokes("down down down tab tab tab");
    let keystroke = Keystroke::parse("enter").unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke });
    cx.run_until_parked();
    let shown = panel.read_with(cx, |p, _| p.rows_text());
    assert_eq!(shown.len(), 3);
    assert!(shown[0].contains("first"));
    assert_eq!(selection(&workspace, cx), (12, 12));
}

#[gpui_kit::test]
fn copy_all_search_results_and_paste_into_a_new_document(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo first\nother\nfoo second");
    search_for(&workspace, "foo", FindOptions::default(), cx);
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    workspace.update_in(cx, |workspace, window, cx| {
        let focus = workspace.search_results.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(&secondary("a"));
    cx.simulate_keystrokes(&secondary("c"));
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("foo first\nfoo second"));
    cx.simulate_keystrokes(&secondary("n"));
    cx.simulate_keystrokes(&secondary("v"));
    assert_eq!(active_text(&workspace, cx), "foo first\nfoo second");
}

#[gpui_kit::test]
fn copy_marked_text_from_the_menu_copies_and_says_so(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo bar\nfoo");
    let run = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace
                .dispatch(
                    &birchpad_commands::Invocation::new("search.copy-marked-text"),
                    window,
                    cx,
                )
                .unwrap();
        });
        cx.run_until_parked();
        birchpad_ui::take_info()
    };
    // Nothing marked: nothing copied.
    cx.update(|_, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("old".into())));
    assert_eq!(run(&workspace, cx), ["Copied 0 marked texts"]);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("old"));
    search_for(&workspace, "foo", FindOptions::default(), cx);
    act(&workspace, FindBarEvent::MarkAll, cx);
    assert_eq!(run(&workspace, cx), ["Copied 2 marked texts"]);
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert!(copied.is_some_and(|text| text.starts_with("foo") && text.matches("foo").count() == 2));
}

#[gpui_kit::test]
fn find_in_these_search_results_searches_their_lines(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("foo one\nbar foo\nfoo two two");
    search_for(&workspace, "foo", FindOptions::default(), cx);
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    let within = |pattern: &str, regex: bool, cx: &mut VisualTestContext| {
        workspace.update(cx, |workspace, cx| {
            let query = birchpad_core::search::Query {
                pattern: pattern.to_owned(),
                mode: if regex {
                    SearchMode::Regex
                } else {
                    SearchMode::Normal
                },
                ..Default::default()
            };
            let searcher = birchpad_core::search::Searcher::new(&query).unwrap();
            workspace.search_results.update(cx, |results, cx| {
                let run = results.run_of(None).unwrap();
                results.search_within(run, &searcher, pattern, cx)
            })
        })
    };
    assert_eq!(within("two", false, cx), 2);
    let rows = workspace.read_with(cx, |workspace, cx| {
        workspace.search_results.read(cx).rows_text()
    });
    assert_eq!(rows[0], "Search \"two\" (2 hits in 1 file of 1 searched)");
    assert_eq!(rows[2], "    Line 3: foo two two");
    // Nothing found: no new search.
    assert_eq!(within("zzz", false, cx), 0);
    let count = workspace.read_with(cx, |workspace, cx| {
        workspace.search_results.read(cx).rows_text().len()
    });
    assert_eq!(count, rows.len());
    // A regular expression over the lines of the newest search.
    assert_eq!(within("^foo t", true, cx), 1);
    assert_eq!(within("^bar", true, cx), 0);
}

#[gpui_kit::test]
fn find_in_these_search_results_needs_results(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let result = workspace.update_in(cx, |workspace, window, cx| {
        workspace.dispatch(
            &birchpad_commands::Invocation::new("search.find-in-results"),
            window,
            cx,
        )
    });
    assert!(result.is_err());
}

#[gpui_kit::test]
fn replace_all_in_all_waits_for_its_answer(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("a a");
    search_for(&workspace, "a", FindOptions::default(), cx);
    set_replacement(&workspace, "b", cx);
    act(&workspace, FindBarEvent::ReplaceAllInAll, cx);
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "a a", "cancelled");
    // Not asked for, it replaces at once.
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .searching
            .confirm_replace_all_documents = false;
    });
    act(&workspace, FindBarEvent::ReplaceAllInAll, cx);
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "b b");
}

#[gpui_kit::test]
fn repeated_sparse_search_reuses_only_completed_unchanged_rows(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let text = format!("hit hit\n{}", "abc def\n".repeat(132000));
    workspace
        .update_in(cx, |ws, window, cx| {
            ws.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "edit.insert-text",
                    serde_json::json!({"text":text}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    for (pat, cached) in [
        ("hit", false),
        ("hit", true),
        ("^hit|hit", false),
        ("^hit|hit", true),
        ("absent", false),
    ] {
        search_for(&workspace, pat, regex(), cx);
        act(
            &workspace,
            FindBarEvent::FindAll {
                all_documents: false,
            },
            cx,
        );
        cx.run_until_parked();
        assert_eq!(
            workspace.read_with(cx, |ws, _| ws.used_document_cache()),
            cached
        );
        if pat != "absent" {
            workspace.update(cx, |ws, cx| {
                ws.search_results.update(cx, |p, cx| {
                    assert_eq!(p.line_hit(2).unwrap().target, 0..3);
                    assert_eq!(p.line_hit(2).unwrap().matches, 2);
                    p.remove(2, cx);
                })
            });
        }
    }
    workspace
        .update_in(cx, |ws, window, cx| {
            ws.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "edit.insert-text",
                    serde_json::json!({"text":"absent"}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    search_for(&workspace, "absent", regex(), cx);
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    workspace.read_with(cx, |ws, cx| {
        assert!(!ws.used_document_cache());
        assert_eq!(ws.search_results.read(cx).line_hit(2).unwrap().target, 0..6);
    });
}

#[test]
fn document_cache_limits_are_inclusive() {
    const M: usize = 1024 * 1024;
    assert!(Workspace::document_cache_fits(M, 4096, 8192, 8 * M));
    assert!(!Workspace::document_cache_fits(M - 1, 4096, 8192, 8 * M));
    assert!(!Workspace::document_cache_fits(M, 4097, 8192, 8 * M));
    assert!(!Workspace::document_cache_fits(M, 4096, 8193, 8 * M));
    assert!(!Workspace::document_cache_fits(M, 4096, 8192, 8 * M + 1));
}

#[gpui_kit::test]
fn late_log_regex_failure_keeps_the_newer_find_notice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notice.log");
    std::fs::write(
        &path,
        format!("{}{}", "hit\n".repeat(2000), "x".repeat(131073)),
    )
    .unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace
        .update_in(cx, |w, window, cx| {
            w.dispatch(
                &birchpad_commands::Invocation::with_args(
                    "file.open-large",
                    serde_json::json!({"path":path}),
                ),
                window,
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();
    let first = workspace.update(cx, |w, _| w.hold_first_delivery());
    let log =
        birchpad::large_file::OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap());
    search_for(
        &workspace,
        "hi.",
        FindOptions {
            mode: SearchMode::Regex,
            match_case: true,
            ..Default::default()
        },
        cx,
    );
    act(
        &workspace,
        FindBarEvent::FindAll {
            all_documents: false,
        },
        cx,
    );
    cx.run_until_parked();
    act(
        &workspace,
        FindBarEvent::Find(birchpad_core::search::Direction::Forward),
        cx,
    );
    cx.run_until_parked();
    let selected = birchpad_i18n::t!("large-file.match", offset = 0);
    log.read_with(cx, |v, _| assert_eq!(v.notice(), Some(selected.as_str())));
    first.send(()).unwrap();
    cx.run_until_parked();
    log.read_with(cx, |v, _| assert_eq!(v.notice(), Some(selected.as_str())));
    workspace.read_with(cx, |w, cx| assert!(!w.search_results.read(cx).running()));
}
