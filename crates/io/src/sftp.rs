//! Bounded SFTP v3 over the user's OpenSSH client. Remote paths are protocol data,
//! never shell commands. This module does not ask for passwords or trust unknown hosts.

use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const LIMIT: usize = 32 * 1024 * 1024;
const CHUNK: usize = 32 * 1024;
const MAX_PACKET: usize = 1024 * 1024;
const FILE: u32 = 0o100000;
const DIR: u32 = 0o040000;
const EOF: u32 = 1;
const RENAME: &str = "posix-rename@openssh.com";
const FSYNC: &str = "fsync@openssh.com";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Location {
    host: String,
    path: String,
}

impl Location {
    /// An existing OpenSSH host or user@host alias followed by an absolute remote path.
    pub fn parse(input: &str) -> io::Result<Self> {
        let input = input.strip_prefix("sftp://").unwrap_or(input);
        let (host, path) = input.split_once('/').ok_or_else(invalid_location)?;
        if host.is_empty()
            || host.starts_with('-')
            || host.matches('@').count() > 1
            || host
                .split('@')
                .any(|part| part.is_empty() || part.starts_with('-'))
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
            || path.len() > 16 * 1024
            || path.chars().any(char::is_control)
        {
            return Err(invalid_location());
        }
        Ok(Self {
            host: host.into(),
            path: format!("/{}", path.trim_end_matches('/')),
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn label(&self) -> String {
        format!("sftp://{}{}", self.host, self.path)
    }

    pub fn parent(&self) -> Self {
        let mut next = self.clone();
        let (parent, _) = self
            .path
            .trim_end_matches('/')
            .rsplit_once('/')
            .unwrap_or(("", ""));
        next.path = if parent.is_empty() {
            "/".into()
        } else {
            parent.into()
        };
        next
    }

    pub fn child(&self, name: &str) -> io::Result<Self> {
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains('/')
            || name.chars().any(char::is_control)
        {
            return Err(invalid_location());
        }
        Self::parse(&format!(
            "{}{}/{}",
            self.host,
            self.path.trim_end_matches('/'),
            name
        ))
    }
}

fn invalid_location() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Use sftp://[user@]host/absolute/path (configure ports or IPv6 via an OpenSSH Host alias).",
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Version {
    hash: [u8; 32],
    attrs: Attrs,
}

#[derive(Debug)]
pub struct RemoteFile {
    pub bytes: Vec<u8>,
    pub version: Version,
    pub writable: bool,
}

#[derive(Debug)]
pub enum Entry {
    File(RemoteFile),
    Directory(Vec<DirectoryEntry>),
}

#[derive(Debug)]
pub struct DirectoryEntry {
    pub name: String,
    pub directory: bool,
}

impl Location {
    pub fn open(&self) -> io::Result<Entry> {
        let (_child, mut client) = Client::connect(&self.host)?;
        client.open(self)
    }

    /// Writes a new inode beside the destination, compares the full current contents and
    /// attributes with the opened revision, then uses OpenSSH's atomic replacement extension.
    /// This is not a server-side compare-and-swap; out-of-band writers must coordinate.
    pub fn save(&self, bytes: &[u8], version: Version) -> io::Result<Version> {
        if bytes.len() > LIMIT {
            return Err(too_large());
        }
        let (_child, mut client) = Client::connect(&self.host)?;
        client.save(self, bytes, version)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Attrs {
    permissions: Option<u32>,
    owner: Option<(u32, u32)>,
    size: Option<u64>,
    modified: Option<u32>,
}

impl Attrs {
    fn kind(self) -> Option<u32> {
        self.permissions.map(|p| p & 0o170000)
    }
    fn parse(r: &mut Reader<'_>) -> io::Result<Self> {
        let f = r.u32()?;
        if f & !(0x80000000 | 15) != 0 {
            return Err(protocol());
        }
        let size = (f & 1 != 0).then(|| r.u64()).transpose()?;
        let owner = (f & 2 != 0)
            .then(|| Ok::<_, io::Error>((r.u32()?, r.u32()?)))
            .transpose()?;
        let permissions = (f & 4 != 0).then(|| r.u32()).transpose()?;
        let modified = (f & 8 != 0)
            .then(|| {
                r.u32()?;
                r.u32()
            })
            .transpose()?;
        if f & 0x80000000 != 0 {
            for _ in 0..r.u32()? {
                r.string()?;
                r.string()?;
            }
        }
        Ok(Self {
            permissions,
            owner,
            size,
            modified,
        })
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        self.0
            .split_at_checked(n)
            .map(|(a, b)| {
                self.0 = b;
                a
            })
            .ok_or_else(protocol)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(
            self.take(4)?.try_into().map_err(|_| protocol())?,
        ))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_be_bytes(
            self.take(8)?.try_into().map_err(|_| protocol())?,
        ))
    }
    fn string(&mut self) -> io::Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

fn put(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_be_bytes());
}
fn string(out: &mut Vec<u8>, value: &[u8]) {
    put(
        out,
        u32::try_from(value.len()).expect("bounded request string"),
    );
    out.extend(value);
}
fn path_args(path: &str) -> Vec<u8> {
    let mut args = Vec::new();
    string(&mut args, path.as_bytes());
    args
}
fn protocol() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid or unsupported SFTP response.",
    )
}
fn conflict() -> io::Error {
    io::Error::other(
        "The remote file changed since it was opened. Your edits are still in Birchpad; use Save As to keep a local copy, then reopen the remote file before merging changes.",
    )
}
fn too_large() -> io::Error {
    io::Error::other("Remote editing supports files up to 32 MiB.")
}

// A live transport can respond to SSH keepalives while never answering an SFTP
// request. Bound the total operation as well, including all reads and cleanup.
struct ChildGuard {
    child: Arc<Mutex<Child>>,
    finish: Option<mpsc::Sender<()>>,
    watchdog: Option<std::thread::JoinHandle<()>>,
}

impl ChildGuard {
    fn new(child: Child) -> io::Result<Self> {
        let (finish, done) = mpsc::channel();
        let mut guard = Self {
            child: Arc::new(Mutex::new(child)),
            finish: Some(finish),
            watchdog: None,
        };
        let observed = guard.child.clone();
        guard.watchdog = Some(
            std::thread::Builder::new()
                .name("sftp-timeout".into())
                .spawn(move || {
                    if matches!(
                        done.recv_timeout(Duration::from_secs(120)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) && let Ok(mut child) = observed.lock()
                    {
                        let _ = child.kill();
                    }
                })?,
        );
        Ok(guard)
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(finish) = self.finish.take() {
            let _ = finish.send(());
        }
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(watchdog) = self.watchdog.take() {
            let _ = watchdog.join();
        }
    }
}

struct Client {
    input: Box<dyn Write + Send>,
    output: Box<dyn Read + Send>,
    next_id: u32,
    atomic_rename: bool,
    fsync: bool,
}

enum Reply {
    Data(u8, Vec<u8>),
    Status(u32),
}

impl Reply {
    fn data(self, expected: u8) -> io::Result<Vec<u8>> {
        match self {
            Self::Data(kind, body) if kind == expected => Ok(body),
            Self::Status(code) => Err(status(code)),
            _ => Err(protocol()),
        }
    }
    fn ok(self) -> io::Result<()> {
        match self {
            Self::Status(0) => Ok(()),
            Self::Status(code) => Err(status(code)),
            _ => Err(protocol()),
        }
    }
}

fn status(code: u32) -> io::Error {
    let (kind, message) = match code {
        2 => (
            io::ErrorKind::NotFound,
            "Remote file or directory was not found.",
        ),
        3 => (
            io::ErrorKind::PermissionDenied,
            "The SSH account does not have permission for this operation.",
        ),
        8 => (
            io::ErrorKind::Unsupported,
            "The SFTP server does not support this operation.",
        ),
        _ => (
            io::ErrorKind::Other,
            "The SFTP server could not complete this operation.",
        ),
    };
    io::Error::new(kind, message)
}

impl Client {
    fn connect(host: &str) -> io::Result<(ChildGuard, Self)> {
        let mut ssh = Command::new("ssh");
        ssh.args([
            "-T",
            "-x",
            "-a",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oNumberOfPasswordPrompts=0",
            "-oConnectTimeout=10",
            "-oServerAliveInterval=10",
            "-oServerAliveCountMax=2",
            "-oClearAllForwardings=yes",
            "-oPermitLocalCommand=no",
            "-oControlMaster=no",
            "-oControlPath=none",
            "-s",
            "--",
        ])
        .args([host, "sftp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            ssh.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        Self::start(ssh).map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                io::Error::other("OpenSSH client (ssh) was not found on PATH.")
            } else {
                io::Error::other(format!("Cannot start SFTP: {err} Check network access, key authentication, the trusted host key in your OpenSSH known_hosts, and the server's SFTP subsystem."))
            }
        })
    }

    fn start(mut command: Command) -> io::Result<(ChildGuard, Self)> {
        let child = ChildGuard::new(command.spawn()?)?;
        let (input, output) = {
            let mut process = child.child.lock().map_err(|_| protocol())?;
            (
                process.stdin.take().ok_or_else(protocol)?,
                process.stdout.take().ok_or_else(protocol)?,
            )
        };
        let client = Self::negotiate(Box::new(input), Box::new(output))?;
        Ok((child, client))
    }

    fn negotiate(input: Box<dyn Write + Send>, output: Box<dyn Read + Send>) -> io::Result<Self> {
        let mut this = Self {
            input,
            output,
            next_id: 0,
            atomic_rename: false,
            fsync: false,
        };
        this.send(&[1, 0, 0, 0, 3])?;
        let reply = this.receive()?;
        let mut r = Reader(&reply);
        if r.u8()? != 2 || r.u32()? != 3 {
            return Err(protocol());
        }
        while !r.0.is_empty() {
            let name = r.string()?;
            let version = r.string()?;
            this.atomic_rename |= name == RENAME.as_bytes() && version == b"1";
            this.fsync |= name == FSYNC.as_bytes() && version == b"1";
        }
        Ok(this)
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.input.write_all(&(bytes.len() as u32).to_be_bytes())?;
        self.input.write_all(bytes)?;
        self.input.flush()
    }

    fn receive(&mut self) -> io::Result<Vec<u8>> {
        let mut len = [0; 4];
        self.output.read_exact(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(1..=MAX_PACKET).contains(&len) {
            return Err(protocol());
        }
        let mut bytes = vec![0; len];
        self.output.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn request(&mut self, op: u8, body: &[u8]) -> io::Result<Reply> {
        self.next_id = self.next_id.checked_add(1).ok_or_else(protocol)?;
        let mut request = vec![op];
        put(&mut request, self.next_id);
        request.extend(body);
        self.send(&request)?;
        let reply = self.receive()?;
        let mut r = Reader(&reply);
        let kind = r.u8()?;
        if r.u32()? != self.next_id {
            return Err(protocol());
        }
        if kind == 101 {
            Ok(Reply::Status(r.u32()?))
        } else {
            Ok(Reply::Data(kind, r.0.to_vec()))
        }
    }

    fn open(&mut self, location: &Location) -> io::Result<Entry> {
        let path = &location.path;
        let attrs = self.lstat(path)?;
        match attrs.kind() {
            Some(FILE) => self.file(path, attrs).map(Entry::File),
            Some(DIR) => self.directory(path).map(Entry::Directory),
            _ => Err(io::Error::other(
                "Only regular remote files and directories can be opened; symbolic links are not followed.",
            )),
        }
    }

    fn lstat(&mut self, path: &str) -> io::Result<Attrs> {
        let response = self.request(7, &path_args(path))?.data(105)?;
        Attrs::parse(&mut Reader(&response))
    }

    fn fstat(&mut self, handle: &[u8]) -> io::Result<Attrs> {
        let mut args = Vec::new();
        string(&mut args, handle);
        let response = self.request(8, &args)?.data(105)?;
        Attrs::parse(&mut Reader(&response))
    }

    fn file(&mut self, path: &str, attrs: Attrs) -> io::Result<RemoteFile> {
        if attrs.kind() != Some(FILE) {
            return Err(conflict());
        }
        if attrs.size.ok_or_else(protocol)? > LIMIT as u64 {
            return Err(too_large());
        }
        let mut args = path_args(path);
        put(&mut args, 1); // SSH_FXF_READ
        put(&mut args, 0); // No creation attributes.
        let handle = self.handle(3, &args)?;
        let result = (|| {
            if self.fstat(&handle)? != attrs {
                return Err(conflict());
            }
            let mut bytes = Vec::new();
            loop {
                let mut read = Vec::new();
                string(&mut read, &handle);
                read.extend((bytes.len() as u64).to_be_bytes());
                put(&mut read, CHUNK as u32);
                let data = match self.request(5, &read)? {
                    Reply::Status(EOF) => break,
                    reply => reply.data(103)?,
                };
                let bytes_read = Reader(&data).string()?;
                if bytes_read.is_empty() || bytes_read.len() > CHUNK {
                    return Err(protocol());
                }
                if bytes.len() + bytes_read.len() > LIMIT {
                    return Err(too_large());
                }
                bytes.extend(bytes_read);
            }
            if self.fstat(&handle)? != attrs
                || self.lstat(path)? != attrs
                || attrs.size != Some(bytes.len() as u64)
            {
                return Err(conflict());
            }
            let hash = Sha256::digest(&bytes).into();
            Ok(RemoteFile {
                bytes,
                writable: attrs.permissions.is_some_and(|mode| mode & 0o200 != 0),
                version: Version { hash, attrs },
            })
        })();
        let closed = self.close(&handle);
        result.and_then(|value| {
            closed?;
            Ok(value)
        })
    }

    fn directory(&mut self, path: &str) -> io::Result<Vec<DirectoryEntry>> {
        let handle = self.handle(11, &path_args(path))?;
        let result = (|| {
            let mut entries = Vec::new();
            let mut seen: usize = 0;
            loop {
                let mut args = Vec::new();
                string(&mut args, &handle);
                let data = match self.request(12, &args)? {
                    Reply::Status(EOF) => break,
                    reply => reply.data(104)?,
                };
                let mut r = Reader(&data);
                let count = r.u32()? as usize;
                seen = seen.saturating_add(count);
                if count == 0 || seen > 10_000 {
                    return Err(io::Error::other(
                        "Remote folder listing is empty or over 10,000 entries. Open a file or subfolder directly.",
                    ));
                }
                for _ in 0..count {
                    let name = std::str::from_utf8(r.string()?).ok();
                    r.string()?; // Do not display server-formatted LS output.
                    let attrs = Attrs::parse(&mut r)?;
                    if let Some(name) = name.filter(|name| {
                        !name.is_empty()
                            && !matches!(*name, "." | "..")
                            && !name.contains('/')
                            && !name.chars().any(char::is_control)
                    }) && let Some(kind @ (FILE | DIR)) = attrs.kind()
                    {
                        entries.push(DirectoryEntry {
                            name: name.into(),
                            directory: kind == DIR,
                        });
                    }
                }
            }
            entries.sort_by(|a, b| {
                b.directory
                    .cmp(&a.directory)
                    .then_with(|| a.name.cmp(&b.name))
            });
            Ok(entries)
        })();
        let closed = self.close(&handle);
        result.and_then(|value| {
            closed?;
            Ok(value)
        })
    }

    fn handle(&mut self, op: u8, args: &[u8]) -> io::Result<Vec<u8>> {
        let response = self.request(op, args)?.data(102)?;
        let handle = Reader(&response).string()?;
        if handle.len() > 256 {
            return Err(protocol());
        }
        Ok(handle.into())
    }

    fn close(&mut self, handle: &[u8]) -> io::Result<()> {
        let mut args = Vec::new();
        string(&mut args, handle);
        self.request(4, &args)?.ok()
    }

    fn save(&mut self, location: &Location, bytes: &[u8], version: Version) -> io::Result<Version> {
        if !self.atomic_rename {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "The server has no OpenSSH atomic rename extension. The original was not changed; use Save As for a local copy.",
            ));
        }
        let path = &location.path;
        let attrs = self.lstat(path)?;
        if attrs != version.attrs || attrs.kind() != Some(FILE) {
            return Err(conflict());
        }
        if attrs.permissions.ok_or_else(protocol)? & 0o200 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The remote file is read-only; use Save As for a local copy.",
            ));
        }
        let stage = location.parent().child(&stage_name())?;
        let mut args = path_args(&stage.path);
        put(&mut args, 2 | 8 | 32); // WRITE | CREAT | EXCL: do not touch an existing path.
        put(&mut args, 4); // ATTR_PERMISSIONS
        put(&mut args, 0o600);
        let handle = self.handle(3, &args)?;
        let result = self.replace(path, &stage.path, &handle, bytes, version);
        if result.is_err() {
            // Best effort: disconnects may leave a private staging file behind.
            let _ = self.request(13, &path_args(&stage.path));
        }
        result
    }

    fn replace(
        &mut self,
        path: &str,
        stage: &str,
        handle: &[u8],
        bytes: &[u8],
        version: Version,
    ) -> io::Result<Version> {
        let written = (|| {
            for (index, block) in bytes.chunks(CHUNK).enumerate() {
                let mut args = Vec::new();
                string(&mut args, handle);
                args.extend(((index * CHUNK) as u64).to_be_bytes());
                string(&mut args, block);
                self.request(6, &args)?.ok()?;
            }
            let stage_attrs = self.fstat(handle)?;
            if stage_attrs.owner.is_none() || stage_attrs.owner != version.attrs.owner {
                return Err(io::Error::other(
                    "Atomic replacement would change remote ownership; no save was made.",
                ));
            }
            let permissions = version.attrs.permissions.ok_or_else(protocol)? & 0o7777;
            if permissions & 0o7000 != 0 {
                return Err(io::Error::other(
                    "Atomic replacement of a file with special mode bits is not supported.",
                ));
            }
            let mut args = Vec::new();
            string(&mut args, handle);
            put(&mut args, 4);
            put(&mut args, permissions);
            self.request(10, &args)?.ok()?;
            if self.fsync {
                let mut args = path_args(FSYNC);
                string(&mut args, handle);
                self.request(200, &args)?.ok()?;
            }
            let ensured = self.fstat(handle)?;
            if ensured.size != Some(bytes.len() as u64)
                || ensured.permissions.map(|mode| mode & 0o7777) != Some(permissions)
            {
                return Err(protocol());
            }
            Ok(ensured)
        })();
        let closed = self.close(handle);
        let attrs = written?;
        closed?;
        let current = self.lstat(path)?;
        if current != version.attrs || self.file(path, current)?.version != version {
            return Err(conflict());
        }
        if self.lstat(stage)? != attrs {
            return Err(conflict());
        }
        let mut args = path_args(RENAME);
        string(&mut args, stage.as_bytes());
        string(&mut args, path.as_bytes());
        // A lost connection before acknowledgement leaves the result unknown; the caller
        // keeps the edits in that case, and the next Save compares against the opened revision.
        self.request(200, &args)?.ok()?;
        Ok(Version {
            hash: Sha256::digest(bytes).into(),
            attrs,
        })
    }
}

fn stage_name() -> String {
    format!(".birchpad-save-{}", uuid::Uuid::new_v4())
}

#[cfg(test)]
#[path = "../tests/sftp_protocol_cases/mod.rs"]
mod tests;
