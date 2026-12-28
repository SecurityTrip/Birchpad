//! Optional, local Hub offer. The editor's update and announcement channels are independent.
mod conversion;
pub mod eligibility;
mod marker;

pub(crate) use conversion::settings_changed;
use conversion::{Event, Offer, Source};

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationDelivery};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::{
    Anchor, App, AppContext as _, Context, Global, IntoElement, Render, WeakEntity, Window, div,
    prelude::*,
};

use crate::app_state::AppState;
use crate::commands::{CommandRegistry, Register as _};
use crate::workspace::Workspace;
use eligibility::Action;

pub(crate) fn register_commands(registry: &mut CommandRegistry) {
    registry.workspace("help.birch-hub", |workspace, (), window, cx| {
        match eligibility::available(cx, workspace.admin_editor) {
            Some(Action::Launch) => eligibility::launch(cx)
                .map_err(|_| anyhow::anyhow!("{}", t!("hub.launch-failed")))?,
            Some(action) => {
                // Manual access is always possible after a decline. If Help wins the
                // race with startup, the same visible offer also consumes the first show.
                if !showing(cx) {
                    let _ = eligibility::claim(
                        cx,
                        workspace.admin_editor,
                        window.is_visible() && window.is_window_active(),
                    );
                    present(action, Source::Help, window, cx);
                }
            }
            None => anyhow::bail!("{}", t!("hub.unavailable")),
        }
        Ok(())
    });
    registry.enabled_when("help.birch-hub", |cx| {
        eligibility::available(cx, false).is_some()
    });
}

/// Called after session restore and tray setup. No prompt or marker for a hidden window.
pub fn startup(workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    crate::default_app::offer_then(window, cx, move |window, cx| {
        workspace
            .update(cx, |workspace, cx| {
                if !matches!(
                    eligibility::available(cx, workspace.admin_editor),
                    Some(Action::Setup | Action::Page)
                ) {
                    return;
                }
                // Activation and visibility can arrive in either order when restoring from the tray.
                let pending = Rc::new(Cell::new(true));
                let schedule = move |window: &mut Window| {
                    if !pending.get() {
                        return;
                    }
                    let pending = pending.clone();
                    window.on_next_frame(move |window, cx| {
                        if window.is_visible()
                            && window.is_window_active()
                            && pending.replace(false)
                            && !showing(cx)
                            && let Some(action) = eligibility::claim(cx, false, true)
                        {
                            present(action, Source::Automatic, window, cx);
                        }
                    });
                };
                schedule(window);
                let visible = schedule.clone();
                cx.observe_window_activation(window, move |_, window, _| schedule(window))
                    .detach();
                cx.observe_window_visibility(window, move |_, _, window, _| visible(window))
                    .detach();
            })
            .ok();
    });
}

struct Active(WeakEntity<Card>);
impl Global for Active {}

fn showing(cx: &App) -> bool {
    cx.try_global::<Active>()
        .and_then(|a| a.0.upgrade())
        .is_some_and(|card| !matches!(card.read(cx).stage, Stage::Closed))
}

fn present(action: Action, source: Source, window: &mut Window, cx: &mut App) {
    if showing(cx) {
        return;
    }
    let card = cx.new(|_| Card {
        stage: Stage::Offer(action),
        source: Some(source),
        offer: None,
        cancelled: Arc::new(AtomicBool::new(false)),
    });
    let weak = card.downgrade();
    cx.set_global(Active(weak.clone()));
    window.push_notification(
        Notification::new()
            .id::<Card>()
            .delivery(NotificationDelivery::InApp)
            .placement(Anchor::BottomRight)
            .autohide(false)
            .title(t!("hub.title"))
            .content(move |_, _, _| card.clone().into_any_element())
            .on_close(move |_, cx| {
                weak.update(cx, |card, cx| card.close(Event::Dismissed, cx))
                    .ok();
            }),
        cx,
    );
}

struct Card {
    stage: Stage,
    source: Option<Source>,
    offer: Option<Offer>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
struct Progress {
    received: AtomicU64,
    total: AtomicU64,
}

enum Stage {
    Offer(Action),
    Download(Arc<Progress>),
    Failed,
    Ready(Box<backend::Prepared>),
    Running,
    Notice(String),
    Closed,
}

impl Drop for Card {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Card {
    fn stop(&mut self) {
        // Dismissing the notification after the second confirmation cannot stop Setup.
        if matches!(self.stage, Stage::Running) {
            return;
        }
        self.cancelled.store(true, Ordering::Relaxed);
        self.stage = Stage::Closed;
    }

    fn record(&self, event: Event, cx: &App) {
        if let Some(offer) = &self.offer {
            offer.record(event, cx);
        }
    }

    fn close(&mut self, choice: Event, cx: &App) {
        match self.stage {
            Stage::Offer(_) => self.record(choice, cx),
            Stage::Download(_) | Stage::Failed | Stage::Ready(_) => {
                self.record(Event::Cancelled, cx)
            }
            Stage::Running | Stage::Notice(_) | Stage::Closed => {}
        }
        self.stop();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(Event::Declined, cx);
        window.remove_notification::<Card>(cx);
    }

    fn notice(&mut self, text: String, cx: &mut Context<Self>) {
        self.stage = Stage::Notice(text);
        cx.notify();
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expected = match self.stage {
            Stage::Offer(action) => action,
            Stage::Failed => Action::Setup,
            _ => return,
        };
        // Settings and installed programs can change while the notification is open.
        if eligibility::available(cx, false) != Some(expected) {
            self.notice(t!("hub.unavailable"), cx);
            return;
        }
        if matches!(self.stage, Stage::Offer(_)) {
            self.record(Event::Accepted, cx);
        }
        match expected {
            Action::Page => {
                let page = eligibility::page(birchpad_i18n::language() == "ru");
                self.stop();
                window.remove_notification::<Card>(cx);
                cx.open_url(page);
                self.record(Event::PageOpened, cx);
            }
            Action::Setup => self.download(cx),
            Action::Launch => {}
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let progress = Arc::new(Progress::default());
        self.stage = Stage::Download(progress.clone());
        cx.notify();
        let job = backend::prepare(cx, self.cancelled.clone(), progress.clone());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let running = this
                    .update(cx, |card, cx| {
                        if !matches!(&card.stage, Stage::Download(p) if Arc::ptr_eq(&progress, p)) {
                            return false;
                        }
                        if !AppState::global(cx).settings.network.online_features {
                            card.cancelled.store(true, Ordering::Relaxed);
                            card.notice(t!("hub.unavailable"), cx);
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |card, cx| {
                if !matches!(card.stage, Stage::Download(_)) {
                    return;
                }
                card.stage = if eligibility::available(cx, false) != Some(Action::Setup) {
                    Stage::Notice(t!("hub.unavailable"))
                } else {
                    match result {
                        Ok(prepared) => {
                            card.record(Event::Downloaded, cx);
                            Stage::Ready(Box::new(prepared))
                        }
                        Err(_) => {
                            card.record(Event::DownloadFailed, cx);
                            Stage::Failed
                        }
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Ready(_)) {
            return;
        }
        if eligibility::available(cx, false) != Some(Action::Setup) {
            self.notice(t!("hub.unavailable"), cx);
            return;
        }
        let Stage::Ready(prepared) = std::mem::replace(&mut self.stage, Stage::Running) else {
            return;
        };
        cx.notify();
        let offer = self.offer.clone().filter(|o| o.permitted(cx));
        let job = backend::launch(cx, *prepared, self.cancelled.clone(), offer);
        // Keep the operation alive even if the user closes the notification.
        // A second Help invocation must not start another installation.
        let this = cx.entity();
        cx.spawn(async move |_, cx| {
            let ok = job.await;
            this.update(cx, |card, cx| {
                if matches!(card.stage, Stage::Running) {
                    let text = if ok && eligibility::available(cx, false) == Some(Action::Launch) {
                        card.record(Event::Installed, cx);
                        t!("hub.installed")
                    } else {
                        if let Some(offer) = card.offer.clone() {
                            cx.background_spawn(async move { offer.clear() }).detach();
                        }
                        card.record(Event::SetupFailed, cx);
                        t!("hub.install-failed")
                    };
                    card.notice(text, cx);
                }
            });
        })
        .detach();
    }
}

fn button(id: &'static str, label: String) -> Button {
    Button::new(id)
        .debug_selector(move || id.into())
        .small()
        .label(label)
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A pending notification in the tray is not an impression. Consume the
        // source once, even when statistics are disabled at the time of display.
        if let Stage::Offer(action) = self.stage
            && window.is_visible()
            && window.is_window_active()
            && let Some(source) = self.source.take()
        {
            self.offer = Offer::begin(source, action, cx);
        }
        let mut body = div().flex().flex_col().gap_2().w_full().min_w_0();
        let mut actions = div().flex().flex_wrap().gap_1().items_center();
        let mut dismiss = Some(t!("hub.cancel"));
        match &self.stage {
            Stage::Offer(action) => {
                body = body.child(t!("hub.description"));
                let text = if *action == Action::Page {
                    t!("hub.page")
                } else {
                    t!("hub.install")
                };
                actions = actions.child(
                    button("hub-accept", text)
                        .primary()
                        .on_click(cx.listener(|card, _, window, cx| card.accept(window, cx))),
                );
                dismiss = Some(t!("hub.keep"));
            }
            Stage::Download(state) => {
                let n = state.received.load(Ordering::Relaxed);
                let total = state.total.load(Ordering::Relaxed);
                let label = if total > 0 && n >= total {
                    t!("hub.verify")
                } else {
                    t!("hub.downloading")
                };
                body = body.child(label);
                if total > 0 {
                    let fraction = (n as f32 / total as f32).clamp(0., 1.);
                    body = body
                        .child(crate::updates::bar(fraction, "hub-progress"))
                        .child(format!("{:.0}%", fraction * 100.));
                }
            }
            Stage::Failed => {
                body = body.child(t!("hub.failed"));
                actions = actions.child(
                    button("hub-retry", t!("hub.retry"))
                        .primary()
                        .on_click(cx.listener(|card, _, window, cx| card.accept(window, cx))),
                );
            }
            Stage::Ready(prepared) => {
                body = body.child(t!("hub.ready", file = prepared.file_name()));
                actions = actions.child(
                    button("hub-run", t!("hub.run"))
                        .primary()
                        .on_click(cx.listener(|card, _, _, cx| card.run(cx))),
                );
            }
            Stage::Running => {
                body = body.child(t!("hub.starting"));
                dismiss = None;
            }
            Stage::Notice(text) => {
                body = body.child(text.clone());
                dismiss = Some(t!("common.ok"));
            }
            Stage::Closed => dismiss = None,
        }
        if let Some(label) = dismiss {
            actions = actions.child(
                button("hub-dismiss", label)
                    .on_click(cx.listener(|card, _, window, cx| card.dismiss(window, cx))),
            );
        }
        body.child(actions)
    }
}

#[cfg(not(feature = "test-support"))]
mod backend {
    use super::*;
    pub(super) use birchpad_update::hub::Prepared;
    use gpui_kit::Task;

    pub(super) fn prepare(
        cx: &App,
        cancelled: Arc<AtomicBool>,
        progress: Arc<Progress>,
    ) -> Task<Result<Prepared, String>> {
        let state = AppState::global(cx);
        let profile = state.paths.user_data.clone();
        let proxy = state.settings.updates.proxy.clone();
        cx.background_spawn(async move {
            let profile = profile.ok_or("missing profile")?;
            birchpad_update::hub::prepare(
                &profile,
                eligibility::TRUSTED_KEYS,
                &proxy,
                &cancelled,
                |received, total| {
                    progress.total.store(total, Ordering::Relaxed);
                    progress.received.store(received, Ordering::Relaxed);
                },
            )
        })
    }
    pub(super) fn launch(
        cx: &App,
        prepared: Prepared,
        cancelled: Arc<AtomicBool>,
        offer: Option<Offer>,
    ) -> Task<bool> {
        cx.background_spawn(async move {
            prepared
                .launch_observed(
                    &cancelled,
                    || {
                        if let Some(offer) = &offer {
                            offer.before_spawn();
                        }
                    },
                    || {
                        if let Some(offer) = &offer {
                            offer.started();
                        }
                    },
                )
                .is_ok()
        })
    }
}

#[cfg(feature = "test-support")]
#[path = "hub/fake_backend.rs"]
pub mod backend;
