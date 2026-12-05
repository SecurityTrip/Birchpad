use gpui_kit::{MouseButton, PromptButton, PromptLevel, TestAppContext};

use crate::workspace::{click_on, open_workspace};
use birchpad::app_state::AppState;

#[gpui_kit::test]
fn the_workbench_linux_prompt_keeps_the_original_answer_indexes(cx: &mut TestAppContext) {
    let (_, cx) = open_workspace(cx);
    let mut answer = cx.update(|window, cx| {
        birchpad::init_workbench_prompt_for_test(cx);
        window.prompt(
            PromptLevel::Warning,
            "Save the changes?",
            Some("The document has unsaved changes."),
            &[
                PromptButton::ok("Save"),
                PromptButton::new("Discard"),
                PromptButton::cancel("Cancel"),
            ],
            cx,
        )
    });
    let container = cx.debug_bounds("workbench-prompt").unwrap();
    let middle = cx.debug_bounds("workbench-prompt-action-1").unwrap();
    assert!(container.contains(&middle.center()));
    click_on("workbench-prompt-action-1", MouseButton::Left, cx);
    assert_eq!(answer.try_recv().unwrap(), Some(1));
    assert!(cx.debug_bounds("workbench-prompt").is_none());

    let _classic = cx.update(|window, cx| {
        cx.global_mut::<AppState>().settings.appearance.workbench = false;
        window.prompt(PromptLevel::Info, "Classic confirmation", None, &["OK"], cx)
    });
    assert!(cx.debug_bounds("workbench-prompt").is_none());
}
