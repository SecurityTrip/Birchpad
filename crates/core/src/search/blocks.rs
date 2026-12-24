//! Bounded, ordered work for Find All in one immutable document.
use super::{LineHit, LineHits, Matcher, SearchError, Searcher};
use crate::motion::{line_of, line_range_with_break};
use memchr::memmem;
use rayon::{ThreadPool, ThreadPoolBuilder};
use regex_syntax::hir::{Class, Hir, HirKind, Look};
use ropey::Rope;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};

// A line-local block produces at most one row per source line. Each of
// the (at most eight) outstanding tickets holds only one such block.
const BLOCK_LINES: usize = 512;
const BLOCK: usize = 1024 * 1024;
const MAX_IN_FLIGHT: usize = 8 * 1024 * 1024;
type Rows = Result<Vec<LineHit>, SearchError>;

fn local(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Literal(lit) => !lit.0.iter().any(|b| matches!(b, b'\r' | b'\n')),
        HirKind::Class(Class::Unicode(set)) => !set.iter().any(|r| {
            ['\r', '\n']
                .iter()
                .any(|c| (r.start()..=r.end()).contains(c))
        }),
        HirKind::Class(Class::Bytes(_)) => false,
        HirKind::Look(look) => matches!(
            look,
            Look::WordAscii | Look::WordUnicode | Look::WordAsciiNegate | Look::WordUnicodeNegate
        ),
        node => node.subs().iter().all(local),
    }
}

fn pool() -> Option<&'static ThreadPool> {
    static POOL: OnceLock<Option<ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let n = std::thread::available_parallelism().ok()?.get();
        ThreadPoolBuilder::new()
            .num_threads(n.saturating_sub(2).clamp(1, 8))
            .thread_name(|i| format!("find-all-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

struct Plan {
    text: Rope,
    searcher: Searcher,
    finder: Option<memmem::Finder<'static>>,
    cancel: Arc<AtomicBool>,
    abandoned: AtomicBool,
    #[cfg(feature = "test-support")]
    observe: Option<Arc<dyn Fn(usize, bool) + Send + Sync>>,
}

impl Searcher {
    #[cfg(feature = "test-support")]
    pub fn document_strategy(&self, text: &Rope, range: Range<usize>) -> (&'static str, usize) {
        if range != (0..text.len()) {
            return ("selection", 1);
        }
        if range.len() < BLOCK {
            return ("small", 1);
        }
        if self.whole_word {
            return ("word context", 1);
        }
        let Some(blocks) = self.document_blocks(text, range, Default::default()) else {
            return ("full context or unavailable pool", 1);
        };
        let path = match self.matcher {
            Matcher::Regex(_) => "line-local regex",
            Matcher::Exact { .. } => "memmem",
            Matcher::Folded { .. } => "ASCII with Unicode fallback",
        };
        (path, blocks.workers())
    }
    /// Return None before scheduling anything if this search needs full context.
    pub fn document_blocks(
        &self,
        text: &Rope,
        range: Range<usize>,
        cancel: Arc<AtomicBool>,
    ) -> Option<DocumentBlocks> {
        if range.len() < BLOCK || range != (0..text.len()) {
            return None;
        }
        // A giant line could otherwise monopolize a slot with millions of matches.
        // Sample the line index, without flattening or scanning the input.
        let limit = MAX_IN_FLIGHT / 2;
        for at in (limit..text.len()).step_by(limit) {
            if cancel.load(Ordering::Relaxed)
                || line_range_with_break(text, line_of(text, at)).len() > limit
            {
                return None;
            }
        }
        self.blocks(text, cancel, BLOCK, pool()?.current_num_threads())
    }

    fn blocks(
        &self,
        text: &Rope,
        cancel: Arc<AtomicBool>,
        size: usize,
        workers: usize,
    ) -> Option<DocumentBlocks> {
        if self.whole_word {
            return None;
        }
        let finder = match &self.matcher {
            Matcher::Exact { needle } => {
                if needle.iter().any(|b| matches!(b, b'\r' | b'\n')) {
                    return None;
                }
                Some(memmem::Finder::new(needle).into_owned())
            }
            Matcher::Folded { needle } => {
                if !needle.iter().all(char::is_ascii)
                    || needle.iter().any(|c| matches!(c, '\r' | '\n'))
                {
                    return None;
                }
                Some(memmem::Finder::new(needle.iter().collect::<String>().as_bytes()).into_owned())
            }
            Matcher::Regex(_) => {
                self.line_regex()?;
                None
            }
        };
        Some(DocumentBlocks {
            plan: Arc::new(Plan {
                text: text.clone(),
                searcher: self.clone(),
                finder,
                cancel,
                abandoned: AtomicBool::new(false),
                #[cfg(feature = "test-support")]
                observe: None,
            }),
            pool: pool()?,
            size: size.clamp(1, MAX_IN_FLIGHT),
            workers: workers.clamp(1, pool()?.current_num_threads()),
            pending: VecDeque::new(),
            next: 0,
            number: 0,
            bytes: 0,
            done: false,
        })
    }

    #[cfg(feature = "test-support")]
    pub fn test_blocks(
        &self,
        text: &Rope,
        cancel: Arc<AtomicBool>,
        size: usize,
        workers: usize,
        observe: Option<Arc<dyn Fn(usize, bool) + Send + Sync>>,
    ) -> Option<DocumentBlocks> {
        let mut blocks = self.blocks(text, cancel, size, workers)?;
        Arc::get_mut(&mut blocks.plan)?.observe = observe;
        Some(blocks)
    }
}

struct Ticket {
    bytes: usize,
    ready: mpsc::Receiver<Rows>,
}

/// Each numbered block owns a single reply slot, including empty blocks.
/// Later completions cannot consume the first block's capacity.
pub struct DocumentBlocks {
    plan: Arc<Plan>,
    pool: &'static ThreadPool,
    size: usize,
    workers: usize,
    pending: VecDeque<Ticket>,
    next: usize,
    number: usize,
    bytes: usize,
    done: bool,
}

impl DocumentBlocks {
    #[cfg(feature = "test-support")]
    pub fn workers(&self) -> usize {
        self.workers
    }

    fn fill(&mut self) {
        let text = &self.plan.text;
        while self.pending.len() < self.workers && self.next < text.len() {
            let size = if self.number == 0 {
                self.size.min(32 * 1024)
            } else {
                self.size
            };
            let at = (self.next + size - 1).min(text.len() - 1);
            let last = line_of(text, at).min(line_of(text, self.next) + BLOCK_LINES - 1);
            let end = line_range_with_break(text, last).end;
            let range = self.next..end;
            if !self.pending.is_empty() && self.bytes + range.len() > MAX_IN_FLIGHT {
                break;
            }
            let (send, ready) = mpsc::sync_channel(1);
            self.bytes += range.len();
            self.pending.push_back(Ticket {
                bytes: range.len(),
                ready,
            });
            self.next = end;
            let plan = self.plan.clone();
            #[cfg(feature = "test-support")]
            let number = self.number;
            self.number += 1;
            self.pool.spawn_fifo(move || {
                #[cfg(feature = "test-support")]
                if let Some(hook) = &plan.observe {
                    hook(number, false);
                }
                let rows = plan.scan(range);
                let _ = send.send(rows);
                #[cfg(feature = "test-support")]
                if let Some(hook) = &plan.observe {
                    hook(number, true);
                }
            });
        }
    }
}

impl Drop for DocumentBlocks {
    fn drop(&mut self) {
        self.plan.abandoned.store(true, Ordering::Relaxed);
        // Each reply has its own slot. Wait on the background coordinator so
        // superseded jobs cannot accumulate behind a saturated UI channel.
        for ticket in self.pending.drain(..) {
            let _ = ticket.ready.recv();
        }
    }
}

impl Iterator for DocumentBlocks {
    type Item = Rows;
    fn next(&mut self) -> Option<Rows> {
        if self.done || self.plan.cancel.load(Ordering::Relaxed) {
            return None;
        }
        self.fill();
        let ticket = self.pending.pop_front()?;
        self.bytes -= ticket.bytes;
        let rows = ticket
            .ready
            .recv()
            .expect("search worker dropped its reply");
        self.done = rows.is_err();
        (!self.plan.cancel.load(Ordering::Relaxed)).then_some(rows)
    }
}

thread_local! {
    static SCRATCH: RefCell<String> = const {RefCell::new(String::new())};
}

impl Plan {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.abandoned.load(Ordering::Relaxed)
    }

    fn scan(&self, range: Range<usize>) -> Rows {
        if self.stopped() {
            return Ok(Vec::new());
        }
        let slice = self.text.slice(range.clone());
        SCRATCH.with_borrow_mut(|scratch| {
            scratch.clear();
            let folded = matches!(self.searcher.matcher, Matcher::Folded { .. });
            let s = if let Some(s) = slice.as_str()
                && !folded
            {
                s
            } else {
                scratch.extend(slice.chunks());
                if folded && scratch.is_ascii() {
                    scratch.make_ascii_lowercase();
                }
                scratch.as_str()
            };
            let result = self.matches(s, range);
            if scratch.capacity() > MAX_IN_FLIGHT {
                *scratch = String::new();
            }
            result
        })
    }

    fn matches(&self, s: &str, range: Range<usize>) -> Rows {
        let base = range.start;
        let mut hits = LineHits::default();
        if let Some(finder) = &self.finder {
            if matches!(self.searcher.matcher, Matcher::Folded { .. }) && !s.is_ascii() {
                // Use the existing character fold on the entire block, without
                // altering offsets or switching paths after a partial delivery.
                for found in self
                    .searcher
                    .input(&self.text, range)
                    .batches(&self.cancel)
                    .flatten()
                {
                    if self.stopped() {
                        return Ok(Vec::new());
                    }
                    hits.push(&self.text, &found);
                }
            } else {
                for pos in finder.find_iter(s.as_bytes()) {
                    if self.stopped() {
                        return Ok(Vec::new());
                    }
                    hits.push(
                        &self.text,
                        &(base + pos..base + pos + finder.needle().len()),
                    );
                }
            }
        } else if let Matcher::Regex(regex) = &self.searcher.matcher {
            for found in regex.find_iter(s) {
                if self.stopped() {
                    return Ok(Vec::new());
                }
                let m = found.map_err(|e| SearchError::RegexFailed(e.to_string()))?;
                hits.push(&self.text, &(base + m.start()..base + m.end()));
            }
        }
        if self.stopped() {
            return Ok(Vec::new());
        }
        Ok(hits.rows)
    }
}
impl Searcher {
    /// Share the document block safety proof with streaming line readers.
    pub fn line_regex(&self) -> Option<LineRegex> {
        let Matcher::Regex(regex) = &self.matcher else {
            return None;
        };
        let q = &self.query;
        // Only use the common grammar. Keep the original validated engine
        // for matching, including Unicode word boundaries and error reporting.
        if q.pattern.contains("(?")
            || q.pattern.contains("++")
            || q.pattern.contains("*+")
            || q.pattern.contains("?+")
            || q.pattern.contains("}+")
        {
            return None;
        }
        let hir = regex_syntax::ParserBuilder::new()
            .multi_line(true)
            .crlf(true)
            .case_insensitive(!q.match_case)
            .dot_matches_new_line(q.dot_matches_newline)
            .build()
            .parse(&q.pattern)
            .ok()?;
        if hir.properties().minimum_len()? == 0 || !local(&hir) {
            return None;
        }

        Some(LineRegex(regex.clone()))
    }
}

/// A non-empty matcher independent of the context across CR and LF.
pub struct LineRegex(Arc<fancy_regex::Regex>);

impl LineRegex {
    pub fn matches<'a>(
        &'a self,
        line: &'a str,
        range: Range<usize>,
    ) -> impl Iterator<Item = Result<Range<usize>, SearchError>> + 'a {
        self.0
            .find_iter_input(super::search_input(line, range))
            .map(|m| {
                m.map(|m| m.range())
                    .map_err(|e| SearchError::RegexFailed(e.to_string()))
            })
    }
}
