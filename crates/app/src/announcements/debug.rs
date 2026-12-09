//! An explicitly configured local feed. Not compiled into release builds.

use std::{
    fs,
    io::Read as _,
    path::{Path, PathBuf},
};

use super::*;

pub(super) struct Local {
    path: PathBuf,
    pub(super) inbox: notices::Inbox,
}

pub(super) fn configured() -> Option<Local> {
    (BUILD_CHANNEL == "development")
        .then(|| std::env::var_os("BIRCHPAD_DEBUG_NOTIFICATIONS"))
        .flatten()
        .filter(|value| !value.is_empty())
        .map(|path| Local::new(path.into()))
}

impl Local {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            inbox: notices::Inbox::default(),
        }
    }
}

fn load(path: &Path) -> Result<Feed, String> {
    if !path.metadata().is_ok_and(|info| info.is_file()) {
        return Err("expected a local JSON file".into());
    }
    let file = fs::File::open(path).map_err(|err| err.to_string())?;
    let mut bytes = Vec::new();
    file.take(notices::MAX_FEED_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > notices::MAX_FEED_BYTES {
        return Err("notification feed too large".into());
    }
    // Windows PowerShell 5's Set-Content -Encoding UTF8 prepends a BOM.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    notices::debug_feed(bytes, now())
}

pub(super) fn check(window: &mut Window, cx: &mut App) {
    let delivery = cx.global_mut::<Delivery>();
    let Some(local) = &delivery.local else { return };
    if delivery.checking {
        return;
    }
    let path = local.path.clone();
    delivery.checking = true;
    let handle = window.window_handle();
    let fetching = cx.background_spawn(async move { load(&path) });
    cx.spawn(async move |cx| {
        let result = fetching.await;
        let _ = cx.update_window(handle, |_, window, cx| {
            let at = now();
            let delivery = cx.global_mut::<Delivery>();
            delivery.checking = false;
            delivery.failures = u32::from(result.is_err());
            let added = result
                .ok()
                .zip(delivery.local.as_mut())
                .map_or(0, |(feed, local)| {
                    local.inbox.apply(&feed, &current_client(), at)
                });
            present_new(added, window, cx);
        });
    })
    .detach();
    cx.refresh_windows();
}
