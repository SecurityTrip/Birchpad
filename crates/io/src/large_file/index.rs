//! Compact line breaks grouped by source byte block. A sparse block uses two
//! bytes per break, a dense one uses one bit per source byte.

use std::{io, sync::atomic::AtomicBool};

use super::{CHUNK, LargeFile, check_cancelled};

const BLOCK: usize = 1 << 16;

/// Absolute coordinates for a bounded editor fragment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogWindow {
    pub first_line: Option<u64>,
    pub available: u64,
    pub long_row: Option<LongRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LongRow {
    pub start: u64,
    pub displayed: u64,
    pub end: u64,
}

enum Breaks {
    Sparse(Box<[u16]>),
    Dense(Box<[u64]>),
}

struct Block {
    before: u64,
    breaks: Breaks,
}

impl Breaks {
    fn new(bytes: &[u8], next: Option<u8>) -> (Self, u64) {
        let mut offsets = Vec::new();
        for at in memchr::memchr2_iter(b'\r', b'\n', bytes) {
            if bytes[at] == b'\r' && bytes.get(at + 1).copied().or(next) == Some(b'\n') {
                continue;
            }
            offsets.push(at as u16);
        }
        let count = offsets.len() as u64;
        let breaks = if offsets.len() <= BLOCK / 16 {
            Self::Sparse(offsets.into_boxed_slice())
        } else {
            let mut bits = vec![0; BLOCK / 64];
            for at in offsets {
                bits[usize::from(at) / 64] |= 1 << (at % 64);
            }
            Self::Dense(bits.into_boxed_slice())
        };
        (breaks, count)
    }

    fn before(&self, byte: usize) -> u64 {
        match self {
            Self::Sparse(offsets) => offsets.partition_point(|&at| usize::from(at) < byte) as u64,
            Self::Dense(bits) => {
                let whole = bits[..byte / 64]
                    .iter()
                    .map(|word| word.count_ones())
                    .sum::<u32>();
                let mask = (1_u64 << (byte % 64)) - 1;
                u64::from(whole + (bits[byte / 64] & mask).count_ones())
            }
        }
    }

    fn position(&self, mut ordinal: usize) -> usize {
        match self {
            Self::Sparse(offsets) => usize::from(offsets[ordinal]),
            Self::Dense(bits) => {
                for (i, &word) in bits.iter().enumerate() {
                    let count = word.count_ones() as usize;
                    if ordinal < count {
                        let mut remaining = word;
                        for _ in 0..ordinal {
                            remaining &= remaining - 1;
                        }
                        return i * 64 + remaining.trailing_zeros() as usize;
                    }
                    ordinal -= count;
                }
                unreachable!("ordinal within indexed block")
            }
        }
    }
}

/// A prefix of a single log revision. Lines are numbered from one, including
/// the empty line after a final terminator, like the text editor.
#[derive(Default)]
pub struct LineIndex {
    blocks: Vec<Block>,
    scanned: u64,
    breaks: u64,
    first: u64,
}

impl LineIndex {
    pub fn scanned(&self) -> u64 {
        self.scanned
    }
    pub fn available(&self) -> u64 {
        self.breaks + 1
    }

    pub fn line_start(&self, line: u64) -> Option<u64> {
        if line == 1 {
            return Some(self.first);
        }
        if line == 0 || line > self.available() {
            return None;
        }
        let ordinal = line - 2;
        let i = self.blocks.partition_point(|block| block.before <= ordinal) - 1;
        let block = &self.blocks[i];
        let at = block.breaks.position((ordinal - block.before) as usize);
        Some(i as u64 * BLOCK as u64 + at as u64 + 1)
    }

    pub fn line_at(&self, byte: u64) -> Option<u64> {
        if byte == self.scanned {
            return Some(self.available());
        }
        if byte > self.scanned {
            return None;
        }
        let block = &self.blocks[(byte / BLOCK as u64) as usize];
        Some(block.before + block.breaks.before((byte % BLOCK as u64) as usize) + 1)
    }

    fn append(&mut self, bytes: &[u8], next: Option<u8>) {
        for (i, part) in bytes.chunks(BLOCK).enumerate() {
            let following = bytes.get((i + 1) * BLOCK).copied().or(next);
            let (breaks, count) = Breaks::new(part, following);
            self.blocks.push(Block {
                before: self.breaks,
                breaks,
            });
            self.breaks += count;
        }
        self.scanned += bytes.len() as u64;
    }

    /// Only the first row can extend past the viewport. A partially read
    /// trailing row is held back until a later viewport starts there.
    pub fn window(&self, offset: u64) -> LogWindow {
        let first_line = self.line_at(offset);
        let long_row = first_line.and_then(|line| {
            let start = self.line_start(line)?;
            let end = self.line_start(line + 1).unwrap_or(self.scanned);
            (end.saturating_sub(start) > super::VIEWPORT_BYTES).then_some(LongRow {
                start,
                displayed: offset.max(start),
                end,
            })
        });
        LogWindow {
            first_line,
            available: self.available(),
            long_row,
        }
    }

    /// First line of a bounded final screen, even if the penultimate row is huge.
    pub fn tail_start(&self, rows: usize) -> u64 {
        let mut top = self.available();
        for _ in 1..rows {
            let Some(start) = self.line_start(top - 1) else {
                break;
            };
            if self.scanned.saturating_sub(start) >= super::VIEWPORT_BYTES {
                break;
            }
            top -= 1;
        }
        top
    }

    /// Append the next contiguous delivery. No source bytes are retained.
    pub fn extend(&mut self, mut batch: IndexBatch) {
        assert_eq!(self.scanned, batch.start);
        for block in &mut batch.part.blocks {
            block.before += self.breaks;
        }
        self.blocks.append(&mut batch.part.blocks);
        self.breaks += batch.part.breaks;
        self.scanned = batch.part.scanned;
        self.first = batch.part.first;
    }

    /// Build the same block representation for an in-memory reference or small input.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut index = Self {
            first: if bytes.starts_with(b"\xef\xbb\xbf") {
                3
            } else {
                0
            },
            ..Self::default()
        };
        index.append(bytes, None);
        index
    }
}

pub struct IndexBatch {
    start: u64,
    part: LineIndex,
}

impl LargeFile {
    /// Read up to eight blocks of 1 MiB, yielding between reads for cancellation.
    /// Pass the scanned prefix length returned by the same revision's index.
    pub fn index_batch(&self, start: u64, stop: &AtomicBool) -> io::Result<IndexBatch> {
        if start > self.len || !start.is_multiple_of(BLOCK as u64) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut index = LineIndex {
            first: self.content_start,
            scanned: start,
            ..LineIndex::default()
        };
        for _ in 0..8 {
            check_cancelled(stop)?;
            let start = index.scanned;
            if start >= self.len {
                break;
            }
            let end = (start + CHUNK as u64).min(self.len);
            let bytes = self.read_range(start..(end + 1).min(self.len))?;
            let n = (end - start) as usize;
            index.append(&bytes[..n], bytes.get(n).copied());
        }
        Ok(IndexBatch { start, part: index })
    }
}
