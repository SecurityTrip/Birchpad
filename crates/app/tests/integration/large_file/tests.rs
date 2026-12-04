use birchpad::large_file::OPENED;
use birchpad_commands::Invocation;
use gpui_kit::{TestAppContext, component::WindowExt as _};
use serde_json::json;

use crate::workspace::{open_workspace, tab_names};

#[gpui_kit::test]
fn large_file_command_opens_and_finds_text_without_creating_a_document(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.log");
    let text = format!("start\n{}\nneedle\nneedle\nlast", "x".repeat(16_384));
    std::fs::write(&path, &text).unwrap();

    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let tabs = tab_names(&workspace, cx);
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
    cx.update(|window, cx| window.close_dialog(cx));
    cx.run_until_parked();
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
}
