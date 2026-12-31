use std::collections::HashSet;

use gpui_kit::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};

use crate::workspace::{open_workspace, secondary, tab_names};
use birchpad::app_state::AppState;
use birchpad::panels::document_list::Column;
use birchpad::panels::*;
use birchpad::workspace::Workspace;
use birchpad_commands::Invocation;

#[test]
fn every_panel_has_an_id_a_title_a_side_and_a_command() {
    let mut ids = HashSet::new();
    let mut titles = HashSet::new();
    for kind in PanelKind::ALL {
        assert_eq!(PanelKind::from_id(kind.id()), Some(kind));
        assert_eq!(PanelKind::of_invocation(&kind.invocation()), Some(kind));
        assert!(ids.insert(kind.id()), "{kind:?}");
        assert!(titles.insert(kind.title()), "{kind:?}");
    }
    assert_eq!(PanelKind::FunctionList.side(), Side::Right);
    assert_eq!(PanelKind::DocumentMap.side(), Side::Right);
    assert_eq!(PanelKind::Project(2).side(), Side::Left);
    // Names no panel has, and commands that are no panel's.
    for id in ["", "project-0", "project-4", "Function-List"] {
        assert_eq!(PanelKind::from_id(id), None, "{id:?}");
    }
    let project =
        |panel: u8| Invocation::with_args("panel.project", serde_json::json!({ "panel": panel }));
    assert_eq!(PanelKind::of_invocation(&project(4)), None);
    assert_eq!(
        PanelKind::of_invocation(&Invocation::new("panel.project")),
        None
    );
    assert_eq!(PanelKind::of_invocation(&Invocation::new("file.new")), None);
    // The project panels are 1 to 3.
    assert!(project_panel(0).is_err());
    assert_eq!(project_panel(1).unwrap(), PanelKind::Project(1));
    assert_eq!(project_panel(3).unwrap(), PanelKind::Project(3));
    assert!(project_panel(4).is_err());
}

fn run(workspace: &Entity<Workspace>, invocation: Invocation, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.dispatch(&invocation, window, cx).unwrap();
    });
    cx.run_until_parked();
}

fn docks(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (Vec<PanelKind>, Option<PanelKind>, Option<PanelKind>) {
    workspace.read_with(cx, |workspace, _| {
        (
            workspace.docks.open.clone(),
            workspace.docks.shown(Side::Left),
            workspace.docks.shown(Side::Right),
        )
    })
}

fn remembered(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| AppState::global(cx).state.panels.open.clone())
}

#[gpui_kit::test]
fn panels_open_close_and_share_their_dock(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(docks(&workspace, cx), (vec![], None, None));

    run(&workspace, PanelKind::DocumentList.invocation(), cx);
    run(&workspace, PanelKind::FunctionList.invocation(), cx);
    run(&workspace, PanelKind::Project(2).invocation(), cx);
    assert_eq!(
        docks(&workspace, cx),
        (
            vec![
                PanelKind::DocumentList,
                PanelKind::FunctionList,
                PanelKind::Project(2)
            ],
            Some(PanelKind::Project(2)),
            Some(PanelKind::FunctionList)
        ),
        "the last opened on each side is shown"
    );
    assert_eq!(
        remembered(cx),
        ["document-list", "function-list", "project-2"]
    );
    let checked = workspace.read_with(cx, |workspace, _| {
        PanelKind::ALL.map(|kind| is_checked(&workspace.docks, &kind.invocation()))
    });
    assert_eq!(
        checked
            .iter()
            .filter(|checked| **checked == Some(true))
            .count(),
        3
    );
    assert_eq!(
        workspace.read_with(cx, |workspace, _| is_checked(
            &workspace.docks,
            &Invocation::new("file.new")
        )),
        None
    );

    // A tab of the left dock.
    workspace.update(cx, |workspace, cx| {
        workspace.show_panel(PanelKind::DocumentList, cx);
    });
    assert_eq!(docks(&workspace, cx).1, Some(PanelKind::DocumentList));
    // Showing a panel that is not open does nothing.
    workspace.update(cx, |workspace, cx| {
        workspace.show_panel(PanelKind::DocumentMap, cx)
    });
    assert_eq!(docks(&workspace, cx).2, Some(PanelKind::FunctionList));

    // Closing the shown panel shows the one opened last on that side; the menu command closes
    // an open panel.
    workspace.update(cx, |workspace, cx| {
        workspace.close_panel(PanelKind::DocumentList, cx);
    });
    assert_eq!(docks(&workspace, cx).1, Some(PanelKind::Project(2)));
    run(&workspace, PanelKind::Project(2).invocation(), cx);
    run(&workspace, PanelKind::FunctionList.invocation(), cx);
    assert_eq!(docks(&workspace, cx), (vec![], None, None));
    assert!(remembered(cx).is_empty());
    // Closing a panel that is not open changes nothing.
    workspace.update(cx, |workspace, cx| {
        workspace.close_panel(PanelKind::DocumentMap, cx);
    });
    assert_eq!(docks(&workspace, cx), (vec![], None, None));
}

#[gpui_kit::test]
fn the_panels_open_at_the_last_quit_come_back(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        AppState::update_state(cx, |state, _| {
            state.panels.open = vec![
                "function-list".into(),
                "no-such-panel".into(),
                "document-list".into(),
                "function-list".into(),
            ];
        });
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.restore_panels(window, cx)
    });
    assert_eq!(
        docks(&workspace, cx),
        (
            vec![PanelKind::FunctionList, PanelKind::DocumentList],
            Some(PanelKind::DocumentList),
            Some(PanelKind::FunctionList)
        ),
        "unknown names are left out, a name twice opens it once"
    );
    assert_eq!(remembered(cx), ["function-list", "document-list"]);
}

fn document_list(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<DocumentList> {
    workspace.read_with(cx, |workspace, _| {
        workspace
            .docks
            .view(PanelKind::DocumentList)
            .expect("open")
            .clone()
            .downcast::<DocumentList>()
            .expect("a document list")
    })
}

fn rows(list: &Entity<DocumentList>, cx: &mut VisualTestContext) -> Vec<String> {
    list.read_with(cx, |list, cx| {
        list.entries(cx)
            .iter()
            .map(|entry| {
                let active = if entry.active { "> " } else { "" };
                format!("{active}{}", entry.label())
            })
            .collect()
    })
}

#[gpui_kit::test]
fn the_document_list_shows_clicks_and_closes_documents(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_input("changed");
    cx.simulate_keystrokes(&secondary("n"));
    cx.simulate_keystrokes(&secondary("n"));
    run(&workspace, PanelKind::DocumentList.invocation(), cx);
    let list = document_list(&workspace, cx);
    assert_eq!(rows(&list, cx), ["new 1 *", "new 2", "> new 3"]);

    // A click shows a document.
    let row = cx.debug_bounds("document-list-0").expect("drawn").center();
    cx.simulate_click(row, Modifiers::none());
    assert_eq!(rows(&list, cx), ["> new 1 *", "new 2", "new 3"]);

    // In split view, the second view's documents are marked.
    run(&workspace, Invocation::new("view.move-to-other-view"), cx);
    assert_eq!(rows(&list, cx), ["new 2", "new 3", "> new 1 * (2)"]);

    // A middle click closes; a modified document is asked about first.
    let row = cx.debug_bounds("document-list-1").expect("drawn").center();
    cx.simulate_mouse_down(row, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(row, MouseButton::Middle, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), ["new 2", "new 1"]);
    let row = cx.debug_bounds("document-list-1").expect("drawn").center();
    cx.simulate_mouse_down(row, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(row, MouseButton::Middle, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(tab_names(&workspace, cx), ["new 2", "new 1"], "kept");
}

#[gpui_kit::test]
fn the_document_list_sorts_by_a_column_and_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (workspace, cx) = open_workspace(cx);
    for name in ["b.txt", "A.txt", "c.txt"] {
        let path = dir.path().join(name);
        std::fs::write(&path, "").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_path(&path, window, cx)
        });
        cx.run_until_parked();
    }
    cx.simulate_keystrokes(&secondary("n"));
    run(&workspace, PanelKind::DocumentList.invocation(), cx);
    let list = document_list(&workspace, cx);
    let names = |cx: &mut VisualTestContext| {
        list.read_with(cx, |list, cx| {
            list.entries(cx)
                .into_iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        names(cx),
        ["b.txt", "A.txt", "c.txt", "new 1"],
        "the tabs' order"
    );
    let heading = cx
        .debug_bounds("document-list-heading-Name")
        .expect("drawn")
        .center();
    cx.simulate_click(heading, Modifiers::none());
    assert_eq!(
        names(cx),
        ["A.txt", "b.txt", "c.txt", "new 1"],
        "without regard to case"
    );
    cx.simulate_click(heading, Modifiers::none());
    assert_eq!(names(cx), ["new 1", "c.txt", "b.txt", "A.txt"]);
    cx.simulate_click(heading, Modifiers::none());
    assert_eq!(names(cx), ["b.txt", "A.txt", "c.txt", "new 1"]);
    // By path, an untitled document (no path) first.
    list.update(cx, |list, cx| list.sort_by(Column::Path, cx));
    assert_eq!(names(cx), ["new 1", "A.txt", "b.txt", "c.txt"]);
    // Another column starts ascending again.
    list.update(cx, |list, cx| {
        list.sort_by(Column::Path, cx);
        list.sort_by(Column::Name, cx);
    });
    assert_eq!(
        list.read_with(cx, |list, _| list.sort),
        Some((Column::Name, false))
    );
}

fn drag_left_dock(cx: &mut VisualTestContext, width: gpui_kit::Pixels) {
    use gpui_kit::{point, px};

    let (dock, divider) = if let Some(dock) = cx.debug_bounds("dock-0") {
        (dock, dock.right())
    } else {
        // In Workbench the gap between the two frames belongs to the dock.
        let dock = cx.debug_bounds("workbench-dock-0").unwrap();
        (dock, cx.debug_bounds("workbench-documents").unwrap().left())
    };
    let start = point(divider, dock.center().y);
    let end = point(dock.left() + width, start.y);
    cx.simulate_mouse_move(start, None, Modifiers::none());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        start + point(px(7.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn project_buttons_stay_stacked_inside_the_resized_dock(cx: &mut TestAppContext) {
    use gpui_kit::px;

    let (workspace, cx) = open_workspace(cx);
    run(&workspace, PanelKind::Project(1).invocation(), cx);
    let check_layout = |cx: &mut VisualTestContext, width| {
        let dock = cx.debug_bounds("workbench-dock-0").unwrap();
        let documents = cx.debug_bounds("workbench-documents").unwrap();
        assert_eq!(documents.left() - dock.left(), width);
        let new = cx.debug_bounds("project-new").unwrap();
        let open = cx.debug_bounds("project-open").unwrap();
        assert!(new.bottom() <= open.top(), "New above Open");
        for button in [new, open] {
            assert!(!button.is_empty() && button.is_contained_within(&dock));
        }
    };
    check_layout(cx, px(236.));
    drag_left_dock(cx, px(360.));
    check_layout(cx, px(360.));
    drag_left_dock(cx, px(120.));
    check_layout(cx, px(200.));
}

#[gpui_kit::test]
fn restoring_old_dock_widths_distinguishes_narrow_from_invalid(cx: &mut TestAppContext) {
    use gpui_kit::px;

    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().settings.appearance.workbench = false;
        AppState::update_state(cx, |state, _| {
            state.panels.open = vec!["document-list".into(), "function-list".into()];
            state.panels.left_width = Some(120);
            state.panels.right_width = Some(1);
        });
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.restore_panels(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("dock-0").unwrap().size.width, px(200.));
    assert_eq!(cx.debug_bounds("dock-1").unwrap().size.width, px(300.));
}

#[gpui_kit::test]
fn resizing_one_dock_at_low_zoom_keeps_the_other_at_its_default(cx: &mut TestAppContext) {
    use gpui_kit::px;

    let (workspace, cx) = open_workspace(cx);
    let zoom = |cx: &mut VisualTestContext, percent| {
        cx.update(|_, cx| {
            cx.global_mut::<AppState>().settings.appearance.ui_zoom = percent;
            birchpad::themes::reapply(cx);
        });
        cx.run_until_parked();
    };
    zoom(cx, 80);
    run(&workspace, PanelKind::FolderWorkspace.invocation(), cx);
    run(&workspace, PanelKind::FunctionList.invocation(), cx);
    drag_left_dock(cx, px(260.));
    cx.update(|_, cx| {
        let panels = &AppState::global(cx).state.panels;
        assert_eq!(panels.left_width, Some(260));
        assert_eq!(panels.right_width, None);
    });

    zoom(cx, 100);
    let left = cx.debug_bounds("workbench-dock-0").unwrap();
    let right = cx.debug_bounds("workbench-dock-1").unwrap();
    let docs = cx.debug_bounds("workbench-documents").unwrap();
    assert_eq!(docs.left() - left.left(), px(260.));
    assert_eq!(right.right() - docs.right(), px(236.));
}

#[gpui_kit::test]
fn dock_widths_survive_divider_drag_reopening_and_restore(cx: &mut TestAppContext) {
    use gpui_kit::{AppContext as _, px};

    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().settings.appearance.workbench = false;
        cx.refresh_windows();
    });
    let bounds = |cx: &mut VisualTestContext| cx.debug_bounds("dock-0").unwrap();

    run(&workspace, PanelKind::FolderWorkspace.invocation(), cx);
    let initial = bounds(cx).size.width;
    assert_eq!(initial, px(300.));
    drag_left_dock(cx, px(210.));
    assert_ne!(bounds(cx).size.width, initial);
    assert_eq!(
        cx.update(|_, cx| AppState::global(cx).state.panels.left_width),
        Some(210)
    );

    cx.update(|_, cx| {
        cx.global_mut::<AppState>().settings.appearance.ui_zoom = 125;
        birchpad::themes::reapply(cx);
    });
    cx.run_until_parked();
    assert_eq!(bounds(cx).size.width, px(210.), "keep the dragged width");
    run(&workspace, PanelKind::FunctionList.invocation(), cx);
    assert_eq!(bounds(cx).size.width, px(210.));
    assert_eq!(
        cx.debug_bounds("dock-1").unwrap().size.width,
        px(375.),
        "scale the default width"
    );
    run(&workspace, PanelKind::FolderWorkspace.invocation(), cx);
    assert!(cx.debug_bounds("dock-0").is_none());
    run(&workspace, PanelKind::FolderWorkspace.invocation(), cx);
    assert_eq!(bounds(cx).size.width, px(210.));

    // The startup path reads the widths in addition to the list of open panels.
    cx.update(|_, cx| {
        AppState::update_state(cx, |state, _| {
            state.panels.open = vec![PanelKind::FolderWorkspace.id().into()];
            state.panels.left_width = Some(245);
            state.panels.right_width = Some(1); // malformed/old hand-edited state
        });
    });
    let opening = workspace.update_in(cx, |_, _, cx| {
        gpui_kit::open_window(Default::default(), cx, |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(window, cx);
                workspace.restore_panels(window, cx);
                workspace
            })
        })
    });
    let (other, _) = cx.cx.foreground_executor().block_test(opening).unwrap();
    cx.run_until_parked();
    other
        .update(cx, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    let other = VisualTestContext::from_window(other, cx);
    assert_eq!(bounds(other.into_mut()).size.width, px(245.));
}

#[gpui_kit::test]
fn the_inline_map_coexists_with_the_function_dock_and_has_its_own_width(cx: &mut TestAppContext) {
    use gpui_kit::px;

    let (workspace, cx) = open_workspace(cx);
    assert!(cx.debug_bounds("editor-minimap").is_none());
    run(&workspace, PanelKind::FunctionList.invocation(), cx);
    let dock = cx
        .debug_bounds("workbench-dock-1")
        .expect("Function List dock");
    run(&workspace, PanelKind::DocumentMap.invocation(), cx);

    let map = cx.debug_bounds("editor-minimap").expect("Inline map");
    assert_eq!(map.size.width, px(112.));
    assert!(map.right() <= dock.left());
    assert_eq!(cx.debug_bounds("workbench-dock-1"), Some(dock));
    assert_eq!(docks(&workspace, cx).2, Some(PanelKind::FunctionList));
    assert!(remembered(cx).contains(&PanelKind::DocumentMap.id().to_owned()));
    assert_eq!(
        workspace.read_with(cx, |workspace, _| is_checked(
            &workspace.docks,
            &PanelKind::DocumentMap.invocation(),
        )),
        Some(true)
    );

    cx.update(|_, cx| {
        cx.global_mut::<AppState>()
            .settings
            .appearance
            .document_map_width = 160;
        cx.refresh_windows();
    });
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("editor-minimap").unwrap().size.width,
        px(160.)
    );

    run(&workspace, PanelKind::DocumentMap.invocation(), cx);
    assert!(cx.debug_bounds("editor-minimap").is_none());
    assert_eq!(cx.debug_bounds("workbench-dock-1"), Some(dock));
    assert!(!remembered(cx).contains(&PanelKind::DocumentMap.id().to_owned()));
}

#[gpui_kit::test]
fn the_inline_map_follows_the_focused_text_pane(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    run(&workspace, PanelKind::FunctionList.invocation(), cx);
    let function_bounds = cx.debug_bounds("workbench-dock-1").expect("Function List");
    run(&workspace, PanelKind::DocumentMap.invocation(), cx);
    cx.simulate_keystrokes(&secondary("n"));
    run(&workspace, Invocation::new("view.move-to-other-view"), cx);
    let bounds = |cx: &mut VisualTestContext| {
        cx.debug_bounds("editor-minimap")
            .expect("Inline map")
            .center()
    };
    let second = cx.debug_bounds("pane-content-1").expect("Second pane");
    assert!(second.contains(&bounds(cx)));

    run(&workspace, Invocation::new("view.focus-other-view"), cx);
    let first = cx.debug_bounds("pane-content-0").expect("First pane");
    assert!(first.contains(&bounds(cx)));
    assert!(!second.contains(&bounds(cx)));
    assert_eq!(cx.debug_bounds("workbench-dock-1"), Some(function_bounds));
    run(&workspace, Invocation::new("view.focus-other-view"), cx);
    assert!(second.contains(&bounds(cx)));
    assert_eq!(cx.debug_bounds("workbench-dock-1"), Some(function_bounds));
}

#[gpui_kit::test]
fn the_inline_map_marks_keep_their_places_and_jump_to_the_document(cx: &mut TestAppContext) {
    use birchpad_core::{Document, Rope, motion::line_range};

    let (workspace, cx) = open_workspace(cx);
    let text = Rope::from("first\n".repeat(150));
    let search = line_range(&text, 70);
    let bookmark = line_range(&text, 120).start;
    let hit = search.start..search.start + 5;
    let view = workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_document(Document::from_text(text), window, cx);
        workspace.active_view(cx).unwrap()
    });
    let buffer = view.read_with(cx, |view, _| view.buffer.clone());
    buffer.update(cx, |buffer, cx| {
        buffer.update_marks(cx, |marks, text| {
            marks.bookmarks.set_lines(text, vec![120]);
            marks.found.insert(hit.clone(), ());
        });
    });
    run(&workspace, PanelKind::DocumentMap.invocation(), cx);
    let found = || "document-map-mark-0-70";
    let bookmarked = || "document-map-mark-1-120";
    let search_bounds = cx.debug_bounds(found()).expect("search mark");
    let bookmark_bounds = cx.debug_bounds(bookmarked()).expect("bookmark");
    assert!(search_bounds.top() < bookmark_bounds.top());

    view.update(cx, |view, cx| view.scroll_to_line(30, cx));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds(found()), Some(search_bounds));
    assert_eq!(cx.debug_bounds(bookmarked()), Some(bookmark_bounds));

    cx.simulate_click(search_bounds.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.selection.primary().to()),
        hit.end
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.selection.primary().from()),
        hit.start
    );

    cx.simulate_click(bookmark_bounds.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.selection.primary().head),
        bookmark,
    );
    buffer.update(cx, |buffer, cx| {
        buffer.update_marks(cx, |marks, text| {
            marks.bookmarks.set_lines(text, Vec::new());
            marks.found.clear();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(found()).is_none());
    assert!(cx.debug_bounds(bookmarked()).is_none());
}
