//! Best-effort, per-card conversion events. No update check, install ID or persistent queue.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::{App, AppContext as _, Global};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Action, eligibility, marker};
use crate::app_state::AppState;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Source {
    Automatic,
    Help,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Event {
    Shown,
    Accepted,
    Declined,
    Dismissed,
    Cancelled,
    PageOpened,
    Downloaded,
    SetupStarted,
    Installed,
    DownloadFailed,
    SetupFailed,
}

// Turning statistics back on must never revive queued events or an in-flight offer.
struct Consent(Arc<AtomicBool>);
impl Global for Consent {}

fn enabled(cx: &App) -> bool {
    let settings = &AppState::global(cx).settings;
    settings.updates.statistics
        && settings.network.online_features
        && settings.updates.mode != birchpad_config::UpdateMode::Off
        && birchpad_update::mirror(&settings.updates).is_none()
}

fn supported() -> bool {
    cfg!(feature = "test-support")
        || (!cfg!(any(debug_assertions, test)) && crate::help::BUILD_CHANNEL == "stable")
}

fn local_data(cx: &App) -> Option<PathBuf> {
    #[cfg(feature = "test-support")]
    return cx
        .try_global::<super::backend::Calls>()
        .and_then(|_| AppState::global(cx).paths.user_data.clone());
    #[cfg(not(feature = "test-support"))]
    {
        let _ = cx;
        if !cfg!(all(windows, target_arch = "x86_64")) {
            return None;
        }
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }
}

pub(crate) fn settings_changed(cx: &mut App) {
    if !supported() {
        return;
    }
    let off = !enabled(cx);
    if off && let Some(consent) = cx.try_global::<Consent>() {
        consent.0.store(false, Ordering::Release);
    }
    if let Some(root) = local_data(cx)
        && !eligibility::elevated()
        && !AppState::global(cx).paths.portable
    {
        // Revocation above is immediate. Avoid waiting for Hub's file lock on the UI thread.
        cx.background_spawn(async move { marker::clean(&root, off, crate::updates::now()) })
            .detach();
    }
}

#[derive(Clone)]
pub(super) struct Offer {
    id: String,
    source: Source,
    platform: &'static str,
    local: Option<PathBuf>,
    allowed: Arc<AtomicBool>,
    #[cfg(feature = "test-support")]
    events: Arc<std::sync::Mutex<Vec<Value>>>,
    #[cfg(not(feature = "test-support"))]
    events: futures::channel::mpsc::UnboundedSender<Value>,
}

impl Offer {
    pub(super) fn begin(source: Source, action: Action, cx: &mut App) -> Option<Self> {
        if !supported() || !enabled(cx) || eligibility::available(cx, false) != Some(action) {
            return None;
        }
        #[cfg(feature = "test-support")]
        let platform = match action {
            Action::Setup => "windows-x64",
            Action::Page => "linux-x64",
            Action::Launch => return None,
        };
        #[cfg(not(feature = "test-support"))]
        let platform = birchpad_update::component::platform()?;
        if !matches!(
            (action, platform),
            (Action::Setup, "windows-x64")
                | (Action::Page, "linux-x64" | "macos-arm64" | "macos-x64")
        ) {
            return None;
        }
        if cx
            .try_global::<Consent>()
            .is_none_or(|c| !c.0.load(Ordering::Acquire))
        {
            cx.set_global(Consent(Arc::new(AtomicBool::new(true))));
        }
        let allowed = cx.global::<Consent>().0.clone();
        #[cfg(feature = "test-support")]
        let events = cx.try_global::<super::backend::Calls>()?.events.clone();
        #[cfg(not(feature = "test-support"))]
        let events = sender(cx, allowed.clone());

        let offer = Self {
            id: birchpad_update::hub::new_offer_id(),
            source,
            platform,
            local: local_data(cx),
            allowed,
            events,
        };
        offer.emit(Event::Shown);
        Some(offer)
    }

    pub(super) fn permitted(&self, cx: &App) -> bool {
        if !enabled(cx) {
            self.allowed.store(false, Ordering::Release);
        }
        self.allowed.load(Ordering::Acquire)
    }

    pub(super) fn record(&self, event: Event, cx: &App) {
        if self.permitted(cx) {
            self.emit(event);
        }
    }

    fn body(&self) -> Value {
        json!({
            "offerId": self.id,
            "source": self.source,
            "platform": self.platform,
            "version": crate::help::VERSION,
        })
    }

    fn emit(&self, event: Event) {
        if !self.allowed.load(Ordering::Acquire) {
            return;
        }
        let mut body = self.body();
        body["event"] = json!(event);
        #[cfg(feature = "test-support")]
        self.events.lock().unwrap().push(body);
        #[cfg(not(feature = "test-support"))]
        let _ = self.events.unbounded_send(body);
    }

    // Called on the installer thread only after the final revalidation.
    pub(super) fn before_spawn(&self) {
        if let Some(root) = &self.local
            && self.allowed.load(Ordering::Acquire)
        {
            let mut body = self.body();
            body["createdAt"] = json!(crate::updates::now());
            let _ = marker::write(root, &body);
            if !self.allowed.load(Ordering::Acquire) {
                self.clear();
            }
        }
    }

    pub(super) fn started(&self) {
        self.emit(Event::SetupStarted);
    }

    pub(super) fn clear(&self) {
        if let Some(root) = &self.local {
            marker::clear_owner(root, &self.id);
        }
    }
}

#[cfg(not(feature = "test-support"))]
fn sender(cx: &App, allowed: Arc<AtomicBool>) -> futures::channel::mpsc::UnboundedSender<Value> {
    use futures::StreamExt as _;
    use std::time::Duration;
    const ENDPOINT: &str = "https://api.birchpad.ru/v2/products/birch-hub/conversion";

    // A single background sender keeps events ordered, even on a slow connection.
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Value>();
    let proxy = AppState::global(cx).settings.updates.proxy.clone();
    cx.background_spawn(async move {
        let Ok(client) = birchpad_update::HttpTransport::with_proxy("Birchpad", &proxy) else {
            return;
        };
        let agent = client.https_agent();
        while let Some(body) = rx.next().await {
            if !allowed.load(Ordering::Acquire) {
                break;
            }
            let response = agent
                .post(ENDPOINT)
                .config()
                .https_only(true)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(8)))
                .build()
                .header("Content-Type", "application/json")
                .send(body.to_string().as_bytes());
            if !response.is_ok_and(|reply| reply.status().as_u16() == 204) {
                // Never retry, log identifiers, or affect the install outcome.
                continue;
            }
        }
    })
    .detach();
    tx
}
