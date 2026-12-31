//! The find panel in a window of its own (ADR 0070): opened by Ctrl+F, searching in the main
//! window from there, its keys going on to the main window, docked and floated again by its
//! button, closed by Escape and by its close button.

use std::fs;

use gpui_kit::{
    AnyWindowHandle, Bounds, Entity, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};

use crate::workspace::{click_on, document_start, open_workspace, secondary};
use birchpad::app_state::AppState;
use birchpad::find::window::{fit_to_display, placement};
use birchpad::find::*;
use birchpad::workspace::Workspace;
use birchpad_commands::Invocation;

const TEXT: &str = "cat Cat category\ncat";

/// The panel set to float, written to a settings file of the test's own, which the panel's
/// button writes too.
fn floating(cx: &mut VisualTestContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    // Messages in English, whatever the system's language: the settings are read again.
    fs::write(&path, "[appearance]\nlanguage = \"en\"\n").unwrap();
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().paths.user_settings = Some(path);
        birchpad::preferences::set(
            "searching.find-panel-floats",
            Some(toml::Value::Boolean(true)),
            cx,
        )
        .unwrap();
    });
    dir
}

fn find_window(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<AnyWindowHandle> {
    workspace.read_with(cx, |workspace, _| workspace.find_panel_window())
}

fn bar<R>(
    workspace: &Entity<Workspace>,
    read: impl FnOnce(&FindBar, &gpui_kit::App) -> R,
    cx: &mut VisualTestContext,
) -> R {
    workspace.read_with(cx, |workspace, cx| read(workspace.find_bar.read(cx), cx))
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

fn floats(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| FindBar::floats(cx))
}

/// The text typed in the main window, the caret at its start, and Ctrl+F: the panel's window,
/// and a test context for it.
fn open_find(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (AnyWindowHandle, VisualTestContext) {
    cx.simulate_input(TEXT);
    cx.simulate_keystrokes(document_start());
    cx.simulate_keystrokes(&secondary("f"));
    cx.run_until_parked();
    let handle = find_window(workspace, cx).expect("the panel's window is open");
    (handle, VisualTestContext::from_window(handle, cx))
}

#[gpui_kit::test]
fn the_workbench_frame_follows_the_layout_setting_in_the_open_find_window(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let (handle, mut find) = open_find(&workspace, cx);

    let frame = find
        .debug_bounds("workbench-floating-find")
        .expect("the floating Workbench frame");
    let tabs = find.debug_bounds("tab-find-in-files").unwrap();
    let action = find.debug_bounds("find-next").unwrap();
    assert!(tabs.top() >= frame.top() && tabs.bottom() < frame.bottom());
    assert!(action.top() >= tabs.bottom() && action.right() <= frame.right());

    click_on("tab-find-in-files", MouseButton::Left, &mut find);
    let browse = find.debug_bounds("browse-folder").unwrap();
    let action = find.debug_bounds("find-in-files").unwrap();
    assert!(
        browse.right() <= action.left(),
        "fields stay left of the actions"
    );

    cx.update(|_, cx| {
        birchpad::preferences::set(
            "appearance.workbench",
            Some(toml::Value::Boolean(false)),
            cx,
        )
        .unwrap();
    });
    find.run_until_parked();
    assert!(find.debug_bounds("workbench-floating-find").is_none());
    assert!(find.debug_bounds("find-in-files").is_some());
    assert_eq!(find_window(&workspace, cx), Some(handle));
}

#[gpui_kit::test]
fn a_zoomed_docked_find_panel_keeps_space_for_the_editor(cx: &mut TestAppContext) {
    let (_, cx) = open_workspace(cx);
    let viewport = size(px(800.), px(600.));
    cx.simulate_resize(viewport);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().settings.appearance.ui_zoom = 150;
        birchpad::themes::reapply(cx);
    });
    cx.simulate_keystrokes(&secondary("f"));
    cx.run_until_parked();
    click_on("tab-find-in-files", MouseButton::Left, cx);
    let panel = cx.debug_bounds("find-bar").unwrap();
    let editor = cx.debug_bounds("pane-content-0").unwrap();
    assert!(panel.size.height <= viewport.height * 0.5);
    assert!(editor.size.height > px(0.) && editor.bottom() <= panel.top());
    assert!(cx.debug_bounds("find-input").unwrap().right() <= panel.right());
}

#[gpui_kit::test]
fn ui_zoom_reflows_the_open_find_window_without_changing_its_size(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let (handle, mut find) = open_find(&workspace, cx);
    find.simulate_resize(size(px(810.), px(600.)));
    for zoom in [150, 100] {
        cx.update(|_, cx| {
            birchpad::preferences::set("appearance.ui-zoom", Some(toml::Value::Integer(zoom)), cx)
                .unwrap();
        });
        find.run_until_parked();
        assert_eq!(find_window(&workspace, cx), Some(handle));
        assert_eq!(
            find.update(|window, _| window.viewport_size().width),
            px(810.)
        );
        let query = find.debug_bounds("find-input").unwrap();
        let action = find.debug_bounds("find-next").unwrap();
        if zoom == 150 {
            assert!(action.top() > query.bottom());
        } else {
            assert!(action.left() > query.right());
        }
    }
}

#[gpui_kit::test]
fn the_panel_opens_in_a_window_of_its_own_and_searches_from_there(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let (handle, mut find) = open_find(&workspace, cx);

    // A second window, not the docked panel in the first.
    assert_eq!(cx.windows().len(), 2);
    assert!(cx.update(|_, cx| is_find_window(handle, cx)));
    let main = gpui_kit::VisualContext::window_handle(cx);
    assert!(!cx.update(|_, cx| is_find_window(main, cx)));
    assert!(cx.debug_bounds("find-bar").is_none(), "not docked");
    assert!(find.debug_bounds("find-bar").is_some());

    // Typed into its find field, Enter finds in the main window's document.
    find.simulate_input("cat");
    find.simulate_keystrokes("enter");
    assert_eq!(selection(&workspace, cx), (0, 3));
    find.simulate_keystrokes("enter");
    assert_eq!(selection(&workspace, cx), (4, 7));
    // F3, a key of the main window's commands, works from here too.
    find.simulate_keystrokes("f3");
    find.run_until_parked();
    assert_eq!(selection(&workspace, cx), (8, 11));
    // Its buttons, in a column at the right.
    click_on("count", MouseButton::Left, &mut find);
    assert_eq!(
        bar(&workspace, |bar, _| bar.status_text(), cx).as_deref(),
        Some("Count: 4 matches in entire file")
    );

    // Ctrl+F again does not open another window.
    cx.simulate_keystrokes(&secondary("f"));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    assert_eq!(find_window(&workspace, cx), Some(handle));

    // Escape closes it, and the panel.
    find.simulate_keystrokes("escape");
    find.run_until_parked();
    cx.run_until_parked();
    assert_eq!(find_window(&workspace, cx), None);
    assert_eq!(cx.windows().len(), 1);
    assert!(!bar(&workspace, |bar, _| bar.visible, cx));

    // Opened again: what it held is there.
    cx.simulate_keystrokes(&secondary("f"));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    assert_eq!(bar(&workspace, |bar, cx| bar.query(cx).pattern, cx), "cat");
}

#[gpui_kit::test]
fn the_floating_panel_keeps_its_layout_on_resize(cx: &mut TestAppContext) {
    assert_resized_find(cx, true);
}

#[gpui_kit::test]
fn the_classic_floating_panel_keeps_its_layout_on_resize(cx: &mut TestAppContext) {
    assert_resized_find(cx, false);
}

fn assert_resized_find(cx: &mut TestAppContext, workbench: bool) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    cx.update(|_, cx| {
        birchpad::preferences::set(
            "appearance.workbench",
            Some(toml::Value::Boolean(workbench)),
            cx,
        )
        .unwrap();
    });
    let (_, mut find) = open_find(&workspace, cx);
    let action = find.debug_bounds("find-next").unwrap();
    let query = find.debug_bounds("find-input").unwrap();
    assert!(
        action.left() > query.right(),
        "wide actions sit beside the field"
    );

    click_on("tab-replace", MouseButton::Left, &mut find);
    let controls = ["match-case", "in-selection", "mode-normal", "dot-newline"];
    let positions = controls.map(|id| find.debug_bounds(id).unwrap());
    let next = find.debug_bounds("find-next").unwrap();
    let initial = find.debug_bounds("find-input").unwrap();
    for width in [809., 800., 780., 1200., 810.] {
        find.simulate_resize(size(px(width), px(500.)));
        find.run_until_parked();
        let query = find.debug_bounds("find-input").unwrap();
        let replace = find.debug_bounds("replace-input").unwrap();
        assert_eq!(query.origin, initial.origin);
        assert_eq!(query.size.width, initial.size.width + px(width - 810.));
        assert_eq!(replace.left(), query.left());
        assert_eq!(replace.right(), query.right());
        assert_eq!(controls.map(|id| find.debug_bounds(id).unwrap()), positions);
        let mut top = next.top();
        for id in ["find-next", "replace", "replace-all", "replace-all-in-all"] {
            let button = find.debug_bounds(id).unwrap();
            assert!(button.top() >= top && button.left() > query.right(), "{id}");
            assert_eq!(button.size.width, next.size.width);
            assert_eq!(button.right(), next.right() + px(width - 810.));
            top = button.bottom();
        }
    }

    // At the native minimum width the compact controls are still usable.
    click_on("tab-find", MouseButton::Left, &mut find);
    let narrow = size(px(360.), px(600.));
    find.simulate_resize(narrow);
    find.run_until_parked();
    let query = find.debug_bounds("find-input").unwrap();
    let action = find.debug_bounds("find-next").unwrap();
    assert!(
        query.right() <= narrow.width,
        "query fits the resized window"
    );
    assert!(
        action.top() > query.bottom(),
        "narrow actions sit below the fields"
    );
    for id in [
        "wrap-around",
        "find-next",
        "count",
        "find-all-in-all",
        "close-find",
    ] {
        let bounds = find.debug_bounds(id).unwrap();
        assert!(
            bounds.right() <= narrow.width && bounds.bottom() <= narrow.height,
            "{id} fits the resized window: {bounds:?}"
        );
    }

    find.simulate_input("cat");
    click_on("find-next", MouseButton::Left, &mut find);
    assert_eq!(selection(&workspace, cx), (0, 3));
}

#[gpui_kit::test]
fn open_find_can_move_to_a_narrower_scaled_display_and_back(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let (handle, mut find) = open_find(&workspace, cx);
    find.simulate_input("cat");

    // GPUI's test window does not enforce the native minimum. Check the limit
    // requested on the first display before simulating the new scale and size.
    let wide = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
    let (initial, minimum) = fit_to_display(placement(wide), Some(wide));
    let portrait_width = px(1080. / 1.5);
    assert!(minimum.width <= portrait_width);
    find.simulate_scale_factor_change(1.5);
    find.simulate_resize(size(portrait_width, px(600.)));
    find.run_until_parked();
    let query = find.debug_bounds("find-input").unwrap();
    let action = find.debug_bounds("find-next").unwrap();
    assert!(action.top() > query.bottom() && action.right() <= portrait_width);
    click_on("find-next", MouseButton::Left, &mut find);
    assert_eq!(selection(&workspace, cx), (0, 3));

    find.simulate_scale_factor_change(1.);
    find.simulate_resize(initial.size);
    find.run_until_parked();
    let query = find.debug_bounds("find-input").unwrap();
    assert!(find.debug_bounds("find-next").unwrap().left() > query.right());
    assert_eq!(find_window(&workspace, cx), Some(handle));
    assert_eq!(bar(&workspace, |bar, cx| bar.query(cx).pattern, cx), "cat");
}

#[gpui_kit::test]
fn the_two_column_breakpoint_scales_with_the_find_controls(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let (_, mut find) = open_find(&workspace, cx);
    find.update(|window, cx| {
        gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(24.));
        window.refresh();
    });
    find.simulate_resize(size(px(1169.), px(800.)));
    find.run_until_parked();
    let query = find.debug_bounds("find-input").unwrap();
    assert!(find.debug_bounds("find-next").unwrap().top() > query.bottom());

    find.simulate_resize(size(px(1170.), px(800.)));
    find.run_until_parked();
    let query = find.debug_bounds("find-input").unwrap();
    let actions = find.debug_bounds("find-actions").unwrap();
    assert!(actions.left() > query.right());
    assert_eq!(actions.size.width, px(290. * 1.5));
    assert_eq!(
        find.debug_bounds("find-options").unwrap().size.width,
        px(400. * 1.5)
    );
}

#[gpui_kit::test]
fn the_button_docks_the_panel_and_floats_it_again(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let settings = floating(cx);
    let (_, mut find) = open_find(&workspace, cx);
    find.simulate_input("cat");
    click_on("match-case", MouseButton::Left, &mut find);

    // Docked: the window closes, the panel is under the documents with what it held, and the
    // settings keep it.
    click_on("float-find", MouseButton::Left, &mut find);
    cx.run_until_parked();
    assert!(!floats(cx));
    assert_eq!(find_window(&workspace, cx), None);
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.debug_bounds("find-bar").is_some());
    assert!(bar(&workspace, |bar, _| bar.visible, cx));
    assert_eq!(bar(&workspace, |bar, cx| bar.query(cx).pattern, cx), "cat");
    assert!(bar(&workspace, |bar, _| bar.options.match_case, cx));
    let text = fs::read_to_string(settings.path().join("settings.toml")).unwrap();
    assert!(text.contains("find-panel-floats = false"), "{text}");
    click_on("find-next", MouseButton::Left, cx);
    assert_eq!(selection(&workspace, cx), (0, 3));
    click_on("find-next", MouseButton::Left, cx);
    assert_eq!(
        selection(&workspace, cx),
        (8, 11),
        "not Cat, which differs in case"
    );

    // And floating again: a window again, with the same.
    click_on("float-find", MouseButton::Left, cx);
    cx.run_until_parked();
    assert!(floats(cx));
    let handle = find_window(&workspace, cx).expect("a window again");
    assert_eq!(cx.windows().len(), 2);
    assert!(cx.debug_bounds("find-bar").is_none());
    let mut find = VisualTestContext::from_window(handle, cx);
    assert!(find.debug_bounds("find-bar").is_some());
    assert_eq!(bar(&workspace, |bar, cx| bar.query(cx).pattern, cx), "cat");
    let text = fs::read_to_string(settings.path().join("settings.toml")).unwrap();
    assert!(text.contains("find-panel-floats = true"), "{text}");
}

#[gpui_kit::test]
fn the_close_button_of_the_window_closes_the_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let (_, mut find) = open_find(&workspace, cx);
    find.simulate_input("cat");
    assert!(find.simulate_close(), "the window may close");
    find.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(find_window(&workspace, cx), None);
    assert!(!bar(&workspace, |bar, _| bar.visible, cx));
    // F3 still repeats the search from the main window, as with the panel closed.
    cx.simulate_keystrokes("f3");
    assert_eq!(selection(&workspace, cx), (0, 3));
    // Ctrl+F opens a new window.
    cx.simulate_keystrokes(&secondary("f"));
    cx.run_until_parked();
    assert!(find_window(&workspace, cx).is_some());
    assert_eq!(cx.windows().len(), 2);
}

#[gpui_kit::test]
fn the_latest_command_selects_the_tab_while_find_is_opening(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        for command in ["search.find", "search.replace"] {
            workspace
                .dispatch(&Invocation::new(command), window, cx)
                .unwrap();
        }
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2, "only one floating panel opens");
    assert!(find_window(&workspace, cx).is_some());
    assert_eq!(bar(&workspace, |bar, _| bar.tab, cx), FindTab::Replace);
}

#[gpui_kit::test]
fn closing_find_while_opening_does_not_leave_an_extra_window(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .dispatch(&Invocation::new("search.find"), window, cx)
            .unwrap();
        workspace
            .dispatch(&Invocation::new("search.close"), window, cx)
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(find_window(&workspace, cx).is_none());
    assert!(!bar(&workspace, |bar, _| bar.visible, cx));
}

#[gpui_kit::test]
fn the_folder_command_supplies_the_path_to_the_new_floating_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let _settings = floating(cx);
    let folder = tempfile::tempdir().unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.find_in_folder(folder.path(), window, cx);
    });
    cx.run_until_parked();
    assert!(find_window(&workspace, cx).is_some());
    assert_eq!(bar(&workspace, |bar, _| bar.tab, cx), FindTab::FindInFiles);
    assert_eq!(
        bar(&workspace, |bar, cx| bar.directory(cx), cx),
        folder.path().display().to_string()
    );
}

#[gpui_kit::test]
fn without_a_settings_file_the_panel_says_why_it_stays_docked(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| cx.global_mut::<AppState>().paths.user_settings = None);
    cx.simulate_input(TEXT);
    cx.simulate_keystrokes(&secondary("f"));
    click_on("float-find", MouseButton::Left, cx);
    assert!(!floats(cx), "nothing changed");
    assert_eq!(find_window(&workspace, cx), None);
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.debug_bounds("find-bar").is_some());
    assert!(bar(
        &workspace,
        |bar, _| bar.status.as_ref().is_some_and(|(_, failed)| *failed),
        cx
    ));
}

#[test]
fn the_find_window_and_its_minimum_fit_the_owners_display() {
    let main = Bounds::new(point(px(100.), px(50.)), size(px(1200.), px(800.)));
    let preferred = placement(main);
    let minimum = size(px(360.), px(230.));
    assert_eq!(fit_to_display(preferred, None), (preferred, minimum));
    assert_eq!(fit_to_display(preferred, Some(main)), (preferred, minimum));

    let small = Bounds::new(point(px(-640.), px(0.)), size(px(640.), px(200.)));
    assert_eq!(
        fit_to_display(preferred, Some(small)),
        (small, size(minimum.width, small.size.height))
    );
    let tiny = Bounds::new(point(px(0.), px(0.)), size(px(320.), px(200.)));
    assert_eq!(fit_to_display(preferred, Some(tiny)), (tiny, tiny.size));
    let portrait = Bounds::new(point(px(0.), px(0.)), size(px(720.), px(370.)));
    assert_eq!(
        fit_to_display(preferred, Some(portrait)),
        (portrait, minimum)
    );
}

#[test]
fn the_window_opens_near_the_top_right_corner_of_the_main_one() {
    let main = Bounds::new(point(px(100.), px(50.)), size(px(1200.), px(800.)));
    let at = placement(main);
    assert_eq!(at.size, size(px(810.), px(370.)));
    assert_eq!(
        at.right(),
        main.right() - px(32.),
        "a little in from the right"
    );
    assert_eq!(
        at.top(),
        main.top() + px(96.),
        "below the menus and the tabs"
    );
    // A main window narrower than the panel: from its left edge, not off it.
    let narrow = Bounds::new(point(px(100.), px(50.)), size(px(500.), px(400.)));
    assert_eq!(placement(narrow).left(), narrow.left());
    // Exactly as wide as the panel and its margin: at the left edge.
    let fits = Bounds::new(point(px(0.), px(0.)), size(px(842.), px(400.)));
    assert_eq!(placement(fits).left(), px(0.));
}
