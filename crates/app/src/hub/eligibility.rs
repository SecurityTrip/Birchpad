//! The Hub offer is a local, one-time choice. A signed catalog is fetched only
//! after the user selects Setup. This module never asks a service for availability.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::Result;
use gpui_kit::App;

use crate::app_state::AppState;

pub const TRUSTED_KEYS: &str = match option_env!("BIRCH_REGISTRY_TRUSTED_KEYS") {
    Some(keys) => keys,
    None => "",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Launch,
    Setup,
    Page,
}

pub fn page(russian: bool) -> &'static str {
    if russian {
        "https://birchpad.ru/hub/"
    } else {
        "https://birchpad.ru/en/hub/"
    }
}

/// Automatic offers apply to the initial stable release only, including clean installs.
pub fn automatic_build(version: &str, channel: &str) -> bool {
    version == "1.0.0" && channel == "stable"
}

/// Explicit build-time opt-in per target. An unconfigured build cannot offer a
/// package, even if a publisher key is present for some other feature.
pub fn configured(mode: &str, os: &str, arch: &str, installed: bool, keys: &str) -> Option<Action> {
    match (mode, os, arch) {
        ("setup", "windows", "x86_64")
            if installed && birch_feed::CatalogVerifier::new(keys).is_ok() =>
        {
            Some(Action::Setup)
        }
        ("page", "macos", "x86_64" | "aarch64") | ("page", "linux", "x86_64") => Some(Action::Page),
        _ => None,
    }
}

/// The settings folder may be shared by several editor instances. Claiming a
/// separate marker avoids races between their independent state.toml writers.
fn claim_once(dir: &Path) -> bool {
    dir.is_absolute()
        && fs::create_dir_all(dir).is_ok()
        && File::create_new(dir.join("hub-offer-1.0.0.shown")).is_ok()
}

pub fn claim(cx: &App, admin_editor: bool, visible: bool) -> Option<Action> {
    if !visible || !system::stable(cx) {
        return None;
    }
    let action = available(cx, admin_editor)?;
    if action == Action::Launch {
        return None;
    }
    let dir = AppState::global(cx).paths.user_data.as_deref()?;
    claim_once(dir).then_some(action)
}

/// Help and each action re-evaluate these guards, including after a long download.
pub fn available(cx: &App, admin_editor: bool) -> Option<Action> {
    if admin_editor || system::elevated() {
        return None;
    }
    let state = AppState::global(cx);
    let action = system::action(cx)?;
    if action != Action::Launch
        && (state.paths.portable
            || !state.settings.network.online_features
            || state
                .paths
                .user_data
                .as_deref()
                .is_none_or(|dir| !dir.is_absolute()))
    {
        return None;
    }
    Some(action)
}

pub(super) fn elevated() -> bool {
    system::elevated()
}

pub fn launch(cx: &App) -> Result<()> {
    anyhow::ensure!(!system::elevated(), "elevated process");
    system::launch(cx)
}

#[cfg(not(feature = "test-support"))]
mod system {
    use super::*;
    use std::process::{Command, Stdio};

    pub(super) fn stable(_: &App) -> bool {
        automatic_build(crate::help::VERSION, crate::help::BUILD_CHANNEL)
    }

    pub(super) fn elevated() -> bool {
        #[cfg(windows)]
        {
            crate::admin_file::is_admin()
        }
        #[cfg(unix)]
        {
            let effective = rustix::process::geteuid();
            effective.is_root() || effective != rustix::process::getuid()
        }
        #[cfg(not(any(windows, unix)))]
        {
            true
        }
    }

    fn installed() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
            windows_hub(&local.join("BirchHub"))
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Applications"))
                .into_iter()
                .chain([PathBuf::from("/Applications")])
                .find_map(|dir| mac_hub(&dir))
        }
        #[cfg(target_os = "linux")]
        {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/bin/birch-hub"))
                .into_iter()
                .chain(
                    [
                        "/usr/local/bin/birch-hub",
                        "/usr/bin/birch-hub",
                        "/opt/birch-hub/birch-hub",
                    ]
                    .map(PathBuf::from),
                )
                .find(|path| executable(path))
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        None
    }

    pub(super) fn action(cx: &App) -> Option<Action> {
        if installed().is_some() {
            return Some(Action::Launch);
        }
        #[cfg(windows)]
        {
            if ["PROCESSOR_ARCHITEW6432", "PROCESSOR_ARCHITECTURE"]
                .iter()
                .any(|name| std::env::var(name).is_ok_and(|v| v.eq_ignore_ascii_case("arm64")))
            {
                return None;
            }
            // The user installation uses current/birchpad.exe. A machine-wide
            // MSI and a copied ZIP are not eligible for a per-user installer.
            let exe = std::env::current_exe().ok()?;
            let current = exe.parent()?;
            if current.file_name()? != "current"
                || current.parent()?.join(".msi-installed").try_exists().ok()?
            {
                return None;
            }
        }
        configured(
            option_env!("BIRCHPAD_HUB_OFFER").unwrap_or_default(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            crate::updates::Updates::installed(cx),
            TRUSTED_KEYS,
        )
    }

    pub(super) fn launch(cx: &App) -> Result<()> {
        let exe = installed().ok_or_else(|| anyhow::anyhow!("Hub installation unavailable"))?;
        let mut cmd = Command::new(&exe);
        cmd.arg("--show");
        if !AppState::global(cx).settings.network.online_features {
            cmd.arg("--offline");
        }
        let mut child = cmd
            .current_dir(exe.parent().expect("fixed Hub path"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

// Only inspect fixed locations. Neither an XML field nor a URL can become a command.
fn plain_file(path: &Path) -> bool {
    plain(path, false)
}

pub(super) fn plain(path: &Path, directory: bool) -> bool {
    use std::path::Component;
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return false;
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return false;
    }
    #[cfg(windows)]
    if path
        .ancestors()
        .last()
        .and_then(crate::admin_file::canonical_local)
        .is_none()
    {
        return false;
    }
    path.ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .all(|part| {
            fs::symlink_metadata(part).is_ok_and(|meta| {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return false;
                    }
                }
                if part == path && !directory {
                    meta.is_file()
                } else {
                    meta.is_dir()
                }
            })
        })
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        plain_file(path) && fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    plain_file(path)
}

fn metadata(path: &Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: u64 = 256 * 1024;
    if !plain_file(path) {
        return None;
    }
    let mut text = String::new();
    let size = File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .ok()?;
    (size as u64 <= LIMIT).then_some(text)
}

/// Recognize the Velopack installation by both its package and executable identity.
pub fn windows_hub(root: &Path) -> Option<PathBuf> {
    let current = root.join("current");
    let exe = current.join("birch-hub.exe");
    if !plain_file(&exe) || !plain_file(&root.join("Update.exe")) {
        return None;
    }
    let xml = metadata(&current.join("sq.version"))?;
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let package = doc.root_element();
    if !package.has_tag_name("package") {
        return None;
    }
    let mut items = package
        .children()
        .filter(|node| node.has_tag_name("metadata"));
    let item = items.next()?;
    if items.next().is_some() {
        return None;
    }
    let field = |key: &str| {
        let mut nodes = item.children().filter(|node| node.has_tag_name(key));
        let node = nodes.next()?;
        if nodes.next().is_some() {
            return None;
        }
        node.text().map(str::trim)
    };
    if field("id")? != "BirchHub" || field("mainExe")? != "birch-hub.exe" {
        return None;
    }
    semver::Version::parse(field("version")?).ok()?;
    Some(exe)
}

/// Recognize the bundle emitted by the Hub DMG packager.
pub fn mac_hub(applications: &Path) -> Option<PathBuf> {
    let contents = applications.join("Birch Hub.app/Contents");
    let exe = contents.join("MacOS/birch-hub");
    if !executable(&exe) {
        return None;
    }
    let xml = metadata(&contents.join("Info.plist"))?.replace(
        r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">"#,"");
    let doc = roxmltree::Document::parse(&xml).ok()?;
    let dict = doc.root_element().first_element_child()?;
    if !dict.has_tag_name("dict") {
        return None;
    }
    let field = |key: &str| {
        let mut keys = dict
            .children()
            .filter(|node| node.has_tag_name("key") && node.text() == Some(key));
        let value = keys.next()?.next_sibling_element()?;
        if keys.next().is_some() || !value.has_tag_name("string") {
            return None;
        }
        value.text()
    };
    if field("CFBundleIdentifier")? != "io.github.securitytrip.birchhub"
        || field("CFBundleExecutable")? != "birch-hub"
    {
        return None;
    }
    Some(exe)
}

#[cfg(feature = "test-support")]
pub use system::{launches, simulate};

#[cfg(feature = "test-support")]
mod system {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        action: Option<Action>,
        launches: Cell<usize>,
    }
    impl gpui_kit::Global for Fake {}

    pub fn simulate(cx: &mut App, action: Option<Action>) {
        cx.set_global(Fake {
            action,
            launches: Cell::new(0),
        });
    }

    pub fn launches(cx: &App) -> usize {
        cx.try_global::<Fake>().map_or(0, |s| s.launches.get())
    }

    pub(super) fn stable(cx: &App) -> bool {
        cx.has_global::<Fake>()
    }
    pub(super) fn elevated() -> bool {
        false
    }
    pub(super) fn action(cx: &App) -> Option<Action> {
        cx.try_global::<Fake>()?.action
    }
    pub(super) fn launch(cx: &App) -> Result<()> {
        let fake = cx.global::<Fake>();
        anyhow::ensure!(fake.action == Some(Action::Launch), "unexpected Hub launch");
        fake.launches.set(fake.launches.get() + 1);
        Ok(())
    }
}

#[cfg(feature = "test-support")]
pub fn claim_profile(dir: &Path) -> bool {
    claim_once(dir)
}
