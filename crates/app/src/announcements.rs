//! Birchpad notification center: anonymous delivery, then a local inbox and in-app UI.

use std::time::{Duration, Instant};

use birchpad_notifications::{
    self as notices, Action, Channel, Client, EventKind, Feed, Level, Platform, Response,
};
use birchpad_update::HttpTransport;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::{Notification, NotificationDelivery};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::{
    Anchor, AnyWindowHandle, App, AppContext as _, Global, Window, div, prelude::*, px,
};

use crate::app_state::AppState;
use crate::commands::{CommandRegistry, Register as _};
use crate::help::{BUILD_CHANNEL, VERSION};
use crate::updates::now;

#[cfg(debug_assertions)]
mod debug;
mod metrics;

#[derive(Default)]
struct Delivery {
    #[cfg(debug_assertions)]
    local: Option<debug::Local>,
    cached: Option<(Feed, Option<String>)>,
    last_started: Option<Instant>,
    retry_at: Option<Instant>,
    failures: u32,
    checking: bool,
    center: Option<AnyWindowHandle>,
    metrics_sending: bool,
    metrics_retry_at: Option<Instant>,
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
    if !network_source_available() {
        return;
    }
    cx.spawn(async move |cx| {
        let skew = u64::from(std::process::id()) % 61;
        cx.background_executor()
            .timer(Duration::from_secs(30 + skew))
            .await;
        loop {
            if cx
                .update_window(window, |_, window, cx| {
                    check(window, cx, false);
                    metrics::flush(window, cx);
                })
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

fn network_source_available() -> bool {
    BUILD_CHANNEL != "development"
        || std::env::var_os("BIRCHPAD_BACKGROUND_ANNOUNCEMENTS").is_some()
}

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
    if !network_source_available() {
        return;
    }
    check_with(window, cx, manual, |proxy, etag| {
        let agent = HttpTransport::with_proxy("Birchpad", &proxy)?.https_agent();
        match notices::fetch(&agent, notices::URL, etag.as_deref())? {
            Response::Unchanged => Ok(None),
            Response::Fresh { bytes, etag } => {
                notices::verify_published(&bytes, now()).map(|feed| Some((feed, etag)))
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
    let previous = &AppState::global(cx).state.announcements;
    let mut inbox = previous.clone();
    let at = now();
    let added = cx
        .global::<Delivery>()
        .cached
        .as_ref()
        .map_or(0, |(feed, _)| inbox.apply(feed, &current_client(), at));
    if inbox != *previous {
        let delivered = if added > 0 && metrics::allowed(cx) {
            let known = previous.entries();
            inbox
                .entries()
                .into_iter()
                .filter(|entry| !known.iter().any(|old| entry.notice.id == old.notice.id))
                .map(|entry| (entry.notice.id.clone(), entry.notice.expires))
                .collect()
        } else {
            Vec::new()
        };
        AppState::update_state(cx, |state, _| state.announcements = inbox);
        metrics::record(cx, EventKind::Delivered, delivered);
    }
    present_new(added, window, cx);
}

pub(crate) fn notification_settings_changed(cx: &mut App) {
    metrics::disabled_changed(cx);
}

fn current_client() -> Client {
    Client {
        version: semver::Version::parse(VERSION).ok(),
        platform: Platform::current(),
        channel: Channel::from_build(BUILD_CHANNEL),
    }
}

struct ProjectNoticeToast;

fn center_visible(window: &mut Window, cx: &mut App) -> bool {
    cx.try_global::<Delivery>()
        .and_then(|delivery| delivery.center)
        == Some(window.window_handle())
        && window.has_active_dialog(cx)
}

fn acknowledge(window: &mut Window, cx: &mut App) {
    if inbox(cx).unread() > 0 {
        let shown = if metrics::allowed(cx) {
            inbox(cx)
                .entries()
                .into_iter()
                .filter(|entry| !entry.read)
                .map(|entry| (entry.notice.id.clone(), entry.notice.expires))
                .collect()
        } else {
            Vec::new()
        };
        change(cx, notices::Inbox::mark_all_read);
        metrics::record(cx, EventKind::Shown, shown);
    }
    window.remove_notification::<ProjectNoticeToast>(cx);
}

fn present_new(added: usize, window: &mut Window, cx: &mut App) {
    if window.is_window_active() && center_visible(window, cx) {
        acknowledge(window, cx);
    } else if inbox(cx).unread() == 0 {
        window.remove_notification::<ProjectNoticeToast>(cx);
    } else if added > 0 && window.is_window_active() {
        window.push_notification(
            Notification::new()
                .id::<ProjectNoticeToast>()
                .title(t!("announcements.title"))
                .delivery(NotificationDelivery::InApp)
                .placement(Anchor::BottomRight)
                .message(t!("announcements.arrived"))
                .action(|_, _, _| {
                    Button::new("open-notifications")
                        .debug_selector(|| "open-notifications".into())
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
            .when(crate::workbench::enabled(cx), |button| {
                button.icon(Icon::default().path("icons/bell-dot.svg"))
            })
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
    acknowledge(window, cx);
    if center_visible(window, cx) {
        return;
    }
    if cx.try_global::<Delivery>().is_some() {
        cx.global_mut::<Delivery>().center = Some(window.window_handle());
    }
    birchpad_ui::open_dialog(window, cx, |dialog, window, cx| {
        let workbench = crate::workbench::enabled(cx);
        let viewport = window.viewport_size();
        let width = if workbench {
            px(620.).min((viewport.width - px(32.)).max(px(1.)))
        } else {
            px(620.)
        };
        let list_height = if workbench {
            px(420.).min((viewport.height - px(216.)).max(px(64.)))
        } else {
            px(420.)
        };
        let language = birchpad_i18n::language();
        let inbox = inbox(cx);
        let entries = inbox.entries();
        let muted = crate::theme::paint(crate::theme::ui().muted);
        let border = crate::theme::paint(crate::theme::ui().border);
        let local = local_mode(cx);
        let can_fetch = local
            || (enabled(cx) && cx.try_global::<Delivery>().is_some() && network_source_available());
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
                let at = now();
                let card = if workbench {
                    crate::workbench::group().px_3()
                } else {
                    div().px_1().border_b_1().border_color(border)
                };
                let rows = card
                    .id(entry.notice.id.clone())
                    .debug_selector(|| "notification-center-card".into())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py_2()
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(gpui_kit::text!(copy.title.clone())),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .when(entry.notice.level == Level::Important, |row| {
                                row.child(t!("announcements.important"))
                            })
                            .when(entry.notice.expires <= at, |row| {
                                row.when(entry.notice.level == Level::Important, |row| {
                                    row.child(" · ")
                                })
                                .child(t!("announcements.archived"))
                            }),
                    )
                    .child(div().min_w_0().child(gpui_kit::text!(copy.body.clone())));
                let link = entry
                    .notice
                    .action
                    .filter(|_| entry.notice.is_active(at))
                    .map(|action| {
                        let id = entry.notice.id.clone();
                        let expires = entry.notice.expires;
                        let selector = format!("notice-link-{id}");
                        Button::new(selector.clone())
                            .debug_selector(move || selector)
                            .xsmall()
                            .label(action_label(action))
                            .on_click(move |_, _, cx| {
                                if now() < expires {
                                    metrics::record(
                                        cx,
                                        EventKind::Clicked,
                                        vec![(id.clone(), expires)],
                                    );
                                    cx.open_url(action.url());
                                }
                            })
                    });
                Some(rows.children(link.map(|link| div().flex().child(link))))
            })
            .collect::<Vec<_>>();
        let has_archive = inbox
            .entries()
            .iter()
            .any(|entry| !entry.notice.is_active(now()));
        let actions = if workbench {
            crate::workbench::group()
                .debug_selector(|| "workbench-notification-actions".into())
                .p_2()
                .flex_wrap()
        } else {
            div()
        };
        dialog
            .title(t!("announcements.title"))
            .w(width)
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
                        actions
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
                            .max_h(list_height)
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .when(workbench, |list| list.gap_2())
                            .children(rows),
                    ),
            )
            .footer(
                DialogFooter::new().child(crate::workspace::dialog_action(
                    Button::new("notification-close")
                        .debug_selector(|| "notification-close".into())
                        .primary()
                        .label(t!("common.ok")),
                )),
            )
            .on_ok(|_, _, _| true)
            .on_close(|_, window, cx| {
                if cx
                    .try_global::<Delivery>()
                    .and_then(|delivery| delivery.center)
                    == Some(window.window_handle())
                {
                    cx.global_mut::<Delivery>().center = None;
                }
            })
    });
}

#[cfg(test)]
mod tests;
