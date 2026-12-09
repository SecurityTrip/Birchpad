//! Poll project news independently of updates, then display one plain-text notification.

use std::time::Duration;

use birchpad_update::{
    HttpTransport,
    announcements::{self, Feed, Response},
    manifest,
};
use gpui_kit::component::{
    WindowExt as _,
    notification::{Notification, NotificationDelivery},
};
use gpui_kit::{Anchor, AnyWindowHandle, App, AppContext as _};

use crate::{app_state::AppState, help::BUILD_CHANNEL, updates::now};

fn enabled(cx: &App) -> bool {
    let settings = &AppState::global(cx).settings;
    settings.network.online_features && settings.network.announcements
}

pub(crate) fn start(window: AnyWindowHandle, cx: &mut App) {
    if BUILD_CHANNEL == "development"
        && std::env::var_os("BIRCHPAD_BACKGROUND_ANNOUNCEMENTS").is_none()
    {
        return;
    }
    cx.spawn(async move |cx| {
        let skew = u64::from(std::process::id()) % 61;
        let mut delay = Duration::from_secs(30 + skew);
        let mut failures = 0u32;
        let mut cached: Option<(Feed, Option<String>)> = None;
        let keys = manifest::trusted_keys();
        loop {
            cx.background_executor().timer(delay).await;
            delay = Duration::from_secs(announcements::POLL_SECONDS + skew);
            let request = cx.update_window(window, |_, _, cx| {
                let app = AppState::global(cx);
                let at = now();
                if !enabled(cx)
                    || !announcements::due(at, app.state.announcements.last_attempt)
                    || keys.is_empty()
                {
                    return None;
                }
                let proxy = app.settings.updates.proxy.clone();
                AppState::update_state(cx, |state, _| state.announcements.last_attempt = Some(at));
                Some(proxy)
            });
            let proxy = match request {
                Ok(Some(proxy)) => proxy,
                Ok(None) => continue,
                Err(_) => break,
            };
            let etag = cached
                .as_ref()
                .filter(|(feed, _)| feed.expires > now())
                .and_then(|(_, etag)| etag.clone());
            let keys = keys.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match HttpTransport::with_proxy("Birchpad", &proxy)?
                        .fetch_announcements(announcements::URL, etag.as_deref())?
                    {
                        Response::Unchanged => Ok::<_, String>(None),
                        Response::Fresh { bytes, etag } => {
                            announcements::verify(&bytes, &keys, now())
                                .map(|feed| Some((feed, etag)))
                        }
                    }
                })
                .await;
            match result {
                Ok(new) => {
                    failures = 0;
                    if new.is_some() {
                        cached = new;
                    }
                }
                Err(_) => {
                    failures = (failures + 1).min(3);
                    delay *= 2u32.pow(failures);
                    continue;
                }
            }
            let result = cx.update_window(window, |_, window, cx| {
                if !enabled(cx) || !window.is_window_active() {
                    return;
                }
                let Some((feed, _)) = &cached else {
                    return;
                };
                let at = now();
                let seen = &AppState::global(cx).state.announcements.seen;
                let Some(item) = feed.next(at, seen) else {
                    return;
                };
                let text = item.localized(&birchpad_i18n::language()).to_owned();
                window.push_notification(
                    Notification::new()
                        .title(t!("announcements.title"))
                        .autohide(false)
                        .delivery(NotificationDelivery::InApp)
                        .placement(Anchor::BottomRight)
                        .message(text),
                    cx,
                );
                AppState::update_state(cx, |state, _| {
                    let seen = &mut state.announcements.seen;
                    seen.retain(|_, expiry| *expiry > at);
                    seen.insert(item.id.clone(), item.expires);
                });
            });
            if result.is_err() {
                break;
            }
        }
    })
    .detach();
}
