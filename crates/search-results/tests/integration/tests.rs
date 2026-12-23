#![allow(
    clippy::single_range_in_vec_init,
    clippy::type_complexity,
    reason = "expected results written out"
)]

use birchpad_core::search::LineHit;
use birchpad_search_results::*;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    WindowOptions,
};

fn hit(line: usize, text: &str, matches: usize) -> LineHit {
    LineHit {
        line,
        text: text.to_owned(),
        highlights: Vec::new(),
        target: 0..1,
        matches,
    }
}

fn file(name: &str, lines: Vec<LineHit>) -> FileResults {
    let hits = lines.iter().map(|line| line.matches).sum();
    FileResults::new(
        ResultLocation::File(name.into()),
        name.to_owned(),
        lines,
        hits,
    )
}

/// The panel of a new window, focused, with a search for "foo" in a.txt (three hits on two
/// lines) and b.txt (one), of five documents searched.
fn panel_with_results(cx: &mut TestAppContext) -> (Entity<SearchResults>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let opening = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
            cx.new(SearchResults::new)
        })
    });
    let (window, results) = cx
        .foreground_executor()
        .block_test(opening)
        .expect("open the test window");
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    results.update_in(cx, |results, window, cx| {
        let run = SearchRun::new(
            "foo",
            vec![
                file("a.txt", vec![hit(0, "foo foo", 2), hit(2, "foo", 1)]),
                file("b.txt", vec![hit(1, "x foo", 1)]),
            ],
            5,
        );
        results.add(run, cx);
        window.focus(&results.focus_handle, cx);
    });
    cx.run_until_parked();
    (results, cx)
}

fn rows(results: &Entity<SearchResults>, cx: &mut VisualTestContext) -> Vec<String> {
    results.read_with(cx, |results, _| results.rows_text())
}

fn selected(results: &Entity<SearchResults>, cx: &mut VisualTestContext) -> Option<usize> {
    results.read_with(cx, |results, _| results.selected)
}

#[gpui_kit::test]
fn remove_a_folded_search_without_changing_the_newer_results(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |p, cx| {
        p.wrap = true;
        cx.notify();
    });
    cx.run_until_parked();
    click_row(0, Modifiers::none(), MouseButton::Left, cx);
    assert_eq!(rows(&results, cx).len(), 1);
    results.update(cx, |p, cx| {
        p.add(
            SearchRun::new("new", vec![file("new.txt", vec![hit(0, "new", 1)])], 1),
            cx,
        );
    });
    cx.run_until_parked();
    let both = rows(&results, cx);
    assert_eq!(both.len(), 4);
    let heading = cx.debug_bounds("search-result-3").unwrap();
    cx.simulate_click(
        heading.origin + gpui_kit::point(gpui_kit::px(30.), gpui_kit::px(10.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(rows(&results, cx), &both[..3]);
}

#[gpui_kit::test]
fn a_click_before_repaint_cannot_fold_a_removed_heading(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent as _, MouseDownEvent, MouseUpEvent};
    let (results, cx) = panel_with_results(cx);
    let position = cx.debug_bounds("search-result-0").unwrap().center();
    cx.update(|window, cx| {
        results.update(cx, |p, cx| p.remove(0, cx));
        // Deliver a second click while the previous frame's handlers are still installed.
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
    });
    cx.run_until_parked();
    assert!(rows(&results, cx).is_empty());
}

#[gpui_kit::test]
fn a_new_search_cannot_inherit_a_pending_remove_click(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    let heading = cx.debug_bounds("search-result-0").unwrap();
    let remove = heading.origin + gpui_kit::point(gpui_kit::px(30.), gpui_kit::px(10.));
    cx.simulate_mouse_down(remove, MouseButton::Left, Modifiers::none());
    results.update(cx, |p, cx| {
        p.add(
            SearchRun::new("foo", vec![file("new.txt", vec![hit(0, "foo", 1)])], 1),
            cx,
        );
    });
    cx.run_until_parked();
    let both = rows(&results, cx);
    assert_eq!(both.len(), 9);
    cx.simulate_mouse_up(remove, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(rows(&results, cx), both);
}

#[gpui_kit::test]
fn delete_removes_the_selected_line_and_what_it_leaves_empty(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    // Nothing selected: Delete removes nothing.
    cx.simulate_keystrokes("delete");
    assert_eq!(rows(&results, cx).len(), 6);

    cx.simulate_keystrokes("down down down delete");
    assert_eq!(
        rows(&results, cx),
        [
            "Search \"foo\" (2 hits in 2 files of 5 searched)",
            "  a.txt (1)",
            "    Line 3: foo",
            "  b.txt (1)",
            "    Line 2: x foo",
        ],
        "the line's two hits no longer count"
    );
    assert_eq!(selected(&results, cx), Some(2), "the next line");
    // The last line of a document takes the document with it.
    cx.simulate_keystrokes("delete");
    assert_eq!(
        rows(&results, cx),
        [
            "Search \"foo\" (1 hit in 1 file of 5 searched)",
            "  b.txt (1)",
            "    Line 2: x foo",
        ]
    );
    assert_eq!(
        selected(&results, cx),
        Some(2),
        "the last row, past the end"
    );
    // The last document of a search takes the search with it.
    cx.simulate_keystrokes("delete");
    assert!(rows(&results, cx).is_empty());
    assert_eq!(selected(&results, cx), None);
    cx.simulate_keystrokes("delete down enter shift-delete");
    assert!(rows(&results, cx).is_empty());
}

#[gpui_kit::test]
fn delete_on_a_search_or_a_document_removes_everything_under_it(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |results, cx| {
        results.add(
            SearchRun::new("x", vec![file("c.txt", vec![hit(4, "x", 1)])], 1),
            cx,
        );
    });
    // The newer search is on top; its heading is row 0, the older one's row 3.
    cx.simulate_keystrokes("down down down down delete");
    assert_eq!(
        rows(&results, cx),
        [
            "Search \"x\" (1 hit in 1 file of 1 searched)",
            "  c.txt (1)",
            "    Line 5: x",
        ]
    );
    // Delete with a modifier is not Delete.
    cx.simulate_keystrokes("up shift-delete");
    assert_eq!(rows(&results, cx).len(), 3);
    cx.simulate_keystrokes("delete");
    assert!(
        rows(&results, cx).is_empty(),
        "the search went with its only document"
    );
    // F4 has nothing to go to.
    let stepped = results.update(cx, |results, cx| results.step(true, cx));
    assert!(!stepped);
}

#[gpui_kit::test]
fn the_right_click_menu_removes_copies_folds_and_clears(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    let right_click = |index: usize, cx: &mut VisualTestContext| {
        let selector: &'static str = format!("search-result-{index}").leak();
        let center = cx.debug_bounds(selector).expect("drawn").center();
        cx.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(center, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    };
    let clipboard = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };

    // Remove, Copy Selected Line, Copy Selected Pathname, Open Selected Pathname, Open All,
    // Fold All, Unfold All, Wrap Long Lines, Purge for Every Search, Find in These Search
    // Results..., Clear All; the arrow
    // keys skip the items that are disabled for the row.
    right_click(5, cx);
    assert_eq!(selected(&results, cx), Some(5), "the right click selects");
    cx.simulate_keystrokes("down down enter");
    assert_eq!(clipboard(cx).as_deref(), Some("x foo"));
    right_click(2, cx);
    cx.simulate_keystrokes("down down down enter");
    assert_eq!(clipboard(cx).as_deref(), Some("a.txt"));
    right_click(2, cx);
    cx.simulate_keystrokes("down enter");
    assert_eq!(rows(&results, cx)[2], "    Line 3: foo", "removed");

    // A search heading has neither a line nor a path to copy or open.
    right_click(0, cx);
    cx.simulate_keystrokes("down down down enter");
    assert_eq!(
        rows(&results, cx),
        ["Search \"foo\" (2 hits in 2 files of 5 searched)"],
        "folded"
    );
    right_click(0, cx);
    cx.simulate_keystrokes("down down down down enter");
    assert_eq!(rows(&results, cx).len(), 5, "unfolded");
    // A document has no line to copy.
    right_click(1, cx);
    cx.simulate_keystrokes("down down enter");
    assert_eq!(clipboard(cx).as_deref(), Some("a.txt"));
    // Escape closes the menu without doing anything.
    right_click(1, cx);
    cx.simulate_keystrokes("down escape");
    assert_eq!(rows(&results, cx).len(), 5);
    right_click(1, cx);
    cx.simulate_keystrokes("down down down down down down down down down down enter");
    assert!(rows(&results, cx).is_empty(), "cleared");
}

fn copy_key(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    });
}

fn select_all_key(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
}

fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn click_row(index: usize, modifiers: Modifiers, button: MouseButton, cx: &mut VisualTestContext) {
    let selector: &'static str = format!("search-result-{index}").leak();
    let center = cx.debug_bounds(selector).expect("drawn").center();
    cx.simulate_mouse_down(center, button, modifiers);
    cx.simulate_mouse_up(center, button, modifiers);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn copy_all_includes_folded_files_and_searches_without_headings(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    // Fold the oldest search, then add a second search above it.
    click_row(0, Modifiers::none(), MouseButton::Left, cx);
    results.update(cx, |results, cx| {
        results.add(
            SearchRun::new("x", vec![file("c.txt", vec![hit(4, "x", 1)])], 1),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(rows(&results, cx).len(), 4);
    select_all_key(cx);
    copy_key(cx);
    assert_eq!(rows(&results, cx).len(), 9);
    assert_eq!(clipboard(cx).as_deref(), Some("x\nfoo foo\nfoo\nx foo"));
    // Copy must not drop or change results, and Delete must not delete an arbitrary row.
    cx.simulate_keystrokes("delete");
    assert_eq!(rows(&results, cx).len(), 9);
    results.update(cx, |results, cx| results.clear(cx));
    select_all_key(cx);
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("x\nfoo foo\nfoo\nx foo"));
}

#[gpui_kit::test]
fn mouse_multiselect_copies_in_panel_order_and_right_click_keeps_selection(
    cx: &mut TestAppContext,
) {
    let (results, cx) = panel_with_results(cx);
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    click_row(5, Modifiers::none(), MouseButton::Left, cx);
    click_row(2, secondary, MouseButton::Left, cx);
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nx foo"));
    click_row(5, Modifiers::none(), MouseButton::Right, cx);
    // Remove is disabled for a multiple selection; Copy Selected Lines is the first action.
    cx.simulate_keystrokes("down enter");
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nx foo"));
    click_row(2, secondary, MouseButton::Left, cx);
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("x foo"));
    click_row(2, Modifiers::none(), MouseButton::Left, cx);
    click_row(
        5,
        Modifiers {
            shift: true,
            ..Modifiers::none()
        },
        MouseButton::Left,
        cx,
    );
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nfoo\nx foo"));
    // A plain click resets the multiselection.
    click_row(3, Modifiers::none(), MouseButton::Left, cx);
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo"));
    assert_eq!(selected(&results, cx), Some(3));
}

#[gpui_kit::test]
fn keyboard_ranges_and_new_results_do_not_copy_stale_indices(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    cx.simulate_keystrokes("down down down shift-down shift-down shift-down");
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nfoo\nx foo"));
    cx.simulate_keystrokes("shift-up shift-up");
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nfoo"));
    results.update(cx, |results, cx| {
        results.add(
            SearchRun::new("z", vec![file("z.txt", vec![hit(0, "z", 1)])], 1),
            cx,
        );
    });
    // When no result is selected, leave the clipboard alone.
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nfoo"));
    cx.simulate_keystrokes("down down down");
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("z"));
}

#[gpui_kit::test]
fn a_search_heading_has_nothing_to_copy(cx: &mut TestAppContext) {
    let results = cx.new(SearchResults::new);
    results.update(cx, |results, cx| {
        results.add(
            SearchRun::new("foo", vec![file("a.txt", vec![hit(0, "foo", 1)])], 1),
            cx,
        );
        assert_eq!(results.line_text(0), None);
        assert_eq!(results.path_text(0), None);
        assert_eq!(results.line_text(1), None, "a document has no line");
        assert_eq!(results.path_text(1).as_deref(), Some("a.txt"));
        assert_eq!(results.line_text(2).as_deref(), Some("foo"));
        assert_eq!(results.path_text(2).as_deref(), Some("a.txt"));
        assert_eq!(results.line_text(3), None, "past the end");
        assert_eq!(results.path_text(3), None);
        // Removing a row that is not there changes nothing.
        results.remove(3, cx);
        assert_eq!(results.rows_text().len(), 3);
    });
}

#[test]
fn a_list_with_a_heading_of_its_own() {
    let run = SearchRun::titled(
        "References of main",
        vec![file(
            "a.rs",
            vec![hit(0, "fn main", 1), hit(3, "main()", 2)],
        )],
        1,
    );
    let title = run.title();
    assert!(title.starts_with("References of main ("), "{title}");
    assert!(!title.contains("Search"), "{title}");
    assert!(title.contains('3'), "the hits: {title}");
    // A searched run keeps Notepad++'s heading.
    let searched = SearchRun::new("main", vec![file("a.rs", vec![hit(0, "main", 1)])], 1);
    assert!(searched.title().starts_with("Search \"main\""));
    // Empty, a heading alone.
    let empty = SearchRun::titled("", Vec::new(), 0);
    assert!(empty.title().starts_with(" ("), "{}", empty.title());
}
