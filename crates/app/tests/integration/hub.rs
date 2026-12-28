//! User-facing Hub flow, with a local profile and no network or system launches.
use std::time::Duration;

use birchpad::app_state::AppState;
use birchpad::default_app::system::{FAKE, Fake};
use birchpad::hub::{
    backend::Calls,
    eligibility::{self, Action},
};
use birchpad::workspace::Workspace;
use birchpad_commands::Invocation;
use gpui_kit::{Entity, MouseButton, TestAppContext, VisualTestContext, component::WindowExt as _};

use crate::workspace::{active_text, click_on, open_workspace};

fn setup(
    action: Action,
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, Entity<Workspace>, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    FAKE.with(|fake| {
        *fake.borrow_mut() = Fake {
            default: true,
            ..Fake::default()
        }
    });
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().paths.user_data = Some(dir.path().to_owned());
        eligibility::simulate(cx, Some(action));
        cx.set_global(Calls::default());
    });
    (dir, workspace, cx)
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    // GPUI's test platform has no frame clock. Deliver the first visible frame explicitly.
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn start(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| birchpad::hub::startup(workspace.downgrade(), window, cx));
    settle(cx);
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    click_on(id, MouseButton::Left, cx);
    settle(cx);
}

fn help(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    let result = workspace.update_in(cx, |app, window, cx| {
        app.dispatch(&Invocation::new("help.birch-hub"), window, cx)
    });
    settle(cx);
    result.is_ok()
}

fn calls(cx: &mut VisualTestContext) -> (usize, usize) {
    cx.update(|_, cx| {
        let c = cx.global::<Calls>();
        (c.downloads, c.installs)
    })
}

#[gpui_kit::test]
fn offer_follows_default_app_and_does_not_block_editing(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Setup, cx);
    FAKE.with(|fake| *fake.borrow_mut() = Fake::default());
    let settings = cx.update(|_, cx| AppState::global(cx).settings.updates.mode);
    start(&workspace, cx);
    assert!(cx.has_pending_prompt());
    assert!(cx.debug_bounds("hub-accept").is_none());
    assert!(!dir.path().join("hub-offer-1.0.0.shown").exists());
    cx.simulate_prompt_answer("Not Now");
    settle(cx);
    assert!(cx.debug_bounds("hub-accept").is_some());
    assert!(!cx.has_pending_prompt());
    assert!(!cx.update(|w, cx| w.has_active_dialog(cx)));
    cx.simulate_input("abc");
    assert_eq!(active_text(&workspace, cx), "abc");
    let file = dir.path().join("example.txt");
    std::fs::write(&file, "hello").unwrap();
    workspace.update_in(cx, |app, window, cx| app.open_path(&file, window, cx));
    settle(cx);
    assert_eq!(active_text(&workspace, cx), "hello");
    assert!(cx.debug_bounds("hub-dismiss").is_some());
    click("hub-dismiss", cx);
    assert_eq!(calls(cx), (0, 0));
    assert!(cx.opened_url().is_none());
    assert_eq!(
        settings,
        cx.update(|_, cx| AppState::global(cx).settings.updates.mode)
    );
    FAKE.with(|fake| fake.borrow_mut().default = true);
    start(&workspace, cx);
    assert!(cx.debug_bounds("hub-accept").is_none());
    assert!(help(&workspace, cx));
    assert!(cx.debug_bounds("hub-accept").is_some());
}

#[gpui_kit::test]
fn signed_file_requires_a_second_action_and_retry_is_explicit(cx: &mut TestAppContext) {
    let (_dir, workspace, cx) = setup(Action::Setup, cx);
    start(&workspace, cx);
    assert_eq!(calls(cx), (0, 0));
    cx.update(|_, cx| cx.global_mut::<Calls>().fail_next = true);
    click("hub-accept", cx);
    assert_eq!(calls(cx), (1, 0));
    assert!(cx.debug_bounds("hub-run").is_none());
    click("hub-retry", cx);
    assert_eq!(calls(cx), (2, 0));
    assert!(cx.debug_bounds("hub-run").is_some());
    click("hub-dismiss", cx);
    assert_eq!(calls(cx), (2, 0));
    assert!(help(&workspace, cx));
    click("hub-accept", cx);
    assert_eq!(calls(cx), (3, 0));
    click("hub-run", cx);
    assert_eq!(calls(cx), (3, 1));
    assert!(cx.debug_bounds("hub-run").is_none());
}

#[gpui_kit::test]
fn no_opening_the_website_until_the_explicit_action(cx: &mut TestAppContext) {
    let (_dir, workspace, cx) = setup(Action::Page, cx);
    start(&workspace, cx);
    assert!(cx.opened_url().is_none());
    assert!(help(&workspace, cx));
    assert_eq!(cx.update(|window, cx| window.notifications(cx).len()), 1);
    click("hub-accept", cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://birchpad.ru/en/hub/")
    );
    assert_eq!(calls(cx), (0, 0));
    birchpad_i18n::set_language("ru");
    assert!(help(&workspace, cx));
    click("hub-accept", cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://birchpad.ru/hub/"));
    birchpad_i18n::set_language("en");
}

#[gpui_kit::test]
fn policy_changes_and_other_installations_are_rechecked(cx: &mut TestAppContext) {
    let (_dir, workspace, cx) = setup(Action::Setup, cx);
    start(&workspace, cx);
    cx.update(|_, cx| cx.global_mut::<AppState>().settings.network.online_features = false);
    click("hub-accept", cx);
    assert_eq!(calls(cx), (0, 0));
    click("hub-dismiss", cx);
    assert!(!help(&workspace, cx));
    cx.update(|_, cx| cx.global_mut::<AppState>().settings.network.online_features = true);
    assert!(help(&workspace, cx));
    click("hub-accept", cx);
    cx.update(|_, cx| eligibility::simulate(cx, Some(Action::Launch)));
    click("hub-run", cx);
    assert_eq!(calls(cx), (1, 0));
    assert!(help(&workspace, cx));
    assert_eq!(cx.update(|_, cx| eligibility::launches(cx)), 1);
}

#[gpui_kit::test]
fn installed_or_unconfigured_hub_never_prompts(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Launch, cx);
    start(&workspace, cx);
    assert!(cx.debug_bounds("hub-accept").is_none());
    assert_eq!(cx.update(|_, cx| eligibility::launches(cx)), 0);
    assert!(help(&workspace, cx));
    assert_eq!(cx.update(|_, cx| eligibility::launches(cx)), 1);
    cx.update(|_, cx| eligibility::simulate(cx, None));
    start(&workspace, cx);
    assert!(!help(&workspace, cx));
    assert!(!dir.path().join("hub-offer-1.0.0.shown").exists());
    assert_eq!(calls(cx), (0, 0));
}

#[gpui_kit::test]
fn restoring_from_tray_offers_once_and_closing_means_no_download(cx: &mut TestAppContext) {
    use gpui_kit::WindowVisibility;
    let (dir, workspace, cx) = setup(Action::Setup, cx);
    let shown = dir.path().join("hub-offer-1.0.0.shown");
    cx.simulate_visibility_change(WindowVisibility::Hidden);
    start(&workspace, cx);
    assert!(!shown.exists());
    assert_eq!(calls(cx), (0, 0));
    cx.simulate_visibility_change(WindowVisibility::Visible);
    settle(cx);
    assert!(shown.exists());
    assert!(cx.debug_bounds("hub-accept").is_some());
    cx.update(|window, cx| {
        let note = window.notifications(cx)[0].clone();
        note.update(cx, |n, cx| n.dismiss(window, cx));
    });
    settle(cx);
    cx.simulate_visibility_change(WindowVisibility::Hidden);
    cx.simulate_visibility_change(WindowVisibility::Visible);
    settle(cx);
    assert!(cx.debug_bounds("hub-accept").is_none());
    assert_eq!(calls(cx), (0, 0));
    assert!(cx.opened_url().is_none());
}

#[gpui_kit::test]
fn help_before_startup_counts_as_the_first_visible_offer(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Setup, cx);
    assert!(help(&workspace, cx));
    assert!(dir.path().join("hub-offer-1.0.0.shown").is_file());
    click("hub-dismiss", cx);
    start(&workspace, cx);
    assert!(cx.debug_bounds("hub-accept").is_none());
    assert!(help(&workspace, cx));
    assert!(cx.debug_bounds("hub-accept").is_some());
    assert_eq!(calls(cx), (0, 0));
}
