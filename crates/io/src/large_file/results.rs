//! Ordered Find All. A single cursor owns each match start once and carries
//! the end of a match across reads, including for self-overlapping literals.
use std::{
    io,
    sync::{Arc, atomic::AtomicBool},
};

use birchpad_core::search::LineHit;
use memchr::memmem::Finder;

use super::{CHUNK, LargeFile, MAX_QUERY_BYTES, check_cancelled, utf8_boundary};

const CONTEXT: u64 = 512;
pub(super) const PREVIEW_BUDGET: usize = 16 << 20;
pub(super) const ROWS: usize = 512;

pub struct LogResults<'a> {
    source: Source<'a>,
    content_start: u64,
    size: u64,
    previous: Option<(usize, usize, Arc<str>)>,
    needle: Finder<'a>,
    pattern: Arc<str>,
    grouped: bool,
    at: u64,
    base: u64,
    end: u64,
    bytes: Vec<u8>,
    line: usize,
    line_start: u64,
    counted: u64,
    remaining: usize,
}

pub(super) enum Source<'a> {
    File(&'a LargeFile),
    Bytes(&'a [u8]),
}

impl Source<'_> {
    pub(super) fn read(&self, range: std::ops::Range<u64>) -> io::Result<Vec<u8>> {
        match self {
            Self::File(file) => file.read_range(range),
            Self::Bytes(bytes) => Ok(bytes[range.start as usize..range.end as usize].to_vec()),
        }
    }

    pub(super) fn verify(&self) -> io::Result<()> {
        match self {
            Self::File(file) => file.verify_revision(),
            Self::Bytes(_) => Ok(()),
        }
    }
}

impl LargeFile {
    pub fn results<'a>(&'a self, pattern: &'a str, grouped: bool) -> io::Result<LogResults<'a>> {
        LogResults::new(
            Source::File(self),
            self.content_start,
            self.len,
            pattern,
            grouped,
        )
    }
}

impl<'a> LogResults<'a> {
    /// Run the same streaming cursor over a borrowed fixture without file I/O.
    pub fn from_bytes(bytes: &'a [u8], pattern: &'a str, grouped: bool) -> io::Result<Self> {
        let start = if bytes.starts_with(b"\xef\xbb\xbf") {
            3
        } else {
            0
        };
        Self::new(
            Source::Bytes(bytes),
            start,
            bytes.len() as u64,
            pattern,
            grouped,
        )
    }

    fn new(
        source: Source<'a>,
        content_start: u64,
        size: u64,
        pattern: &'a str,
        grouped: bool,
    ) -> io::Result<Self> {
        if pattern.is_empty() || pattern.len() > MAX_QUERY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                birchpad_i18n::t!("large-file.invalid-query", max = MAX_QUERY_BYTES),
            ));
        }
        source.verify()?;
        Ok(LogResults {
            source,
            content_start,
            size,
            previous: None,
            needle: Finder::new(pattern),
            pattern: pattern.into(),
            grouped,
            at: content_start,
            base: 0,
            end: 0,
            bytes: Vec::new(),
            line: 0,
            line_start: content_start,
            counted: content_start,
            remaining: PREVIEW_BUDGET,
        })
    }
}

impl LogResults<'_> {
    fn load(&mut self) -> io::Result<()> {
        // Keep the unread overlap in the line count even when a match crosses a block.
        self.base = self.at.saturating_sub(CONTEXT).max(self.content_start);
        self.end = self.at.saturating_add(CHUNK as u64).min(self.size);
        let through = self
            .end
            .saturating_add(CONTEXT + self.pattern.len() as u64)
            .min(self.size);
        self.bytes = self.source.read(self.base..through)?;
        Ok(())
    }

    fn advance_lines(&mut self, to: u64) {
        let start = (self.counted - self.base) as usize;
        for offset in
            memchr::memchr2_iter(b'\r', b'\n', &self.bytes[start..(to - self.base) as usize])
        {
            let i = start + offset;
            if self.bytes[i] == b'\r' && self.bytes.get(i + 1) == Some(&b'\n') {
                continue;
            }
            self.line += 1;
            self.line_start = self.base + i as u64 + 1;
        }
        self.counted = to;
    }

    // After the contextual preview budget, keep a shared literal as the
    // excerpt. Navigation always uses the original absolute target.
    fn row(&mut self, hit: u64) -> LineHit {
        let pos = (hit - self.base) as usize;
        let mut begin = pos;
        let mut text = self.pattern.clone();
        let mut first = 0;
        if self.remaining >= CONTEXT as usize * 3 {
            begin = utf8_boundary(
                &self.bytes,
                ((hit.saturating_sub(128).max(self.line_start)) - self.base) as usize,
            );
            let stop = (begin + CONTEXT as usize).min(self.bytes.len());
            let slice = &self.bytes[begin..stop];
            let len = memchr::memchr2(b'\r', b'\n', slice).unwrap_or(slice.len());
            let end = utf8_boundary(&self.bytes, begin + len);
            let preview = String::from_utf8_lossy(&self.bytes[begin..end]);
            first = String::from_utf8_lossy(&self.bytes[begin..pos]).len();
            self.remaining -= preview.len();
            text = preview.as_ref().into();
        }
        first = first.min(text.len());
        let end = first + self.pattern.len();
        let target = hit as usize..hit as usize + self.pattern.len();
        let visible = first..end.min(text.len());
        LineHit {
            line: self.line,
            preview_start: (self.base + begin as u64) as usize,
            clipped_end: (end > text.len()).then_some(target.end),
            text,
            highlights: std::iter::once(visible).collect(),
            target,
            matches: 1,
        }
    }

    /// At most one block or 512 matching rows per delivery. An empty batch
    /// indicates progress, None indicates completion.
    pub fn next_batch(&mut self, stop: &AtomicBool) -> io::Result<Option<Vec<LineHit>>> {
        check_cancelled(stop)?;
        if self.at >= self.size {
            self.source.verify()?;
            return Ok(None);
        }
        if self.at >= self.end {
            self.load()?;
        } else {
            self.source.verify()?;
        }
        let mut rows: Vec<LineHit> = Vec::new();
        let len = self.pattern.len();
        let limit = ((self.end - self.base) as usize + len - 1).min(self.bytes.len());
        let mut checks = 0usize;
        while self.at < self.end && rows.len() < ROWS {
            if checks.is_multiple_of(1024) {
                check_cancelled(stop)?;
            }
            checks += 1;
            let Some(relative) = self
                .needle
                .find(&self.bytes[(self.at - self.base) as usize..limit])
            else {
                self.at = self.end;
                break;
            };
            let hit = self.at + relative as u64;
            self.advance_lines(hit);
            self.at = hit + len as u64;
            // A continuation must keep display coordinates from the original
            // excerpt. Raw deltas are wrong after a replacement character.
            if rows.is_empty()
                && self.grouped
                && let Some((line, start, text)) = self.previous.take()
                && line == self.line
            {
                rows.push(LineHit {
                    line,
                    preview_start: start,
                    text,
                    highlights: Vec::new(),
                    matches: 0,
                    target: hit as usize..hit as usize + len,
                    clipped_end: None,
                });
            }
            if self.grouped
                && let Some(row) = rows.last_mut().filter(|row| row.line == self.line)
            {
                row.matches += 1;
                let start = hit as usize - row.preview_start;
                if start < row.text.len() && row.preview_start >= self.base as usize {
                    let pos = (hit - self.base) as usize;
                    let display = String::from_utf8_lossy(
                        &self.bytes[row.preview_start - self.base as usize..pos],
                    )
                    .len();
                    if display < row.text.len() {
                        if display + len > row.text.len() {
                            row.clipped_end = Some(hit as usize + len);
                        }
                        row.highlights
                            .push(display..(display + len).min(row.text.len()));
                    }
                }
            } else {
                rows.push(self.row(hit));
            }
        }
        if self.grouped
            && let Some(last) = rows.last()
        {
            self.previous = Some((last.line, last.preview_start, last.text.clone()));
        }
        self.advance_lines(self.at);
        Ok(Some(rows))
    }
}
