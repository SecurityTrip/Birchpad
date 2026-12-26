use std::fs;

use birchpad_core::search::SearchMode;
use gpui_kit::{TestAppContext, VisualTestContext};

use crate::workspace::{active_text, open_workspace, secondary, tab_names};
use birchpad::app_state::AppState;
use birchpad::find::FindTab;
use birchpad::find::{FindBarEvent, FindOptions, FolderSearch};
use birchpad::find_in_files::*;
use birchpad::workspace::Workspace;
use birchpad_config::FindInFilesState;
use birchpad_io::search_files::Skipped;
use gpui_kit::Entity;
use std::path::Path;

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../io/tests/fixtures")
        .join(name);
    fs::read(path).unwrap()
}

#[test]
fn skipped_files_are_described_in_one_phrase() {
    let mut counts = SkipCounts::default();
    assert_eq!(counts.describe(), "");
    counts.add(Skipped::Binary);
    assert_eq!(counts.describe(), "; 1 binary file skipped");
    counts.add(Skipped::Failed);
    counts.add(Skipped::Failed);
    counts.add(Skipped::ReadOnly);
    assert_eq!(
        counts.describe(),
        "; 2 unreadable files, 1 binary file and 1 read-only file skipped"
    );
    counts.add(Skipped::NotExact);
    assert!(
        counts
            .describe()
            .contains("1 not exactly decodable file and 1 read-only file skipped")
    );
}

// --- In the window -------------------------------------------------------------------------

/// Sets up the Find in Files tab: the text to find, the folder and the filters.
fn search_files(
    workspace: &Entity<Workspace>,
    pattern: &str,
    directory: &Path,
    filters: &str,
    cx: &mut VisualTestContext,
) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.show(
                FindTab::FindInFiles,
                Some(pattern.to_owned()),
                None,
                window,
                cx,
            );
            bar.set_directory(directory, window, cx);
            bar.set_filters(filters, window, cx);
        });
    });
}

fn act(workspace: &Entity<Workspace>, event: FindBarEvent, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        let bar = workspace.find_bar.clone();
        workspace.on_find_bar_event(&bar, &event, window, cx);
    });
}

fn status(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    workspace.read_with(cx, |workspace, cx| {
        workspace.find_bar.read(cx).status_text()
    })
}

fn rows(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |workspace, cx| {
        workspace.search_results.read(cx).rows_text()
    })
}

/// Find All in files, run to the end.
fn find_all(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    act(workspace, FindBarEvent::FindInFiles, cx);
    cx.run_until_parked();
    status(workspace, cx)
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

fn open(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(path, window, cx)
    });
    cx.run_until_parked();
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

#[gpui_kit::test]
fn late_file_progress_cannot_overwrite_a_completed_document_search(cx: &mut TestAppContext) {
    use birchpad::search_results::{FileResults, ResultLocation};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, "foo").unwrap();
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "foo", dir.path(), "*.txt", cx);
    // Finish a newer group before the event loop can deliver the directory listing.
    workspace.update_in(cx, |ws, window, cx| {
        ws.find_in_files(window, cx);
        ws.search_results.update(cx, |p, cx| {
            let file = FileResults::new(ResultLocation::File(path), "current".into(), vec![], 0);
            let token = p.begin("absent", file, cx);
            assert_eq!(p.finish(&token, None, cx), Some(0));
        });
        ws.report(Some("Find All: 0 hits".into()), true, cx);
    });
    cx.run_until_parked();
    assert_eq!(status(&workspace, cx).as_deref(), Some("Find All: 0 hits"));
    let shown = rows(&workspace, cx);
    assert!(shown[0].starts_with("Search \"absent\""));
    assert!(shown[1].starts_with("Search \"foo\""));
}

#[gpui_kit::test]
fn finds_in_the_files_that_the_filters_take(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "foo\nbar").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/b.txt"), "x foo foo\r\nFOO").unwrap();
    fs::write(dir.path().join("c.rs"), "foo").unwrap();
    fs::write(dir.path().join("d.txt"), "nothing").unwrap();
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "foo", dir.path(), "*.txt", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 4 hits in 2 files of 3 searched")
    );
    assert_eq!(
        rows(&workspace, cx),
        [
            "Search \"foo\" (4 hits in 2 files of 3 searched)".to_owned(),
            format!("  {} (1)", shown(&dir.path().join("a.txt"))),
            "    Line 1: foo".to_owned(),
            format!("  {} (3)", shown(&dir.path().join("sub").join("b.txt"))),
            "    Line 1: x foo foo".to_owned(),
            "    Line 2: FOO".to_owned(),
        ]
    );

    // Without subfolders, and with options of the panel: match case.
    workspace.update(cx, |workspace, cx| {
        workspace.find_bar.update(cx, |bar, _| {
            bar.folder.subfolders = false;
            bar.options.match_case = true;
        });
    });
    search_files(&workspace, "FOO", dir.path(), "", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 0 hits in 0 files of 3 searched"),
        "a.txt, c.rs and d.txt, without sub/b.txt"
    );
    assert_eq!(
        rows(&workspace, cx)[0],
        "Search \"FOO\" (0 hits in 0 files of 3 searched)",
        "an empty search is listed too, above the earlier one"
    );
}

fn open_log(
    workspace: &Entity<Workspace>,
    path: &Path,
    cx: &mut VisualTestContext,
) -> Entity<birchpad::large_file::LargeFileViewer> {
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
        birchpad::large_file::OPENED.with(|o| o.borrow().as_ref().unwrap().upgrade().unwrap())
    })
}

#[gpui_kit::test]
fn f4_does_not_apply_decoded_columns_to_a_log_opened_after_search(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.log");
    fs::write(&path, b"\xe9 needle here").unwrap();
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    assert!(find_all(&workspace, cx).unwrap().contains("1 hit"));
    open_log(&workspace, &path, cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 0));
    assert_eq!(
        status(&workspace, cx),
        Some(birchpad_i18n::t!("large-file.search-again"))
    );
}

#[gpui_kit::test]
fn f4_prefers_exact_log_paths_after_rotation_creates_aliases(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Logs");
    fs::create_dir(&folder).unwrap();
    let alias = dir.path().join("LOGS");
    #[cfg(unix)]
    if !alias.exists() {
        std::os::unix::fs::symlink(&folder, &alias).unwrap();
    }
    let a = folder.join("a.log");
    let b = folder.join("b.log");
    fs::write(&a, "old").unwrap();
    fs::write(&b, "needle").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let first = open_log(&workspace, &a, cx);
    cx.run_until_parked();
    open_log(&workspace, &b, cx);
    cx.run_until_parked();
    fs::rename(&a, dir.path().join("previous")).unwrap();
    fs::hard_link(&b, &a).unwrap();
    first.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    for root in [&folder, &alias].into_iter().filter(|root| root.exists()) {
        search_files(&workspace, "needle", root, "*.log", cx);
        assert!(find_all(&workspace, cx).unwrap().contains("2 hits"));
        for path in [&a, &b] {
            cx.simulate_keystrokes("f4");
            cx.run_until_parked();
            workspace.read_with(cx, |ws, cx| {
                let view = ws.active_view(cx).unwrap();
                assert_eq!(
                    view.read(cx).buffer.read(cx).log_source(),
                    Some(path.as_path())
                );
            });
            assert_eq!(selection(&workspace, cx), (0, 6));
            // Refreshing the first must not invalidate the second result.
            if path == &a {
                first.update(cx, |v, cx| v.refresh(cx));
                cx.run_until_parked();
            }
        }
    }
}

#[gpui_kit::test]
fn a_file_search_invalidates_a_changed_log_until_refresh(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.log");
    fs::write(&path, "a needle").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let log = open_log(&workspace, &path, cx);
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "a needle");
    fs::write(&path, "a longer needle").unwrap();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    assert!(find_all(&workspace, cx).unwrap().contains("0 hits"));
    assert_eq!(active_text(&workspace, cx), "");
    assert!(log.read_with(cx, |v, _| v.notice().is_some()));
    log.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "a longer needle");
}

#[gpui_kit::test]
fn f4_rejects_a_refreshed_log_even_at_the_same_length(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.log");
    fs::write(&path, "a needle").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let log = open_log(&workspace, &path, cx);
    cx.run_until_parked();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    assert!(find_all(&workspace, cx).unwrap().contains("1 hit"));
    fs::write(&path, "changed!").unwrap();
    log.update(cx, |v, cx| v.refresh(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(active_text(&workspace, cx), "changed!");
    assert_eq!(selection(&workspace, cx), (0, 0));
    assert_eq!(
        status(&workspace, cx),
        Some(birchpad_i18n::t!("large-file.search-again"))
    );
}

#[gpui_kit::test]
fn f4_respects_the_log_viewport_limit_for_multiline_matches(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let limit = birchpad_io::large_file::VIEWPORT_BYTES as usize;
    let (workspace, cx) = open_workspace(cx);
    for len in [4097, limit, limit + 1] {
        let name = format!("{len}.log");
        let path = dir.path().join(&name);
        let hit = format!("X\n{}", "Y".repeat(len - 2));
        fs::write(&path, format!("before{hit}{}", "z".repeat(limit))).unwrap();
        let log = open_log(&workspace, &path, cx);
        cx.run_until_parked();
        workspace.update(cx, |ws, cx| {
            ws.find_bar
                .update(cx, |bar, _| bar.options.mode = SearchMode::Regex)
        });
        search_files(&workspace, r"X\nY+", dir.path(), &name, cx);
        assert!(find_all(&workspace, cx).unwrap().contains("1 hit"));
        cx.simulate_keystrokes("f4");
        cx.run_until_parked();
        let (start, end) = selection(&workspace, cx);
        if len <= limit {
            assert_eq!(end - start, len);
            assert_eq!(&active_text(&workspace, cx)[start..end], hit);
        } else {
            assert_eq!(start, end);
            assert_eq!(
                log.read_with(cx, |v, _| v.notice().map(str::to_owned)),
                Some(birchpad_i18n::t!("io.log-match-too-long"))
            );
        }
    }
}

#[gpui_kit::test]
fn f4_after_cancelling_before_the_first_index_batch_skips_the_bom(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.log");
    fs::write(&path, "\u{feff}abcneedle").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let log = open_log(&workspace, &path, cx);
    let release = log.update(cx, |v, _| v.pause_before_first_index_batch());
    cx.run_until_parked();
    log.update(cx, |v, cx| v.cancel_index(cx));
    release.send(()).unwrap();
    cx.run_until_parked();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    assert!(find_all(&workspace, cx).unwrap().contains("1 hit"));
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    let (start, end) = selection(&workspace, cx);
    assert_eq!(&active_text(&workspace, cx)[start..end], "needle");
}

#[gpui_kit::test]
fn clearing_file_results_cancels_an_index_waiting_jump(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.log");
    fs::write(&path, "first\nneedle").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let log = open_log(&workspace, &path, cx);
    let release = log.update(cx, |v, _| v.pause_before_first_index_batch());
    cx.run_until_parked();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    assert!(find_all(&workspace, cx).unwrap().contains("1 hit"));
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| {
        ws.search_results.update(cx, |panel, cx| panel.clear(cx))
    });
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 0));
    assert_eq!(active_text(&workspace, cx), "first\nneedle");
}

#[gpui_kit::test]
fn cancelling_the_index_releases_a_waiting_file_match(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.log");
    let row = format!("{}\n", "x".repeat(1023));
    fs::write(&path, format!("{}needle", row.repeat(9000))).unwrap();
    let (workspace, cx) = open_workspace(cx);
    let log = open_log(&workspace, &path, cx);
    let release = log.update(cx, |v, _| v.pause_after_index_prefix());
    cx.run_until_parked();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    assert!(find_all(&workspace, cx).unwrap().contains("1 hit"));
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 0));
    log.update(cx, |v, cx| v.cancel_index(cx));
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(selection(&workspace, cx), (0, 0));
    assert_eq!(
        log.read_with(cx, |v, _| v.notice().map(str::to_owned)),
        Some(birchpad_i18n::t!("large-file.not-indexed"))
    );
}

#[gpui_kit::test]
fn f4_loads_a_log_match_beyond_the_first_fragment(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.log");
    fs::write(
        &path,
        format!("\u{feff}{}한 needle", "line\r\n".repeat(30_000)),
    )
    .unwrap();
    let (workspace, cx) = open_workspace(cx);
    open_log(&workspace, &path, cx);
    cx.run_until_parked();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    find_all(&workspace, cx);
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    let (start, end) = selection(&workspace, cx);
    assert_eq!(&active_text(&workspace, cx)[start..end], "needle");
    workspace.read_with(cx, |ws, cx| {
        let view = ws.active_view(cx).unwrap();
        let buffer = view.read(cx).buffer.read(cx);
        assert_eq!(buffer.log_window().unwrap().first_line, Some(30_001));
    });
}

#[gpui_kit::test]
fn a_log_with_non_utf8_columns_is_reported_instead_of_selecting_unrelated_bytes(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.log");
    fs::write(&path, b"\xe9 needle here").unwrap();
    let (workspace, cx) = open_workspace(cx);
    open_log(&workspace, &path, cx);
    cx.run_until_parked();
    search_files(&workspace, "needle", dir.path(), "*.log", cx);
    let message = find_all(&workspace, cx).unwrap();
    assert!(
        message.ends_with("1 not exactly decodable file skipped"),
        "{message}"
    );
    assert_eq!(rows(&workspace, cx).len(), 1);
}

#[gpui_kit::test]
fn f4_opens_a_file_result_and_selects_its_match(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    fs::write(&path, "first\nthe needle here\nneedle").unwrap();
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "needle", dir.path(), "", cx);
    find_all(&workspace, cx);
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), ["notes.txt"], "replaces new 1");
    assert_eq!(selection(&workspace, cx), (10, 16));
    cx.simulate_keystrokes("f4");
    assert_eq!(selection(&workspace, cx), (22, 28));
    // The file changed meanwhile: a result past its end goes to the end.
    workspace.update_in(cx, |workspace, _, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.update(cx, |view, cx| view.select_in_line(99, 30..40, cx));
    });
    let len = active_text(&workspace, cx).len();
    assert_eq!(selection(&workspace, cx), (len, len));
}

#[gpui_kit::test]
fn open_documents_are_searched_and_changed_as_they_are_in_their_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("open.txt");
    fs::write(&path, "saved text").unwrap();
    let (workspace, cx) = open_workspace(cx);
    open(&workspace, &path, cx);
    cx.simulate_input("unsaved word ");
    search_files(&workspace, "word", dir.path(), "", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 1 hit in 1 file of 1 searched")
    );
    // Its result is the tab, not the file.
    cx.simulate_keystrokes("f4");
    assert_eq!(selection(&workspace, cx), (8, 12));

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.replace_input_for_tests("phrase", window, cx);
        });
    });
    act(&workspace, FindBarEvent::ReplaceInFiles, cx);
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    assert_eq!(
        status(&workspace, cx).as_deref(),
        Some("Replace in Files: 1 occurrence replaced in 1 file")
    );
    assert_eq!(active_text(&workspace, cx), "unsaved phrase saved text");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "saved text",
        "not saved"
    );
    cx.simulate_keystrokes(&secondary("z"));
    assert_eq!(active_text(&workspace, cx), "unsaved word saved text");
}

#[gpui_kit::test]
fn replace_reserves_each_batch_and_rechecks_logs_between_batches(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..33 {
        fs::write(dir.path().join(format!("{i:02}.txt")), "one").unwrap();
    }
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "one", dir.path(), "*.txt", cx);
    let release = workspace.update_in(cx, |ws, window, cx| {
        ws.find_bar
            .update(cx, |bar, cx| bar.replace_input_for_tests("1", window, cx));
        let release = ws.pause_next_save();
        ws.replace_in_files(window, cx);
        release
    });
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    let first = dir.path().join("00.txt");
    let last = dir.path().join("32.txt");
    assert_eq!(fs::read_to_string(&first).unwrap(), "one");
    workspace.update_in(cx, |ws, window, cx| {
        ws.dispatch(
            &birchpad_commands::Invocation::with_args(
                "file.open-large",
                serde_json::json!({"path":first}),
            ),
            window,
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), ["new 1"]);
    open_log(&workspace, &last, cx);
    cx.run_until_parked();
    // An active batch path now aliases a log opened after reservation.
    let relinked = dir.path().join("01.txt");
    fs::remove_file(&relinked).unwrap();
    fs::hard_link(&last, &relinked).unwrap();
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(first).unwrap(), "1");
    assert_eq!(fs::read_to_string(last).unwrap(), "one");
    assert_eq!(active_text(&workspace, cx), "one");
}

#[gpui_kit::test]
fn replace_in_files_skips_the_entire_open_log(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Logs");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("protected.txt");
    let alternate = dir.path().join("LOGS");
    let root = if alternate.exists() {
        &alternate
    } else {
        &folder
    };
    let source = format!("{}one", "x".repeat(8192));
    fs::write(&path, &source).unwrap();
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &birchpad_commands::Invocation::with_args(
                    "file.open-large",
                    serde_json::json!({"path":path}),
                ),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    search_files(&workspace, "one", root, "*.txt", cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .find_bar
            .update(cx, |bar, cx| bar.replace_input_for_tests("1", window, cx));
    });
    act(&workspace, FindBarEvent::ReplaceInFiles, cx);
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    assert!(fs::read_to_string(path).unwrap() == source);
}

#[gpui_kit::test]
fn replace_in_files_asks_first_and_changes_files_on_disk(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.log");
    fs::write(&a, "one two one").unwrap();
    fs::write(&b, "one").unwrap();
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "one", dir.path(), "*.txt", cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.replace_input_for_tests("1", window, cx);
        });
    });

    // Cancel changes nothing.
    act(&workspace, FindBarEvent::ReplaceInFiles, cx);
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&a).unwrap(), "one two one");

    act(&workspace, FindBarEvent::ReplaceInFiles, cx);
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    assert_eq!(
        status(&workspace, cx).as_deref(),
        Some("Replace in Files: 2 occurrences replaced in 1 file")
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "1 two 1");
    assert_eq!(fs::read_to_string(&b).unwrap(), "one", "not in the filters");

    // Nothing left to replace: a failure, and no file is touched.
    act(&workspace, FindBarEvent::ReplaceInFiles, cx);
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    assert_eq!(
        status(&workspace, cx).as_deref(),
        Some("Replace in Files: 0 occurrences replaced in 0 files")
    );
}

#[gpui_kit::test]
fn folders_and_filters_that_cannot_be_searched_are_reported(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("file.txt"), "x").unwrap();
    let (workspace, cx) = open_workspace(cx);

    search_files(&workspace, "x", Path::new("  "), "", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: choose a folder")
    );
    let missing = dir.path().join("missing");
    search_files(&workspace, "x", &missing, "", cx);
    assert_eq!(
        find_all(&workspace, cx),
        Some(format!("Find in Files: {} does not exist", shown(&missing)))
    );
    let file = dir.path().join("file.txt");
    search_files(&workspace, "x", &file, "", cx);
    assert_eq!(
        find_all(&workspace, cx),
        Some(format!("Find in Files: {} is not a folder", shown(&file)))
    );
    search_files(&workspace, "x", dir.path(), "*.txt !", cx);
    assert!(
        find_all(&workspace, cx)
            .is_some_and(|status| status.starts_with("Find in Files: \"!\" leaves out nothing"))
    );
    search_files(&workspace, "", dir.path(), "", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find: the search text is empty")
    );
    let regex = FindOptions {
        mode: SearchMode::Regex,
        ..FindOptions::default()
    };
    workspace.update(cx, |workspace, cx| {
        workspace.find_bar.update(cx, |bar, _| bar.options = regex);
    });
    search_files(&workspace, "(", dir.path(), "", cx);
    assert!(
        find_all(&workspace, cx)
            .is_some_and(|status| status.starts_with("Find: invalid regular expression"))
    );
    assert!(rows(&workspace, cx).is_empty(), "none of them searched");
    // Replace in Files refuses the same way, before asking anything.
    search_files(&workspace, "x", &missing, "", cx);
    act(&workspace, FindBarEvent::ReplaceInFiles, cx);
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
}

#[gpui_kit::test]
fn empty_folders_binary_files_and_stopping(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let (workspace, cx) = open_workspace(cx);
    search_files(&workspace, "a", &empty, "", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 0 hits in 0 files of 0 searched")
    );

    fs::write(dir.path().join("nul.bin"), fixture("nul-bytes.txt")).unwrap();
    fs::write(dir.path().join("text.txt"), "a").unwrap();
    search_files(&workspace, "a", dir.path(), "", cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 1 hit in 1 file of 2 searched; 1 binary file skipped")
    );

    // Stop before the folder has been listed: nothing is searched.
    act(&workspace, FindBarEvent::FindInFiles, cx);
    let running = workspace.read_with(cx, |workspace, cx| workspace.files_running(cx));
    assert!(running);
    // A second start while one runs is ignored.
    act(&workspace, FindBarEvent::FindInFiles, cx);
    act(&workspace, FindBarEvent::StopFiles, cx);
    cx.run_until_parked();
    assert_eq!(
        status(&workspace, cx).as_deref(),
        Some("Find in Files: 0 hits in 0 files of 0 searched (stopped)")
    );
    let running = workspace.read_with(cx, |workspace, cx| workspace.files_running(cx));
    assert!(!running);
    // Stop with nothing running does nothing.
    act(&workspace, FindBarEvent::StopFiles, cx);
}

#[gpui_kit::test]
fn the_folder_follows_the_current_document_and_is_remembered(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let path = dir.path().join("doc.txt");
    fs::write(&path, "x").unwrap();
    let (workspace, cx) = open_workspace(cx);
    let directory = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.find_bar.read(cx).directory(cx)
        })
    };

    // An untitled document has no folder: the field stays empty.
    cx.simulate_keystrokes(&secondary("shift-f"));
    assert_eq!(directory(cx), "");
    open(&workspace, &path, cx);
    // An empty field is filled in from the document even without Follow current doc.
    cx.simulate_keystrokes(&secondary("shift-f"));
    assert_eq!(directory(cx), shown(dir.path()));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.set_directory(elsewhere.path(), window, cx);
        });
    });
    cx.simulate_keystrokes(&secondary("shift-f"));
    assert_eq!(
        directory(cx),
        shown(elsewhere.path()),
        "a typed folder stays"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.find_bar.update(cx, |bar, _| {
            bar.folder = FolderSearch {
                subfolders: false,
                hidden: true,
                follow_current_document: true,
            };
        });
    });
    cx.simulate_keystrokes(&secondary("shift-f"));
    assert_eq!(directory(cx), shown(dir.path()), "it follows");

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.show(FindTab::FindInFiles, Some("x".into()), None, window, cx);
            bar.set_filters("*.txt", window, cx);
        });
    });
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 1 hit in 1 file of 1 searched")
    );
    let remembered = cx.update(|_, cx| AppState::global(cx).state.find_in_files.clone());
    assert_eq!(
        remembered,
        FindInFilesState {
            filters: "*.txt".into(),
            directory: Some(dir.path().to_owned()),
            subfolders: false,
            hidden: true,
            follow_current_document: true,
        }
    );
}

#[gpui_kit::test]
fn typing_a_directory_overrides_following_a_saved_document(cx: &mut TestAppContext) {
    let source = tempfile::tempdir().unwrap();
    let chosen = tempfile::tempdir().unwrap();
    let active = source.path().join("active.txt");
    let result = chosen.path().join("result.txt");
    fs::write(&active, "needle in the active file").unwrap();
    fs::write(&result, "needle in the selected folder").unwrap();
    let (workspace, cx) = open_workspace(cx);
    open(&workspace, &active, cx);

    cx.update(|_, cx| {
        cx.global_mut::<AppState>()
            .settings
            .searching
            .folder_from_document = true;
    });
    cx.simulate_keystrokes(&secondary("shift-f"));
    cx.simulate_input("needle");
    let path = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.find_bar.read(cx).directory(cx)
        })
    };
    assert_eq!(path(cx), shown(source.path()));
    crate::workspace::click_on("follow-current", gpui_kit::MouseButton::Left, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_bar.update(cx, |bar, cx| {
            bar.focus_directory_for_tests(window, cx);
        });
    });
    cx.simulate_input(&shown(chosen.path()));
    assert_eq!(path(cx), shown(chosen.path()));

    // Searching from the directory field and reopening the tab both keep the override.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        rows(&workspace, cx)
            .iter()
            .any(|row| row.contains(&shown(&result)))
    );
    assert!(
        !rows(&workspace, cx)
            .iter()
            .any(|row| row.contains(&shown(&active)))
    );
    assert_eq!(path(cx), shown(chosen.path()));
    crate::workspace::click_on("close-find", gpui_kit::MouseButton::Left, cx);
    assert!(!workspace.read_with(cx, |workspace, cx| workspace.find_bar.read(cx).visible));
    cx.simulate_keystrokes(&secondary("shift-f"));
    assert_eq!(path(cx), shown(chosen.path()));
    let remembered = cx.update(|_, cx| AppState::global(cx).state.find_in_files.clone());
    assert_eq!(remembered.directory.as_deref(), Some(chosen.path()));
    assert!(!remembered.follow_current_document);

    // Re-enabling the checkbox explicitly switches back to the active file's folder.
    crate::workspace::click_on("follow-current", gpui_kit::MouseButton::Left, cx);
    assert_eq!(
        find_all(&workspace, cx).as_deref(),
        Some("Find in Files: 1 hit in 1 file of 1 searched")
    );
    assert_eq!(path(cx), shown(source.path()));
}

#[gpui_kit::test]
fn forbidden_replacement_never_prompts_or_writes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "a").unwrap();
    let (w, cx) = open_workspace(cx);
    search_files(&w, "a", dir.path(), "*", cx);
    for forbidden in [true, false] {
        cx.update(|_, cx| {
            let state = cx.global_mut::<AppState>();
            state.full_read_only = !forbidden;
            state.saving_forbidden = forbidden;
        });
        act(&w, FindBarEvent::ReplaceInFiles, cx);
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt());
        assert_eq!(fs::read(&file).unwrap(), b"a");
    }
}

#[gpui_kit::test]
fn stopping_after_listing_prevents_open_and_closed_edits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let closed = dir.path().join("b.txt");
    fs::write(&file, "a").unwrap();
    fs::write(&closed, "a").unwrap();
    let (w, cx) = open_workspace(cx);
    open(&w, &file, cx);
    search_files(&w, "a", dir.path(), "*", cx);
    let (tx, rx) = futures::channel::oneshot::channel();
    w.update(cx, |w, _| w.pause_after_listing = Some(rx));
    act(&w, FindBarEvent::ReplaceInFiles, cx);
    cx.simulate_prompt_answer("Replace");
    cx.run_until_parked();
    act(&w, FindBarEvent::StopFiles, cx);
    tx.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(active_text(&w, cx), "a");
    assert_eq!(fs::read(closed).unwrap(), b"a");
    assert!(!w.read_with(cx, |w, cx| w.files_running(cx)));
}

#[gpui_kit::test]
fn a_hard_link_is_replaced_once_and_uses_its_open_buffer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let alias = dir.path().join("b.txt");
    fs::write(&file, "a").unwrap();
    fs::hard_link(&file, &alias).unwrap();
    let (w, cx) = open_workspace(cx);
    let replace = |mask: &str, cx: &mut VisualTestContext| {
        search_files(&w, "a", dir.path(), mask, cx);
        w.update_in(cx, |w, win, cx| {
            w.find_bar
                .update(cx, |bar, cx| bar.replace_input_for_tests("aa", win, cx))
        });
        act(&w, FindBarEvent::ReplaceInFiles, cx);
        cx.simulate_prompt_answer("Replace");
        cx.run_until_parked();
    };
    replace("*.txt", cx);
    assert_eq!(fs::read(&file).unwrap(), b"aa");
    open(&w, &file, cx);
    open(&w, &alias, cx);
    assert_eq!(tab_names(&w, cx).len(), 1);
    replace("b.txt", cx);
    assert_eq!(active_text(&w, cx), "aaaa");
    assert_eq!(fs::read(alias).unwrap(), b"aa");
}
