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

use serde_json::{Value, json};

use crate::workspace::{active_text, click_on, open_workspace};

fn events(cx: &mut VisualTestContext) -> Vec<Value> {
    cx.update(|_, cx| cx.global::<Calls>().events.lock().unwrap().clone())
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    events(cx)
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_owned())
        .collect()
}

fn offer_id(events: &[Value], source: &str, platform: &str) -> String {
    let id = events[0]["offerId"].as_str().unwrap();
    assert_eq!(id.len(), 36);
    assert_eq!(&id[14..15], "4");
    assert!(matches!(id.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
    for event in events {
        assert_eq!(
            event,
            &json!({
                "offerId": id, "source": source, "platform": platform,
                "version": birchpad::help::VERSION, "event": event["event"],
            })
        );
    }
    id.to_owned()
}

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
        cx.global_mut::<AppState>().paths.user_data = Some(dir.path().canonicalize().unwrap());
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
    assert!(events(cx).is_empty());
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
    assert_eq!(
        names(cx),
        [
            "shown",
            "accepted",
            "download_failed",
            "downloaded",
            "cancelled"
        ]
    );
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
    assert_eq!(
        names(cx),
        [
            "shown",
            "accepted",
            "page_opened",
            "shown",
            "accepted",
            "page_opened"
        ]
    );
    let log = events(cx);
    let first = offer_id(&log[..3], "automatic", "linux-x64");
    assert_ne!(first, offer_id(&log[3..], "help", "linux-x64"));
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
    assert!(events(cx).is_empty());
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
    assert!(events(cx).is_empty());
    assert_eq!(calls(cx), (0, 0));
    cx.simulate_visibility_change(WindowVisibility::Visible);
    settle(cx);
    assert!(shown.exists());
    assert_eq!(names(cx), ["shown"]);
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
    assert_eq!(names(cx), ["shown", "dismissed"]);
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

#[gpui_kit::test]
fn conversion_starts_at_display_and_hands_off_only_after_confirmation(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Setup, cx);
    let marker = dir.path().join("Birch/HubOffer/v1.json");
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().state.updates.install_id = Some("editor-id".into())
    });
    start(&workspace, cx);
    click("hub-dismiss", cx);
    assert_eq!(names(cx), ["shown", "declined"]);
    assert!(help(&workspace, cx));
    click("hub-accept", cx);
    assert!(!marker.exists());
    click("hub-run", cx);
    click("hub-dismiss", cx);
    assert!(help(&workspace, cx)); // Launch the installed Hub without creating a new offer.
    assert_eq!(
        names(cx),
        [
            "shown",
            "declined",
            "shown",
            "accepted",
            "downloaded",
            "setup_started",
            "installed"
        ]
    );
    let log = events(cx);
    let first = offer_id(&log[..2], "automatic", "windows-x64");
    let second = offer_id(&log[2..], "help", "windows-x64");
    assert_ne!(first, second);
    let handoff: Value = serde_json::from_slice(&std::fs::read(&marker).unwrap()).unwrap();
    assert_eq!(
        handoff,
        json!({
            "offerId": second, "source": "help", "platform": "windows-x64",
            "version": birchpad::help::VERSION, "createdAt": handoff["createdAt"],
        })
    );
    assert!(handoff["createdAt"].as_u64().unwrap() > 0);
    cx.update(|_, cx| {
        assert_eq!(
            AppState::global(cx).state.updates.install_id.as_deref(),
            Some("editor-id")
        );
        cx.global_mut::<AppState>().settings.network.online_features = false;
        birchpad::updates::forget_install_id_when_off(cx);
    });
    settle(cx);
    assert!(!marker.exists());
}

#[gpui_kit::test]
fn setup_failure_or_missing_installation_clears_the_marker(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Setup, cx);
    for failure in ["spawn", "exit", "detect"] {
        cx.update(|_, cx| {
            cx.set_global(Calls {
                fail_spawn: failure == "spawn",
                fail_install: failure == "exit",
                undetected: failure == "detect",
                ..Calls::default()
            })
        });
        assert!(help(&workspace, cx));
        click("hub-accept", cx);
        click("hub-run", cx);
        assert!(!dir.path().join("Birch/HubOffer/v1.json").exists());
        let mut expected = vec!["shown", "accepted", "downloaded"];
        if failure != "spawn" {
            expected.push("setup_started");
        }
        expected.push("setup_failed");
        assert_eq!(names(cx), expected);
        click("hub-dismiss", cx);
    }
}

#[gpui_kit::test]
fn disabling_statistics_invalidates_the_whole_offer_even_if_reenabled(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Setup, cx);
    start(&workspace, cx);
    for statistics in [false, true] {
        cx.update(|_, cx| {
            cx.global_mut::<AppState>().settings.updates.statistics = statistics;
            birchpad::updates::forget_install_id_when_off(cx);
        });
    }
    click("hub-accept", cx);
    click("hub-run", cx);
    assert_eq!(calls(cx), (1, 1));
    assert_eq!(names(cx), ["shown"]);
    assert!(!dir.path().join("Birch/HubOffer/v1.json").exists());
}

#[gpui_kit::test]
fn policy_mirror_update_mode_and_statistics_suppress_events(cx: &mut TestAppContext) {
    let (dir, workspace, cx) = setup(Action::Page, cx);
    for policy in ["mirror", "off", "statistics"] {
        cx.update(|_, cx| {
            let settings = &mut cx.global_mut::<AppState>().settings.updates;
            *settings = Default::default();
            match policy {
                "mirror" => settings.url = Some("https://internal.invalid/update.json".into()),
                "off" => settings.mode = birchpad_config::UpdateMode::Off,
                _ => settings.statistics = false,
            }
        });
        assert!(help(&workspace, cx));
        click("hub-accept", cx);
        assert!(events(cx).is_empty());
        assert!(!dir.path().join("Birch").exists());
    }
}
