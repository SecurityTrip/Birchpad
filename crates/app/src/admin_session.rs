//! User-approved Windows restart. A one-use loopback connection carries the text, not the
//! elevated process's command line or a file that a lower-privileged process can replace.

use std::{
    ffi::OsString,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use birchpad_config::Session;
use gpui_kit::{AppContext as _, Context, PromptLevel, Window};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    admin_file::{canonical_local, is_admin, launch_elevated},
    app_state::AppState,
    commands::{CommandRegistry, Register as _},
    workspace::{Workspace, report_error},
};

const FLAG: &str = "--birchpad-admin-session";
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(30);
const ACK: u8 = 0xa5;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[doc(hidden)]
pub struct Handoff {
    pub session: Session,
    pub texts: Vec<Option<String>>,
}

impl Handoff {
    fn validate_paths(&mut self, received: bool) -> Result<()> {
        if self.session.documents.len() != self.texts.len()
            || self.session.active_view > 1
            || self
                .session
                .views()
                .into_iter()
                .any(|view| view.tabs.iter().any(|tab| tab.document >= self.texts.len()))
        {
            bail!("invalid administrator session");
        }
        for (doc, text) in self.session.documents.iter_mut().zip(&self.texts) {
            // The receiver never reads session backup paths, including absolute paths
            // imported from other editors, and never opens anything other than regular files.
            if doc.backup.is_some() || ((doc.modified || doc.path.is_none()) && text.is_none()) {
                bail!("incomplete administrator session");
            }
            if let Some(path) = &mut doc.path {
                let local = canonical_local(path)
                    .filter(|file| file.is_file())
                    .with_context(|| format!("not a local file: {}", path.display()))?;
                if received && *path != local {
                    bail!(
                        "local file target changed during restart: {}",
                        path.display()
                    );
                }
                *path = local;
            }
        }
        Ok(())
    }
}

pub(crate) struct Received {
    pub(crate) handoff: Handoff,
    stream: TcpStream,
}

impl Received {
    pub(crate) fn acknowledge(&mut self) -> io::Result<()> {
        self.stream.write_all(&[ACK])
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").expect("writing to a string");
        out
    })
}

fn hex32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * index..2 * index + 2], 16).ok()?;
    }
    Some(bytes)
}

pub(crate) fn is_request(args: &[OsString]) -> bool {
    args.first().is_some_and(|flag| flag == FLAG)
}

pub(crate) fn receive(args: &[OsString]) -> Result<Received> {
    let [_, port, capability, digest] = args else {
        bail!("invalid administrator session request");
    };
    if !is_admin() {
        bail!("administrator session requires Windows elevation");
    }
    let port: u16 = port.to_str().context("invalid port")?.parse()?;
    let capability = capability
        .to_str()
        .and_then(hex32)
        .context("invalid capability")?;
    let digest = digest
        .to_str()
        .and_then(hex32)
        .context("invalid session digest")?;
    let mut stream =
        TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(), WAIT)?;
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    stream.write_all(&capability)?;
    let handoff = read_handoff(&mut stream, digest)?;
    Ok(Received { handoff, stream })
}

fn read_handoff(stream: impl Read, digest: [u8; 32]) -> Result<Handoff> {
    let mut bytes = Vec::new();
    stream.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES || <[u8; 32]>::from(Sha256::digest(&bytes)) != digest {
        bail!("administrator session transfer failed integrity check");
    }
    let mut handoff: Handoff = serde_json::from_slice(&bytes)?;
    handoff.validate_paths(true)?;
    Ok(handoff)
}

fn send(mut handoff: Handoff) -> Result<bool> {
    handoff.validate_paths(false)?;
    let bytes = serde_json::to_vec(&handoff)?;
    if bytes.len() > MAX_BYTES {
        bail!("administrator session is too large to transfer");
    }
    let mut capability = [0u8; 32];
    getrandom::fill(&mut capability).map_err(|error| anyhow::anyhow!("{error}"))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let digest = hex(&Sha256::digest(&bytes));
    let parameters: Vec<u16> = format!("{FLAG} {port} {} {digest}", hex(&capability))
        .encode_utf16()
        .chain([0])
        .collect();
    if !launch_elevated(&parameters)? {
        return Ok(false);
    }
    serve(&listener, &capability, &bytes)?;
    Ok(true)
}

fn serve(listener: &TcpListener, capability: &[u8; 32], bytes: &[u8]) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    loop {
        if Instant::now() >= deadline {
            bail!("administrator window did not acknowledge the session");
        }
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        let mut presented = [0; 32];
        if stream.read_exact(&mut presented).is_err() || &presented != capability {
            continue;
        }
        stream.set_read_timeout(Some(WAIT))?;
        stream.set_write_timeout(Some(WAIT))?;
        stream.write_all(bytes)?;
        stream.shutdown(Shutdown::Write)?;
        let mut answer = [0];
        stream
            .read_exact(&mut answer)
            .context("administrator window did not restore the session")?;
        if answer != [ACK] {
            bail!("invalid administrator session acknowledgement");
        }
        return Ok(());
    }
}

pub(crate) fn register(registry: &mut CommandRegistry) {
    const ID: &str = "file.restart-as-administrator";
    registry.workspace(ID, |this, (), window, cx| {
        this.restart_as_administrator(window, cx);
        Ok(())
    });
    registry.enabled_when(ID, |cx| {
        let app = AppState::global(cx);
        !app.saving_forbidden && !app.full_read_only && !is_admin()
    });
}

impl Workspace {
    fn restart_as_administrator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.admin_editor
            || is_admin()
            || self.admin_restart_pending
            || AppState::global(cx).full_read_only
            || AppState::global(cx).saving_forbidden
        {
            return;
        }
        let keep = t!("common.cancel");
        let restart = t!("file-ops.restart-as-administrator");
        let answer = window.prompt(
            PromptLevel::Warning,
            &restart,
            Some(&t!("file-ops.administrator-restart-detail")),
            &[keep.as_str(), restart.as_str()],
            cx,
        );
        self.admin_restart_pending = true;
        cx.spawn_in(window, async move |this, cx| {
            let result = async {
                if answer.await.ok() != Some(1) {
                    return Ok(false);
                }
                let handoff = this.update(cx, |this, cx| this.admin_handoff(cx))??;
                let original = handoff.clone();
                let completed = cx.background_spawn(async move { send(handoff) }).await?;
                if !completed {
                    return Ok(false);
                }
                this.update(cx, |this, cx| {
                    // UAC and startup are asynchronous. If anything changed, do not discard it.
                    if this
                        .admin_handoff(cx)
                        .as_ref()
                        .is_ok_and(|now| *now == original)
                    {
                        this.save_session_for_quit(cx)?;
                        Ok(true)
                    } else {
                        bail!("{}", t!("file-ops.administrator-session-changed"))
                    }
                })?
            }
            .await;
            this.update(cx, |this, _| this.admin_restart_pending = false)
                .ok();
            match result {
                Ok(true) => {
                    cx.update(|_, cx| cx.quit()).ok();
                }
                Ok(false) => {}
                Err(error) => {
                    let report = anyhow::anyhow!(
                        "{}",
                        t!("file-ops.administrator-restart-failed", error = error)
                    );
                    cx.update(|window, cx| report_error(&report, window, cx))
                        .ok();
                }
            }
        })
        .detach();
    }
}

#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support {
    use super::*;

    /// Exercises the same authenticated channel and acknowledgement without showing UAC.
    pub fn transfer(handoff: Handoff, tamper: bool, acknowledge: bool) -> Result<Handoff> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let capability = [91; 32];
        let mut bytes = serde_json::to_vec(&handoff)?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if tamper {
            bytes.push(0);
        }
        let worker = thread::spawn(move || serve(&listener, &capability, &bytes));
        let received: Result<Handoff> = (|| {
            let mut stream = TcpStream::connect(address)?;
            stream.write_all(&capability)?;
            let handoff = read_handoff(&mut stream, digest)?;
            if acknowledge {
                stream.write_all(&[ACK])?;
            }
            Ok(handoff)
        })();
        let sent = worker.join().expect("handoff worker panicked");
        let received = received?;
        sent?;
        Ok(received)
    }
}
