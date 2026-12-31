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
        preview_start: 0,
        clipped_end: None,
        line,
        text: text.into(),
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
fn zoom_keeps_the_top_result_in_place_during_delivery(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollEvent, component::Theme, point, px};

    let (results, cx) = panel_with_results(cx);
    for wrap in [false, true] {
        let token = results.update(cx, |p, cx| {
            p.clear(cx);
            p.wrap = wrap;
            let history = (0..200).map(|i| hit(i, "old", 1)).collect();
            p.add(SearchRun::new("old", vec![file("old.txt", history)], 1), cx);
            p.begin("new", file("new.txt", vec![]), cx)
        });
        cx.run_until_parked();
        let initial = cx.debug_bounds("search-result-10").unwrap();
        let top = results.read_with(cx, |p, _| p.viewport().top());
        cx.simulate_event(ScrollEvent {
            position: initial.center(),
            delta: ScrollDelta::Pixels(point(px(0.), top - initial.top())),
            ..Default::default()
        });
        cx.run_until_parked();
        let mut selector = "search-result-10";
        for scale in [1.5, 0.8, 1.] {
            cx.update(|_, cx| Theme::update(cx, |theme| theme.font_size = px(16.) * scale));
            cx.run_until_parked();
            let row = cx.debug_bounds(selector).unwrap();
            assert!((row.size.height - initial.size.height * scale).abs() <= px(1.));
            let top = results.read_with(cx, |p, _| p.viewport().top());
            assert!((row.top() - top).abs() <= px(1.));
            if selector == "search-result-10" {
                results.update(cx, |p, cx| p.append(&token, vec![hit(0, "new", 1)], cx));
                cx.run_until_parked();
                // The new file and its first hit entered above the old search.
                selector = "search-result-12";
                assert_eq!(cx.debug_bounds(selector), Some(row));
            }
        }
    }
}

#[gpui_kit::test]
fn inserting_before_history_keeps_the_selected_line_in_place(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    for wrap in [false, true] {
        let token = results.update(cx, |p, cx| {
            p.clear(cx);
            p.wrap = wrap;
            let history = (0..200).map(|i| hit(i, "old", 1)).collect();
            p.add(SearchRun::new("old", vec![file("old.txt", history)], 1), cx);
            let token = p.begin("new", file("new.txt", vec![]), cx);
            p.append(&token, vec![hit(0, "new new", 1)], cx);
            token
        });
        cx.run_until_parked();
        assert!(results.update(cx, |p, cx| p.step(false, cx)));
        cx.run_until_parked();
        assert_eq!(selected(&results, cx), Some(204));
        let before = cx
            .debug_bounds("search-result-204")
            .unwrap_or_else(|| panic!("last history row, wrap={wrap}"));
        results.update(cx, |p, cx| {
            p.append(&token, vec![hit(0, "new new", 1), hit(1, "new", 1)], cx);
            assert_eq!(p.finish(&token, None, cx), Some(3));
        });
        cx.run_until_parked();
        assert_eq!(selected(&results, cx), Some(205));
        assert_eq!(
            cx.debug_bounds("search-result-205"),
            Some(before),
            "wrap={wrap}"
        );
        assert_eq!(rows(&results, cx)[205], "    Line 200: old");
        assert_eq!(rows(&results, cx)[1], "  new.txt (3)");
    }
}

#[gpui_kit::test]
fn wheel_and_double_click_work_during_a_foldable_stream(cx: &mut TestAppContext) {
    use gpui_kit::{MouseDownEvent, MouseUpEvent, ScrollDelta, ScrollEvent, point, px};
    let (results, cx) = panel_with_results(cx);
    for wrap in [false, true] {
        let token = results.update(cx, |p, cx| {
            p.clear(cx);
            p.wrap = wrap;
            let token = p.begin("live", file("live.txt", vec![]), cx);
            p.append(&token, (0..200).map(|i| hit(i, "live", 1)).collect(), cx);
            token
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        results.update(cx, |p, cx| p.append(&token, vec![hit(200, "live", 1)], cx));
        assert_eq!(rows(&results, cx).len(), 1);
        cx.simulate_keystrokes("enter");
        assert_eq!(rows(&results, cx).len(), 203);
        let initial = cx.debug_bounds("search-result-12").expect("drawn");
        cx.simulate_event(ScrollEvent {
            position: initial.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-163.))),
            ..Default::default()
        });
        cx.run_until_parked();
        let scrolled = cx.debug_bounds("search-result-12").expect("scrolled");
        assert_eq!(initial.top() - scrolled.top(), px(163.));
        results.update(cx, |p, cx| p.append(&token, vec![hit(201, "live", 1)], cx));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("search-result-12"), Some(scrolled));
        cx.simulate_event(MouseDownEvent {
            position: scrolled.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: scrolled.center(),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 2,
        });
        cx.run_until_parked();
        assert_eq!(selected(&results, cx), Some(12));
        let opened = cx.debug_bounds("search-result-12").expect("opened");
        results.update(cx, |p, cx| {
            p.append(&token, vec![hit(202, "live", 1)], cx);
            assert_eq!(p.finish(&token, None, cx), Some(203));
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("search-result-12"), Some(opened));
        assert_eq!(selected(&results, cx), Some(12));
    }
}

#[gpui_kit::test]
fn wrapped_wheel_keeps_the_same_position_during_delivery_and_after_stop(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollEvent, point, px};

    let (results, cx) = panel_with_results(cx);
    let mut scroll = |finish: Option<bool>| {
        let token = results.update(cx, |p, cx| {
            p.clear(cx);
            p.wrap = true;
            p.purge = false;
            let history = (0..600).map(|i| hit(i, "old", 1)).collect();
            p.add(SearchRun::new("old", vec![file("old", history)], 1), cx);
            let token = p.begin("new", file("new", vec![]), cx);
            p.append(&token, vec![hit(0, "new", 1)], cx);
            token
        });
        cx.run_until_parked();
        results.update(cx, |p, cx| {
            p.append(&token, (1..=300).map(|i| hit(i, "new", 1)).collect(), cx);
            match finish {
                Some(true) => assert_eq!(p.finish(&token, None, cx), Some(301)),
                Some(false) => p.stop(cx),
                None => {}
            }
        });
        cx.run_until_parked();
        let position = cx.debug_bounds("search-result-2").unwrap().center();
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-2520.))),
            ..Default::default()
        });
        cx.run_until_parked();
        cx.debug_bounds("search-result-140")
    };
    let completed = scroll(Some(true));
    assert!(completed.is_some());
    let stopped = scroll(Some(false));
    let streaming = scroll(None);
    assert_eq!((stopped, streaming), (completed, completed));
}

#[gpui_kit::test]
fn clear_discards_pending_listings_and_progress_but_accepts_new_requests(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |p, cx| {
        p.purge = false;
        let references = SearchRun::titled("References", vec![], 0);
        let files = SearchRun::new("pending", vec![], 0);
        let places = || vec![file("a", vec![hit(0, "pending", 1)])];
        assert!(p.is_current(&files));
        p.clear(cx);
        assert!(!p.is_current(&files));
        assert!(!p.add(references.with_results(places(), 1), cx));
        assert!(p.rows_text().is_empty());
        let fresh = SearchRun::new("fresh", vec![], 0);
        assert!(p.is_current(&fresh));
        assert!(p.add(fresh, cx));
        assert!(!p.add(files.with_results(places(), 1), cx));
        assert_eq!(p.rows_text().len(), 1);
    });
}

#[gpui_kit::test]
fn an_unrelated_completion_cannot_replace_a_hidden_stream(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    for purge in [false, true] {
        results.update(cx, |p, cx| {
            p.purge = purge;
            let older =
                SearchRun::titled("Older", vec![file("other", vec![hit(0, "other", 1)])], 1);
            let token = p.begin("live", file("live.txt", vec![]), cx);
            p.visible = false;
            p.purge = !purge;
            p.add(older, cx);
            p.append(&token, vec![hit(0, "live", 1)], cx);
            assert!(!p.visible);
            assert_eq!(p.finish(&token, None, cx), Some(1));
            assert_eq!(p.line_text(2).as_deref(), Some("live"));
            assert_eq!(p.rows_text().iter().any(|r| r.starts_with("Older")), !purge);
            if !purge {
                assert!(p.rows_text()[3].starts_with("Older"));
                assert!(p.rows_text()[6].starts_with("Search \"foo\""));
            }
        });
    }
}

#[gpui_kit::test]
fn a_delayed_listing_only_replaces_the_stream_it_was_requested_over(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |p, cx| {
        p.purge = true;
        let listing = || SearchRun::titled("References", vec![], 0);
        let places = || vec![file("other", vec![hit(0, "foo", 1), hit(1, "foo", 1)])];
        let first = p.begin("one", file("one", vec![]), cx);
        let requested = listing();
        p.append(&first, vec![hit(0, "one", 1)], cx);
        assert!(p.add(requested.with_results(places(), 1), cx));
        assert!(!p.running());
        assert_eq!(p.finish(&first, None, cx), None);
        assert!(p.rows_text()[0].starts_with("References"));
        let delayed = listing();
        let second = p.begin("two", file("two", vec![]), cx);
        assert!(!p.add(delayed.with_results(places(), 1), cx));
        assert!(p.running());
        p.append(&second, vec![hit(0, "two", 1)], cx);
        assert_eq!(p.finish(&second, None, cx), Some(1));
        assert_eq!(p.line_text(2).as_deref(), Some("two"));
    });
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
fn a_batch_during_a_remove_click_does_not_fold_the_replacement_row(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};
    let (results, cx) = panel_with_results(cx);
    let history = rows(&results, cx);
    let token = results.update(cx, |p, cx| p.begin("live", file("live.txt", vec![]), cx));
    cx.run_until_parked();
    let remove = cx.debug_bounds("search-result-1").unwrap().origin + point(px(30.), px(10.));
    cx.simulate_mouse_down(remove, MouseButton::Left, Modifiers::none());
    results.update(cx, |p, cx| p.append(&token, vec![hit(0, "live", 1)], cx));
    cx.run_until_parked();
    cx.simulate_mouse_up(remove, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let shown = rows(&results, cx);
    assert_eq!(shown[2], "    Line 1: live");
    assert_eq!(&shown[3..], history);
}

#[gpui_kit::test]
fn remove_click_tracks_a_stationary_heading_when_its_index_changes(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollEvent, point, px};
    let (results, cx) = panel_with_results(cx);
    let token = results.update(cx, |p, cx| {
        p.clear(cx);
        let history = (0..200).map(|i| hit(i, "old", 1)).collect();
        p.add(SearchRun::new("old", vec![file("old.txt", history)], 1), cx);
        let token = p.begin("live", file("live.txt", vec![]), cx);
        p.append(&token, vec![hit(0, "live", 1)], cx);
        token
    });
    cx.run_until_parked();
    let position = cx.debug_bounds("search-result-3").unwrap().center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let bounds = cx.debug_bounds("search-result-3").unwrap();
    let remove = bounds.origin + point(px(30.), px(10.));
    cx.simulate_mouse_down(remove, MouseButton::Left, Modifiers::none());
    results.update(cx, |p, cx| p.append(&token, vec![hit(1, "live", 1)], cx));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("search-result-4"), Some(bounds));
    cx.simulate_mouse_up(remove, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(rows(&results, cx).len(), 4);
}

#[gpui_kit::test]
fn heading_button_removes_only_its_search_while_streaming(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |p, cx| {
        p.wrap = true;
        cx.notify();
    });
    cx.run_until_parked();
    click_row(0, Modifiers::none(), MouseButton::Left, cx);
    assert_eq!(rows(&results, cx).len(), 1, "folded history");
    let token = results.update(cx, |p, cx| p.begin("foo", file("live.txt", vec![]), cx));
    cx.run_until_parked();
    let remove = |selector, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(
            bounds.origin + gpui_kit::point(gpui_kit::px(30.), gpui_kit::px(10.)),
            Modifiers::none(),
        );
        cx.run_until_parked();
    };
    remove("search-result-1", cx);
    assert_eq!(
        rows(&results, cx).len(),
        1,
        "only the running search remains"
    );
    results.update(cx, |p, cx| p.append(&token, vec![hit(0, "foo", 1)], cx));
    cx.run_until_parked();
    assert_eq!(rows(&results, cx)[2], "    Line 1: foo");
    remove("search-result-0", cx);
    assert!(token.load(std::sync::atomic::Ordering::Relaxed));
    results.update(cx, |p, cx| p.append(&token, vec![hit(1, "foo", 1)], cx));
    assert!(rows(&results, cx).is_empty());
}

#[gpui_kit::test]
fn menu_remove_keeps_its_target_when_a_new_search_arrives(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    let center = cx.debug_bounds("search-result-0").unwrap().center();
    cx.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(center, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    results.update(cx, |p, cx| {
        p.add(
            SearchRun::new("bar", vec![file("new.txt", vec![hit(0, "bar", 1)])], 1),
            cx,
        );
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    let shown = rows(&results, cx);
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[2], "    Line 1: bar");
}

#[gpui_kit::test]
fn menu_remove_tracks_a_heading_when_the_first_hit_arrives(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    let token = results.update(cx, |p, cx| p.begin("live", file("live.txt", vec![]), cx));
    cx.run_until_parked();
    let center = cx.debug_bounds("search-result-1").unwrap().center();
    cx.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(center, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    results.update(cx, |p, cx| p.append(&token, vec![hit(0, "live", 1)], cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    let shown = rows(&results, cx);
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[2], "    Line 1: live");
}

#[gpui_kit::test]
fn menu_remove_tracks_history_as_the_running_group_grows(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    let token = results.update(cx, |p, cx| {
        let token = p.begin("live", file("live.txt", vec![]), cx);
        p.append(&token, vec![hit(0, "live", 1)], cx);
        token
    });
    cx.run_until_parked();
    let center = cx.debug_bounds("search-result-6").unwrap().center();
    cx.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(center, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    results.update(cx, |p, cx| p.append(&token, vec![hit(1, "live", 1)], cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    let shown = rows(&results, cx);
    assert!(shown.contains(&"    Line 1: foo foo".to_owned()));
    assert!(!shown.contains(&"    Line 3: foo".to_owned()));
}

#[gpui_kit::test]
fn grouped_batches_preserve_text_highlights_counts_and_destinations(cx: &mut TestAppContext) {
    use birchpad_core::Rope;
    use birchpad_core::search::{Query, SearchMode, Searcher, line_hits};
    let (results, cx) = panel_with_results(cx);
    let source = format!("한글😀 foo foo\tFoo\r\n{}bar foo!", "foo xfoo ".repeat(180));
    let text = Rope::from_str(&source);
    let start = source.find("foo").unwrap();
    for pattern in [
        r"(?i)\bfoo\b",
        r"(?m)^|$",
        r"Foo\r\nfoo",
        "한글|😀|foo",
        "absent",
    ] {
        let searcher = Searcher::new(&Query {
            pattern: pattern.into(),
            match_case: true,
            mode: SearchMode::Regex,
            ..Query::default()
        })
        .unwrap();
        for scope in [0..text.len(), start..text.len() - 1, start..start] {
            let hits = searcher.find_all_in(&text, scope);
            let expected = line_hits(&text, &hits);
            results.update(cx, |panel, cx| {
                panel.purge = true;
                let token = panel.begin(pattern, file("a", vec![]), cx);
                for batch in hits.chunks(1) {
                    panel.append(&token, line_hits(&text, batch), cx);
                }
                assert_eq!(panel.finish(&token, None, cx), Some(hits.len()));
                for (i, row) in expected.iter().enumerate() {
                    assert_eq!(panel.line_hit(i + 2), Some(row));
                }
                assert!(panel.line_hit(expected.len() + 2).is_none());
            });
        }
    }
}

#[gpui_kit::test]
fn deleting_two_tail_rows_does_not_restore_the_first_one(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |p, cx| {
        p.purge = true;
        let token = p.begin("x", file("x.txt", vec![]), cx);
        p.append(&token, (0..3).map(|i| hit(i, "x x", 1)).collect(), cx);
        p.remove(4, cx);
        p.remove(3, cx);
        p.append(&token, vec![hit(2, "x x", 1), hit(3, "x", 1)], cx);
        assert_eq!(p.finish(&token, None, cx), Some(2));
        assert_eq!(p.line_hit(3).unwrap().line, 3);
    });
}

#[gpui_kit::test]
fn a_late_batch_cannot_replace_the_current_search_or_a_deleted_line(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    results.update(cx, |p, cx| {
        p.purge = true;
        let old = p.begin("old", file("old.txt", vec![]), cx);
        let current = p.begin("x", file("x.txt", vec![]), cx);
        p.append(&current, vec![hit(0, "x", 1), hit(1, "x x", 1)], cx);
        p.remove(3, cx);
        p.append(&old, vec![hit(3, "old", 1)], cx);
        assert_eq!(p.finish(&old, None, cx), None);
        p.append(&current, vec![hit(1, "x x", 1), hit(2, "x", 1)], cx);
        assert_eq!(p.finish(&current, None, cx), Some(2));
        assert_eq!(
            p.rows_text(),
            [
                "Search \"x\" (2 hits in 1 file of 1 searched)",
                "  x.txt (2)",
                "    Line 1: x",
                "    Line 3: x"
            ]
        );
    });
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
fn copying_history_tracks_the_selection_and_anchor_as_results_arrive(cx: &mut TestAppContext) {
    let (results, cx) = panel_with_results(cx);
    let token = results.update(cx, |panel, cx| {
        panel.purge = false;
        panel.begin("live", file("live.txt", vec![]), cx)
    });
    cx.run_until_parked();
    click_row(3, Modifiers::none(), MouseButton::Left, cx);
    cx.simulate_keystrokes("shift-down");
    results.update(cx, |p, cx| p.append(&token, vec![hit(0, "live", 1)], cx));
    cx.run_until_parked();
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo\nfoo"));
    cx.simulate_keystrokes("shift-up");
    copy_key(cx);
    assert_eq!(clipboard(cx).as_deref(), Some("foo foo"));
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

#[gpui_kit::test]
fn offscreen_width_grows_and_shrinks_with_the_stream(cx: &mut TestAppContext) {
    let (panel, cx) = panel_with_results(cx);
    let token = panel.update(cx, |p, cx| {
        p.clear(cx);
        let token = p.begin("live", file("log", vec![]), cx);
        p.append(&token, (0..200).map(|i| hit(i, "short", 1)).collect(), cx);
        token
    });
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |p, _| p.horizontal_range()), 0.);
    panel.update(cx, |p, cx| {
        p.append(&token, vec![hit(200, &"한\t🙂".repeat(150), 1)], cx)
    });
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| p.horizontal_range()) > 0.);
    use gpui_kit::{ScrollDelta, ScrollEvent, point, px};
    let initial = cx.debug_bounds("search-result-2").unwrap();
    cx.simulate_event(ScrollEvent {
        position: initial.center(),
        delta: ScrollDelta::Pixels(point(px(-150.), px(0.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let left = || initial.left() - px(150.);
    assert_eq!(cx.debug_bounds("search-result-2").unwrap().left(), left());
    panel.update(cx, |p, cx| p.append(&token, vec![hit(201, "short", 1)], cx));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("search-result-2").unwrap().left(), left());
    panel.update(cx, |p, cx| p.remove(202, cx));
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |p, _| p.horizontal_range()), 0.);
    assert_eq!(
        cx.debug_bounds("search-result-2").unwrap().left(),
        initial.left()
    );
}

#[gpui_kit::test]
fn stepping_reveals_a_distant_hit(cx: &mut TestAppContext) {
    let (panel, cx) = panel_with_results(cx);
    let mut row = hit(0, &format!("{}hit", "x".repeat(2000)), 1);
    row.target = 2000..2003;
    row.highlights = vec![2000..2003];
    panel.update(cx, |p, cx| {
        p.clear(cx);
        p.add(SearchRun::new("hit", vec![file("log", vec![row])], 1), cx);
    });
    cx.run_until_parked();
    let bounds = cx.debug_bounds("search-result-2").unwrap();
    let range = gpui_kit::px(panel.read_with(cx, |p, _| p.horizontal_range()));
    assert!(range > gpui_kit::px(0.));
    panel.update(cx, |p, cx| p.step(true, cx));
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("search-result-2").unwrap().left(),
        bounds.left() - range
    );
}

#[gpui_kit::test]
fn dragging_the_vertical_thumb_reaches_the_end_without_selecting(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};
    let (panel, cx) = panel_with_results(cx);
    for wrap in [false, true] {
        let token = panel.update(cx, |p, cx| {
            p.clear(cx);
            p.wrap = wrap;
            let token = p.begin("live", file("log", vec![]), cx);
            p.append(&token, (0..800).map(|i| hit(i, "short", 1)).collect(), cx);
            token
        });
        cx.run_until_parked();
        let first = cx.debug_bounds("search-result-0").unwrap();
        let thumb = point(first.right() + px(7.), first.top() + px(8.));
        let end = point(thumb.x, thumb.y + px(3000.));
        cx.simulate_mouse_move(thumb, None, Modifiers::none());
        cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::none());
        panel.update(cx, |p, cx| {
            p.append(
                &token,
                (800..1000).map(|i| hit(i, "short", 1)).collect(),
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("search-result-0"), Some(first));
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(selected(&panel, cx), None);
        assert!(
            cx.debug_bounds("search-result-1001").is_some(),
            "wrap={wrap}"
        );
    }
}

#[test]
fn split_rows_share_the_preview_and_keep_the_full_clipped_target() {
    use birchpad_core::search::{MAX_LINE_SHOWN, line_hits};
    let start = MAX_LINE_SHOWN - 5;
    let text = birchpad_core::Rope::from_str(&format!("{}hit-hit", "x".repeat(start)));
    let rows = entry_per_match(line_hits(&text, &[start..start + 3, start + 4..start + 7]));
    assert_eq!(rows[1].target, start + 4..start + 7);
    assert!(std::sync::Arc::ptr_eq(&rows[0].text, &rows[1].text));
}

#[gpui_kit::test]
fn wrapped_navigation_reveals_a_hit_in_the_middle_of_a_tall_row(cx: &mut TestAppContext) {
    let (panel, cx) = panel_with_results(cx);
    let mut row = hit(
        0,
        &format!("{}hit {}", "x".repeat(9000), "y".repeat(6000)),
        1,
    );
    row.target = 9000..9003;
    row.highlights = vec![9000..9003];
    panel.update(cx, |p, cx| {
        p.clear(cx);
        p.wrap = true;
        p.add(SearchRun::new("hit", vec![file("log", vec![row])], 1), cx);
    });
    cx.run_until_parked();
    panel.update(cx, |p, cx| p.step(true, cx));
    cx.run_until_parked();
    let row = cx.debug_bounds("search-result-2").unwrap();
    assert!(row.size.height > gpui_kit::px(1080.), "{row:?}");
    let middle = row.top() + row.size.height * 0.6;
    assert!(
        middle > gpui_kit::px(28.) && middle < gpui_kit::px(1080.),
        "{row:?}"
    );
}
