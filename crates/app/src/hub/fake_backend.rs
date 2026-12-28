//! UI tests never start the network client, an installer or a separate process.
use super::*;
use gpui_kit::Task;

#[derive(Default)]
pub struct Calls {
    pub downloads: usize,
    pub installs: usize,
    pub fail_next: bool,
    pub fail_spawn: bool,
    pub fail_install: bool,
    pub undetected: bool,
    pub events: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
}

impl Global for Calls {}

pub(super) struct Prepared;
impl Prepared {
    pub(super) fn file_name(&self) -> &'static str {
        "birch-hub-0.1.0-windows-x64-setup.exe"
    }
}

pub(super) fn prepare(
    cx: &mut App,
    _: Arc<AtomicBool>,
    _: Arc<Progress>,
) -> Task<Result<Prepared, String>> {
    let calls = cx.default_global::<Calls>();
    calls.downloads += 1;
    if std::mem::take(&mut calls.fail_next) {
        Task::ready(Err("simulated failure".into()))
    } else {
        Task::ready(Ok(Prepared))
    }
}

pub(super) fn launch(
    cx: &mut App,
    _: Prepared,
    _: Arc<AtomicBool>,
    offer: Option<Offer>,
) -> Task<bool> {
    if let Some(offer) = &offer {
        offer.before_spawn();
    }
    let calls = cx.default_global::<Calls>();
    if calls.fail_spawn {
        return Task::ready(false);
    }
    calls.installs += 1;
    if let Some(offer) = &offer {
        offer.started();
    }
    if calls.fail_install {
        return Task::ready(false);
    }
    if !calls.undetected {
        eligibility::simulate(cx, Some(Action::Launch));
    }
    Task::ready(true)
}
