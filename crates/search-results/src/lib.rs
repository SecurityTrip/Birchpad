//! The search results panel, as Notepad++'s Search results window: Find All in the current
//! document or in all opened documents (and Find in Files) list their matches here.
//!
//! Searches stack, the newest first. Each lists its documents, and under each document the lines
//! with matches, the matches highlighted. Clicking a search or a document folds it; double-
//! clicking a line, or Enter, goes to its first match; F4 and Shift+F4 go to the next and
//! previous line from anywhere. Lines are kept as their line number and the match's offsets
//! within the line, as Notepad++ does: an edit above a match moves it away from its result.
//!
//! Select result lines with Ctrl/Cmd-click or Shift-click (or Shift+Up/Down). Ctrl/Cmd+A
//! selects all result lines, and Ctrl/Cmd+C copies their previews in panel order.
//! Escape hides the panel. The × on a search removes that group. Delete removes a single
//! selected line, document or search from the list; the right-click menu
//! does too, and copies the selected lines or path, folds and unfolds everything, clears the
//! list, and searches the lines of a search again (Find in These Search Results...), which
//! lists what it finds as a search of its own.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use birchpad_core::search::LineHit;
use birchpad_i18n::t;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::{
    App, ClickEvent, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, KeyDownEvent, ListAlignment, ListState, Modifiers, MouseButton, ScrollStrategy,
    SharedString, StyledText, UniformListScrollHandle, WeakEntity, Window, div, list, prelude::*,
    px, uniform_list,
};
use gpui_kit::{Bounds, Pixels, Point, Rems, Size};
use unicode_width::UnicodeWidthStr;

use birchpad_buffer::Buffer;
use birchpad_config::SearchResultsState;
use birchpad_ui::{AppState, ui_size};
use birchpad_widgets::{BarColors, Line, bar};

const ROW_HEIGHT: f32 = 20.;
const TEXT_SIZE: Rems = ui_size(13.);
const LINE_INDENT: Rems = ui_size(36.);

/// Where a document with results is.
#[derive(Clone)]
pub enum ResultLocation {
    /// An open document.
    Buffer(WeakEntity<Buffer>),
    /// Absolute byte targets are valid only during the originating log revision.
    Log {
        buffer: WeakEntity<Buffer>,
        revision: std::sync::Weak<()>,
        group: std::sync::Weak<()>,
    },
    /// Find in Files columns relative to a line in this particular UTF-8 log.
    LogFile {
        group: std::sync::Weak<()>,
        buffer: WeakEntity<Buffer>,
        revision: std::sync::Weak<()>,
    },
    /// A file on disk (Find in Files).
    File(PathBuf),
}

/// The results of one search in one document.
pub struct FileResults {
    pub location: ResultLocation,
    /// The path, or the name of an untitled document.
    pub name: String,
    pub lines: Vec<LineHit>,
    pub hits: usize,
    matching_lines: usize,
    // A late jump loses its destination when a group is stopped or deleted.
    navigation: Option<Arc<()>>,
    collapsed: bool,
}

impl FileResults {
    pub fn log(buffer: WeakEntity<Buffer>, revision: std::sync::Weak<()>, name: String) -> Self {
        let location = ResultLocation::Log {
            buffer,
            revision,
            group: Default::default(),
        };
        Self::new(location, name, Vec::new(), 0)
    }
    pub fn new(
        mut location: ResultLocation,
        name: String,
        lines: Vec<LineHit>,
        hits: usize,
    ) -> Self {
        // A filtered search owns its jumps independently of the original group.
        let navigation = match &mut location {
            ResultLocation::Log { group, .. } | ResultLocation::LogFile { group, .. } => {
                let guard = Arc::new(());
                *group = Arc::downgrade(&guard);
                Some(guard)
            }
            _ => None,
        };
        Self {
            matching_lines: 0,
            navigation,
            location,
            name,
            lines,
            hits,
            collapsed: false,
        }
    }
}

/// One search: what was searched for, and its documents.
pub struct SearchRun {
    /// Assigned on submission, so deferred results retain their place in history.
    id: usize,
    pattern: String,
    /// A heading of its own instead of `Search "pattern"` (a language server's references).
    heading: Option<String>,
    /// How many documents were searched.
    searched: usize,
    pub files: Vec<FileResults>,
    collapsed: bool,
    status: Option<String>,
}

impl SearchRun {
    fn next_id() -> usize {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    pub fn new(pattern: &str, files: Vec<FileResults>, searched: usize) -> Self {
        Self {
            id: Self::next_id(),
            pattern: pattern.to_owned(),
            heading: None,
            searched,
            files,
            collapsed: false,
            status: None,
        }
    }

    /// Keep a completion notice alongside the result counts in history.
    pub fn with_status(mut self, status: String) -> Self {
        self.status = Some(status);
        self
    }

    /// Fill a previously submitted background search without changing its identity.
    pub fn with_results(mut self, files: Vec<FileResults>, searched: usize) -> Self {
        self.files = files;
        self.searched = searched;
        self
    }

    /// A list that is no search: `heading` stands where `Search "pattern"` would.
    pub fn titled(heading: &str, files: Vec<FileResults>, searched: usize) -> Self {
        Self {
            heading: Some(heading.to_owned()),
            ..Self::new(heading, files, searched)
        }
    }

    /// Notepad++'s heading: `Search "foo" (3 hits in 2 files of 5 searched)`. Results removed
    /// from the list no longer count.
    pub fn title(&self) -> String {
        let hits: usize = self.files.iter().map(|file| file.hits).sum();
        let count = birchpad_i18n::count;
        let found = t!(
            "find-in-files.found",
            hits = count(hits, "hit", "hits"),
            files = count(self.files.len(), "file", "files"),
            searched = self.searched
        );
        let title = match &self.heading {
            Some(heading) => format!("{heading} ({found})"),
            None => t!(
                "search-results.title",
                pattern = self.pattern,
                found = found
            ),
        };
        let title = if let [file] = self.files.as_slice()
            && matches!(file.location, ResultLocation::Log { .. })
        {
            format!(
                "{title} · {}",
                t!("large-file.matching-lines", count = file.matching_lines)
            )
        } else {
            title
        };
        match &self.status {
            Some(status) => format!("{title} — {status}"),
            None => title,
        }
    }
}

/// The lines found, a line with several matches once for each of them.
pub fn entry_per_match(lines: Vec<LineHit>) -> Vec<LineHit> {
    let mut split = Vec::with_capacity(lines.len());
    for line in lines {
        append_per_match(&mut split, line);
    }
    split
}

fn append_per_match(rows: &mut Vec<LineHit>, line: LineHit) {
    if line.highlights.len() <= 1 {
        rows.push(line);
        return;
    }
    for range in line.highlights {
        rows.push(LineHit {
            line: line.line,
            text: line.text.clone(),
            preview_start: line.preview_start,
            clipped_end: line.clipped_end,
            target: range.start + line.preview_start..if range.end == line.text.len() {
                line.clipped_end.unwrap_or(range.end + line.preview_start)
            } else {
                range.end + line.preview_start
            },
            highlights: vec![range],
            matches: 1,
        });
    }
}

/// Only grouped results can continue the last row across batches.
/// Per-match destinations are independent even when their line is the same.
fn append_lines(rows: &mut Vec<LineHit>, batch: Vec<LineHit>, one_per_line: bool) {
    if !one_per_line {
        for line in batch {
            append_per_match(rows, line);
        }
        return;
    }
    let mut incoming = batch.into_iter().peekable();
    if let Some(last) = rows.last_mut()
        && let Some(more) = incoming.next_if(|line| line.line == last.line)
    {
        last.matches += more.matches;
        let shift = more.preview_start.saturating_sub(last.preview_start);
        if let Some(range) = more
            .highlights
            .iter()
            .find(|r| r.start + shift < last.text.len() && r.end + shift >= last.text.len())
        {
            let end = range.end + more.preview_start;
            let end = if range.end == more.text.len() {
                more.clipped_end.unwrap_or(end)
            } else {
                end
            };
            last.clipped_end = (end > last.preview_start + last.text.len()).then_some(end);
        }
        last.highlights
            .extend(more.highlights.into_iter().filter_map(|range| {
                let start = range.start + shift;
                let end = (range.end + shift).min(last.text.len());
                (start < end).then_some(start..end)
            }));
    }
    rows.extend(incoming);
}

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Run(usize),
    File(usize, usize),
    Line(usize, usize, usize),
}

impl Row {
    fn run(self) -> usize {
        match self {
            Self::Run(r) | Self::File(r, _) | Self::Line(r, ..) => r,
        }
    }

    fn in_run(self, r: usize) -> Self {
        match self {
            Self::Run(_) => Self::Run(r),
            Self::File(_, f) => Self::File(r, f),
            Self::Line(_, f, l) => Self::Line(r, f, l),
        }
    }
}

pub enum SearchResultsEvent {
    Stopped(Arc<AtomicBool>),
    /// Go to a line's first match.
    Open {
        location: ResultLocation,
        line: usize,
        target: Range<usize>,
    },
    Close,
}

/// Only the newest group can grow. Its file enters the list with its first hit.
struct Stream {
    cancel: Arc<AtomicBool>,
    file: Option<FileResults>,
    one_per_line: bool,
    removed_tail: Option<usize>,
}

// The last rows can grow as they are measured. At the track end, anchor
// to the actual end instead of the pixel estimate from the start of the drag.
#[derive(Clone)]
struct WrappedRows(ListState, Rc<Cell<usize>>, Pixels);

impl WrappedRows {
    fn resolve_pending(&self) {
        if self.1.take() != 0 {
            self.0.clone().with_uniform_item_height(self.2);
        }
    }
}

impl ScrollbarHandle for WrappedRows {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.viewport_bounds()
    }
    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.0.content_size();
        size.height += self.2 * self.1.get();
        size
    }
    fn offset(&self) -> Point<Pixels> {
        self.0.offset()
    }
    fn start_drag(&self) {
        self.resolve_pending();
        self.0.start_drag();
    }
    fn end_drag(&self) {
        self.0.end_drag();
    }
    fn set_offset(&self, offset: Point<Pixels>) {
        self.resolve_pending();
        if offset.y < px(0.) && -offset.y >= self.0.max_offset_for_scrollbar().y - px(1.) {
            self.0.scroll_to_end();
        } else {
            self.0.set_offset(offset);
        }
    }
}

pub struct SearchResults {
    pub visible: bool,
    /// Long lines wrap (as rows of their own height) instead of being cut.
    pub wrap: bool,
    /// Each new search clears the earlier ones.
    pub purge: bool,
    runs: Vec<SearchRun>,
    // Keep submission boundaries even after the corresponding row is removed.
    latest: usize,
    purged_before: usize,
    stream: Option<Stream>,
    /// The rows shown: searches, documents and lines, without those inside folded rows.
    rows: Vec<Row>,
    widest: (usize, usize),
    /// The focused row, used by navigation and commands addressed to one search.
    pub selected: Option<usize>,
    /// Indices into the current visible rows. Cleared whenever their identity changes.
    selection: BTreeSet<usize>,
    anchor: Option<usize>,
    scroll: UniformListScrollHandle,
    /// The rendered row height, also used for insertions between frames.
    row_height: Pixels,
    /// The rows' heights when long lines wrap.
    list_state: ListState,
    pending_heights: Rc<Cell<usize>>,
    reveal_wrapped: Option<usize>,
    pub focus_handle: FocusHandle,
}

impl EventEmitter<SearchResultsEvent> for SearchResults {}

impl Focusable for SearchResults {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SearchResults {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let remembered = cx
            .try_global::<AppState>()
            .map(|state| state.state.search_results.clone())
            .unwrap_or_default();
        Self {
            visible: false,
            wrap: remembered.wrap_long_lines,
            purge: remembered.purge,
            runs: Vec::new(),
            latest: 0,
            purged_before: 0,
            stream: None,
            rows: Vec::new(),
            widest: (0, 0),
            selected: None,
            selection: BTreeSet::new(),
            anchor: None,
            scroll: UniformListScrollHandle::new(),
            row_height: px(ROW_HEIGHT),
            list_state: ListState::new(0, ListAlignment::Top, px(200.)),
            pending_heights: Rc::default(),
            reveal_wrapped: None,
            focus_handle: cx.focus_handle(),
        }
    }

    /// A pending file search may still report progress until a newer search takes over.
    pub fn is_current(&self, run: &SearchRun) -> bool {
        run.id >= self.latest
    }

    /// Insert in submission order. Only the newest search takes over the panel and status.
    pub fn add(&mut self, mut run: SearchRun, cx: &mut Context<Self>) -> bool {
        if run.id < self.purged_before {
            return false;
        }
        // Preferences > Searching: off, a line with several matches has a row for each.
        let one_per_line = cx
            .try_global::<AppState>()
            .is_none_or(|state| state.settings.searching.one_entry_per_line);
        if !one_per_line {
            for file in &mut run.files {
                file.lines = entry_per_match(std::mem::take(&mut file.lines));
            }
        }
        // A late completion belongs below all newer searches, even if they finished
        // while the file search or language server was still working.
        if !self.is_current(&run) {
            let position = self.runs.partition_point(|shown| shown.id > run.id);
            let at = self.rows.partition_point(|row| row.run() < position);
            let old = self.rows.len();
            self.runs.insert(position, run);
            self.rows.clear();
            self.push_rows();
            self.inserted(at, self.rows.len() - old);
            cx.notify();
            return false;
        }
        self.stop(cx);
        self.latest = run.id;
        self.visible = true;
        if self.purge {
            self.purged_before = run.id;
            self.runs.clear();
        }
        self.runs.insert(0, run);
        self.rebuild_rows();
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(Default::default());
        self.select_one(None);
        self.scroll_to(0);
        cx.notify();
        true
    }

    /// Start one group. The cancellation flag doubles as the generation identity.
    pub fn begin(
        &mut self,
        pattern: &str,
        file: FileResults,
        cx: &mut Context<Self>,
    ) -> Arc<AtomicBool> {
        self.stop(cx);
        let mut run = SearchRun::new(pattern, Vec::new(), 1);
        run.status = Some("…".into());
        self.add(run, cx);
        let cancel = Arc::new(AtomicBool::new(false));
        self.stream = Some(Stream {
            cancel: cancel.clone(),
            file: Some(file),
            one_per_line: cx
                .try_global::<AppState>()
                .is_none_or(|state| state.settings.searching.one_entry_per_line),
            removed_tail: None,
        });
        cancel
    }

    pub fn running(&self) -> bool {
        self.stream.is_some()
    }

    fn wrapped_rows(&self) -> WrappedRows {
        WrappedRows(
            self.list_state.clone(),
            self.pending_heights.clone(),
            self.row_height,
        )
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stream) = self.stream.take() {
            stream.cancel.store(true, Ordering::Relaxed);
            self.wrapped_rows().resolve_pending();
            for file in &mut self.runs[0].files {
                file.navigation = None;
            }
            self.runs[0].status = Some(t!("find-in-files.stopped"));
            cx.emit(SearchResultsEvent::Stopped(stream.cancel));
            cx.notify();
        }
    }

    /// Complete only the submitted generation. A failed iterator may have sent partial rows.
    pub fn finish(
        &mut self,
        token: &Arc<AtomicBool>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let stream = self.stream.as_ref()?;
        if !Arc::ptr_eq(&stream.cancel, token) {
            return None;
        }
        self.stream = None;
        self.wrapped_rows().resolve_pending();
        let run = &mut self.runs[0];
        run.status = error;
        cx.notify();
        Some(run.files.first().map_or(0, |file| file.hits))
    }

    /// Add only the new rows, leaving the older searches and the viewport in place.
    pub fn append(
        &mut self,
        token: &Arc<AtomicBool>,
        mut lines: Vec<LineHit>,
        cx: &mut Context<Self>,
    ) {
        let Some(stream) = &mut self.stream else {
            return;
        };
        if !Arc::ptr_eq(&stream.cancel, token) || token.load(Ordering::Relaxed) {
            return;
        }
        if let Some(line) = stream.removed_tail {
            lines.retain(|hit| hit.line != line);
        }
        if lines.is_empty() {
            return;
        }
        let run = &mut self.runs[0];
        let first = stream.file.is_some();
        if let Some(file) = stream.file.take() {
            run.files.push(file);
        }
        let file = &mut run.files[0];
        let old = file.lines.len();
        file.hits += lines.iter().map(|line| line.matches).sum::<usize>();
        if matches!(file.location, ResultLocation::Log { .. }) {
            let mut last = file.lines.last().map(|row| row.line);
            for row in &lines {
                if last != Some(row.line) {
                    file.matching_lines += 1;
                    last = Some(row.line);
                }
            }
        }
        append_lines(&mut file.lines, lines, stream.one_per_line);
        if !run.collapsed && !file.collapsed {
            let at = if first { 1 } else { 2 + old };
            let count = usize::from(first) + file.lines.len() - old;
            if count > 0 {
                let header = first.then_some(Row::File(0, 0));
                self.rows.splice(
                    at..at,
                    header
                        .into_iter()
                        .chain((old..file.lines.len()).map(|i| Row::Line(0, 0, i))),
                );
                if self.widest.1 >= at {
                    self.widest.1 += count;
                }
                self.track_width(at..at + count);
                self.inserted(at, count);
            }
        }
        cx.notify();
    }

    fn inserted(&mut self, at: usize, count: usize) {
        if self.wrap {
            self.list_state.splice(at..at, count);
            self.pending_heights.set(self.pending_heights.get() + count);
            // Spliced rows have no height hint. Refresh at geometric intervals
            // during delivery, then once more when the stream completes.
            let total = self.rows.len();
            if at == 1 || total.ilog2() != (total - count).max(1).ilog2() {
                self.wrapped_rows().resolve_pending();
            }
        }
        if let Some(index) = &mut self.reveal_wrapped
            && *index >= at
        {
            *index += count;
        }
        for index in [&mut self.selected, &mut self.anchor].into_iter().flatten() {
            if *index >= at {
                *index += count;
            }
        }
        if self.selection.last().is_some_and(|&last| last >= at) {
            let shifted = self.selection.split_off(&at);
            self.selection
                .extend(shifted.into_iter().map(|i| i + count));
        }
        let mut scroll = self.scroll.0.borrow_mut();
        let mut offset = scroll.base_handle.offset();
        if -offset.y >= self.row_height * at {
            offset.y -= self.row_height * count;
            scroll.base_handle.set_offset(offset);
        }
        if let Some(target) = &mut scroll.deferred_scroll_to_item
            && target.item_index >= at
        {
            target.item_index += count;
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        // Include submissions that have not displayed a single row yet.
        self.latest = SearchRun::next_id();
        self.purged_before = self.latest;
        self.runs.clear();
        self.rebuild_rows();
        self.select_one(None);
        cx.notify();
    }

    /// Brings row `index` into view, as the list is drawn now.
    fn scroll_to(&mut self, index: usize) {
        self.reveal_wrapped = self.wrap.then_some(index);
        if self.wrap {
            if self.list_state.bounds_for_item(index).is_some() {
                self.list_state.scroll_to_reveal_item(index);
            } else {
                // Unmeasured rows have no pixel height yet. Jump by identity instead.
                self.list_state.scroll_to(gpui_kit::ListOffset {
                    item_ix: index,
                    offset_in_item: px(0.),
                });
            }
        } else {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// Wrap Long Lines and Purge for Every Search, remembered for the next start.
    pub fn set_switches(&mut self, wrap: bool, purge: bool, cx: &mut Context<Self>) {
        if self.wrap != wrap {
            self.scroll
                .0
                .borrow()
                .base_handle
                .set_offset(Default::default());
        }
        self.wrap = wrap;
        self.purge = purge;
        AppState::update_state(cx, |state, _| {
            state.search_results = SearchResultsState {
                wrap_long_lines: wrap,
                purge,
            };
        });
        self.rebuild_rows();
        cx.notify();
    }

    /// Open Selected Pathname: the document of row `index` at its first line found; Open All
    /// (`all`): every document of its search.
    pub fn open_documents(&mut self, index: usize, all: bool, cx: &mut Context<Self>) {
        let (r, only) = match self.rows.get(index).copied() {
            Some(Row::Run(r)) => (r, None),
            Some(Row::File(r, f) | Row::Line(r, f, _)) => (r, Some(f)),
            None => return,
        };
        let files: Vec<usize> = match (all, only) {
            (false, Some(f)) => vec![f],
            (false, None) => return,
            (true, _) => (0..self.runs[r].files.len()).collect(),
        };
        for f in files {
            let file = &self.runs[r].files[f];
            if let Some(hit) = file.lines.first() {
                cx.emit(SearchResultsEvent::Open {
                    location: file.location.clone(),
                    line: hit.line,
                    target: hit.target.clone(),
                });
            }
        }
    }

    /// Removes the search, document or line in row `index` from the list. A document without
    /// lines left goes too, and so does a search without documents left. The row that takes
    /// its place is selected.
    pub fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).copied() else {
            return;
        };
        match row {
            Row::Run(0) | Row::File(0, _) => self.stop(cx),
            Row::Line(0, 0, l) if self.stream.is_some() => {
                let lines = &self.runs[0].files[0].lines;
                if lines.len() == 1 {
                    self.stop(cx);
                } else if l + 1 == lines.len()
                    && let Some(stream) = &mut self.stream
                    && stream.one_per_line
                {
                    stream.removed_tail = stream.removed_tail.max(Some(lines[l].line));
                }
            }
            _ => {}
        }
        match row {
            Row::Run(r) => {
                self.runs.remove(r);
            }
            Row::File(r, f) => {
                self.runs[r].files.remove(f);
            }
            Row::Line(r, f, l) => {
                let file = &mut self.runs[r].files[f];
                let line = file.lines.remove(l);
                file.hits = file.hits.saturating_sub(line.matches);
                if matches!(file.location, ResultLocation::Log { .. })
                    && file.lines.get(l).is_none_or(|row| row.line != line.line)
                    && l.checked_sub(1)
                        .is_none_or(|i| file.lines[i].line != line.line)
                {
                    file.matching_lines -= 1;
                }
                if file.lines.is_empty() {
                    self.runs[r].files.remove(f);
                }
            }
        }
        if let Row::File(r, _) | Row::Line(r, ..) = row
            && self.runs[r].files.is_empty()
        {
            self.runs.remove(r);
        }
        self.rebuild_rows();
        self.select_one((!self.rows.is_empty()).then(|| index.min(self.rows.len() - 1)));
        cx.notify();
    }

    // GPUI measures one representative at max-content width, even when offscreen.
    fn track_width(&mut self, range: Range<usize>) {
        for i in range {
            let width = match self.rows[i] {
                // Allow for the fold arrow and the remove button.
                Row::Run(r) => self.runs[r].title().width() + 5,
                Row::File(r, f) => self.runs[r].files[f].name.width() + 12,
                Row::Line(r, f, l) => {
                    let hit = &self.runs[r].files[f].lines[l];
                    let text = hit.text.as_ref();
                    let cells = if text.is_ascii() {
                        text.len()
                    } else {
                        text.width()
                    };
                    cells + 3 * text.matches('\t').count() + (hit.line + 1).ilog10() as usize + 13
                }
            };
            if width > self.widest.0 {
                self.widest = (width, i);
            }
        }
    }

    /// Folds or unfolds every search and document.
    fn fold_all(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        for run in &mut self.runs {
            run.collapsed = collapsed;
            for file in &mut run.files {
                file.collapsed = collapsed;
            }
        }
        self.rebuild_rows();
        self.select_one(None);
        cx.notify();
    }

    /// The search that row `index` belongs to, or the newest one.
    pub fn run_of(&self, index: Option<usize>) -> Option<usize> {
        match index.and_then(|index| self.rows.get(index)) {
            Some(Row::Run(r) | Row::File(r, _) | Row::Line(r, ..)) => Some(*r),
            None => (!self.runs.is_empty()).then_some(0),
        }
    }

    pub fn has_log(&self, run: usize) -> bool {
        self.runs.get(run).is_some_and(|run| {
            run.files
                .iter()
                .any(|file| matches!(file.location, ResultLocation::Log { .. }))
        })
    }

    /// Find in These Search Results: the lines of search `run` that `searcher` finds
    /// something in, with what it found, as a new search above the others named `pattern`.
    /// Returns how many matches it found; nothing is added when there are none.
    pub fn search_within(
        &mut self,
        run: usize,
        searcher: &birchpad_core::search::Searcher,
        pattern: &str,
        cx: &mut Context<Self>,
    ) -> usize {
        let Some(source) = self.runs.get(run) else {
            return 0;
        };
        let mut files = Vec::new();
        for file in &source.files {
            // A lossy log preview cannot provide offsets for a different query.
            if matches!(file.location, ResultLocation::Log { .. }) {
                continue;
            }
            let mut lines = Vec::new();
            let mut hits = 0;
            for hit in &file.lines {
                let found = searcher.find_all(&birchpad_core::Rope::from_str(&hit.text));
                let Some(first) = found.first() else {
                    continue;
                };
                hits += found.len();
                lines.push(LineHit {
                    line: hit.line,
                    text: hit.text.clone(),
                    preview_start: hit.preview_start,
                    clipped_end: None,
                    target: first.start + hit.preview_start..first.end + hit.preview_start,
                    matches: found.len(),
                    highlights: found,
                });
            }
            if !lines.is_empty() {
                files.push(FileResults::new(
                    file.location.clone(),
                    file.name.clone(),
                    lines,
                    hits,
                ));
            }
        }
        let searched = source.files.len();
        let hits = files.iter().map(|file| file.hits).sum();
        if hits > 0 {
            self.stop(cx);
            let purge = std::mem::replace(&mut self.purge, false);
            self.add(SearchRun::new(pattern, files, searched), cx);
            self.purge = purge;
        }
        hits
    }

    /// The text of the line in row `index`, without its "Line N:".
    pub fn line_text(&self, index: usize) -> Option<SharedString> {
        self.line_hit(index).map(|hit| hit.text.clone().into())
    }

    /// The displayed preview, highlights and navigation target of a result row.
    pub fn line_hit(&self, index: usize) -> Option<&LineHit> {
        match self.rows.get(index)? {
            Row::Line(r, f, l) => Some(&self.runs[*r].files[*f].lines[*l]),
            _ => None,
        }
    }

    /// The path, or untitled name, of the document in row `index` or of its line.
    pub fn path_text(&self, index: usize) -> Option<String> {
        match self.rows.get(index)? {
            Row::File(r, f) | Row::Line(r, f, _) => Some(self.runs[*r].files[*f].name.clone()),
            Row::Run(_) => None,
        }
    }

    fn select_one(&mut self, index: Option<usize>) {
        self.selected = index;
        self.anchor = index;
        self.selection.clear();
        self.selection.extend(index);
    }

    fn select_line(&mut self, index: usize, toggle: bool, range: bool) {
        if range {
            let anchor = self.anchor.or(self.selected).unwrap_or(index);
            self.anchor = Some(anchor);
            self.selection = (anchor.min(index)..=anchor.max(index))
                .filter(|&i| matches!(self.rows.get(i), Some(Row::Line(..))))
                .collect();
            self.selected = Some(index);
        } else if toggle {
            if matches!(self.rows.get(index), Some(Row::Line(..))) {
                // A previously selected heading must not become part of a line selection.
                self.selection
                    .retain(|&i| matches!(self.rows.get(i), Some(Row::Line(..))));
                if !self.selection.remove(&index) {
                    self.selection.insert(index);
                }
                self.selected = Some(index);
                self.anchor = Some(index);
            }
        } else {
            self.select_one(Some(index));
        }
    }

    /// All results, including the lines of folded files and searches. Unfold them so
    /// selection highlights correspond to exactly what will be copied.
    fn select_all(&mut self) {
        let folded = self
            .runs
            .iter()
            .any(|run| run.collapsed || run.files.iter().any(|file| file.collapsed));
        if folded {
            for run in &mut self.runs {
                run.collapsed = false;
                for file in &mut run.files {
                    file.collapsed = false;
                }
            }
            self.rebuild_rows();
        }
        self.selection = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| matches!(row, Row::Line(..)).then_some(i))
            .collect();
        self.selected = self.selection.first().copied();
        self.anchor = self.selected;
    }

    /// Copies only result text, not search headings, paths or line-number prefixes.
    /// The existing one-entry-per-match setting determines which rows exist.
    fn copy_selected_lines(&self, cx: &mut Context<Self>) {
        let mut text = String::new();
        let mut first = true;
        for &index in &self.selection {
            if let Some(Row::Line(r, f, l)) = self.rows.get(index).copied() {
                if !first {
                    text.push('\n');
                }
                first = false;
                text.push_str(&self.runs[r].files[f].lines[l].text);
            }
        }
        if !first {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn can_remove(&self) -> bool {
        self.selection.len() == 1 && self.selected.is_some_and(|i| self.selection.contains(&i))
    }

    /// The right-click menu of row `index`.
    fn context_menu(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let row = self.rows[index];
        let id = self.runs[row.run()].id;
        let line = self.line_text(index);
        let multiple = self.selection.len() > 1 && self.selection.contains(&index);
        let path = self.path_text(index);
        let (wrap, purge) = (self.wrap, self.purge);
        move |menu, _, _| {
            let act = |run: fn(&mut SearchResults, usize, &mut Context<SearchResults>)| {
                let this = this.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| {
                        if let Some(current) = this.current_index(index, row, id) {
                            run(this, current, cx);
                        }
                    })
                    .ok();
                }
            };
            let copy = |text: Option<String>| {
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    if let Some(text) = &text {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }
                }
            };
            menu.item(
                PopupMenuItem::new(t!("search-results.remove"))
                    .disabled(multiple)
                    .on_click(act(|this, index, cx| {
                        if this.selection.len() <= 1 {
                            this.remove(index, cx);
                        }
                    })),
            )
            .separator()
            .item(
                PopupMenuItem::new(t!("search-results.copy-selected-lines"))
                    .disabled(line.is_none())
                    .on_click(act(|this, _, cx| this.copy_selected_lines(cx))),
            )
            .item(
                PopupMenuItem::new(t!("search-results.copy-selected-pathname"))
                    .disabled(path.is_none())
                    .on_click(copy(path.clone())),
            )
            .separator()
            .item(
                PopupMenuItem::new(t!("search-results.open-selected-pathname"))
                    .disabled(path.is_none())
                    .on_click(act(|this, index, cx| this.open_documents(index, false, cx))),
            )
            .item(
                PopupMenuItem::new(t!("search-results.open-all"))
                    .on_click(act(|this, index, cx| this.open_documents(index, true, cx))),
            )
            .separator()
            .item(
                PopupMenuItem::new(t!("search-results.fold-all")).on_click(act(|this, _, cx| {
                    this.fold_all(true, cx);
                })),
            )
            .item(
                PopupMenuItem::new(t!("search-results.unfold-all")).on_click(act(|this, _, cx| {
                    this.fold_all(false, cx);
                })),
            )
            .separator()
            .item(
                PopupMenuItem::new(t!("search-results.wrap-long-lines"))
                    .checked(wrap)
                    .on_click(act(|this, _, cx| {
                        this.set_switches(!this.wrap, this.purge, cx)
                    })),
            )
            .item(
                PopupMenuItem::new(t!("search-results.purge-for-every-search"))
                    .checked(purge)
                    .on_click(act(|this, _, cx| {
                        this.set_switches(this.wrap, !this.purge, cx)
                    })),
            )
            .separator()
            .item(
                PopupMenuItem::new(t!("search-results.find-in-these-search-results")).on_click(
                    |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        window.dispatch_action(
                            Box::new(birchpad_ui::RunCommand::new("search.find-in-results")),
                            cx,
                        );
                    },
                ),
            )
            .item(
                PopupMenuItem::new(t!("search-results.clear-all"))
                    .on_click(act(|this, _, cx| this.clear(cx))),
            )
        }
    }

    fn rebuild_rows(&mut self) {
        self.pending_heights.set(0);
        self.reveal_wrapped = None;
        self.rows.clear();
        self.push_rows();
        self.list_state
            .reset_with_uniform_height(self.rows.len(), self.row_height);
    }

    /// The rows of the searches and documents that are not folded.
    fn push_rows(&mut self) {
        for (r, run) in self.runs.iter().enumerate() {
            self.rows.push(Row::Run(r));
            if run.collapsed {
                continue;
            }
            for (f, file) in run.files.iter().enumerate() {
                self.rows.push(Row::File(r, f));
                if file.collapsed {
                    continue;
                }
                self.rows
                    .extend((0..file.lines.len()).map(|l| Row::Line(r, f, l)));
            }
        }
        self.widest = (0, 0);
        self.track_width(0..self.rows.len());
    }

    /// Folds or unfolds a search or a document.
    fn toggle(&mut self, row: Row, cx: &mut Context<Self>) {
        match row {
            Row::Run(r) => self.runs[r].collapsed ^= true,
            Row::File(r, f) => self.runs[r].files[f].collapsed ^= true,
            Row::Line(..) => return,
        }
        self.rebuild_rows();
        self.select_one(self.rows.iter().position(|shown| *shown == row));
        cx.notify();
    }

    /// Opens the line in `row`, if it is one.
    fn open(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select_one(Some(index));
        self.scroll_to(index);
        if let Some(Row::Line(r, f, l)) = self.rows.get(index).copied() {
            let file = &self.runs[r].files[f];
            let hit = &file.lines[l];
            cx.emit(SearchResultsEvent::Open {
                location: file.location.clone(),
                line: hit.line,
                target: hit.target.clone(),
            });
        }
        cx.notify();
    }

    /// F4 / Shift+F4: the next or previous line, wrapping around. Returns false when there is
    /// none.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let lines: Vec<usize> = (0..self.rows.len())
            .filter(|&i| matches!(self.rows[i], Row::Line(..)))
            .collect();
        if lines.is_empty() {
            return false;
        }
        let next = match self.selected {
            None if forward => lines[0],
            None => lines[lines.len() - 1],
            Some(current) if forward => lines
                .iter()
                .copied()
                .find(|&i| i > current)
                .unwrap_or(lines[0]),
            Some(current) => lines
                .iter()
                .rev()
                .copied()
                .find(|&i| i < current)
                .unwrap_or(lines[lines.len() - 1]),
        };
        self.visible = true;
        self.open(next, cx);
        true
    }

    /// The visible list area in window coordinates, for scripted pointer input.
    #[cfg(feature = "test-support")]
    pub fn viewport(&self) -> Bounds<Pixels> {
        if self.wrap {
            self.list_state.viewport_bounds()
        } else {
            self.scroll.0.borrow().base_handle.bounds()
        }
    }

    /// Horizontal overflow in logical pixels after layout.
    #[cfg(feature = "test-support")]
    pub fn horizontal_range(&self) -> f32 {
        self.scroll.0.borrow().base_handle.max_offset().x.into()
    }

    #[cfg(feature = "test-support")]
    pub fn rows_text(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| match *row {
                Row::Run(r) => self.runs[r].title(),
                Row::File(r, f) => {
                    let file = &self.runs[r].files[f];
                    format!("  {} ({})", file.name, file.hits)
                }
                Row::Line(r, f, l) => {
                    let hit = &self.runs[r].files[f].lines[l];
                    format!("    Line {}: {}", hit.line + 1, hit.text)
                }
            })
            .collect()
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let key = keystroke.key.as_str();
        if modifiers == Modifiers::secondary_key(cx) {
            match key {
                "a" => self.select_all(),
                "c" => self.copy_selected_lines(cx),
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let range = modifiers
            == Modifiers {
                shift: true,
                ..Modifiers::none()
            };
        if modifiers.modified() && !(range && matches!(key, "up" | "down")) {
            return;
        }
        let last = self.rows.len().saturating_sub(1);
        match key {
            "escape" => {
                cx.stop_propagation();
                cx.emit(SearchResultsEvent::Close);
                return;
            }
            // An empty list has no row to select.
            "down" | "up" if self.rows.is_empty() => {}
            "down" | "up" => {
                let index = if key == "down" {
                    self.selected.map_or(0, |i| (i + 1).min(last))
                } else {
                    self.selected.map_or(0, |i| i.saturating_sub(1))
                };
                self.select_line(index, false, modifiers.shift);
            }
            // A focused button activates on key-up. Opening a line here would steal focus.
            "enter" if self.focus_handle.is_focused(window) => {
                if let Some(index) = self.selected
                    && let Some(row) = self.rows.get(index).copied()
                {
                    match row {
                        Row::Line(..) => self.open(index, cx),
                        row => self.toggle(row, cx),
                    }
                }
            }
            "delete" => {
                if self.can_remove()
                    && let Some(index) = self.selected
                {
                    self.remove(index, cx);
                }
            }
            _ => return,
        }
        if let Some(index) = self.selected {
            self.scroll_to(index);
        }
        cx.stop_propagation();
        cx.notify();
    }

    // A delivery can move history between drawing a row and handling the click.
    fn current_index(&self, index: usize, row: Row, id: usize) -> Option<usize> {
        if self.rows.get(index) == Some(&row) && self.runs[row.run()].id == id {
            Some(index)
        } else {
            let run = self.runs.iter().position(|run| run.id == id)?;
            self.rows
                .iter()
                .position(|candidate| *candidate == row.in_run(run))
        }
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = self.rows[index];
        let id = self.runs[row.run()].id;
        let selected = self.selection.contains(&index);
        let wrap = self.wrap;
        // A batch can replace the row under a pressed × before mouse-up.
        // Keep the pending press on the search, including its clickable parent.
        let row_id = match row {
            Row::Run(_) => ("search-run", id),
            _ => ("search-result", index),
        };
        let base = div()
            .id(row_id)
            .debug_selector(move || format!("search-result-{index}"))
            .text_size(TEXT_SIZE)
            .w_full()
            .when(!wrap, |row| {
                row.h(self.row_height)
                    .font_family(birchpad_widgets::MONOSPACE)
                    .whitespace_nowrap()
                    .overflow_hidden()
            })
            .flex()
            .when(wrap, |row| {
                row.min_h(self.row_height).flex_col().whitespace_normal()
            })
            .when(!wrap, |row| row.flex_row().items_center())
            .when(selected, |row| {
                row.bg(birchpad_widgets::theme::paint(
                    birchpad_widgets::theme::ui().selected,
                ))
            })
            // A right click selects the row its menu works on.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    let Some(index) = this.current_index(index, row, id) else {
                        return;
                    };
                    if !this.selection.contains(&index) {
                        this.select_one(Some(index));
                    } else {
                        this.selected = Some(index);
                    }
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let Some(index) = this.current_index(index, row, id) else {
                    return;
                };
                window.focus(&this.focus_handle, cx);
                let modifiers = event.modifiers();
                let toggle = modifiers.secondary(cx);
                if toggle || modifiers.shift {
                    this.select_line(index, toggle, modifiers.shift);
                    cx.notify();
                    return;
                }
                match row {
                    Row::Line(..) if event.click_count() >= 2 => this.open(index, cx),
                    Row::Line(..) => {
                        this.select_one(Some(index));
                        cx.notify();
                    }
                    _ => this.toggle(this.rows[index], cx),
                }
            }));
        let fold = |collapsed: bool| if collapsed { "▸ " } else { "▾ " };
        let menu = self.context_menu(index, cx);
        match row {
            Row::Run(r) => {
                let run = &self.runs[r];
                let heading = base
                    .pl_1()
                    .flex_row()
                    .items_center()
                    .bg(if selected {
                        birchpad_widgets::theme::paint(birchpad_widgets::theme::ui().selected)
                    } else {
                        birchpad_widgets::theme::paint(birchpad_widgets::theme::ui().heading)
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_none().w(ui_size(16.)).child(fold(run.collapsed)))
                    .child(
                        Button::new(("remove-search", id))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Close)
                            .tooltip(t!("search-results.remove"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(index) = this.current_index(index, row, id) {
                                    window.focus(&this.focus_handle, cx);
                                    this.remove(index, cx);
                                }
                            })),
                    )
                    .child(run.title());
                // The menu stays at the pointer. Keep its positional ID out of the
                // heading's parent path so reindexing cannot cancel a press on ×.
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .id(("search-result", index))
                            .context_menu(menu),
                    )
                    .child(heading)
                    .into_any_element()
            }
            Row::File(r, f) => {
                let file = &self.runs[r].files[f];
                base.pl(ui_size(16.))
                    .text_color(birchpad_widgets::theme::paint(
                        birchpad_widgets::theme::ui().line_number,
                    ))
                    .child(format!(
                        "{}{} ({})",
                        fold(file.collapsed),
                        file.name,
                        birchpad_i18n::count(file.hits, "hit", "hits")
                    ))
                    .context_menu(menu)
                    .into_any_element()
            }
            Row::Line(r, f, l) => {
                let hit = &self.runs[r].files[f].lines[l];
                let prefix = t!("search-results.line", line = hit.line + 1);
                let text = format!("{prefix}{}", hit.text.replace('\t', "    "));
                // Highlights are ordered. Walk each tab only once, even on dense rows.
                let mut tabs = hit.text.match_indices('\t').peekable();
                let mut extra = prefix.len();
                let mut display = |byte: usize| {
                    while tabs.next_if(|(at, _)| *at < byte).is_some() {
                        extra += 3;
                    }
                    byte + extra
                };
                let highlight = HighlightStyle {
                    background_color: Some(
                        birchpad_widgets::theme::paint(
                            birchpad_widgets::theme::ui().match_background,
                        )
                        .into(),
                    ),
                    font_weight: Some(FontWeight::BOLD),
                    ..HighlightStyle::default()
                };
                let highlights: Vec<(Range<usize>, HighlightStyle)> = hit
                    .highlights
                    .iter()
                    .map(|range| (display(range.start)..display(range.end), highlight))
                    .collect();
                let start = highlights.first().map(|(range, _)| range.start);
                let styled = StyledText::new(text).with_highlights(highlights);
                let layout = styled.layout().clone();
                let panel = cx.entity().downgrade();
                base.pl(LINE_INDENT)
                    .font_family(birchpad_widgets::MONOSPACE)
                    .child(styled)
                    .when(self.reveal_wrapped == Some(index), |row| {
                        row.child(
                            gpui_kit::canvas(
                                |_, _, _| {},
                                move |_, _, window, _| {
                                    let y = start
                                        .and_then(|byte| layout.position_for_index(byte))
                                        .map(|p| p.y);
                                    let panel = panel.clone();
                                    window.on_next_frame(move |_, cx| {
                                        let _ = panel.update(cx, |p, cx| {
                                            if p.reveal_wrapped != Some(index) {
                                                return;
                                            }
                                            p.reveal_wrapped = None;
                                            let bounds = p.list_state.viewport_bounds();
                                            if let Some(y) = y
                                                && (y < bounds.top()
                                                    || y + p.row_height > bounds.bottom())
                                            {
                                                p.list_state.scroll_by(
                                                    y - bounds.top() - bounds.size.height * 0.25,
                                                );
                                                cx.notify();
                                            }
                                        });
                                    });
                                },
                            )
                            .absolute()
                            .inset_0(),
                        )
                    })
                    .context_menu(menu)
                    .into_any_element()
            }
        }
    }
}

impl SearchResults {
    // Only reveal on a navigation request. Appending or repainting must not undo a drag.
    fn reveal_match(&self, window: &mut Window) {
        let scroll = self.scroll.0.borrow();
        let Some(request) = &scroll.deferred_scroll_to_item else {
            return;
        };
        let handle = &scroll.base_handle;
        let mut offset = handle.offset();
        let Some(Row::Line(r, f, l)) = self.rows.get(request.item_index).copied() else {
            offset.x = px(0.);
            handle.set_offset(offset);
            return;
        };
        let hit = &self.runs[r].files[f].lines[l];
        let Some(range) = hit.highlights.first() else {
            return;
        };
        let prefix = t!("search-results.line", line = hit.line + 1);
        let text = format!("{prefix}{}", hit.text[..range.end].replace('\t', "    "));
        let start = prefix.len() + range.start + 3 * hit.text[..range.start].matches('\t').count();
        let run = gpui_kit::TextRun {
            font: gpui_kit::font(birchpad_widgets::MONOSPACE),
            len: text.len(),
            ..Default::default()
        };
        let font_size = TEXT_SIZE.to_pixels(window.rem_size());
        let indent = LINE_INDENT.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text.into(), font_size, &[run], None);
        let left = indent + line.x_for_index(start);
        let width = handle.bounds().size.width;
        if left + offset.x < px(0.) || indent + line.width + offset.x > width {
            offset.x = (width * 0.25 - left).min(px(0.));
            handle.set_offset(offset);
        }
    }

    /// Keep the top result in view after a UI zoom change. Wrapped rows need
    /// fresh height estimates even if the panel's width did not change.
    fn update_row_height(&mut self, window: &Window) {
        let mut height = ui_size(ROW_HEIGHT).to_pixels(window.rem_size());
        if !self.wrap {
            // The uniform list repeats the measured height of one row.
            height = window.pixel_snap(height);
        }
        if height == self.row_height {
            return;
        }
        let ratio = height / self.row_height;
        self.row_height = height;
        if self.wrap {
            let mut top = self.list_state.logical_scroll_top();
            top.offset_in_item *= ratio;
            self.pending_heights.set(0);
            self.list_state
                .reset_with_uniform_height(self.rows.len(), height);
            self.list_state.scroll_to(top);
        } else {
            let handle = &self.scroll.0.borrow().base_handle;
            handle.set_offset(handle.offset() * ratio);
        }
    }
}

impl Render for SearchResults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_row_height(window);
        if !self.wrap {
            self.reveal_match(window);
        }
        let header = bar(BarColors::surface(), Line::Under)
            .gap_2()
            .px_2()
            .h(ui_size(28.))
            .child(div().flex_1().child(t!("search-results.search-results")))
            .when(self.running(), |header| {
                header.child(
                    Button::new("stop-results")
                        .small()
                        .ghost()
                        .label(t!("find.stop"))
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                )
            })
            .child(
                Button::new("clear-results")
                    .small()
                    .ghost()
                    .label(t!("search-results.clear"))
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            )
            .child(
                Button::new("close-results")
                    .small()
                    .ghost()
                    .icon(IconName::Close)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchResultsEvent::Close))),
            );
        let list = if self.wrap {
            list(
                self.list_state.clone(),
                cx.processor(|this, index: usize, _, cx| {
                    this.render_row(index, cx).into_any_element()
                }),
            )
            .flex_1()
            .text_size(TEXT_SIZE)
            .into_any_element()
        } else {
            uniform_list(
                "search-results-list",
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range
                        .map(|index| this.render_row(index, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .with_horizontal_sizing_behavior(gpui_kit::ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(Some(self.widest.1))
            .flex_1()
            .text_size(TEXT_SIZE)
            .into_any_element()
        };
        let gutter = px(14.);
        let bottom = if self.wrap { px(0.) } else { gutter };
        div()
            .id("search-results")
            .key_context("SearchResults")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(birchpad_widgets::theme::paint(
                birchpad_widgets::theme::ui().background,
            ))
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .pr(gutter)
                    .pb(bottom)
                    .child(list)
                    .when(self.wrap, |d| {
                        // GPUI discards even initial size hints on the first layout and
                        // on width changes. Restore them after list prepaint.
                        let state = self.list_state.clone();
                        let pending = self.pending_heights.clone();
                        let row_height = self.row_height;
                        let rows = self.wrapped_rows();
                        let width = state.viewport_bounds().size.width;
                        d.child(
                            gpui_kit::canvas(
                                move |_, _, _| {
                                    if state.viewport_bounds().size.width != width {
                                        pending.set(0);
                                        state.clone().with_uniform_item_height(row_height);
                                    }
                                },
                                move |bounds, _, window, _| {
                                    // GPUI's wheel handler reads the list's own heights.
                                    // Apply hints before it scrolls, without revisiting
                                    // every row on each background delivery.
                                    window.on_mouse_event(
                                        move |event: &gpui_kit::ScrollEvent, phase, _, _| {
                                            if phase == gpui_kit::DispatchPhase::Capture
                                                && bounds.contains(&event.position)
                                            {
                                                rows.resolve_pending();
                                            }
                                        },
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        )
                    })
                    // Each track must match its viewport exactly for dragging to the end.
                    .when(!self.wrap, |d| {
                        d.child(
                            div().absolute().inset_0().right(gutter).top(gutter).child(
                                Scrollbar::horizontal(&self.scroll)
                                    .id("result-horizontal")
                                    .mode(ScrollbarMode::Always)
                                    .viewport_from_layout(),
                            ),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .bottom(bottom)
                            .left(gutter)
                            .child(
                                (if self.wrap {
                                    Scrollbar::vertical(&self.wrapped_rows())
                                } else {
                                    Scrollbar::vertical(&self.scroll)
                                })
                                .id("result-scrollbars")
                                .mode(ScrollbarMode::Always)
                                .viewport_from_layout(),
                            ),
                    ),
            )
    }
}
