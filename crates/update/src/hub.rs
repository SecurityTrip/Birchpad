//! Optional, user-initiated Birch Hub Setup. The editor's v1 manifest, install ID and
//! updater are never used for this transfer. Dropping a prepared Setup cancels it.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(all(windows, target_arch = "x86_64"))]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use birch_feed::{
    Catalog, CatalogVerifier, Channel, Checkpoint, Download, MAX_ENVELOPE_BYTES, Platform,
};
use semver::Version;
use tempfile::{NamedTempFile, TempDir};
use url::Url;

pub const CATALOG_URL: &str = "https://api.birchpad.ru/v2/catalog";
pub const MAX_SETUP_BYTES: u64 = 256 * 1024 * 1024;
const HUB_RELEASES: &str = "https://github.com/SecurityTrip/birch-hub/releases";
const REGISTRY: &str = "https://github.com/SecurityTrip/birch-registry/releases/download/";
const HOSTS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

/// This ephemeral ID belongs to one offer, irrespective of the editor's install ID.
pub fn new_offer_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    Ok(())
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// One HTTP response. Redirects are followed here, never automatically by the transport.
pub enum Response {
    Body(Box<dyn Read>),
    Redirect(String),
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn request(client: &ureq::Agent, url: &str) -> Result<Response, String> {
    let response = client
        .get(url)
        .config()
        .https_only(true)
        .max_redirects(0)
        .timeout_per_read(Some(Duration::from_secs(15)))
        .build()
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|_| "Hub request failed")?;
    match response.status().as_u16() {
        200 => Ok(Response::Body(Box::new(response.into_body().into_reader()))),
        301 | 302 | 303 | 307 | 308 => {
            let location = response
                .headers()
                .get("Location")
                .and_then(|value| value.to_str().ok())
                .ok_or("missing redirect")?;
            Ok(Response::Redirect(location.to_owned()))
        }
        _ => Err("unexpected Hub response".into()),
    }
}

fn open(
    initial: &str,
    cancelled: &AtomicBool,
    get: &impl Fn(&str) -> Result<Response, String>,
) -> Result<Box<dyn Read>, String> {
    let mut url = Url::parse(initial).map_err(message)?;
    for hop in 0..=5 {
        check(cancelled)?;
        let mirror = hop == 0 && initial == CATALOG_URL;
        let github = url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.port().is_none()
            && url.host_str().is_some_and(|host| HOSTS.contains(&host));
        if !mirror && !github {
            return Err("untrusted Hub source".into());
        }
        match get(url.as_str())? {
            Response::Body(body) => return Ok(body),
            Response::Redirect(next) if !mirror => url = url.join(&next).map_err(message)?,
            Response::Redirect(_) => return Err("unexpected mirror redirect".into()),
        }
    }
    Err("too many Hub redirects".into())
}

/// Transfer up to the declared size, probing just one byte past the limit.
fn receive(
    input: impl Read,
    mut output: impl Write,
    limit: u64,
    cancelled: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<u64, String> {
    let mut input = input.take(limit + 1);
    let mut total = 0;
    let mut buffer = [0; 32 * 1024];
    loop {
        check(cancelled)?;
        let n = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(message(e)),
        };
        total += n as u64;
        if total > limit {
            return Err("Hub response exceeds size limit".into());
        }
        output.write_all(&buffer[..n]).map_err(message)?;
        progress(total);
    }
    Ok(total)
}

/// Never silently fall back to an older release if the latest stable release has no setup.
fn select(catalog: &Catalog) -> Result<Download, String> {
    let hub = catalog.product("birch-hub").ok_or("Hub is unavailable")?;
    let release = hub
        .releases
        .iter()
        .filter(|r| r.channel == Channel::Stable && r.version >= Version::new(0, 1, 0))
        .max_by(|a, b| a.version.cmp_precedence(&b.version))
        .ok_or("no stable Hub release")?;
    let version = &release.version;
    let file = format!("birch-hub-{version}-windows-x64-setup.exe");
    let matching_versions = hub
        .releases
        .iter()
        .filter(|r| r.version.cmp_precedence(version).is_eq())
        .count();
    if matching_versions != 1 {
        return Err("ambiguous Hub version".into());
    }
    let asset = &release
        .installers
        .iter()
        .find(|i| i.supports_setup(Platform::WindowsX64))
        .ok_or("no Windows x64 Hub Setup")?
        .download;
    if release.page != format!("{HUB_RELEASES}/tag/v{version}")
        || asset.file != file
        || asset.url != format!("{HUB_RELEASES}/download/v{version}/{file}")
        || asset.size > MAX_SETUP_BYTES
    {
        return Err("unexpected Hub Setup".into());
    }
    Ok(asset.clone())
}

/// The lock spans a short checkpoint transaction or the handoff to Setup. It is
/// never held during HTTP requests or while waiting for a user's decision.
fn checkpoint(dir: &Path) -> Result<(File, Option<Checkpoint>), String> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("install.lock"))
        .map_err(message)?;
    lock.try_lock().map_err(message)?;
    let path = dir.join("catalog.checkpoint");
    let previous = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 4096 => {
            let bytes = fs::read(path).map_err(message)?;
            Some(serde_json::from_slice(&bytes).map_err(message)?)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(message(e)),
        _ => return Err("invalid Hub checkpoint".into()),
    };
    Ok((lock, previous))
}

fn registry_asset(url: &str) -> bool {
    let Some((tag, file)) = url
        .strip_prefix(REGISTRY)
        .and_then(|path| path.split_once('/'))
    else {
        return false;
    };
    [tag, file].iter().all(|part| {
        !matches!(*part, "" | "." | "..")
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
    })
}

/// Blocking operation for the download worker. The caller checks edition, network
/// policy, installation state and explicit consent before entering this function.
pub fn prepare(
    dir: &Path,
    keys: &str,
    proxy: &str,
    cancelled: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<Prepared, String> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        let client =
            crate::HttpTransport::with_proxy("Birchpad-Hub-Installer", proxy)?.https_agent();
        prepare_with(
            dir,
            keys,
            cancelled,
            progress,
            |url| request(&client, url),
            now,
            option_env!("BIRCH_REGISTRY_FALLBACK"),
        )
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = (dir, keys, proxy, cancelled, progress);
        Err("unsupported Hub installer platform".into())
    }
}

/// Same checks with injectable one-hop transport and UTC clock for offline verification.
pub fn prepare_with(
    dir: &Path,
    keys: &str,
    cancelled: &AtomicBool,
    progress: impl Fn(u64, u64),
    get: impl Fn(&str) -> Result<Response, String>,
    clock: impl Fn() -> u64,
    fallback: Option<&str>,
) -> Result<Prepared, String> {
    check(cancelled)?;
    let verifier = CatalogVerifier::new(keys).map_err(message)?;
    let dir = dir.join("hub-install");
    fs::create_dir_all(&dir).map_err(message)?;
    if !fs::symlink_metadata(&dir).map_err(message)?.is_dir() {
        return Err("invalid Hub profile".into());
    }
    let load = |url: &str| {
        let mut bytes = Vec::new();
        receive(
            open(url, cancelled, &get)?,
            &mut bytes,
            MAX_ENVELOPE_BYTES as u64,
            cancelled,
            |_| {},
        )?;
        let (_lock, previous) = checkpoint(&dir)?;
        let verified = verifier
            .verify(&bytes, clock(), previous.as_ref())
            .map_err(message)?;
        // Persist even a withdrawal (no Hub release) before attempting any download.
        if previous.as_ref() != Some(&verified.checkpoint) {
            let mut tmp = NamedTempFile::new_in(&dir).map_err(message)?;
            serde_json::to_writer(&mut tmp, &verified.checkpoint).map_err(message)?;
            tmp.as_file().sync_all().map_err(message)?;
            tmp.persist(dir.join("catalog.checkpoint"))
                .map_err(message)?;
        }
        Ok::<_, String>((bytes, verified.document))
    };
    let (bytes, catalog) = load(CATALOG_URL).or_else(|error| match fallback {
        Some(url) if registry_asset(url) && !cancelled.load(Ordering::Relaxed) => load(url),
        _ => Err(error),
    })?;
    let download = select(&catalog)?;
    progress(0, download.size);
    let input = open(&download.url, cancelled, &get)?;
    let mut staging = tempfile::Builder::new();
    staging.prefix("birchpad-hub-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staging.permissions(fs::Permissions::from_mode(0o700));
    }
    let folder = staging.tempdir().map_err(message)?;
    let path = folder.path().join(&download.file);
    let file = File::create_new(&path).map_err(message)?;
    let received = receive(input, &file, download.size, cancelled, |n| {
        progress(n, download.size)
    })?;
    if received != download.size {
        return Err("truncated Hub installer".into());
    }
    file.sync_all().map_err(message)?;
    drop(file);
    let prepared = Prepared {
        folder,
        dir,
        download,
        bytes,
        verifier,
    };
    prepared.validate(cancelled, clock)?;
    Ok(prepared)
}

/// Owns both the staged file and its private directory until Setup exits or this value is dropped.
pub struct Prepared {
    folder: TempDir,
    dir: PathBuf,
    download: Download,
    bytes: Vec<u8>,
    verifier: CatalogVerifier,
}

impl Prepared {
    pub fn file_name(&self) -> &str {
        &self.download.file
    }

    pub fn path(&self) -> PathBuf {
        self.folder.path().join(self.file_name())
    }

    fn validate(
        &self,
        cancelled: &AtomicBool,
        clock: impl Fn() -> u64,
    ) -> Result<(File, File), String> {
        check(cancelled)?;
        let path = self.path();
        if !fs::symlink_metadata(self.folder.path())
            .map_err(message)?
            .is_dir()
            || !fs::symlink_metadata(&path).map_err(message)?.is_file()
        {
            return Err("invalid Hub installer file".into());
        }
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(1); // FILE_SHARE_READ until Setup exits.
        }
        let file = options.open(path).map_err(message)?;
        self.download
            .verify(&file, MAX_SETUP_BYTES)
            .map_err(message)?;
        check(cancelled)?;
        let (guard, previous) = checkpoint(&self.dir)?;
        let previous = previous.ok_or("missing Hub checkpoint")?;
        let current = self
            .verifier
            .verify(&self.bytes, clock(), Some(&previous))
            .map_err(message)?;
        if current.checkpoint != previous {
            return Err("Hub catalog changed".into());
        }
        Ok((guard, file))
    }

    /// Runs only after a separate confirmation in the editor.
    pub fn launch(self, cancelled: &AtomicBool) -> Result<(), String> {
        self.launch_observed(cancelled, || {}, || {})
    }

    /// Hooks run on the launching thread, after final verification and after successful spawn.
    pub fn launch_observed(
        self,
        cancelled: &AtomicBool,
        before_spawn: impl FnOnce(),
        started: impl FnOnce(),
    ) -> Result<(), String> {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            self.launch_with(cancelled, now, |path| {
                let mut command = std::process::Command::new(path);
                command.current_dir(path.parent().ok_or("missing temporary directory")?);
                before_spawn();
                let mut process = command.spawn().map_err(message)?;
                started();
                let status = process.wait().map_err(message)?;
                if !status.success() {
                    return Err("Hub Setup did not finish".into());
                }
                Ok(())
            })
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            let _ = (cancelled, before_spawn, started);
            Err("unsupported Hub installer platform".into())
        }
    }

    /// Test and embedder hook. The same checks hold both locks through the callback.
    pub fn launch_with(
        self,
        cancelled: &AtomicBool,
        clock: impl Fn() -> u64,
        start: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let (_guard, _file) = self.validate(cancelled, clock)?;
        check(cancelled)?;
        start(&self.path())
    }
}
