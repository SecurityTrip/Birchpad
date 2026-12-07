//! Clickable overview beside the Document Map. Unlike the syntax miniature, its scale
//! stays anchored to the entire file when the editor or the miniature scrolls.

use std::{ops::Range, rc::Rc};

use birchpad_core::motion::{LINE_TYPE, line_count, line_of};
use birchpad_core::{LineMarkers, RangeSet, RevisionId, Rope};
use birchpad_editor::buffer::BufferEvent;
use birchpad_editor::{DiagnosticLevel, Diagnostics, EditorHooks, EditorView, theme};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, Context, Entity, EntityId, MouseButton, ScrollEvent, Subscription, Window, div,
    prelude::*, px, relative,
};

use crate::Host;

/// At most this many hit targets per category, even for millions of lines.
pub const MAX_ROWS: usize = 96;
const LANES: usize = 3;
const LANE_WIDTH: f32 = 6.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    Search,
    Bookmark,
    Error,
    Warning,
}

impl MarkKind {
    fn lane(self) -> usize {
        match self {
            Self::Search => 0,
            Self::Bookmark => 1,
            Self::Error | Self::Warning => 2,
        }
    }

    fn diagnostic_level(self) -> Option<DiagnosticLevel> {
        match self {
            Self::Error => Some(DiagnosticLevel::Error),
            Self::Warning => Some(DiagnosticLevel::Warning),
            Self::Search | Self::Bookmark => None,
        }
    }

    fn label(self, line: usize) -> String {
        match self {
            Self::Search => t!("panels.map-marks.search", line = line),
            Self::Bookmark => t!("panels.map-marks.bookmark", line = line),
            Self::Error => t!("panels.map-marks.error", line = line),
            Self::Warning => t!("panels.map-marks.warning", line = line),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewMark {
    pub row: usize,
    /// Zero-based document line, not a row of the folded or wrapped editor.
    pub line: usize,
    pub kind: MarkKind,
    /// Position to reveal, or the exact selection for a search match.
    pub target: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    pub rows: usize,
    pub marks: Vec<OverviewMark>,
}

/// One target per lane and band. Neighbors merged into a band keep their first marker,
/// except that an error always takes priority over a warning in the same band.
pub fn overview(
    text: &Rope,
    search: &[&RangeSet<()>],
    bookmarks: &LineMarkers,
    diagnostics: &[(Range<usize>, DiagnosticLevel)],
) -> Overview {
    let total = line_count(text);
    let rows = total.min(MAX_ROWS);
    let mut slots: Vec<Option<OverviewMark>> = vec![None; rows * LANES];
    let row_at = |line: usize| (line as u128 * rows as u128 / total as u128) as usize;
    let mut place = |row: usize, kind: MarkKind, target: Range<usize>| {
        let item = &mut slots[row * LANES + kind.lane()];
        if item.as_ref().is_none_or(|old| {
            (kind == MarkKind::Error && old.kind != MarkKind::Error)
                || (kind == old.kind && target.start < old.target.start)
        }) {
            *item = Some(OverviewMark {
                row,
                line: line_of(text, target.start),
                kind,
                target,
            });
        }
    };

    if search.iter().any(|set| !set.is_empty()) {
        // Find a representative by binary search in each band, rather than visiting every
        // match (Highlight All can contain hundreds of thousands of ranges).
        let line_at = |row: usize| (row as u128 * total as u128).div_ceil(rows as u128) as usize;
        let byte_at = |row: usize| {
            let line = line_at(row);
            if line == total {
                text.len()
            } else {
                text.line_to_byte_idx(line, LINE_TYPE)
            }
        };
        for row in 0..rows {
            let span = byte_at(row)..byte_at(row + 1);
            let hit = search
                .iter()
                .filter_map(|set| {
                    set.overlapping(span.clone())
                        .map(|(range, ())| range)
                        .find(|range| {
                            range.start >= span.start
                                && range.start < span.end
                                && range.end <= text.len()
                                && text.is_char_boundary(range.start)
                                && text.is_char_boundary(range.end)
                        })
                })
                .min_by_key(|range| range.start);
            if let Some(hit) = hit {
                place(row, MarkKind::Search, hit);
            }
        }
    }

    for line in bookmarks.lines(text) {
        let start = text.line_to_byte_idx(line, LINE_TYPE);
        place(row_at(line), MarkKind::Bookmark, start..start);
    }
    for (range, level) in diagnostics {
        let kind = match level {
            DiagnosticLevel::Error => MarkKind::Error,
            DiagnosticLevel::Warning => MarkKind::Warning,
            DiagnosticLevel::Information | DiagnosticLevel::Hint => continue,
        };
        // A server can report positions obsolete after an edit. Do not select invalid bytes.
        if range.start > text.len() || !text.is_char_boundary(range.start) {
            continue;
        }
        let start = range.start;
        place(row_at(line_of(text, start)), kind, start..start);
    }

    Overview {
        rows,
        marks: slots.into_iter().flatten().collect(),
    }
}

/// Keep server text plain, single-line and short. Discard invisible controls including
/// directional overrides so a diagnostic cannot reorder the surrounding tooltip text.
pub fn short_diagnostic(message: &str) -> String {
    const LIMIT: usize = 300;
    let mut output = String::new();
    let mut length = 0;
    let mut space = false;
    for ch in message.chars().take(4 * LIMIT) {
        if ch.is_whitespace() {
            space = !output.is_empty();
            continue;
        }
        if ch.is_control()
            || matches!(
                ch,
                '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                    | '\u{fff9}'..='\u{fffb}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}'
            )
        {
            continue;
        }
        if length + usize::from(space) >= LIMIT {
            if length == LIMIT {
                output.pop();
            }
            output.push('…');
            break;
        }
        if space {
            output.push(' ');
            space = false;
            length += 1;
        }
        output.push(ch);
        length += 1;
    }
    output
}

struct CachedOverview {
    revision: RevisionId,
    diagnostics: Diagnostics,
    overview: Overview,
}

/// The full-file overview stripe next to a syntax miniature with the same host.
pub struct DocumentMapMarks {
    host: Rc<dyn Host>,
    buffer: Option<(EntityId, Subscription)>,
    cached: Option<CachedOverview>,
}

impl DocumentMapMarks {
    pub fn new(host: Rc<dyn Host>, _: &mut Context<Self>) -> Self {
        Self {
            host,
            buffer: None,
            cached: None,
        }
    }

    fn active_view(&self, cx: &App) -> Option<Entity<EditorView>> {
        self.host.peeked(cx).or_else(|| self.host.active_view(cx))
    }

    fn jump(
        &self,
        id: EntityId,
        revision: RevisionId,
        target: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.active_view(cx).filter(|view| view.entity_id() == id) else {
            return;
        };
        let doc = view.read(cx).buffer.read(cx).doc();
        let text = doc.text();
        if doc.revision() != revision
            || self.cached.is_none()
            || target.end > text.len()
            || !text.is_char_boundary(target.start)
            || !text.is_char_boundary(target.end)
        {
            return;
        }
        self.host.activate(&view, window, cx);
        view.update(cx, |view, cx| view.select_range(target, cx));
    }
}

impl Render for DocumentMapMarks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.active_view(cx) else {
            self.buffer = None;
            self.cached = None;
            return div().into_any_element();
        };
        let buffer = view.read(cx).buffer.clone();
        let id = buffer.entity_id();
        if self.buffer.as_ref().map(|(id, _)| *id) != Some(id) {
            self.cached = None;
            // Document marks can change without changing the text's revision.
            let subscription = cx.subscribe(&buffer, |this, _, event, cx| {
                if matches!(
                    event,
                    BufferEvent::Edited { .. }
                        | BufferEvent::Reloaded { .. }
                        | BufferEvent::MarksChanged
                ) {
                    this.cached = None;
                    cx.notify();
                }
            });
            self.buffer = Some((id, subscription));
        }
        let buffer = buffer.read(cx);
        let revision = buffer.doc().revision();
        let diagnostics = (EditorHooks::get(cx).diagnostics)(id, cx);
        if self.cached.as_ref().is_none_or(|cached| {
            cached.revision != revision
                || !(Rc::ptr_eq(&cached.diagnostics, &diagnostics)
                    || (cached.diagnostics.is_empty() && diagnostics.is_empty()))
        }) {
            let marks = buffer.marks();
            let overview = overview(
                buffer.doc().text(),
                &[&marks.found, &marks.incremental],
                &marks.bookmarks,
                &diagnostics,
            );
            self.cached = Some(CachedOverview {
                revision,
                diagnostics,
                overview,
            });
        }
        let map = &self.cached.as_ref().expect("overview cached").overview;
        let editor = theme::editor();
        let view = view.entity_id();
        div()
            .id("document-map-overview")
            .debug_selector(|| "document-map-overview".into())
            .relative()
            .h_full()
            .w(px(LANE_WIDTH * LANES as f32 + 1.))
            .flex_shrink_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(theme::paint(theme::ui().border))
            .bg(theme::paint(editor.background))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                if let Some(view) = this.active_view(cx) {
                    let line_height = window.line_height();
                    let rows = -f64::from(event.delta.pixel_delta(line_height).y / line_height);
                    view.update(cx, |view, cx| view.scroll_by(rows, px(0.), cx));
                }
            }))
            .children(map.marks.iter().map(|mark| {
                let lane = mark.kind.lane();
                let color = match mark.kind {
                    MarkKind::Search => editor.find_mark.with_alpha(0xff),
                    MarkKind::Bookmark => editor.bookmark,
                    MarkKind::Error => editor.diagnostic_error,
                    MarkKind::Warning => editor.diagnostic_warning,
                };
                let label = mark.kind.label(mark.line + 1);
                let level = mark.kind.diagnostic_level();
                let at = mark.target.start;
                let host = Rc::clone(&self.host);
                let target = mark.target.clone();
                let selector = format!("document-map-mark-{lane}-{}", mark.line);
                div()
                    .id(selector.clone())
                    .debug_selector(move || selector.clone())
                    .absolute()
                    .top(relative(mark.row as f32 / map.rows as f32))
                    .left(px(lane as f32 * LANE_WIDTH))
                    .w(px(LANE_WIDTH))
                    .h(relative(1. / map.rows as f32))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(LANE_WIDTH - 1.))
                            .h(px(3.))
                            .max_h(relative(1.))
                            .bg(theme::paint(color)),
                    )
                    .tooltip(move |window, cx| {
                        let description = level
                            .and_then(|level| host.diagnostic_message(id, at, level, cx))
                            .map(|message| short_diagnostic(&message))
                            .filter(|message| !message.is_empty());
                        let label = description.map_or_else(
                            || label.clone(),
                            |description| format!("{label}\n{description}"),
                        );
                        Tooltip::new(label).build(window, cx)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.jump(view, revision, target.clone(), window, cx);
                        }),
                    )
            }))
            .into_any_element()
    }
}
