//! Finding text in a rope.
//!
//! A [`Query`] is compiled into a [`Searcher`], which finds matches forward or backward from a
//! position, optionally wrapping around, and says what replaces each. Three modes, as in
//! Notepad++:
//!
//! - **Normal**: the pattern is literal text. Matching works on the rope's chunks; only the few
//!   bytes around chunk boundaries are copied.
//! - **Extended**: literal text with escapes (`\n`, `\t`, `\x41`, ...), see [`unescape_extended`].
//! - **Regular expression**: Perl syntax with back-references and look-around
//!   ([`fancy_regex`]). `^` and `$` match at every line (CRLF included), `.` matches line
//!   breaks only with [`Query::dot_matches_newline`]. Regular expressions borrow contiguous text or
//!   flatten it once per operation, so that look-behind and anchors see the whole text even
//!   when only a part (a selection) is searched.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fancy_regex::{Regex, RegexBuilder, RegexInput};
use memchr::memmem;
use ropey::Rope;

use crate::motion::{CharClass, char_class, line_of, line_range, next_boundary, word_at};

/// How the pattern is interpreted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SearchMode {
    /// The pattern is literal text.
    #[default]
    Normal,
    /// Literal text with escapes: `\n`, `\r`, `\t`, `\0`, `\\`, `\xHH`, `\uHHHH`, `\oNNN`,
    /// `\dNNN`, `\bNNNNNNNN`.
    Extended,
    /// A regular expression.
    Regex,
}

/// What to search for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Query {
    pub pattern: String,
    pub match_case: bool,
    /// Only matches with a non-word character (or the text edge) on both sides. Not used by
    /// regular expressions, which say it with `\b`.
    pub whole_word: bool,
    pub mode: SearchMode,
    /// Regular expressions: `.` also matches `\r` and `\n`.
    pub dot_matches_newline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SearchError {
    #[error("{}", birchpad_i18n::t!("core.search.empty"))]
    Empty,
    #[error("{}", birchpad_i18n::t!("core.search.invalid-regex", reason = .0))]
    InvalidRegex(String),
    /// The regular expression could not be matched, typically because backtracking took too
    /// long (`(a*)*b` on a long run of `a`).
    #[error("{}", birchpad_i18n::t!("core.search.too-complex", reason = .0))]
    RegexFailed(String),
}

/// Which way to search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

/// A compiled query.
#[derive(Debug, Clone)]
pub struct Searcher {
    query: Arc<Query>,
    whole_word: bool,
    mode: SearchMode,
    matcher: Matcher,
    /// The error that stopped the last regular expression search, if any: searches report "no
    /// match" and leave the reason here.
    failure: Arc<Mutex<Option<SearchError>>>,
}

#[derive(Debug, Clone)]
enum Matcher {
    /// Case-sensitive literal: byte search with `memmem`.
    Exact {
        needle: Vec<u8>,
    },
    /// Case-insensitive literal: compared character by character after simple case folding.
    Folded {
        needle: Vec<char>,
    },
    Regex(Arc<Regex>),
}

/// How many backtracking steps a regular expression may take for one match before it fails.
const BACKTRACK_LIMIT: usize = 10_000_000;

impl Searcher {
    pub fn new(query: &Query) -> Result<Self, SearchError> {
        if query.pattern.is_empty() {
            return Err(SearchError::Empty);
        }
        let literal = |pattern: &str| {
            if pattern.is_empty() {
                Err(SearchError::Empty)
            } else if query.match_case {
                Ok(Matcher::Exact {
                    needle: pattern.as_bytes().to_vec(),
                })
            } else {
                Ok(Matcher::Folded {
                    needle: pattern.chars().map(fold).collect(),
                })
            }
        };
        let matcher = match query.mode {
            SearchMode::Normal => literal(&query.pattern)?,
            SearchMode::Extended => literal(&unescape_extended(&query.pattern))?,
            SearchMode::Regex => {
                if let Some(number) = call_past_groups(&query.pattern) {
                    return Err(SearchError::InvalidRegex(format!(
                        "\\g{number}: there is no group {number}"
                    )));
                }
                let regex = RegexBuilder::new(&query.pattern)
                    .case_insensitive(!query.match_case)
                    .multi_line(true)
                    .crlf(true)
                    .dot_matches_new_line(query.dot_matches_newline)
                    .backtrack_limit(BACKTRACK_LIMIT)
                    .build()
                    .map_err(|error| SearchError::InvalidRegex(error.to_string()))?;
                Matcher::Regex(Arc::new(regex))
            }
        };
        Ok(Self {
            query: Arc::new(query.clone()),
            whole_word: query.whole_word && query.mode != SearchMode::Regex,
            mode: query.mode,
            matcher,
            failure: Arc::default(),
        })
    }

    pub fn query(&self) -> &Query {
        &self.query
    }

    pub fn is_regex(&self) -> bool {
        matches!(self.matcher, Matcher::Regex(_))
    }

    /// Why the last search found nothing although it should have looked further: a regular
    /// expression that failed to match. `None` after a search that simply found nothing.
    pub fn failure(&self) -> Option<SearchError> {
        self.failure.lock().ok().and_then(|failure| failure.clone())
    }

    /// The first match starting at or after `from` and ending at or before `to`.
    pub fn find_in(&self, text: &Rope, range: Range<usize>) -> Option<Range<usize>> {
        if let Matcher::Regex(regex) = &self.matcher {
            let haystack = haystack(text);
            return self.regex_matches(regex, &haystack, range).next();
        }
        let mut start = range.start;
        loop {
            let found = match &self.matcher {
                Matcher::Exact { needle } => find_exact(text, needle, start..range.end)?,
                Matcher::Folded { needle } => find_folded(text, needle, start..range.end)?,
                Matcher::Regex(_) => unreachable!(),
            };
            if !self.whole_word || is_whole_word(text, &found) {
                return Some(found);
            }
            start = next_boundary(text, found.start);
        }
    }

    /// The last match inside `range`.
    pub fn find_last_in(&self, text: &Rope, range: Range<usize>) -> Option<Range<usize>> {
        if let Matcher::Regex(regex) = &self.matcher {
            let haystack = haystack(text);
            return self.regex_matches(regex, &haystack, range).last();
        }
        // Search forward in windows that grow backwards from the end: matches near the end are
        // found without scanning the whole text.
        let mut window = 64 * 1024;
        loop {
            let start = text.floor_char_boundary(range.end.saturating_sub(window).max(range.start));
            let mut last = None;
            let mut from = start;
            while let Some(found) = self.find_in(text, from..range.end) {
                from = next_boundary(text, found.start);
                last = Some(found);
            }
            if last.is_some() || start <= range.start {
                return last;
            }
            window *= 4;
        }
    }

    /// The next match after the caret: forward from `from`, or backward ending at or before
    /// it. With `wrap`, continues from the other end of the text.
    pub fn find(
        &self,
        text: &Rope,
        from: usize,
        direction: Direction,
        wrap: bool,
    ) -> Option<Range<usize>> {
        let len = text.len();
        match direction {
            Direction::Forward => self
                .find_in(text, from..len)
                .or_else(|| wrap.then(|| self.find_in(text, 0..len)).flatten()),
            Direction::Backward => self
                .find_last_in(text, 0..from)
                .or_else(|| wrap.then(|| self.find_last_in(text, 0..len)).flatten()),
        }
    }

    /// Every match, in order, not overlapping.
    pub fn find_all(&self, text: &Rope) -> Vec<Range<usize>> {
        if self.is_regex() {
            return self.find_all_in(text, 0..text.len());
        }
        let mut matches = Vec::new();
        let mut from = 0;
        while let Some(found) = self.find_in(text, from..text.len()) {
            from = if found.is_empty() {
                next_boundary(text, found.end)
            } else {
                found.end
            };
            matches.push(found);
            if from >= text.len() {
                break;
            }
        }
        matches
    }

    /// Every match inside `range`, in order, not overlapping.
    pub fn find_all_in(&self, text: &Rope, range: Range<usize>) -> Vec<Range<usize>> {
        if let Matcher::Regex(regex) = &self.matcher {
            let haystack = haystack(text);
            return self.regex_matches(regex, &haystack, range).collect();
        }
        let mut scan = Scan::new(range);
        scan.run(self, text, || false);
        scan.into_matches()
    }

    /// Prepare on the worker. The input owns any flattened text so the regex iterator
    /// can borrow one full haystack across all deliveries, even for a selection.
    pub fn input<'a>(&'a self, text: &'a Rope, range: Range<usize>) -> SearchInput<'a> {
        SearchInput {
            searcher: self,
            text,
            range,
            flat: self.is_regex().then(|| haystack(text)),
        }
    }

    /// Whether `range` of `text` is a match (to decide what "Replace" replaces).
    pub fn is_match(&self, text: &Rope, range: Range<usize>) -> bool {
        if let Matcher::Regex(regex) = &self.matcher {
            let haystack = haystack(text);
            return haystack.is_char_boundary(range.start)
                && self.regex_match_at(regex, &haystack, range.start) == Some(range);
        }
        self.find_in(text, range.clone()) == Some(range)
    }

    /// What replaces `range`, a match in `text`: `template` as written (Normal mode), with its
    /// escapes (Extended), or with its references to groups expanded (regular expressions, see
    /// [`expand_replacement`]).
    pub fn replacement(&self, text: &Rope, range: Range<usize>, template: &str) -> String {
        match &self.matcher {
            Matcher::Regex(regex) => {
                let haystack = haystack(text);
                if !haystack.is_char_boundary(range.start) {
                    return String::new();
                }
                let input = RegexInput::new(haystack.as_ref())
                    .from_pos(range.start)
                    .anchored(true);
                match regex.captures_input(input) {
                    Ok(Some(captures)) if captures.get(0).is_some_and(|m| m.range() == range) => {
                        expand_with(&captures, template)
                    }
                    _ => String::new(),
                }
            }
            _ => self.literal_replacement(template),
        }
    }

    /// Every match inside `range` with what replaces it, for Replace All.
    pub fn replacements(
        &self,
        text: &Rope,
        range: Range<usize>,
        template: &str,
    ) -> Vec<(Range<usize>, String)> {
        self.try_replacements(text, range, template)
            .unwrap_or_default()
    }

    /// Never return the matches preceding a regex failure as a successful edit.
    pub fn try_replacements(
        &self,
        text: &Rope,
        range: Range<usize>,
        template: &str,
    ) -> Result<Vec<(Range<usize>, String)>, SearchError> {
        let Matcher::Regex(regex) = &self.matcher else {
            let replacement = self.literal_replacement(template);
            return Ok(self
                .find_all_in(text, range)
                .into_iter()
                .map(|found| (found, replacement.clone()))
                .collect());
        };
        let haystack = haystack(text);
        // Preserve the original context for lookarounds and captures before \K.
        self.set_failure(None);
        regex
            .captures_iter_input(search_input(&haystack, range))
            .map(|result| {
                let captures = result.map_err(|error| {
                    let failure = SearchError::RegexFailed(error.to_string());
                    self.set_failure(Some(failure.clone()));
                    failure
                })?;
                let range = captures
                    .get(0)
                    .expect("group zero is the entire match")
                    .range();
                Ok((range, expand_with(&captures, template)))
            })
            .collect()
    }

    fn literal_replacement(&self, template: &str) -> String {
        if self.mode == SearchMode::Extended {
            unescape_extended(template)
        } else {
            template.to_owned()
        }
    }

    fn regex_matches<'a>(
        &'a self,
        regex: &'a Regex,
        haystack: &'a str,
        range: Range<usize>,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        self.set_failure(None);
        regex
            .find_iter_input(search_input(haystack, range))
            .map_while(|result| self.matched(result))
            .map(|m| m.range())
    }

    fn matched<T>(&self, result: fancy_regex::Result<T>) -> Option<T> {
        result
            .map_err(|error| {
                self.set_failure(Some(SearchError::RegexFailed(error.to_string())));
            })
            .ok()
    }

    /// Match at `start` without cutting off the surrounding text needed by assertions.
    fn regex_match_at(&self, regex: &Regex, haystack: &str, start: usize) -> Option<Range<usize>> {
        self.set_failure(None);
        let input = RegexInput::new(haystack).from_pos(start).anchored(true);
        self.matched(regex.find_input(input))
            .flatten()
            .map(|m| m.range())
    }

    fn set_failure(&self, failure: Option<SearchError>) {
        if let Ok(mut slot) = self.failure.lock() {
            *slot = failure;
        }
    }

    /// The longest a match can be, in bytes. Case folding may change a character's length
    /// (the Kelvin sign is three bytes, `k` one), so a folded match may be longer than its
    /// pattern.
    fn max_match_len(&self) -> usize {
        match &self.matcher {
            Matcher::Exact { needle } => needle.len(),
            Matcher::Folded { needle } => needle.len() * 4,
            Matcher::Regex(_) => usize::MAX,
        }
    }
}

/// Borrow contiguous text and flatten only ropes spanning multiple chunks.
fn haystack(text: &Rope) -> std::borrow::Cow<'_, str> {
    text.into()
}

fn search_input(haystack: &str, range: Range<usize>) -> RegexInput<'_, str> {
    let start = range.start.min(haystack.len());
    let end = range.end.min(haystack.len());
    // An inverted selection must exhaust the iterator even for an empty pattern.
    RegexInput::new(haystack)
        .range(start.min(end)..end)
        .from_pos(start)
}

/// An immutable search prepared for incremental consumption.
pub struct SearchInput<'a> {
    searcher: &'a Searcher,
    text: &'a Rope,
    range: Range<usize>,
    flat: Option<std::borrow::Cow<'a, str>>,
}

impl SearchInput<'_> {
    /// Absolute, non-overlapping byte ranges. The first batch holds just the first
    /// match. Subsequent batches may continue its line. Check Searcher::failure at EOF.
    pub fn batches<'a>(
        &'a self,
        cancel: &'a AtomicBool,
    ) -> impl Iterator<Item = Vec<Range<usize>>> + Send + 'a {
        let stopped = move || cancel.load(Ordering::Relaxed);
        let mut matches: Box<dyn Iterator<Item = Range<usize>> + Send + 'a> =
            match (&self.searcher.matcher, &self.flat) {
                (Matcher::Regex(regex), Some(flat)) => Box::new(
                    self.searcher
                        .regex_matches(regex, flat, self.range.clone())
                        .fuse(),
                ),
                _ => {
                    let mut scan = Scan::new(self.range.clone());
                    Box::new(
                        std::iter::from_fn(move || {
                            if stopped() || scan.is_done() {
                                return None;
                            }
                            scan.step(self.searcher, self.text);
                            Some(std::mem::take(&mut scan.matches))
                        })
                        .flatten(),
                    )
                }
            };
        let mut limit = 1;
        std::iter::from_fn(move || {
            let mut batch = Vec::new();
            let start = Instant::now();
            while !stopped() {
                let Some(found) = matches.next() else { break };
                batch.push(found);
                if batch.len() == limit || start.elapsed() >= Duration::from_millis(20) {
                    break;
                }
            }
            limit = 512;
            (!batch.is_empty() && !stopped()).then_some(batch)
        })
    }
}

/// Bytes a [`Scan`] searches between two checks of its caller's budget.
pub const SCAN_STEP: usize = 64 * 1024;

/// A search for every match in a range that can stop and resume, so that a caller with a
/// time budget (smart highlighting on the UI thread) can spread it over several frames.
///
/// The result is the same as searching the range in one go: non-overlapping matches, each
/// found as early as possible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    range: Range<usize>,
    /// Where the next step starts.
    next: usize,
    step: usize,
    matches: Vec<Range<usize>>,
}

impl Scan {
    /// A scan of `range`, whose ends lie on character boundaries.
    pub fn new(range: Range<usize>) -> Self {
        Self::with_step(range, SCAN_STEP)
    }

    /// A scan that searches `step` bytes between checks of the budget.
    pub fn with_step(range: Range<usize>, step: usize) -> Self {
        Self {
            next: range.start,
            range,
            step: step.max(1),
            matches: Vec::new(),
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn is_done(&self) -> bool {
        self.next >= self.range.end
    }

    /// The matches found so far.
    pub fn matches(&self) -> &[Range<usize>] {
        &self.matches
    }

    pub fn into_matches(self) -> Vec<Range<usize>> {
        self.matches
    }

    /// Searches until the range is done or `stop` returns true; `stop` is asked after every
    /// step, so each call makes progress. Returns whether the range is done.
    pub fn run(
        &mut self,
        searcher: &Searcher,
        text: &Rope,
        mut stop: impl FnMut() -> bool,
    ) -> bool {
        while !self.is_done() {
            self.step(searcher, text);
            if stop() {
                break;
            }
        }
        self.is_done()
    }

    /// Finds the matches that start in the next `step` bytes. A regular expression searches
    /// the whole range at once: its matches have no length limit to cut steps by.
    fn step(&mut self, searcher: &Searcher, text: &Rope) {
        if searcher.is_regex() {
            self.matches = searcher.find_all_in(text, self.range.clone());
            self.next = self.range.end;
            return;
        }
        let end = self.range.end;
        let limit = text.ceil_char_boundary((self.next + self.step).min(end));
        // Far enough to see a whole match that starts just before `limit`.
        let window_end =
            text.ceil_char_boundary(limit.saturating_add(searcher.max_match_len()).min(end));
        let mut from = self.next;
        while from < limit {
            match searcher.find_in(text, from..window_end) {
                Some(found) if found.start < limit => {
                    from = if found.is_empty() {
                        next_boundary(text, found.end)
                    } else {
                        found.end
                    };
                    self.matches.push(found);
                }
                _ => break,
            }
        }
        self.next = from.max(limit);
    }
}

/// What smart highlighting looks for when `selection` is selected: the selected text if it
/// is on one line and, with `whole_word`, exactly one word, as in Notepad++.
pub fn smart_highlight_token(
    text: &Rope,
    selection: Range<usize>,
    whole_word: bool,
) -> Option<Range<usize>> {
    if selection.is_empty() {
        return None;
    }
    let mut chars = text.slice(selection.clone()).chars();
    if whole_word {
        let all_word = chars.all(is_word);
        (all_word && is_whole_word(text, &selection)).then_some(selection)
    } else {
        let one_line = !chars.any(|ch| ch == '\n' || ch == '\r');
        one_line.then_some(selection)
    }
}

/// The token of Search > Style All Occurrences of Token: the selection, or the word at the
/// caret when nothing is selected.
pub fn token_at(text: &Rope, selection: Range<usize>) -> Option<Range<usize>> {
    if !selection.is_empty() {
        return Some(selection);
    }
    let word = word_at(text, selection.start);
    let is_word_run = text.slice(word.clone()).chars().next().is_some_and(is_word);
    is_word_run.then_some(word)
}

/// Search > Find Characters in Range: the next character (previous `Backward`) from byte
/// `from` whose code point is in `codes`, starting over at the other end with `wrap`.
pub fn find_char_in_range(
    text: &Rope,
    from: usize,
    codes: std::ops::RangeInclusive<u32>,
    direction: Direction,
    wrap: bool,
) -> Option<Range<usize>> {
    let from = text.floor_char_boundary(from.min(text.len()));
    let hit = |at: usize, c: char| codes.contains(&u32::from(c)).then(|| at..at + c.len_utf8());
    let forward = |start: usize, end: usize| {
        let mut at = start;
        text.slice(start..end).chars().find_map(|c| {
            let found = hit(at, c);
            at += c.len_utf8();
            found
        })
    };
    let backward = |start: usize, end: usize| {
        let mut chars = text.chars_at(end);
        let mut at = end;
        while at > start {
            let c = chars.prev()?;
            at -= c.len_utf8();
            if let Some(found) = hit(at, c) {
                return Some(found);
            }
        }
        None
    };
    match direction {
        Direction::Forward => {
            forward(from, text.len()).or_else(|| wrap.then(|| forward(0, from)).flatten())
        }
        Direction::Backward => {
            backward(0, from).or_else(|| wrap.then(|| backward(from, text.len())).flatten())
        }
    }
}

/// Simple case folding: the first character of the lowercase mapping. Good for the scripts
/// people search in; full folding (ß → ss) comes with regular expressions.
fn fold(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

fn is_word(ch: char) -> bool {
    char_class(ch) == CharClass::Word
}

fn is_whole_word(text: &Rope, range: &Range<usize>) -> bool {
    let before = text.chars_at(range.start).prev();
    let after = text.chars_at(range.end).next();
    !before.is_some_and(is_word) && !after.is_some_and(is_word)
}

/// Byte search over the chunks of `range`, checking matches that span a chunk boundary.
fn find_exact(text: &Rope, needle: &[u8], range: Range<usize>) -> Option<Range<usize>> {
    if range.len() < needle.len() {
        return None;
    }
    let finder = memmem::Finder::new(needle);
    let slice = text.slice(range.clone());
    let mut chunk_start = range.start;
    // The end of the previous chunk, for matches that straddle two chunks.
    let mut tail: Vec<u8> = Vec::new();
    for chunk in slice.chunks() {
        let bytes = chunk.as_bytes();
        if !tail.is_empty() {
            let take = bytes.len().min(needle.len() - 1);
            let mut seam = tail.clone();
            seam.extend_from_slice(&bytes[..take]);
            if let Some(at) = finder.find(&seam) {
                let start = chunk_start - tail.len() + at;
                return Some(start..start + needle.len());
            }
        }
        if let Some(at) = finder.find(bytes) {
            let start = chunk_start + at;
            return Some(start..start + needle.len());
        }
        let keep = bytes.len().min(needle.len() - 1);
        if keep == bytes.len() {
            tail.extend_from_slice(bytes);
            let excess = tail.len().saturating_sub(needle.len() - 1);
            tail.drain(..excess);
        } else {
            tail.clear();
            tail.extend_from_slice(&bytes[bytes.len() - keep..]);
        }
        chunk_start += bytes.len();
    }
    None
}

/// Case-insensitive search: candidates are positions whose character folds to the needle's
/// first character; each candidate is compared character by character.
fn find_folded(text: &Rope, needle: &[char], range: Range<usize>) -> Option<Range<usize>> {
    let first = needle[0];
    let mut pos = range.start;
    let mut chars = text.slice(range.clone()).chars();
    while let Some(ch) = chars.next() {
        if fold(ch) == first {
            let mut end = pos + ch.len_utf8();
            let mut rest = chars.clone();
            let mut matched = true;
            for &expected in &needle[1..] {
                match rest.next() {
                    Some(next) if fold(next) == expected => end += next.len_utf8(),
                    _ => {
                        matched = false;
                        break;
                    }
                }
            }
            if matched && end <= range.end {
                return Some(pos..end);
            }
        }
        pos += ch.len_utf8();
    }
    None
}

/// The number of a call to a group (`\g12`, `\g<12>`, `\g<+12>`, `\g'12'`) past every group
/// `pattern` could have, if it has one. fancy-regex (0.19 and 0.20) sizes a set by that number
/// before it finds the group missing: a long one asks for gigabytes and aborts the process.
pub fn call_past_groups(pattern: &str) -> Option<&str> {
    // Every group opens with `(`: their count is at least the number of groups.
    let groups = pattern.matches('(').count();
    let bytes = pattern.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        if bytes.get(at + 1) != Some(&b'g') {
            // The escaped character, a backslash too, is skipped.
            at += 2;
            continue;
        }
        let mut start = at + 2;
        if matches!(bytes.get(start), Some(b'<' | b'\'')) {
            start += 1;
        }
        if matches!(bytes.get(start), Some(b'+' | b'-')) {
            start += 1;
        }
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
        let number = &pattern[start..end];
        if !number.is_empty() && number.parse::<usize>().map_or(true, |n| n > groups) {
            return Some(number);
        }
        at = end;
    }
    None
}

/// The text an Extended search or replacement stands for, as in Notepad++: `\n`, `\r`, `\t`,
/// `\0` and `\\`; a character by its code as `\xHH` (hexadecimal), `\uHHHH`, `\oNNN` (octal),
/// `\dNNN` (decimal) or `\bNNNNNNNN` (binary). Any other backslash stays as written.
pub fn unescape_extended(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let mut chars = rest.chars();
        let Some(kind) = chars.next() else {
            out.push('\\');
            break;
        };
        let code = |digits: usize, radix: u32| -> Option<char> {
            let number = rest.get(1..1 + digits)?;
            if !number.chars().all(|ch| ch.is_digit(radix)) {
                return None;
            }
            char::from_u32(u32::from_str_radix(number, radix).ok()?)
        };
        let (ch, used) = match kind {
            'n' => (Some('\n'), 1),
            'r' => (Some('\r'), 1),
            't' => (Some('\t'), 1),
            '0' => (Some('\0'), 1),
            '\\' => (Some('\\'), 1),
            'x' => (code(2, 16), 3),
            'u' => (code(4, 16), 5),
            'o' => (code(3, 8), 4),
            'd' => (code(3, 10), 4),
            'b' => (code(8, 2), 9),
            _ => (None, 0),
        };
        match ch {
            Some(ch) => {
                out.push(ch);
                rest = &rest[used..];
            }
            None => out.push('\\'),
        }
    }
    out.push_str(rest);
    out
}

/// Expands a regular expression replacement, as Notepad++ (Boost) does:
///
/// - `$&` or `$0` the whole match, `$1`…`$99` or `\1`…`\9` a group, `${2}` or `${name}` a
///   group by number or name, `$$` a dollar sign;
/// - `\n`, `\r`, `\t`, `\\` a line feed, carriage return, tab and backslash;
/// - `\U` and `\L` turn what follows to uppercase or lowercase until `\E`; `\u` and `\l` only
///   the next character.
///
/// A group that did not take part in the match is empty. Anything else is literal.
pub fn expand_replacement<'a>(
    template: &str,
    group: impl Fn(usize) -> Option<&'a str>,
    named: impl Fn(&str) -> Option<&'a str>,
) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Case {
        Keep,
        Upper,
        Lower,
    }
    let mut out = String::new();
    let mut case = Case::Keep;
    // `\u` or `\l`: the next character only.
    let mut next: Option<Case> = None;
    let push = |out: &mut String, text: &str, case: Case, next: &mut Option<Case>| {
        for ch in text.chars() {
            let applied = next.take().unwrap_or(case);
            match applied {
                Case::Keep => out.push(ch),
                Case::Upper => out.extend(ch.to_uppercase()),
                Case::Lower => out.extend(ch.to_lowercase()),
            }
        }
    };
    let digits = |s: &str, max: usize| -> usize {
        s.bytes()
            .take(max)
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut rest = template;
    while let Some(ch) = rest.chars().next() {
        match ch {
            '$' => {
                let after = &rest[1..];
                if let Some(stripped) = after.strip_prefix('$') {
                    push(&mut out, "$", case, &mut next);
                    rest = stripped;
                } else if let Some(stripped) = after.strip_prefix('&') {
                    push(&mut out, group(0).unwrap_or_default(), case, &mut next);
                    rest = stripped;
                } else if let Some(inner) = after.strip_prefix('{')
                    && let Some(close) = inner.find('}')
                {
                    let name = &inner[..close];
                    let value = match name.parse::<usize>() {
                        Ok(index) => group(index),
                        Err(_) => named(name),
                    };
                    push(&mut out, value.unwrap_or_default(), case, &mut next);
                    rest = &inner[close + 1..];
                } else {
                    let count = digits(after, 2);
                    if count > 0 {
                        let index: usize = after[..count].parse().unwrap_or(0);
                        push(&mut out, group(index).unwrap_or_default(), case, &mut next);
                        rest = &after[count..];
                    } else {
                        push(&mut out, "$", case, &mut next);
                        rest = after;
                    }
                }
            }
            '\\' => {
                let after = &rest[1..];
                let Some(kind) = after.chars().next() else {
                    push(&mut out, "\\", case, &mut next);
                    break;
                };
                rest = &after[kind.len_utf8()..];
                match kind {
                    'n' => push(&mut out, "\n", Case::Keep, &mut None),
                    'r' => push(&mut out, "\r", Case::Keep, &mut None),
                    't' => push(&mut out, "\t", Case::Keep, &mut None),
                    'U' => case = Case::Upper,
                    'L' => case = Case::Lower,
                    'E' => case = Case::Keep,
                    'u' => next = Some(Case::Upper),
                    'l' => next = Some(Case::Lower),
                    '0'..='9' => {
                        let index = kind as usize - '0' as usize;
                        push(&mut out, group(index).unwrap_or_default(), case, &mut next);
                    }
                    other => {
                        let mut buffer = [0; 4];
                        push(&mut out, other.encode_utf8(&mut buffer), case, &mut next);
                    }
                }
            }
            _ => {
                let len = ch.len_utf8();
                push(&mut out, &rest[..len], case, &mut next);
                rest = &rest[len..];
            }
        }
    }
    out
}

fn expand_with(captures: &fancy_regex::Captures<'_, str>, template: &str) -> String {
    expand_replacement(
        template,
        |index| captures.get(index).map(|m| m.as_str()),
        |name| captures.name(name).map(|m| m.as_str()),
    )
}

/// The most of a line a result shows; longer lines are cut there.
pub const MAX_LINE_SHOWN: usize = 16 * 1024;
/// A line with matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineHit {
    /// 0-based.
    pub line: usize,
    /// Byte offset of the preview in the source line.
    pub preview_start: usize,
    /// Source end of a visible highlight clipped by the preview.
    pub clipped_end: Option<usize>,
    /// The line excerpt, without its line break, cut at [`MAX_LINE_SHOWN`] bytes.
    pub text: Arc<str>,
    /// The matches within `text`.
    pub highlights: Vec<Range<usize>>,
    /// The first match, in bytes from the start of the line (it may run past its end).
    pub target: Range<usize>,
    /// How many matches start on the line.
    pub matches: usize,
}

/// The lines of `text` with `matches` (sorted), each with its matches.
pub fn line_hits(text: &Rope, matches: &[Range<usize>]) -> Vec<LineHit> {
    LineHits::collect(text, matches, false)
}

/// One row per source range, including empty matches and those outside
/// the first preview. Highlights alone cannot recover these destinations.
pub fn match_hits(text: &Rope, matches: &[Range<usize>]) -> Vec<LineHit> {
    LineHits::collect(text, matches, true)
}

/// Accumulate matches as they are found, without keeping a second copy of
/// all the source ranges in a worker's block.
#[derive(Default)]
struct LineHits {
    rows: Vec<LineHit>,
    bounds: Range<usize>,
    separate: bool,
}

impl LineHits {
    fn collect(text: &Rope, matches: &[Range<usize>], separate: bool) -> Vec<LineHit> {
        let mut hits = Self {
            separate,
            ..Self::default()
        };
        for found in matches {
            hits.push(text, found);
        }
        hits.rows
    }

    fn push(&mut self, text: &Rope, found: &Range<usize>) {
        let Self {
            rows,
            bounds,
            separate,
        } = self;
        // Sorted starts strictly inside the previous line need no Rope lookup.
        let line = if found.start >= bounds.end {
            let line = line_of(text, found.start);
            *bounds = line_range(text, line);
            line
        } else {
            rows.last().expect("previous line").line
        };
        if *separate || rows.last().is_none_or(|last| last.line != line) {
            let (preview_start, preview) = if let Some(last) = rows.last()
                && last.line == line
                && found.end.min(bounds.end) <= bounds.start + last.preview_start + last.text.len()
            {
                (last.preview_start, last.text.clone())
            } else {
                let begin = if found.end.min(bounds.end) > bounds.start + MAX_LINE_SHOWN
                    || found.start >= bounds.start + MAX_LINE_SHOWN
                {
                    let context =
                        (MAX_LINE_SHOWN / 4).min(MAX_LINE_SHOWN.saturating_sub(found.len()));
                    text.ceil_char_boundary(
                        found
                            .start
                            .saturating_sub(context)
                            .clamp(bounds.start, bounds.end),
                    )
                } else {
                    bounds.start
                };
                let mut end = bounds.end.min(begin + MAX_LINE_SHOWN);
                end = text.floor_char_boundary(end);
                (
                    begin - bounds.start,
                    text.slice(begin..end).to_string().into(),
                )
            };
            rows.push(LineHit {
                line,
                preview_start,
                clipped_end: None,
                text: preview,
                highlights: Vec::new(),
                target: found.start - bounds.start..found.end - bounds.start,
                matches: 0,
            });
        }
        let hit = rows.last_mut().expect("just pushed");
        hit.matches += 1;
        let shown = hit.text.len();
        let origin = bounds.start + hit.preview_start;
        let start = found.start - origin;
        let end = (found.end.min(bounds.end) - origin).min(shown);
        if start < end {
            if found.end > origin + end {
                hit.clipped_end = Some(found.end - bounds.start);
            }
            hit.highlights.push(start..end);
        }
    }
}

mod blocks;
pub use blocks::{DocumentBlocks, LineRegex};
