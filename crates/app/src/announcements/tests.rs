use gpui_kit::{TestAppContext, VisualTestContext, WindowOptions};
use serde_json::json;

use super::*;

fn window(test: &mut TestAppContext) -> &mut VisualTestContext {
    let (window, _) = test.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.set_global(AppState::new(
            birchpad_config::resolve(birchpad_config::Sources::default()),
            birchpad_config::ConfigPaths::default(),
        ));
        crate::commands::init(None, cx);
        cx.set_global(Delivery::default());
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| crate::workspace::Workspace::new(window, cx))
        })
        .unwrap()
    });
    let visual = VisualTestContext::from_window(window, test).into_mut();
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
    visual
}

fn fresh(revision: u64) -> Feed {
    let at = now();
    serde_json::from_value(json!({
        "schema": 2, "revision": revision, "expires": at + 3600,
        "announcements": [{
            "id": "test-notice", "starts": at, "expires": at + 1800,
            "text": { "en": { "title": "Milestone", "body": "Thank you!" } },
            "level": "important", "action": "releases"
        }]
    }))
    .unwrap()
}

#[gpui_kit::test]
fn refresh_delivers_once_reuses_validator_and_recovers_after_a_failure(test: &mut TestAppContext) {
    let visual = window(test);
    visual.update(|window, cx| {
        assert!(badge(cx).is_none());
        show(window, cx);
        check_with(window, cx, true, |proxy, tag| {
            assert!(proxy.is_empty());
            assert!(tag.is_none());
            Ok(Some((fresh(2), Some("new-tag".into()))))
        });
        assert!(cx.global::<Delivery>().checking);
        check_with(window, cx, true, |_, _| panic!("overlapping check"));
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(AppState::global(cx).state.announcements.unread(), 1);
        assert!(badge(cx).is_some());
        assert!(!cx.global::<Delivery>().checking);
        assert!(
            AppState::global(cx)
                .state
                .announcements
                .last_attempt
                .is_some()
        );
        check_with(window, cx, true, |_, _| panic!("manual throttle ignored"));
        cx.global_mut::<Delivery>().last_started = None;
        check_with(window, cx, false, |_, _| {
            panic!("background cadence ignored")
        });
        check_with(window, cx, true, |_, tag| {
            assert_eq!(tag.as_deref(), Some("new-tag"));
            Err("server temporarily unreachable".into())
        });
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(cx.global::<Delivery>().failures, 1);
        assert!(cx.global::<Delivery>().retry_at.is_some());
        assert_eq!(AppState::global(cx).state.announcements.unread(), 1);
        change(cx, |inbox| inbox.mark_read("test-notice"));
        cx.global_mut::<Delivery>().last_started = None;
        check_with(window, cx, true, |_, tag| {
            assert_eq!(tag.as_deref(), Some("new-tag"));
            Ok(None)
        });
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(cx.global::<Delivery>().failures, 0);
        assert!(cx.global::<Delivery>().retry_at.is_none());
        assert_eq!(AppState::global(cx).state.announcements.unread(), 0);
        assert_eq!(AppState::global(cx).state.announcements.entries().len(), 1);
        complete(Ok(Some((fresh(1), Some("stale".into())))), window, cx);
        let (feed, tag) = cx.global::<Delivery>().cached.as_ref().unwrap();
        assert_eq!((feed.revision, tag.as_deref()), (2, Some("new-tag")));
    });
}

#[gpui_kit::test]
fn network_policy_blocks_checks_and_discards_an_in_flight_response(test: &mut TestAppContext) {
    let visual = window(test);
    visual.update(|window, cx| {
        check_with(window, cx, true, |_, _| Ok(Some((fresh(1), None))));
        assert!(cx.global::<Delivery>().checking);
        cx.global_mut::<AppState>().settings.network.online_features = false;
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(!cx.global::<Delivery>().checking);
        assert!(cx.global::<Delivery>().cached.is_none());
        assert!(
            AppState::global(cx)
                .state
                .announcements
                .entries()
                .is_empty()
        );
        cx.global_mut::<Delivery>().last_started = None;
        check_with(window, cx, true, |_, _| {
            panic!("policy allowed outbound request")
        });
    });
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual
        .debug_bounds(selector)
        .expect("visible button")
        .center();
    let modifiers = gpui_kit::Modifiers::none();
    visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, modifiers);
    visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, modifiers);
    visual.run_until_parked();
}

#[gpui_kit::test]
fn active_project_links_are_explicit_and_clearing_archive_keeps_current_cards(
    test: &mut TestAppContext,
) {
    let visual = window(test);
    visual.update(|window, cx| {
        let at = now();
        let mut feed = fresh(1);
        let mut archived = feed.announcements[0].clone();
        archived.id = "expired".into();
        archived.starts = at - 60;
        archived.expires = at - 1;
        feed.announcements.push(archived);
        complete(Ok(Some((feed, None))), window, cx);
        let (feed, _) = cx.global::<Delivery>().cached.as_ref().unwrap();
        let mut inbox = AppState::global(cx).state.announcements.clone();
        let client = Client {
            version: None,
            platform: None,
            channel: None,
        };
        assert_eq!(inbox.apply(feed, &client, at - 10), 1);
        AppState::update_state(cx, |state, _| state.announcements = inbox);
        show(window, cx);
    });
    visual.run_until_parked();
    assert!(visual.opened_url().is_none());
    assert!(visual.debug_bounds("notice-link-expired").is_none());
    click(visual, "notice-link-test-notice");
    assert_eq!(visual.opened_url().as_deref(), Some(Action::Releases.url()));
    click(visual, "notice-read-test-notice");
    click(visual, "notification-clear-history");
    visual.update(|_, cx| {
        let inbox = &AppState::global(cx).state.announcements;
        assert_eq!(inbox.entries().len(), 1);
        assert!(inbox.entries()[0].read);
        assert!(badge(cx).is_none());
    });
}
