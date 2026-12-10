use gpui_kit::{TestAppContext, VisualTestContext, WindowOptions};
use serde_json::json;

use super::*;

fn window(test: &mut TestAppContext) -> &mut VisualTestContext {
    let opening = test.update(|cx| {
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
    });
    let (window, _) = test.foreground_executor().block_test(opening).unwrap();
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
        show(window, cx);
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
    click(visual, "notification-clear-history");
    visual.update(|_, cx| {
        let inbox = &AppState::global(cx).state.announcements;
        assert_eq!(inbox.entries().len(), 1);
        assert!(inbox.entries()[0].read);
        assert!(badge(cx).is_none());
        let events = AppState::global(cx)
            .state
            .notification_metrics
            .pending(now());
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == EventKind::Clicked)
                .count(),
            1
        );
    });
}

#[cfg(debug_assertions)]
#[gpui_kit::test]
fn debug_channel_reloads_file_and_leaves_the_saved_inbox_untouched(test: &mut TestAppContext) {
    let visual = window(test);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("notices.json");
    let feed = fresh(1);
    let mut with_bom = vec![0xEF, 0xBB, 0xBF];
    with_bom.extend(serde_json::to_vec(&feed).unwrap());
    std::fs::write(&path, with_bom).unwrap();

    visual.update(|window, cx| {
        let saved = AppState::global(cx).state.announcements.clone();
        let mut existing = saved.clone();
        let mut release_feed = fresh(8000);
        release_feed.announcements[0].id = "existing-project-notice".into();
        assert_eq!(existing.apply(&release_feed, &current_client(), now()), 1);
        AppState::update_state(cx, |state, _| state.announcements = existing);
        cx.global_mut::<AppState>().settings.network.online_features = false;
        cx.global_mut::<Delivery>().local = Some(debug::Local::new(path.clone()));
        show(window, cx);
        assert!(local_mode(cx));
        assert!(inbox(cx).entries().is_empty());
    });
    visual.run_until_parked();
    click(visual, "notification-refresh");
    visual.update(|_, cx| {
        assert_eq!(inbox(cx).entries()[0].notice.id, "test-notice");
        assert_eq!(inbox(cx).unread(), 0);
    });

    std::fs::write(&path, "{ invalid JSON").unwrap();
    click(visual, "notification-refresh");
    visual.update(|_, cx| {
        assert_eq!(cx.global::<Delivery>().failures, 1);
        assert_eq!(inbox(cx).entries().len(), 1);
        assert_eq!(inbox(cx).unread(), 0);
    });

    let mut updated = fresh(2);
    updated.announcements[0].id = "second-test-notice".into();
    std::fs::write(&path, serde_json::to_vec(&updated).unwrap()).unwrap();
    click(visual, "notification-refresh");
    visual.update(|_, cx| {
        assert_eq!(cx.global::<Delivery>().failures, 0);
        assert_eq!(inbox(cx).entries().len(), 2);
        assert_eq!(inbox(cx).unread(), 0);
        let saved = &AppState::global(cx).state.announcements;
        assert_eq!(saved.entries().len(), 1);
        assert_eq!(saved.entries()[0].notice.id, "existing-project-notice");
        assert_eq!(saved.unread(), 1);
        assert_eq!(saved.last_attempt, None);
        assert!(AppState::global(cx).state.notification_metrics.is_empty());
    });
}

#[gpui_kit::test]
fn opening_from_the_badge_clears_the_counter_and_project_toast(test: &mut TestAppContext) {
    let visual = window(test);
    visual.update(|window, cx| {
        let mut feed = fresh(1);
        let mut second = feed.announcements[0].clone();
        second.id = "second".into();
        feed.announcements.push(second);
        complete(Ok(Some((feed, None))), window, cx);
        assert_eq!(inbox(cx).unread(), 2);
    });
    visual.run_until_parked();
    click(visual, "notification-center-badge");
    visual.update(|window, cx| {
        assert!(window.has_active_dialog(cx));
        assert_eq!(inbox(cx).unread(), 0);
        assert_eq!(inbox(cx).entries().len(), 2);
        let events = AppState::global(cx)
            .state
            .notification_metrics
            .pending(now());
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == EventKind::Delivered)
                .count(),
            2
        );
        assert_eq!(
            events.iter().filter(|e| e.kind == EventKind::Shown).count(),
            2
        );
    });
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(visual.debug_bounds("notification-center-badge").is_none());
    assert!(visual.debug_bounds("open-notifications").is_none());
}

#[gpui_kit::test]
fn notification_center_adapts_to_workbench_and_keeps_classic_available(test: &mut TestAppContext) {
    let visual = window(test);
    visual.simulate_resize(gpui_kit::size(px(470.), px(410.)));
    visual.update(|window, cx| {
        cx.global_mut::<AppState>().settings.appearance.workbench = true;
        complete(Ok(Some((fresh(1), None))), window, cx);
    });
    visual.run_until_parked();
    click(visual, "notification-center-badge");
    let actions = visual
        .debug_bounds("workbench-notification-actions")
        .expect("Workbench groups notification actions");
    assert!(actions.origin.x >= px(0.) && actions.origin.x + actions.size.width <= px(470.));
    assert!(visual.debug_bounds("notification-center-card").is_some());
    assert!(visual.debug_bounds("notification-center-badge").is_none());
    click(visual, "notification-close");

    visual.update(|window, cx| {
        cx.global_mut::<AppState>().settings.appearance.workbench = false;
        show(window, cx);
    });
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("workbench-notification-actions")
            .is_none()
    );
    assert!(visual.debug_bounds("notification-center-card").is_some());
}

#[gpui_kit::test]
fn failed_metrics_retry_with_original_id_and_opt_out_discards_unsent_events(
    test: &mut TestAppContext,
) {
    let visual = window(test);
    let id = visual.update(|window, cx| {
        metrics::record(
            cx,
            EventKind::Delivered,
            vec![("test-notice".into(), now() + 1800)],
        );
        let id = AppState::global(cx)
            .state
            .notification_metrics
            .pending(now())[0]
            .event_id;
        metrics::flush_with(window, cx, move |_, events| {
            assert_eq!(events[0].event_id, id);
            false
        });
        id
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(cx.global::<Delivery>().metrics_retry_at.is_some());
        assert_eq!(
            AppState::global(cx)
                .state
                .notification_metrics
                .pending(now())[0]
                .event_id,
            id
        );
        metrics::flush_with(window, cx, |_, _| panic!("retry interval ignored"));
        cx.global_mut::<Delivery>().metrics_retry_at = None;
        metrics::flush_with(window, cx, move |_, events| {
            assert_eq!(events[0].event_id, id);
            true
        });
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(
            AppState::global(cx)
                .state
                .notification_metrics
                .pending(now())
                .is_empty()
        );
        metrics::record(
            cx,
            EventKind::Shown,
            vec![("test-notice".into(), now() + 1800)],
        );
        cx.global_mut::<AppState>()
            .settings
            .network
            .announcement_metrics = false;
        notification_settings_changed(cx);
        metrics::record(
            cx,
            EventKind::Clicked,
            vec![("test-notice".into(), now() + 1800)],
        );
        metrics::flush_with(window, cx, |_, _| panic!("opt-out still sent data"));
        assert!(
            AppState::global(cx)
                .state
                .notification_metrics
                .pending(now())
                .is_empty()
        );
    });
}
