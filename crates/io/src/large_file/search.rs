//! Literal navigation uses original bytes, including when the display is lossy.

use super::{CHUNK, LargeFile, MAX_QUERY_BYTES, Page, check_cancelled};
use birchpad_core::search::Direction;
use memchr::memmem::{Finder, FinderRev};
use std::{io, ops::Range, sync::atomic::AtomicBool};

impl Page {
    /// Map a display byte boundary to the corresponding source position.
    pub fn source_offset(&self, display: usize) -> u64 {
        let mut remaining = display.min(self.text.len());
        let mut source = self.bytes.start;
        if let Some(raw) = &self.malformed {
            for chunk in raw.utf8_chunks() {
                if remaining <= chunk.valid().len() {
                    break;
                }
                remaining -= chunk.valid().len();
                source += chunk.valid().len() as u64;
                if remaining < '�'.len_utf8() {
                    return source;
                }
                remaining -= '�'.len_utf8();
                source += chunk.invalid().len() as u64;
            }
        }
        source + remaining as u64
    }
}

impl LargeFile {
    pub fn verify_revision(&self) -> io::Result<()> {
        self.checked_handle().map(drop)
    }

    /// Finds the first exact UTF-8 byte match at or after `from`.
    pub fn find(&self, query: &str, from: u64, cancelled: &AtomicBool) -> io::Result<Option<u64>> {
        self.literal(query, from, Direction::Forward, false, cancelled)
            .map(|hit| hit.map(|span| span.start))
    }

    pub fn literal(
        &self,
        query: &str,
        from: u64,
        direction: Direction,
        wrap: bool,
        stop: &AtomicBool,
    ) -> io::Result<Option<Range<u64>>> {
        check_cancelled(stop)?;
        self.verify_revision()?;
        scan_literal::<CHUNK>(
            self.content_start..self.len,
            query,
            from,
            direction,
            wrap,
            stop,
            |range| self.read_range(range),
        )
    }
}

/// Partition candidate starts, reading at most one needle of extra context.
/// A backward match must end at or before the selection. Wrap examines
/// only remaining starts, including matches straddling the caret.
pub fn scan_literal<const WINDOW: usize>(
    content: Range<u64>,
    query: &str,
    from: u64,
    direction: Direction,
    wrap: bool,
    stop: &AtomicBool,
    mut read: impl FnMut(Range<u64>) -> io::Result<Vec<u8>>,
) -> io::Result<Option<Range<u64>>> {
    check_cancelled(stop)?;
    if query.is_empty() || query.len() > MAX_QUERY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            birchpad_i18n::t!("large-file.invalid-query", max = MAX_QUERY_BYTES),
        ));
    }
    let len = query.len() as u64;
    let step = WINDOW.clamp(1, CHUNK) as u64;
    let end = content.end.saturating_sub(len - 1).max(content.start);
    let forward = Finder::new(query);
    let backward = FinderRev::new(query);
    let from = from.min(content.end);
    let split = match direction {
        Direction::Forward => from,
        Direction::Backward => from.saturating_sub(len - 1),
    }
    .clamp(content.start, end);
    let before = content.start..split;
    let after = split..end;
    let parts = match direction {
        Direction::Forward => [after, before],
        Direction::Backward => [before, after],
    };
    for mut part in parts.into_iter().take(if wrap { 2 } else { 1 }) {
        while !part.is_empty() {
            check_cancelled(stop)?;
            let window = match direction {
                Direction::Forward => {
                    let start = part.start;
                    part.start = start.saturating_add(step).min(part.end);
                    start..part.start
                }
                Direction::Backward => {
                    let end = part.end;
                    part.end = end.saturating_sub(step).max(part.start);
                    part.end..end
                }
            };
            let bytes = read(window.start..window.end + (len - 1))?;
            let found = match direction {
                Direction::Forward => forward.find(&bytes),
                Direction::Backward => backward.rfind(&bytes),
            };
            if let Some(at) = found {
                let start = window.start + at as u64;
                return Ok(Some(start..start + len));
            }
        }
    }
    Ok(None)
}
