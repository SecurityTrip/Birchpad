//! On-demand UTF-8 views of regular files. See ADR 0086 for the consistency boundary.

mod index;
mod regex;
pub use regex::{LogScan, ScanError, supports_log_options};
mod results;
pub use results::LogResults;
mod search;
pub use index::{LineIndex, LogWindow, LongRow};
pub use search::scan_literal;

use std::{
    fs::{Metadata, OpenOptions},
    io::{self, ErrorKind, Read as _, Seek as _, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use crate::search_files::{Skipped, is_binary};
use birchpad_core::Rope;
use same_file::Handle;

#[derive(Debug)]
pub enum FileSearchError {
    Source(io::Error),
    Skipped(Skipped),
}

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
    // Only malformed fragments need a mapping from replacement glyphs to bytes.
    malformed: Option<Vec<u8>>,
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

    /// Match the retained file even after log rotation has rebound its path.
    pub fn owns_file(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            crate::file::same_inode(self.identity.as_file().metadata(), path)
        }
        #[cfg(not(unix))]
        {
            crate::file::identity(path).is_ok_and(|handle| handle == self.identity)
        }
    }

    fn checked_handle(&self) -> io::Result<Handle> {
        let handle = open_regular(&self.path)?;
        self.check_revision(&handle)?;
        Ok(handle)
    }

    fn check_revision(&self, handle: &Handle) -> io::Result<()> {
        let metadata = handle.as_file().metadata()?;
        if handle != &self.identity
            || metadata.len() != self.len
            || metadata.modified()? != self.modified
        {
            return Err(io::Error::other(birchpad_i18n::t!("io.log-source-changed")));
        }
        Ok(())
    }

    /// Find in Files needs the whole text for its normal search options.
    /// Keep its file size limit and binary filter, but only use exact UTF-8
    /// from the log revision that will receive the result.
    pub fn read_for_search(&self) -> Result<Rope, FileSearchError> {
        if self.len > crate::MAX_FILE_SIZE {
            self.verify_revision().map_err(FileSearchError::Source)?;
            return Err(FileSearchError::Skipped(Skipped::Failed));
        }
        let bytes = self
            .read_range(self.content_start..self.len)
            .map_err(FileSearchError::Source)?;
        let text =
            std::str::from_utf8(&bytes).map_err(|_| FileSearchError::Skipped(Skipped::NotExact))?;
        let text = Rope::from_str(text);
        if is_binary(&text) {
            return Err(FileSearchError::Skipped(Skipped::Binary));
        }
        Ok(text)
    }

    /// Recheck the path after I/O too, including a rename during a read.
    fn read_range(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        let mut handle = self.checked_handle()?;
        let file = handle.as_file_mut();
        file.seek(SeekFrom::Start(range.start))?;
        let mut bytes = vec![0; (range.end - range.start) as usize];
        for block in bytes.chunks_mut(CHUNK) {
            file.read_exact(block)?;
        }
        self.check_revision(&handle)?;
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
        self.fragment(offset, PAGE_BYTES, 0)
    }

    /// Enough context for continuous scrolling, bounded even on an unbroken row.
    pub fn viewport(&self, offset: u64) -> io::Result<Page> {
        self.fragment(offset.max(self.content_start), VIEWPORT_BYTES, 0)
    }

    /// Keep the entire hit when trimming a trailing incomplete line would split it.
    pub fn match_viewport(&self, span: Range<u64>) -> io::Result<Page> {
        self.fragment(span.start, VIEWPORT_BYTES, span.end)
    }

    /// Find in Files supplies UTF-8 byte columns relative to the indexed line.
    /// Reject a stale or overlong range without invalidating a readable log.
    pub fn file_match(&self, line_start: u64, target: Range<usize>) -> Result<Page, ScanError> {
        let stale = || ScanError::Query(birchpad_i18n::t!("io.log-source-changed"));
        // Before the first index batch, the first line still has offset
        // zero. Search columns never include the hidden UTF-8 BOM.
        let line_start = line_start.max(self.content_start);
        let from = line_start
            .checked_add(target.start as u64)
            .ok_or_else(stale)?;
        let to = line_start
            .checked_add(target.end as u64)
            .ok_or_else(stale)?;
        if from > to || to > self.len {
            return Err(stale());
        }
        if to - from > VIEWPORT_BYTES {
            return Err(ScanError::Query(birchpad_i18n::t!("io.log-match-too-long")));
        }
        let page = self.match_viewport(from..to)?;
        if page.bytes.start != from
            || !page.text.is_char_boundary(target.len())
            || page.source_offset(target.len()) != to
        {
            return Err(stale());
        }
        Ok(page)
    }

    fn fragment(&self, offset: u64, size: u64, keep_through: u64) -> io::Result<Page> {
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
            let mut trimmed = start + last;
            if trimmed > start && bytes.get(trimmed - 1..=trimmed) == Some(b"\r\n") {
                trimmed -= 1;
            }
            // If trimming would split a multiline match, end at that match
            // instead. Never extend the read past the viewport.
            let required = keep_through.saturating_sub(base).min(end as u64) as usize;
            end = trimmed.max(utf8_boundary(&bytes, required));
        }
        Ok(Page::decode(base + start as u64, &bytes[start..end]))
    }
}

impl Page {
    pub fn decode(start: u64, raw: &[u8]) -> Self {
        Self {
            bytes: start..start + raw.len() as u64,
            malformed: std::str::from_utf8(raw).is_err().then(|| raw.to_vec()),
            text: String::from_utf8_lossy(raw).into_owned(),
        }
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
