//! A complete line is the unit of regex execution. Keep the unconsumed
//! suffix across reads, including a possible CR before a split CRLF.
use super::results::{PREVIEW_BUDGET, ROWS, Source};
use super::{LargeFile, LogResults, MAX_QUERY_BYTES, VIEWPORT_BYTES, check_cancelled};
use birchpad_core::search::{Direction, LineHit, LineRegex, Query, SearchMode, Searcher};
use birchpad_i18n::t;
use std::{
    io,
    ops::Range,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error(transparent)]
    Source(#[from] io::Error),
    #[error("{0}")]
    Query(String),
}

/// Whole word is inactive for regex. Validate expression syntax separately.
pub fn supports_log_options(q: &Query) -> bool {
    q.match_case
        && match q.mode {
            SearchMode::Normal => !q.whole_word,
            SearchMode::Regex => true,
            SearchMode::Extended => false,
        }
}

pub struct LogScan<'a>(Scan<'a>);
enum Scan<'a> {
    Literal(Box<LogResults<'a>>),
    Regex(Lines<'a>),
}

impl LargeFile {
    pub fn scan<'a>(&'a self, q: &'a Query, grouped: bool) -> Result<LogScan<'a>, ScanError> {
        LogScan::new(
            Source::File(self),
            self.content_start,
            self.len,
            q,
            grouped,
            65536,
        )
    }

    pub fn find_query(
        &self,
        q: &Query,
        from: u64,
        direction: Direction,
        wrap: bool,
        stop: &AtomicBool,
    ) -> Result<Option<Range<u64>>, ScanError> {
        if q.mode == SearchMode::Normal && supports_log_options(q) {
            return Ok(self.literal(&q.pattern, from, direction, wrap, stop)?);
        }
        let from = from.clamp(self.content_start, self.len);
        let range = match direction {
            Direction::Forward => from..self.len,
            Direction::Backward => self.content_start..from,
        };
        let search = |range: Range<u64>| -> Result<Option<Range<u64>>, ScanError> {
            check_cancelled(stop)?;
            let LogScan(Scan::Regex(mut lines)) = self.scan(q, false)? else {
                unreachable!()
            };
            if range.is_empty() {
                return Ok(None);
            }
            // Include the complete first line so word boundaries see the
            // character before the caret. Earlier lines are outside the search.
            if range.start > self.content_start {
                let base = range
                    .start
                    .saturating_sub(VIEWPORT_BYTES + 1)
                    .max(self.content_start);
                let prefix = self.read_range(base..range.start)?;
                lines.base =
                    base + memchr::memrchr2(b'\r', b'\n', &prefix).map_or(0, |i| i + 1) as u64;
            }
            lines.range = range;
            lines.direction = Some(direction);
            let mut last = None;
            while let Some(rows) = lines.batch(stop)? {
                if let Some(row) = rows.last() {
                    last = Some(row.target.start as u64..row.target.end as u64);
                    if direction == Direction::Forward {
                        break;
                    }
                }
            }
            self.verify_revision()?;
            Ok(last)
        };
        let result = search(range)?;
        if result.is_none() && wrap {
            search(self.content_start..self.len)
        } else {
            Ok(result)
        }
    }
}

impl<'a> LogScan<'a> {
    /// Exercise the file cursor with bounded in-memory partitions.
    pub fn from_bytes(
        bytes: &'a [u8],
        q: &'a Query,
        grouped: bool,
        block: usize,
    ) -> Result<Self, ScanError> {
        let start = if bytes.starts_with(b"\xef\xbb\xbf") {
            3
        } else {
            0
        };
        Self::new(
            Source::Bytes(bytes),
            start,
            bytes.len() as u64,
            q,
            grouped,
            block.clamp(1, 65536),
        )
    }

    fn new(
        source: Source<'a>,
        start: u64,
        size: u64,
        q: &'a Query,
        grouped: bool,
        block: usize,
    ) -> Result<Self, ScanError> {
        if q.pattern.is_empty() || q.pattern.len() > MAX_QUERY_BYTES {
            return Err(ScanError::Query(t!(
                "large-file.invalid-query",
                max = MAX_QUERY_BYTES
            )));
        }
        if !supports_log_options(q) {
            return Err(ScanError::Query(t!("large-file.unsupported")));
        }
        if q.mode == SearchMode::Normal {
            return Ok(LogScan(Scan::Literal(Box::new(match source {
                Source::File(file) => file.results(&q.pattern, grouped)?,
                Source::Bytes(bytes) => LogResults::from_bytes(bytes, &q.pattern, grouped)?,
            }))));
        }
        let searcher = Searcher::new(q).map_err(|e| ScanError::Query(e.to_string()))?;
        let regex = searcher
            .line_regex()
            .filter(|_| !q.dot_matches_newline)
            .ok_or_else(|| ScanError::Query(t!("large-file.regex-unsupported")))?;
        source.verify()?;
        Ok(LogScan(Scan::Regex(Lines {
            source,
            size,
            range: start..size,
            direction: None,
            block,
            regex,
            grouped,
            base: start,
            bytes: Vec::new(),
            at: 0,
            line: 0,
            pending: Vec::new().into_iter(),
            budget: PREVIEW_BUDGET,
        })))
    }

    pub fn next_batch(&mut self, stop: &AtomicBool) -> Result<Option<Vec<LineHit>>, ScanError> {
        match &mut self.0 {
            Scan::Literal(scan) => Ok(scan.next_batch(stop)?),
            Scan::Regex(scan) => scan.batch(stop),
        }
    }
}

struct Lines<'a> {
    source: Source<'a>,
    size: u64,
    block: usize,
    range: Range<u64>,
    direction: Option<Direction>,
    regex: LineRegex,
    grouped: bool,
    base: u64,
    bytes: Vec<u8>,
    at: usize,
    line: usize,
    pending: std::vec::IntoIter<Range<usize>>,
    budget: usize,
}

impl Lines<'_> {
    fn batch(&mut self, stop: &AtomicBool) -> Result<Option<Vec<LineHit>>, ScanError> {
        check_cancelled(stop)?;
        self.source.verify()?;
        let mut rows = Vec::new();
        while rows.len() < ROWS {
            check_cancelled(stop)?;
            if let Some(target) = self.pending.next() {
                let through = if self.grouped {
                    self.pending.as_slice().last().unwrap_or(&target).end
                } else {
                    target.end
                };
                let mut end = (target.start + 128).min(through);
                while end < through && self.bytes[end] & 0xc0 == 0x80 {
                    end -= 1;
                }
                let shown = self.budget >= end - target.start;
                let text: Arc<str> = if shown {
                    self.budget -= end - target.start;
                    std::str::from_utf8(&self.bytes[target.start..end])
                        .expect("validated line")
                        .into()
                } else {
                    "…".into()
                };
                let start = self.base as usize + target.start;
                let last = self.base as usize + target.end;
                let mut highlights = Vec::new();
                let mut clipped_end = None;
                let mut matches = 0;
                let extra = if self.grouped { self.pending.len() } else { 0 };
                for span in std::iter::once(target.clone()).chain(self.pending.by_ref().take(extra))
                {
                    matches += 1;
                    if shown && span.start < end {
                        highlights
                            .push(span.start - target.start..span.end.min(end) - target.start);
                        if span.end > end {
                            clipped_end = Some(self.base as usize + span.end);
                        }
                    }
                }
                rows.push(LineHit {
                    line: self.line - 1,
                    preview_start: start,
                    highlights,
                    text,
                    clipped_end,
                    target: start..last,
                    matches,
                });
                if self.direction == Some(Direction::Forward) {
                    break;
                }
                continue;
            }
            let offset = self.base + self.at as u64;
            if offset >= self.range.end {
                return Ok((!rows.is_empty()).then_some(rows));
            }
            let tail = &self.bytes[self.at..];
            let through = self.base + self.bytes.len() as u64;
            let n = memchr::memchr2(b'\r', b'\n', tail).unwrap_or(tail.len());
            if n > VIEWPORT_BYTES as usize {
                return Err(ScanError::Query(t!("large-file.regex-long")));
            }
            if through < self.size && (n == tail.len() || (tail[n] == b'\r' && n + 1 == tail.len()))
            {
                self.bytes.drain(..self.at);
                self.base += self.at as u64;
                self.at = 0;
                self.bytes.extend(
                    self.source
                        .read(through..(through + self.block as u64).min(self.size))?,
                );
                return Ok(Some(rows));
            }
            if tail.is_empty() {
                return Ok((!rows.is_empty()).then_some(rows));
            }
            let line = std::str::from_utf8(&tail[..n])
                .map_err(|_| ScanError::Query(t!("large-file.regex-encoding")))?;
            let mut spans = Vec::new();
            let start = self.range.start.saturating_sub(offset).min(n as u64) as usize;
            let end = (self.range.end - offset).min(n as u64) as usize;
            for found in self.regex.matches(
                line,
                line.ceil_char_boundary(start)..line.floor_char_boundary(end),
            ) {
                check_cancelled(stop)?;
                let span = found.map_err(|e| ScanError::Query(e.to_string()))?;
                if self.direction == Some(Direction::Backward) {
                    spans.clear();
                }
                spans.push(self.at + span.start..self.at + span.end);
                if self.direction == Some(Direction::Forward) {
                    break;
                }
            }
            self.pending = spans.into_iter();
            self.line += 1;
            self.at += n + if tail[n..].starts_with(b"\r\n") {
                2
            } else {
                usize::from(n < tail.len())
            };
        }
        Ok(Some(rows))
    }
}
