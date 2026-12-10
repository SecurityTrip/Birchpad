//! Bounded-memory, read-only UTF-8 views of an immutable, private disk snapshot.
//!
//! Mapping the user's file itself is unsound: an external process can truncate or write it
//! even after metadata checks. The snapshot is copied in chunks, not retained in RAM.

use std::{
    fs::{File, Metadata, OpenOptions},
    io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _},
    ops::Range,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use memchr::memmem::Finder;
use memmap2::{Mmap, MmapOptions};

/// Nominal bytes in a preview page, before snapping offsets to UTF-8 scalar boundaries.
pub const PAGE_BYTES: u64 = 4 * 1024;
/// Upper bound for a literal search term in bytes.
pub const MAX_QUERY_BYTES: usize = 4096;
const CHUNK: usize = 1024 * 1024;
const ZERO_PAGE: [u8; 4096] = [0; 4096];

/// A byte range and its UTF-8 display text. Invalid bytes are replaced just for display.
#[derive(Debug)]
pub struct Page {
    pub bytes: Range<u64>,
    pub text: String,
}

/// An immutable snapshot with privately created, bounded read-only mapping windows.
pub struct LargeFile {
    snapshot: File,
    len: u64,
}

impl LargeFile {
    /// Copies the original to a private temporary file and maps the copy read-only. Source
    /// size or timestamp changes observed while making the snapshot abort the copy.
    pub fn open(path: &Path, cancelled: &AtomicBool) -> io::Result<Self> {
        check_cancelled(cancelled)?;
        // Reject non-regular paths before open; the opened descriptor is checked too.
        require_regular(&std::fs::metadata(path)?)?;
        let mut options = OpenOptions::new();
        options.read(true);
        // A regular path can be replaced by a FIFO between metadata and open.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut source = options.open(path)?;
        let before = source.metadata()?;
        require_regular(&before)?;
        let mut snapshot = tempfile::tempfile()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            // tempfile's Unix fallback does not propagate an unlink failure. Do not copy
            // any user data or create an mmap if a name can still reach this inode.
            if snapshot.metadata()?.nlink() != 0 {
                return Err(io::Error::other(birchpad_i18n::t!(
                    "large-file.snapshot-private"
                )));
            }
        }
        let mut chunk = vec![0_u8; CHUNK];
        let mut copied = 0;
        while copied < before.len() {
            check_cancelled(cancelled)?;
            let wanted = (before.len() - copied).min(CHUNK as u64) as usize;
            let block = &mut chunk[..wanted];
            source.read_exact(block)?;
            if block
                .chunks(ZERO_PAGE.len())
                .all(|part| part == &ZERO_PAGE[..part.len()])
            {
                // Preserve holes (and long runs of zeroes) on sparse-capable filesystems.
                snapshot.seek(SeekFrom::Current(wanted as i64))?;
            } else {
                snapshot.write_all(block)?;
            }
            copied += wanted as u64;
        }
        check_cancelled(cancelled)?;
        snapshot.set_len(copied)?;
        // Detect common concurrent edits. This is a consistency check, NOT what makes the
        // mapping safe. Even undetectable writes only affect bytes read into the private file.
        let after = source.metadata()?;
        if after.len() != before.len() || before.modified()? != after.modified()? {
            return Err(io::Error::other(birchpad_i18n::t!(
                "large-file.source-changed"
            )));
        }
        Ok(Self {
            snapshot,
            len: copied,
        })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The page starting around `offset`. A valid UTF-8 scalar that crosses either page edge
    /// belongs entirely to one page; byte offsets still refer to the snapshot, not the text.
    pub fn page(&self, offset: u64) -> io::Result<Page> {
        let start = offset.min(self.len);
        if start == self.len {
            return Ok(Page {
                bytes: start..start,
                text: String::new(),
            });
        }
        let end = offset.saturating_add(PAGE_BYTES).min(self.len);
        let map_start = start.saturating_sub(3);
        let map_end = end.saturating_add(3).min(self.len);
        let bytes = self.map(map_start..map_end)?;
        let start = utf8_boundary(&bytes, (start - map_start) as usize);
        let end = utf8_boundary(&bytes, (end - map_start) as usize);
        Ok(Page {
            bytes: (map_start + start as u64)..(map_start + end as u64),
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
        let mut start = from.min(self.len);
        while start < self.len {
            check_cancelled(cancelled)?;
            let end = start.saturating_add(CHUNK as u64).min(self.len);
            let through = end.saturating_add(overlap).min(self.len);
            let bytes = self.map(start..through)?;
            if let Some(position) = needle.find(&bytes) {
                return Ok(Some(start + position as u64));
            }
            start = end;
        }
        Ok(None)
    }

    #[allow(
        unsafe_code,
        reason = "only maps a completed private temporary snapshot"
    )]
    fn map(&self, range: Range<u64>) -> io::Result<Mmap> {
        // SAFETY: LargeFile::open constructs the private temp file completely before
        // returning. Its length never changes and callers provide nonempty, bounded
        // windows in [0, self.len). Unix verifies an anonymous/unlinked descriptor,
        // and Windows tempfile opens with share_mode(0) and delete-on-close. The
        // handle is never cloned, inherited, leaked or returned, and the sole owner
        // never mutates it after opening. Processes able to duplicate or manipulate
        // our private handles (e.g. debugger or administrator) are outside this isolation
        // boundary. The original source path is never mapped. Windows keeps the file
        // handle alive through unmapping: maps are local to page/find and dropped first.
        let mut options = MmapOptions::new();
        // These views never become writable or executable. On Windows this requests
        // read-only protection directly instead of probing the handle for either right.
        options
            .offset(range.start)
            .len((range.end - range.start) as usize)
            .no_probe_handle();
        unsafe { options.map(&self.snapshot) }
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

fn utf8_boundary(bytes: &[u8], offset: usize) -> usize {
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
        if start + width > offset
            && bytes
                .get(start..start + width)
                .is_some_and(|chr| std::str::from_utf8(chr).is_ok())
        {
            return start;
        }
        break;
    }
    offset
}
