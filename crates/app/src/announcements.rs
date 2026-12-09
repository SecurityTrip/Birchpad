//! Birchpad notification center: anonymous delivery, then a local inbox and in-app UI.

use std::time::{Duration, Instant};

use birchpad_notifications::{
    self as notices, Action, Channel, Client, Feed, Level, Platform, Response,
};
use birchpad_update::{HttpTransport, manifest};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::{Notification, NotificationDelivery};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::{
    Anchor, AnyWindowHandle, App, AppContext as _, Global, Window, div, prelude::*, px,
};

use crate::app_state::AppState;
use crate::commands::{CommandRegistry, Register as _};
use crate::help::{BUILD_CHANNEL, VERSION};
use crate::updates::now;

#[cfg(debug_assertions)]
mod debug;

#[derive(Default)]
struct Delivery {
    #[cfg(debug_assertions)]
    local: Option<debug::Local>,
    cached: Option<(Feed, Option<String>)>,
    last_started: Option<Instant>,
    retry_at: Option<Instant>,
    failures: u32,
    checking: bool,
}
impl Global for Delivery {}

fn enabled(cx: &App) -> bool {
    let settings = &AppState::global(cx).settings;
    settings.network.online_features && settings.network.announcements
}

pub(crate) fn register_commands(registry: &mut CommandRegistry) {
    registry.workspace("help.notifications", |_, (), window, cx| {
        show(window, cx);
        Ok(())
    });
}

pub(crate) fn start(window: AnyWindowHandle, cx: &mut App) {
    if cx.try_global::<Delivery>().is_some() {
        return;
    }
    let delivery = Delivery {
        #[cfg(debug_assertions)]
        local: debug::configured(),
        ..Delivery::default()
    };
    cx.set_global(delivery);
    if local_mode(cx) {
        return;
    }
    if BUILD_CHANNEL == "development"
        && std::env::var_os("BIRCHPAD_BACKGROUND_ANNOUNCEMENTS").is_none()
    {
        return;
    }
    cx.spawn(async move |cx| {
        let skew = u64::from(std::process::id()) % 61;
        cx.background_executor()
            .timer(Duration::from_secs(30 + skew))
            .await;
        loop {
            if cx
                .update_window(window, |_, window, cx| check(window, cx, false))
                .is_err()
            {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;
        }
    })
    .detach();
}

type FetchResult = Result<Option<(Feed, Option<String>)>, String>;

fn local_mode(cx: &App) -> bool {
    #[cfg(debug_assertions)]
    {
        cx.try_global::<Delivery>()
            .is_some_and(|delivery| delivery.local.is_some())
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = cx;
        false
    }
}

fn check(window: &mut Window, cx: &mut App, manual: bool) {
    #[cfg(debug_assertions)]
    if local_mode(cx) {
        if manual {
            debug::check(window, cx);
        }
        return;
    }
    let keys = manifest::trusted_keys();
    if keys.is_empty() {
        return;
    }
    check_with(window, cx, manual, move |proxy, etag| {
        let agent = HttpTransport::with_proxy("Birchpad", &proxy)?.https_agent();
        match notices::fetch(&agent, notices::URL, etag.as_deref())? {
            Response::Unchanged => Ok(None),
            Response::Fresh { bytes, etag } => {
                notices::verify(&bytes, &keys, now()).map(|feed| Some((feed, etag)))
            }
        }
    });
}

fn check_with(
    window: &mut Window,
    cx: &mut App,
    manual: bool,
    fetch: impl FnOnce(String, Option<String>) -> FetchResult + Send + 'static,
) {
    if !enabled(cx) || cx.try_global::<Delivery>().is_none() {
        return;
    }
    let at = now();
    let app = AppState::global(cx);
    let status = cx.global::<Delivery>();
    if status.checking
        || status
            .last_started
            .is_some_and(|last| last.elapsed() < Duration::from_secs(30))
        || (!manual
            && (status.retry_at.is_some_and(|retry| Instant::now() < retry)
                || !notices::due(at, app.state.announcements.last_attempt)))
    {
        return;
    }
    let proxy = app.settings.updates.proxy.clone();
    let etag = status
        .cached
        .as_ref()
        .filter(|(feed, _)| at < feed.expires)
        .and_then(|(_, etag)| etag.clone());
    let status = cx.global_mut::<Delivery>();
    status.checking = true;
    status.last_started = Some(Instant::now());
    AppState::update_state(cx, |state, _| state.announcements.last_attempt = Some(at));
    let handle = window.window_handle();
    let fetching = cx.background_spawn(async move { fetch(proxy, etag) });
    cx.spawn(async move |cx| {
        let result = fetching.await;
        let _ = cx.update_window(handle, |_, window, cx| complete(result, window, cx));
    })
    .detach();
    cx.refresh_windows();
}

fn complete(result: FetchResult, window: &mut Window, cx: &mut App) {
    let allowed = enabled(cx);
    let status = cx.global_mut::<Delivery>();
    status.checking = false;
    if !allowed {
        status.cached = None;
        return;
    }
    match result {
        Ok(fresh) => {
            if let Some(fresh) = fresh
                && status
                    .cached
                    .as_ref()
                    .is_none_or(|(cached, _)| fresh.0.revision >= cached.revision)
            {
                status.cached = Some(fresh);
            }
            status.failures = 0;
            status.retry_at = None;
        }
        Err(_) => {
            status.failures = (status.failures + 1).min(3);
            status.retry_at = Some(
                Instant::now() + Duration::from_secs(notices::POLL_SECONDS << status.failures),
            );
        }
    }
    // A cached, still valid signed feed also advances schedules while the server is offline.
    let mut inbox = AppState::global(cx).state.announcements.clone();
    let at = now();
    let added = cx
        .global::<Delivery>()
        .cached
        .as_ref()
        .map_or(0, |(feed, _)| inbox.apply(feed, &current_client(), at));
    if inbox != AppState::global(cx).state.announcements {
        AppState::update_state(cx, |state, _| state.announcements = inbox);
    }
    present_new(added, window, cx);
}

fn current_client() -> Client {
    Client {
        version: semver::Version::parse(VERSION).ok(),
        platform: Platform::current(),
        channel: Channel::from_build(BUILD_CHANNEL),
    }
}

fn present_new(added: usize, window: &mut Window, cx: &mut App) {
    if added > 0 && window.is_window_active() {
        window.push_notification(
            Notification::new()
                .title(t!("announcements.title"))
                .delivery(NotificationDelivery::InApp)
                .placement(Anchor::BottomRight)
                .message(t!("announcements.arrived", count = added))
                .action(|_, _, _| {
                    Button::new("open-notifications")
                        .label(t!("announcements.open"))
                        .on_click(|_, window, cx| show(window, cx))
                }),
            cx,
        );
    }
    cx.refresh_windows();
}

fn inbox(cx: &App) -> &notices::Inbox {
    #[cfg(debug_assertions)]
    if let Some(local) = cx
        .try_global::<Delivery>()
        .and_then(|delivery| delivery.local.as_ref())
    {
        return &local.inbox;
    }
    &AppState::global(cx).state.announcements
}

pub(crate) fn badge(cx: &App) -> Option<Button> {
    let unread = inbox(cx).unread();
    (unread > 0).then(|| {
        Button::new("notification-center-badge")
            .debug_selector(|| "notification-center-badge".into())
            .ghost()
            .xsmall()
            .label(t!("announcements.unread", count = unread))
            .on_click(|_, window, cx| show(window, cx))
    })
}

fn change(cx: &mut App, amend: impl FnOnce(&mut notices::Inbox)) {
    #[cfg(debug_assertions)]
    if local_mode(cx) {
        if let Some(local) = cx.global_mut::<Delivery>().local.as_mut() {
            amend(&mut local.inbox);
        }
        cx.refresh_windows();
        return;
    }
    AppState::update_state(cx, |state, _| amend(&mut state.announcements));
    cx.refresh_windows();
}

fn action_label(action: Action) -> String {
    match action {
        Action::Releases => t!("announcements.releases"),
        Action::Discussions => t!("announcements.discussions"),
        Action::Homepage => t!("announcements.homepage"),
    }
}

fn show(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let language = birchpad_i18n::language();
        let inbox = inbox(cx);
        let entries = inbox.entries();
        let muted = crate::theme::paint(crate::theme::ui().muted);
        let border = crate::theme::paint(crate::theme::ui().border);
        let local = local_mode(cx);
        let can_fetch = local
            || (enabled(cx)
                && cx.try_global::<Delivery>().is_some()
                && !manifest::trusted_keys().is_empty());
        let fetching = cx.try_global::<Delivery>();
        let busy = fetching.is_some_and(|status| status.checking);
        let status = if !can_fetch {
            Some(t!("announcements.offline"))
        } else if busy {
            Some(t!("announcements.checking"))
        } else if fetching.is_some_and(|status| status.failures > 0) {
            Some(if local {
                t!("announcements.debug-failed")
            } else {
                t!("announcements.unavailable")
            })
        } else {
            None
        };
        let empty = entries.is_empty();
        let rows = entries
            .into_iter()
            .filter_map(|entry| {
                let copy = entry.notice.localized(&language)?;
                let id = entry.notice.id.clone();
                let at = now();
                let mut rows = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_2()
                    .px_1()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(copy.title.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(if entry.read {
                                t!("announcements.read")
                            } else {
                                t!("announcements.new")
                            })
                            .when(entry.notice.level == Level::Important, |row| {
                                row.child(" · ").child(t!("announcements.important"))
                            })
                            .when(entry.notice.expires <= at, |row| {
                                row.child(" · ").child(t!("announcements.archived"))
                            }),
                    )
                    .child(div().min_w_0().child(copy.body.clone()));
                let mark = (!entry.read).then(|| {
                    let selector = format!("notice-read-{id}");
                    Button::new(selector.clone())
                        .debug_selector(move || selector)
                        .xsmall()
                        .label(t!("announcements.mark-read"))
                        .on_click(move |_, _, cx| change(cx, |inbox| inbox.mark_read(&id)))
                });
                let link = entry
                    .notice
                    .action
                    .filter(|_| entry.notice.is_active(at))
                    .map(|action| {
                        let selector = format!("notice-link-{}", entry.notice.id);
                        Button::new(selector.clone())
                            .debug_selector(move || selector)
                            .xsmall()
                            .label(action_label(action))
                            .on_click(move |_, _, cx| cx.open_url(action.url()))
                    });
                if mark.is_some() || link.is_some() {
                    rows = rows.child(div().flex().gap_2().children(mark).children(link));
                }
                Some(rows)
            })
            .collect::<Vec<_>>();
        let has_archive = inbox
            .entries()
            .iter()
            .any(|entry| !entry.notice.is_active(now()));
        dialog
            .title(t!("announcements.title"))
            .w(px(620.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(local, |body| {
                        body.child(
                            div()
                                .text_color(muted)
                                .child(t!("announcements.debug-source")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("notification-refresh")
                                    .debug_selector(|| "notification-refresh".into())
                                    .xsmall()
                                    .label(t!("announcements.refresh"))
                                    .disabled(!can_fetch || busy)
                                    .on_click(|_, window, cx| check(window, cx, true)),
                            )
                            .child(
                                Button::new("notification-read-all")
                                    .debug_selector(|| "notification-read-all".into())
                                    .xsmall()
                                    .label(t!("announcements.mark-all-read"))
                                    .disabled(inbox.unread() == 0)
                                    .on_click(|_, _, cx| change(cx, notices::Inbox::mark_all_read)),
                            )
                            .when(has_archive, |row| {
                                row.child(
                                    Button::new("notification-clear-history")
                                        .debug_selector(|| "notification-clear-history".into())
                                        .xsmall()
                                        .label(t!("announcements.clear-history"))
                                        .on_click(|_, _, cx| {
                                            change(cx, |inbox| inbox.clear_history(now()))
                                        }),
                                )
                            }),
                    )
                    .children(status.map(|status| div().text_color(muted).child(status)))
                    .when(empty, |body| {
                        body.child(div().text_color(muted).child(t!("announcements.empty")))
                    })
                    .child(
                        div()
                            .id("notification-center-list")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(rows),
                    ),
            )
            .footer(
                DialogFooter::new().child(crate::workspace::dialog_action(
                    Button::new("notification-close")
                        .primary()
                        .label(t!("common.ok")),
                )),
            )
            .on_ok(|_, _, _| true)
    });
}

#[cfg(test)]
mod tests;
