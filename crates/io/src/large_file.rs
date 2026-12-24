//! On-demand UTF-8 views of regular files. See ADR 0086 for the consistency boundary.

mod index;
pub use index::{LineIndex, LogWindow, LongRow};

use std::{
    fs::{Metadata, OpenOptions},
    io::{self, ErrorKind, Read as _, Seek as _, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use memchr::memmem::Finder;
use same_file::Handle;

/// Nominal bytes in a preview page, before snapping offsets to UTF-8 scalar boundaries.
pub const PAGE_BYTES: u64 = 4 * 1024;
/// Upper bound for a literal search term in bytes.
pub const MAX_QUERY_BYTES: usize = 4096;
/// Maximum bytes before snapping the edges of a scrolling viewport.
pub const VIEWPORT_BYTES: u64 = 128 * 1024;
const CHUNK: usize = 1024 * 1024;

/// A byte range and its UTF-8 display text. Invalid bytes are replaced just for display.
#[derive(Debug)]
pub struct Page {
    pub bytes: Range<u64>,
    pub text: String,
}

/// The open handle pins the identity even if the path is deleted and reused.
pub struct LargeFile {
    path: PathBuf,
    identity: Handle,
    len: u64,
    modified: SystemTime,
    content_start: u64,
}

fn open_regular(path: &Path) -> io::Result<Handle> {
    require_regular(&path.metadata()?)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    require_regular(&file.metadata()?)?;
    Handle::from_file(file)
}

impl LargeFile {
    /// Reads only the encoding prefix. No scan, mapping or temporary file.
    pub fn open(path: &Path, cancelled: &AtomicBool) -> io::Result<Self> {
        check_cancelled(cancelled)?;
        let mut identity = open_regular(path)?;
        let metadata = identity.as_file().metadata()?;
        let mut prefix = [0; 3];
        identity
            .as_file_mut()
            .read_exact(&mut prefix[..metadata.len().min(3) as usize])?;
        check_cancelled(cancelled)?;
        let content_start = match crate::sniff_bom(&prefix) {
            None => 0,
            Some(birchpad_core::Encoding::Utf8) => 3,
            Some(_) => {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    birchpad_i18n::t!("large-file.utf16"),
                ));
            }
        };
        let source = Self {
            path: path.to_owned(),
            identity,
            len: metadata.len(),
            modified: metadata.modified()?,
            content_start,
        };
        source.checked_handle()?;
        Ok(source)
    }

    fn checked_handle(&self) -> io::Result<Handle> {
        let handle = open_regular(&self.path)?;
        let metadata = handle.as_file().metadata()?;
        if handle != self.identity
            || metadata.len() != self.len
            || metadata.modified()? != self.modified
        {
            return Err(io::Error::other(birchpad_i18n::t!(
                "large-file.source-changed"
            )));
        }
        Ok(handle)
    }

    /// Recheck the path after I/O too, including a rename during a read.
    fn read_range(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        let mut handle = self.checked_handle()?;
        let file = handle.as_file_mut();
        file.seek(SeekFrom::Start(range.start))?;
        let mut bytes = vec![0; (range.end - range.start) as usize];
        file.read_exact(&mut bytes)?;
        self.checked_handle()?;
        Ok(bytes)
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Offsets are in original bytes, including any hidden UTF-8 BOM.
    pub fn page(&self, offset: u64) -> io::Result<Page> {
        self.fragment(offset, PAGE_BYTES)
    }

    /// Enough context for continuous scrolling, bounded even on an unbroken row.
    pub fn viewport(&self, offset: u64) -> io::Result<Page> {
        self.fragment(offset.max(self.content_start), VIEWPORT_BYTES)
    }

    fn fragment(&self, offset: u64, size: u64) -> io::Result<Page> {
        let start = offset.clamp(self.content_start, self.len);
        let end = offset.saturating_add(size).min(self.len);
        let base = start.saturating_sub(3).max(self.content_start);
        let bytes = self.read_range(base..end.saturating_add(3).min(self.len))?;
        let start = utf8_boundary(&bytes, (start - base) as usize);
        let mut end = utf8_boundary(&bytes, (end - base) as usize);
        // A fragment ending in a terminator would invent a blank last row.
        // Keep only complete rows unless the first row alone fills the window.
        if size == VIEWPORT_BYTES
            && base + (end as u64) < self.len
            && let Some(last) = memchr::memrchr2(b'\r', b'\n', &bytes[start..end])
        {
            end = start + last;
            if end > start && bytes.get(end - 1..=end) == Some(b"\r\n") {
                end -= 1;
            }
        }
        Ok(Page {
            bytes: (base + start as u64)..(base + end as u64),
            text: String::from_utf8_lossy(&bytes[start..end]).into_owned(),
        })
    }

    /// Finds the first exact UTF-8 byte match at or after `from`, including matches crossing
    /// search chunks. Cancellable between chunks, and does not allocate per match.
    pub fn find(&self, query: &str, from: u64, cancelled: &AtomicBool) -> io::Result<Option<u64>> {
        check_cancelled(cancelled)?;
        if query.is_empty() || query.len() > MAX_QUERY_BYTES {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                birchpad_i18n::t!("large-file.invalid-query", max = MAX_QUERY_BYTES),
            ));
        }
        let needle = Finder::new(query.as_bytes());
        let overlap = query.len() as u64 - 1;
        self.checked_handle()?;
        let mut start = from.clamp(self.content_start, self.len);
        while start < self.len {
            check_cancelled(cancelled)?;
            let end = start.saturating_add(CHUNK as u64).min(self.len);
            let through = end.saturating_add(overlap).min(self.len);
            let bytes = self.read_range(start..through)?;
            if let Some(position) = needle.find(&bytes) {
                return Ok(Some(start + position as u64));
            }
            start = end;
        }
        Ok(None)
    }
}

fn require_regular(metadata: &Metadata) -> io::Result<()> {
    if !metadata.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            birchpad_i18n::t!("large-file.regular-only"),
        ));
    }
    Ok(())
}

fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(ErrorKind::Interrupted.into());
    }
    Ok(())
}

/// Snap a byte offset to the beginning of its scalar or malformed sequence,
/// so that separately decoded fragments agree with whole-input lossy decoding.
pub fn utf8_boundary(bytes: &[u8], offset: usize) -> usize {
    let offset = offset.min(bytes.len());
    if !bytes.get(offset).is_some_and(|byte| byte & 0xC0 == 0x80) {
        return offset;
    }
    for start in (offset.saturating_sub(3)..offset).rev() {
        let width = match bytes[start] {
            0x80..=0xBF => continue,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => break,
        };
        // An incomplete but otherwise well-formed prefix also becomes one U+FFFD.
        let candidate = &bytes[start..(start + width).min(bytes.len())];
        let consumed = match std::str::from_utf8(candidate) {
            Ok(_) => width,
            Err(error) => error.error_len().unwrap_or(candidate.len()),
        };
        if start + consumed > offset {
            return start;
        }
        break;
    }
    offset
}
