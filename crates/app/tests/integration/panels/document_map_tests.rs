#![allow(clippy::single_range_in_vec_init, reason = "expected bars written out")]

use gpui_kit::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};

use crate::workspace::open_workspace;
use birchpad::panels::PanelKind;
use birchpad::panels::document_map::*;
use birchpad::workspace::Workspace;
use birchpad_core::Rope;
use gpui_kit::Entity;
use gpui_kit::MouseButton;
use gpui_kit::Pixels;
use gpui_kit::point;
use gpui_kit::px;

// --- In the window -------------------------------------------------------------------------

fn first_visible(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).visible_lines().unwrap().start
    })
}

/// A document of `lines` numbered lines, without typing them.
fn open_lines(workspace: &Entity<Workspace>, lines: usize, cx: &mut VisualTestContext) {
    let text: String = (0..lines).map(|n| format!("line {n}\n")).collect();
    workspace.update_in(cx, |workspace, window, cx| {
        let doc = birchpad_core::Document::from_text(Rope::from_str(&text));
        workspace.open_document(doc, window, cx);
    });
    cx.run_until_parked();
}

fn click(at: gpui_kit::Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_map_scrolls_the_view(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 150, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
    });
    cx.run_until_parked();
    let map = cx.debug_bounds("document-map").expect("drawn");
    assert!(
        f32::from(map.size.height) >= 150. * LINE_HEIGHT,
        "the whole document fits: {map:?}"
    );
    assert_eq!(first_visible(&workspace, cx), 0);

    // A click on line 120 of the map centers the view there.
    click(
        point(map.center().x, map.top() + px(LINE_HEIGHT * 120.5)),
        cx,
    );
    let shown = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).visible_lines().unwrap()
    });
    assert!(shown.contains(&120) && shown.start > 0, "{shown:?}");

    // The wheel scrolls the view.
    let before = first_visible(&workspace, cx);
    cx.simulate_event(ScrollEvent {
        position: map.center(),
        delta: ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(first_visible(&workspace, cx), before - 3);

    // The top of the map is the first line; below the document's last line, its end.
    click(point(map.center().x, map.top()), cx);
    assert_eq!(first_visible(&workspace, cx), 0);
    click(point(map.center().x, map.bottom() - px(1.)), cx);
    let shown = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).visible_lines().unwrap()
    });
    assert!(shown.contains(&149), "{shown:?}");
}

#[gpui_kit::test]
fn a_long_document_scrolls_its_map_with_the_view(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 5000, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
        let view = workspace.active_view(cx).unwrap();
        view.update(cx, |view, cx| view.scroll_to_line(4000, cx));
    });
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |workspace, _| {
        let map = workspace.docks.view(PanelKind::DocumentMap).unwrap();
        map.clone().downcast::<DocumentMap>().unwrap()
    });
    let drawn = panel.read_with(cx, |map, _| map.drawn.map(|(_, first)| first));
    let first_line = drawn.expect("drawn");
    assert!(first_line > 0 && first_line < 4000, "{first_line}");
    // A click on the map's top goes to the line the map starts with, not to the document's.
    let map = cx.debug_bounds("document-map").expect("drawn");
    click(point(map.center().x, map.top()), cx);
    let shown = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).visible_lines().unwrap()
    });
    assert!(
        shown.start <= first_line && first_line < shown.end,
        "{shown:?} {first_line}"
    );
}

#[gpui_kit::test]
fn scrolling_to_a_line_stays_inside_the_document(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 300, cx);
    workspace.update(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.update(cx, |view, cx| view.scroll_to_line(99_999, cx));
    });
    cx.run_until_parked();
    let shown = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.read(cx).visible_lines().unwrap()
    });
    assert!(shown.contains(&299), "the last line: {shown:?}");
}

#[gpui_kit::test]
fn grabbing_the_map_frame_preserves_the_grab_offset(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 150, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
        workspace
            .active_view(cx)
            .unwrap()
            .update(cx, |view, cx| view.scroll_to_line(60, cx));
    });
    cx.run_until_parked();
    let map = cx.debug_bounds("document-map").expect("drawn");
    let at = point(map.center().x, map.top() + px(LINE_HEIGHT * 62.5));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_visible(&workspace, cx), 60, "no jump on grabbing");

    let one_row = point(at.x, at.y + px(LINE_HEIGHT));
    cx.simulate_mouse_move(one_row, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_visible(&workspace, cx), 61, "one map row");

    // A drag continues outside the panel, even if the pointer moves over the editor.
    let outside = point(map.left() - px(2.), at.y + px(LINE_HEIGHT * 2.));
    cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_visible(&workspace, cx), 62, "one more row outside");
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());

    // A motion reported with a button held, but no new map press, must not resume the old drag.
    cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        first_visible(&workspace, cx),
        62,
        "outside release ends the drag"
    );
}

#[gpui_kit::test]
fn dragging_a_long_map_does_not_scroll_again_at_the_same_position(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 5000, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
        workspace
            .active_view(cx)
            .unwrap()
            .update(cx, |view, cx| view.scroll_to_line(2500, cx));
    });
    cx.run_until_parked();
    let panel = workspace.read_with(cx, |workspace, _| {
        workspace
            .docks
            .view(PanelKind::DocumentMap)
            .unwrap()
            .clone()
            .downcast::<DocumentMap>()
            .unwrap()
    });
    let (map, first) = panel.read_with(cx, |map, _| map.drawn.unwrap());
    let start = first_visible(&workspace, cx);
    let at = point(
        map.center().x,
        map.top() + px(LINE_HEIGHT * ((start - first) as f32 + 3.5)),
    );
    let lower = point(at.x, at.y + px(LINE_HEIGHT * 4.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(lower, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let scroll = first_visible(&workspace, cx);
    assert!(scroll > start);
    assert_ne!(panel.read_with(cx, |map, _| map.drawn.unwrap().1), first);

    for _ in 0..3 {
        cx.simulate_mouse_move(lower, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(first_visible(&workspace, cx), scroll, "no feedback drift");
    }

    cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_visible(&workspace, cx), start, "return to grab point");

    let past_bottom = point(at.x, map.bottom() + px(1.));
    cx.simulate_mouse_move(past_bottom, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let visible = workspace.read_with(cx, |workspace, cx| {
        workspace
            .active_view(cx)
            .unwrap()
            .read(cx)
            .visible_lines()
            .unwrap()
    });
    assert!(visible.contains(&4999), "{visible:?}");
    let past_top = point(at.x, map.top() - px(1.));
    cx.simulate_mouse_move(past_top, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(first_visible(&workspace, cx), 0);
    cx.simulate_mouse_up(past_top, MouseButton::Left, Modifiers::none());
}

fn rest_on_map(at: gpui_kit::Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(at, None::<MouseButton>, Modifiers::none());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_map_previews_source_lines_without_scrolling_or_stealing_focus(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 125, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
    });
    cx.run_until_parked();
    let map = cx.debug_bounds("document-map").expect("drawn");
    let at = point(map.center().x, map.top() + px(LINE_HEIGHT * 103.5));
    cx.simulate_mouse_move(at, None::<MouseButton>, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-map-preview").is_none(), "not yet");

    rest_on_map(at, cx);
    let popup = cx.debug_bounds("document-map-preview").expect("preview");
    assert!(popup.right() < map.left(), "do not cover the map");
    assert!(cx.debug_bounds("document-map-preview-line-104").is_some());
    assert_eq!(first_visible(&workspace, cx), 0);
    // Keystrokes still go to the editor while the passive preview is visible.
    cx.simulate_input("?");
    let changed = workspace.read_with(cx, |workspace, cx| {
        workspace
            .active_view(cx)
            .unwrap()
            .read(cx)
            .buffer
            .read(cx)
            .doc()
            .text()
            .to_string()
    });
    assert!(changed.contains('?'), "the editor retained focus");
}

#[gpui_kit::test]
fn the_map_preview_follows_motion_without_restarting_its_delay(cx: &mut TestAppContext) {
    use std::time::Duration;

    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 125, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
    });
    cx.run_until_parked();
    let map = cx.debug_bounds("document-map").expect("drawn");
    let move_to = |line: usize, cx: &mut VisualTestContext| {
        let at = point(
            map.center().x,
            map.top() + px(LINE_HEIGHT * (line as f32 + 0.5)),
        );
        cx.simulate_mouse_move(at, None::<MouseButton>, Modifiers::none());
        cx.run_until_parked();
    };

    move_to(20, cx);
    cx.executor().advance_clock(Duration::from_millis(60));
    move_to(60, cx);
    cx.executor().advance_clock(Duration::from_millis(39));
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-map-preview").is_none());
    cx.executor().advance_clock(Duration::from_millis(2));
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-map-preview-line-61").is_some());

    // Once shown, shift directly to the new lines without another timer.
    for (line, selector) in [
        (100, "document-map-preview-line-101"),
        (5, "document-map-preview-line-6"),
    ] {
        move_to(line, cx);
        assert!(cx.debug_bounds(selector).is_some());
    }
    assert!(cx.debug_bounds("document-map-preview-line-101").is_none());
    assert_eq!(first_visible(&workspace, cx), 0);

    // Re-entering from outside is a fresh hover, not a held-open popup.
    cx.simulate_mouse_move(
        point(map.left() - px(2.), map.center().y),
        None::<MouseButton>,
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-map-preview").is_none());
    move_to(20, cx);
    assert!(cx.debug_bounds("document-map-preview").is_none());
}

#[gpui_kit::test]
fn map_preview_clears_on_wheel_drag_and_active_tab_change(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    open_lines(&workspace, 125, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
    });
    cx.run_until_parked();
    let map = cx.debug_bounds("document-map").expect("drawn");
    let at = point(map.center().x, map.top() + px(LINE_HEIGHT * 40.5));
    rest_on_map(at, cx);
    assert!(cx.debug_bounds("document-map-preview-line-41").is_some());
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-map-preview").is_none(), "wheel");

    rest_on_map(at, cx);
    assert!(cx.debug_bounds("document-map-preview").is_some());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    let drag_to = point(at.x, at.y + px(LINE_HEIGHT));
    cx.simulate_mouse_move(drag_to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert!(cx.debug_bounds("document-map-preview").is_none(), "drag");
    cx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::none());

    rest_on_map(at, cx);
    assert!(cx.debug_bounds("document-map-preview").is_some());
    open_lines(&workspace, 125, cx);
    assert!(cx.debug_bounds("document-map-preview").is_none(), "tab");
}

#[gpui_kit::test]
fn map_preview_targets_source_rows_with_wrapping_and_stops_at_the_end(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        let text = format!("{}\nsecond\nlast 日本", "very long line ".repeat(120));
        let doc = birchpad_core::Document::from_text(Rope::from_str(&text));
        workspace.open_document(doc, window, cx);
        workspace
            .dispatch(
                &birchpad_commands::Invocation::new("view.word-wrap"),
                window,
                cx,
            )
            .unwrap();
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
    });
    cx.run_until_parked();
    let map = cx.debug_bounds("document-map").expect("drawn");
    // All wrapped rows in the first source line share the first map row, not many map rows.
    let at = |row: f32| point(map.center().x, map.top() + px(LINE_HEIGHT * row));
    rest_on_map(at(0.5), cx);
    assert!(cx.debug_bounds("document-map-preview-line-1").is_some());
    rest_on_map(at(2.5), cx);
    assert!(cx.debug_bounds("document-map-preview-line-3").is_some());
    rest_on_map(at(3.5), cx);
    assert!(
        cx.debug_bounds("document-map-preview").is_none(),
        "blank map"
    );
}

#[gpui_kit::test]
fn the_map_can_preview_folded_source_lines_without_unfolding(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("fn main() {\n    println!(\"hi\");\n}\n");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &birchpad_commands::Invocation::with_args(
                    "language.set",
                    serde_json::json!({ "language": "rust" }),
                ),
                window,
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(
                &birchpad_commands::Invocation::new("view.fold-all"),
                window,
                cx,
            )
            .unwrap();
        workspace.toggle_panel(PanelKind::DocumentMap, window, cx);
    });
    cx.run_until_parked();
    let collapsed = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .active_view(cx)
                .unwrap()
                .read(cx)
                .collapsed_lines(cx)
        })
    };
    let before = collapsed(cx);
    assert_eq!(before, [0]);
    let map = cx.debug_bounds("document-map").expect("drawn");
    rest_on_map(point(map.center().x, map.top() + px(LINE_HEIGHT * 1.5)), cx);
    assert!(cx.debug_bounds("document-map-preview-line-2").is_some());
    assert_eq!(collapsed(cx), before, "preview never unfolds source");
}
