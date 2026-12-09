//! Notification receipts are independent from updates and from the anonymous GET feed.

use super::*;
use birchpad_notifications::EventKind;

pub(super) fn allowed(cx: &App) -> bool {
    !local_mode(cx) && enabled(cx) && AppState::global(cx).settings.network.announcement_metrics
}

pub(super) fn disabled_changed(cx: &mut App) {
    if !local_mode(cx)
        && !allowed(cx)
        && AppState::global(cx)
            .state
            .notification_metrics
            .has_pending()
    {
        AppState::update_state(cx, |state, _| state.notification_metrics.discard_pending());
    }
}

pub(super) fn record(cx: &mut App, kind: EventKind, notices: Vec<(String, u64)>) {
    if !allowed(cx) || notices.is_empty() {
        return;
    }
    let at = now();
    AppState::update_state(cx, |state, _| {
        for (id, expires) in notices {
            state.notification_metrics.record(&id, kind, expires, at);
        }
    });
}

pub(super) fn flush(window: &mut Window, cx: &mut App) {
    flush_with(window, cx, |proxy, events| {
        HttpTransport::with_proxy("Birchpad", &proxy)
            .and_then(|transport| {
                notices::submit(&transport.https_agent(), notices::EVENTS_URL, events)
            })
            .is_ok()
    });
}

pub(super) fn flush_with(
    window: &mut Window,
    cx: &mut App,
    send: impl FnOnce(String, &[notices::Event]) -> bool + Send + 'static,
) {
    if !allowed(cx) {
        disabled_changed(cx);
        return;
    }
    let Some(status) = cx.try_global::<Delivery>() else {
        return;
    };
    if status.metrics_sending
        || status
            .metrics_retry_at
            .is_some_and(|at| Instant::now() < at)
    {
        return;
    }
    let app = AppState::global(cx);
    let events = app.state.notification_metrics.pending(now());
    if events.is_empty() {
        return;
    }
    let proxy = app.settings.updates.proxy.clone();
    cx.global_mut::<Delivery>().metrics_sending = true;
    let handle = window.window_handle();
    let sending = cx.background_spawn(async move {
        let result = send(proxy, &events);
        (events, result)
    });
    cx.spawn(async move |cx| {
        let (events, sent) = sending.await;
        let _ = cx.update_window(handle, |_, _, cx| {
            let status = cx.global_mut::<Delivery>();
            status.metrics_sending = false;
            status.metrics_retry_at =
                (!sent).then(|| Instant::now() + Duration::from_secs(notices::POLL_SECONDS));
            if sent && allowed(cx) {
                AppState::update_state(cx, |state, _| {
                    state.notification_metrics.acknowledge(&events)
                });
            }
        });
    })
    .detach();
}
