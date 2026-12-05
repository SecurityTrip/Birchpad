use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use birchpad::panels::{PanelKind, Side};
use birchpad_git::Git;
use gpui_kit::{MouseButton, TestAppContext, VisualTestContext};

use crate::workspace::{click_on, open_workspace};

fn wait(cx: &mut VisualTestContext, condition: impl Fn(&mut VisualTestContext) -> bool) {
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        if condition(cx) {
            break;
        }
        assert!(Instant::now() < until, "commit panel did not update");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn init(root: &Path, filename: &str) {
    let git = Git::default();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Commit panel tests"],
        &["config", "user.email", "test@example.invalid"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.hooksPath", ".git/no-hooks"],
    ] {
        git.run(root, args, None).unwrap();
    }
    fs::write(root.join(filename), "text").unwrap();
}

#[gpui_kit::test]
fn workbench_commits_act_only_on_the_selected_workspace_repository(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.executor().allow_parking();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    init(first.path(), "first.txt");
    init(second.path(), "second.txt");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.add_workspace_folder(first.path(), window, cx);
        workspace.add_workspace_folder(second.path(), window, cx);
    });
    wait(cx, |cx| cx.debug_bounds("workbench-tool-commits").is_some());
    click_on("workbench-tool-commits", MouseButton::Left, cx);
    wait(cx, |cx| {
        cx.debug_bounds("commit-repo-1").is_some() && cx.debug_bounds("commit-stage-0").is_some()
    });
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.docks.shown(Side::Left)),
        Some(PanelKind::Commits)
    );
    click_on("commit-repo-1", MouseButton::Left, cx);
    wait(cx, |cx| cx.debug_bounds("commit-stage-0").is_some());
    // The selection refresh may still be reading; wait for its buttons to switch back on.
    let git = Git::default();
    wait(cx, |cx| {
        let status = git.workspace_status(second.path()).unwrap().unwrap();
        if status.entries[0].is_staged() {
            return true;
        }
        if cx.debug_bounds("commit-stage-0").is_some() {
            click_on("commit-stage-0", MouseButton::Left, cx);
        }
        false
    });
    wait(cx, |cx| cx.debug_bounds("commit-unstage-0").is_some());
    click_on("commit-message", MouseButton::Left, cx);
    cx.simulate_input("Commit only the second repo");
    wait(cx, |cx| cx.debug_bounds("commit-create").is_some());
    click_on("commit-create", MouseButton::Left, cx);
    wait(cx, |_| {
        !git.recent_commits(second.path()).unwrap().is_empty()
    });
    assert_eq!(
        git.recent_commits(second.path()).unwrap()[0].subject,
        "Commit only the second repo"
    );
    assert!(git.recent_commits(first.path()).unwrap().is_empty());
    assert!(git.workspace_status(first.path()).unwrap().unwrap().entries[0].is_unstaged());
}
