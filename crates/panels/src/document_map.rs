//! Document Map, as Notepad++'s (View > Document Map): the whole document in miniature, with
//! the part the view shows framed.
//!
//! Each line is a strip three pixels high in which every run of characters is a bar in its
//! syntax color, a pixel and a half per column; whitespace is left blank. A map longer than
//! the panel scrolls along with the view, so that the frame keeps the same share of the way
//! down. A click outside the frame centers that place; dragging holds the original point of
//! the frame under the pointer. The mouse wheel scrolls the view; resting over a row previews
//! nearby source lines without moving the editor.

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use birchpad_core::motion::{line_count, line_range};
use birchpad_core::{RevisionId, Rope};
use birchpad_view::cells_at;
use gpui_kit::{
    Anchor, App, Bounds, Context, DispatchPhase, Entity, EntityId, FocusHandle, Focusable,
    FontStyle, FontWeight, HighlightStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, ScrollEvent, StyledText, Task, Window, anchored, canvas, deferred, div, fill, point,
    prelude::*, px, rgb, rgba, size,
};

use crate::FollowView;
use crate::Host;
use birchpad_editor::EditorView;
use birchpad_editor::theme;

/// Height of a line on the map.
pub const LINE_HEIGHT: f32 = 3.;
/// Height of a line's bars.
const BAR_HEIGHT: f32 = 2.;
/// Width of a column.
const COLUMN_WIDTH: f32 = 1.5;
const PREVIEW_DELAY: Duration = Duration::from_millis(100);
const PREVIEW_CONTEXT: usize = 2;
const PREVIEW_BYTES: usize = 400;

fn drawn_rows(height: Pixels) -> usize {
    (f32::from(height) / LINE_HEIGHT).floor().max(1.) as usize
}

/// The map always indexes physical source lines, irrespective of how they wrap in the editor.
fn source_line_at(y: Pixels, bounds: Bounds<Pixels>, first: usize) -> usize {
    let row = (f32::from(y - bounds.top()) / LINE_HEIGHT).max(0.) as usize;
    first.saturating_add(row)
}
/// The first document line the map shows: 0 while the whole document fits, else so that the
/// frame of the `visible` lines sits as far down the map as they sit in the document.
pub fn first_map_line(total: usize, visible: Range<usize>, map_lines: usize) -> usize {
    if total <= map_lines {
        return 0;
    }
    let scrollable = total - map_lines;
    let shown = visible.end.saturating_sub(visible.start).min(total);
    let movable = total.saturating_sub(shown);
    if movable == 0 {
        return 0;
    }
    (visible.start.min(movable) * scrollable / movable).min(scrollable)
}

/// The bars of one line: runs of columns that are not whitespace, each with the color of the
/// highlight over it (`spans`: byte ranges in the line, sorted), up to `max_columns`.
pub fn line_bars(
    line: &str,
    spans: &[(Range<usize>, u32)],
    tab_width: usize,
    max_columns: usize,
) -> Vec<(Range<usize>, u32)> {
    let mut bars: Vec<(Range<usize>, u32)> = Vec::new();
    let mut column = 0;
    let mut span = 0;
    for (offset, ch) in line.char_indices() {
        if column >= max_columns {
            break;
        }
        let width = cells_at(ch, column, tab_width);
        if !ch.is_whitespace() {
            while span < spans.len() && spans[span].0.end <= offset {
                span += 1;
            }
            let color = spans
                .get(span)
                .filter(|(range, _)| range.start <= offset)
                .map_or(theme_text(), |(_, color)| *color);
            let end = (column + width).min(max_columns);
            match bars.last_mut() {
                Some((last, last_color)) if last.end == column && *last_color == color => {
                    last.end = end;
                }
                _ => bars.push((column..end, color)),
            }
        }
        column += width;
    }
    bars
}

fn theme_text() -> u32 {
    theme::editor().text.to_rgb()
}

/// What the map draws for one frame.
struct MapPaint {
    first: usize,
    lines: Vec<Vec<(Range<usize>, u32)>>,
    /// The view's lines, as rows of the map from `first`.
    frame: Range<usize>,
    visible: Range<usize>,
    total: usize,
}

struct PreviewTarget {
    view: EntityId,
    revision: RevisionId,
    visible: Option<Range<usize>>,
    line: usize,
}

impl PreviewTarget {
    fn same_viewport(&self, next: &Self) -> bool {
        self.view == next.view && self.revision == next.revision && self.visible == next.visible
    }

    fn still_matches(&self, view: &Entity<EditorView>, cx: &App) -> bool {
        let editor = view.read(cx);
        self.view == view.entity_id()
            && self.visible == editor.visible_lines()
            && self.revision == editor.buffer.read(cx).doc().revision()
    }
}

struct MapDrag {
    view: EntityId,
    /// The viewport and map keep moving during the drag. Resolve each pointer position relative
    /// to the same grab point so moving the map never moves the target of an ongoing gesture.
    origin_y: Pixels,
    origin_line: usize,
    lines_per_pixel: f64,
    last_line: usize,
}

impl MapDrag {
    fn line_at(&self, y: Pixels) -> usize {
        let delta = f64::from(f32::from(y - self.origin_y));
        (self.origin_line as f64 + delta * self.lines_per_pixel).round() as usize
    }
}

pub struct DocumentMap {
    host: Rc<dyn Host>,
    follow: FollowView,
    /// Where the map was drawn, and the first line it showed.
    pub drawn: Option<(Bounds<Pixels>, usize)>,
    drag: Option<MapDrag>,
    rendered: Option<(EntityId, Range<usize>, usize)>,
    focus_handle: FocusHandle,
    hover: Option<PreviewTarget>,
    preview_ready: bool,
    hover_timer: Task<()>,
}

impl Focusable for DocumentMap {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DocumentMap {
    pub fn new(host: Rc<dyn Host>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            host,
            follow: FollowView::default(),
            drawn: None,
            drag: None,
            rendered: None,
            focus_handle: cx.focus_handle(),
            hover: None,
            preview_ready: false,
            hover_timer: Task::ready(()),
        }
    }

    /// The active view, or the tab the document peeker shows here.
    fn active_view(&self, cx: &App) -> Option<Entity<EditorView>> {
        self.host.peeked(cx).or_else(|| self.host.active_view(cx))
    }

    /// The map of `view` for a panel `height` high.
    fn paint_data(view: &Entity<EditorView>, height: Pixels, width: Pixels, cx: &App) -> MapPaint {
        let view = view.read(cx);
        let buffer = view.buffer.read(cx);
        let text: &Rope = buffer.doc().text();
        let total = line_count(text);
        let visible = view.visible_lines().unwrap_or(0..1);
        let map_lines = drawn_rows(height);
        let first = first_map_line(total, visible.clone(), map_lines);
        let last = (first + map_lines).min(total);
        let max_columns = (f32::from(width) / COLUMN_WIDTH).ceil() as usize;
        let tab_width = view.tab_width();
        let start = line_range(text, first).start;
        let end = line_range(text, last.saturating_sub(1).max(first)).end;
        let language = buffer.syntax().map(|syntax| syntax.language().id);
        let highlights = buffer
            .syntax()
            .map(|syntax| syntax.highlights(text, start..end))
            .unwrap_or_default();
        let mut next = 0;
        let lines = (first..last)
            .map(|line| {
                let bounds = line_range(text, line);
                // Enough bytes for the columns shown: a column is at most a byte or a tab.
                let cut =
                    text.floor_char_boundary((bounds.start + max_columns * 4).min(bounds.end));
                let content = text.slice(bounds.start..cut).to_string();
                while next < highlights.len() && highlights[next].0.end <= bounds.start {
                    next += 1;
                }
                let spans: Vec<(Range<usize>, u32)> = highlights[next..]
                    .iter()
                    .take_while(|(range, _)| range.start < cut)
                    .filter_map(|(range, highlight)| {
                        let color = theme::syntax_style(language, *highlight)?.color? >> 8;
                        Some((
                            range.start.max(bounds.start) - bounds.start
                                ..range.end.min(cut) - bounds.start,
                            color,
                        ))
                    })
                    .collect();
                line_bars(&content, &spans, tab_width, max_columns)
            })
            .collect();
        MapPaint {
            first,
            lines,
            frame: visible.start.saturating_sub(first)..visible.end.saturating_sub(first),
            visible,
            total,
        }
    }

    fn clear_preview(&mut self, cx: &mut Context<Self>) {
        if self.hover.take().is_some() {
            self.hover_timer = Task::ready(());
        }
        if std::mem::take(&mut self.preview_ready) {
            cx.notify();
        }
    }

    fn preview_target(&self, event: &MouseMoveEvent, cx: &App) -> Option<PreviewTarget> {
        if self.drag.is_some() || event.pressed_button.is_some() {
            return None;
        }
        let (bounds, first) = self.drawn?;
        let (painted, visible, total) = self.rendered.as_ref()?;
        let view = self.active_view(cx)?;
        let editor = view.read(cx);
        let current = editor.visible_lines();
        if *painted != view.entity_id()
            || current.clone().unwrap_or(0..1) != *visible
            || !bounds.contains(&event.position)
        {
            return None;
        }
        let line = source_line_at(event.position.y, bounds, first);
        if line >= (*total).min(first.saturating_add(drawn_rows(bounds.size.height))) {
            return None;
        }
        Some(PreviewTarget {
            view: *painted,
            revision: editor.buffer.read(cx).doc().revision(),
            visible: current,
            line,
        })
    }

    fn schedule_preview(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(next) = self.preview_target(event, cx) else {
            self.clear_preview(cx);
            return;
        };
        if let Some(current) = &mut self.hover
            && current.same_viewport(&next)
        {
            if current.line != next.line {
                current.line = next.line;
                if self.preview_ready {
                    cx.notify();
                }
            }
            return;
        }

        // Wait only on entry into a new hover. The pointer can change lines while
        // waiting, and a visible preview follows it without closing or restarting.
        self.clear_preview(cx);
        self.hover = Some(next);
        self.hover_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(hover) = &this.hover
                    && this
                        .active_view(cx)
                        .is_some_and(|view| hover.still_matches(&view, cx))
                {
                    this.preview_ready = true;
                    cx.notify();
                }
            });
        });
    }

    fn render_preview(
        &self,
        view: &Entity<EditorView>,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let hover = self.hover.as_ref().filter(|_| self.preview_ready)?;
        if !hover.still_matches(view, cx) {
            return None;
        }
        let (bounds, first) = self.drawn?;
        let width = px(340.).min(bounds.left() - px(16.));
        if width < px(100.) {
            return None;
        }
        let editor = view.read(cx);
        let buffer = editor.buffer.read(cx);
        let text = buffer.doc().text();
        let total = line_count(text);
        if hover.line < first
            || hover.line >= total.min(first.saturating_add(drawn_rows(bounds.size.height)))
        {
            return None;
        }
        let start = hover.line.saturating_sub(PREVIEW_CONTEXT);
        let end = (hover.line + PREVIEW_CONTEXT + 1).min(total);
        let language = buffer.syntax().map(|syntax| syntax.language().id);
        let colors = theme::editor();
        let ui = theme::ui();
        let last = line_range(text, end - 1);
        let last_preview_end = text.floor_char_boundary((last.start + PREVIEW_BYTES).min(last.end));
        let highlights = buffer
            .syntax()
            .map(|syntax| syntax.highlights(text, line_range(text, start).start..last_preview_end))
            .unwrap_or_default();
        let rows = (start..end).map(|line| {
            let range = line_range(text, line);
            let stop = text.floor_char_boundary((range.start + PREVIEW_BYTES).min(range.end));
            let mut shown = text.slice(range.start..stop).to_string().replace('\t', " ");
            if stop < range.end {
                shown.push('…');
            }
            let highlights = highlights
                .iter()
                .skip_while(|(span, _)| span.end <= range.start)
                .take_while(|(span, _)| span.start < stop)
                .filter_map(|(span, highlight)| {
                    let start = span.start.max(range.start);
                    let end = span.end.min(stop);
                    if start >= end {
                        return None;
                    }
                    let style = theme::syntax_style(language, *highlight)?;
                    Some((
                        start - range.start..end - range.start,
                        HighlightStyle {
                            color: style.color.map(|color| rgba(color).into()),
                            font_weight: style.bold.then_some(FontWeight::BOLD),
                            font_style: style.italic.then_some(FontStyle::Italic),
                            ..Default::default()
                        },
                    ))
                });
            let row = div()
                .flex()
                .gap_2()
                .px_1()
                .min_w_0()
                .line_height(px(17.))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(48.))
                        .text_right()
                        .text_color(theme::paint(ui.muted))
                        .child((line + 1).to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_ellipsis()
                        .child(StyledText::new(shown).with_highlights(highlights)),
                );
            if line == hover.line {
                row.debug_selector(move || format!("document-map-preview-line-{}", line + 1))
                    .bg(theme::paint(ui.accent.with_alpha(0x22)))
            } else {
                row
            }
        });
        let y = bounds.top() + px((hover.line - first) as f32 * LINE_HEIGHT);
        Some(deferred(
            anchored()
                .anchor(Anchor::TopRight)
                .position(point(bounds.left() - px(8.), y))
                .snap_to_window()
                .child(
                    div()
                        .debug_selector(|| "document-map-preview".into())
                        .w(width)
                        .overflow_hidden()
                        .bg(theme::paint(colors.background))
                        .border_1()
                        .border_color(theme::paint(ui.border))
                        .rounded(px(4.))
                        .shadow_md()
                        .py_1()
                        .text_size(px(12.))
                        .font_family(birchpad_widgets::MONOSPACE)
                        .text_color(theme::paint(colors.text))
                        .children(rows),
                ),
        ))
    }

    fn begin_drag(&mut self, y: Pixels, cx: &mut Context<Self>) {
        self.drag = None;
        self.clear_preview(cx);
        let (Some((bounds, first)), Some((painted, visible, total)), Some(view)) =
            (self.drawn, &self.rendered, self.active_view(cx))
        else {
            return;
        };
        if *painted != view.entity_id() {
            return;
        }
        let line = source_line_at(y, bounds, first);
        let shown = visible.len().min(*total);
        let origin_line = if visible.contains(&line) {
            // Grabbing the frame must not recenter the editor on mouse-down.
            visible.start
        } else {
            let target = line.saturating_sub(shown / 2).min(total.saturating_sub(1));
            view.update(cx, |view, cx| view.scroll_to_line(target, cx));
            target
        };

        // For long documents the map scrolls too, compressing frame travel. Use the inverse
        // of that scale rather than looking up a different map row on every move.
        let map_lines = drawn_rows(bounds.size.height);
        let travel = (*total).min(map_lines).saturating_sub(shown);
        let row_height = f64::from(LINE_HEIGHT);
        let lines_per_pixel = if travel > 0 {
            total.saturating_sub(shown) as f64 / (travel as f64 * row_height)
        } else {
            1. / row_height
        };
        self.drag = Some(MapDrag {
            view: view.entity_id(),
            origin_y: y,
            origin_line,
            lines_per_pixel,
            last_line: origin_line,
        });
    }

    fn move_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut drag) = self.drag.take() else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            return false;
        }
        let Some(view) = self
            .active_view(cx)
            .filter(|view| view.entity_id() == drag.view)
        else {
            return false;
        };
        if let Some((bounds, _)) = self.drawn {
            let total = line_count(view.read(cx).buffer.read(cx).doc().text());
            let last = total.saturating_sub(1);
            let y = event.position.y;
            let target = if y < bounds.top() {
                0
            } else if y >= bounds.bottom() {
                last
            } else {
                drag.line_at(y).min(last)
            };
            // Multiple motion events may point to the same line. Don't redraw on each of them.
            if target != drag.last_line {
                view.update(cx, |view, cx| view.scroll_to_line(target, cx));
                drag.last_line = target;
            }
        }
        self.drag = Some(drag);
        true
    }
}

impl Render for DocumentMap {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.active_view(cx);
        self.follow.follow(view.as_ref(), cx);
        if self.hover.as_ref().is_some_and(|hover| {
            let at = window.mouse_position();
            !view
                .as_ref()
                .is_some_and(|view| hover.still_matches(view, cx))
                || !self.drawn.is_some_and(|(bounds, first)| {
                    bounds.contains(&at) && source_line_at(at.y, bounds, first) == hover.line
                })
        }) {
            self.clear_preview(cx);
        }
        let Some(view) = view else {
            self.drag = None;
            self.drawn = None;
            self.rendered = None;
            return div()
                .p_2()
                .text_color(theme::paint(theme::ui().muted))
                .child(t!("panels.document-map.no-document"))
                .into_any_element();
        };
        let this = cx.entity().downgrade();
        let painted = view.clone();
        let drag_target = this.clone();
        let preview = self.render_preview(&view, cx);
        div()
            .id("document-map")
            .debug_selector(|| "document-map".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .bg(theme::paint(theme::editor().background))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.begin_drag(event.position.y, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.schedule_preview(event, cx);
            }))
            .on_mouse_exit(cx.listener(|this, _, _, cx| this.clear_preview(cx)))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                this.clear_preview(cx);
                let line_height = window.line_height();
                let rows = -f64::from(event.delta.pixel_delta(line_height).y / line_height);
                view.update(cx, |view, cx| view.scroll_by(rows, px(0.), cx));
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let data =
                            Self::paint_data(&painted, bounds.size.height, bounds.size.width, cx);
                        this.update(cx, |this, cx| {
                            let drawn = (bounds, data.first);
                            let rendered = (painted.entity_id(), data.visible.clone(), data.total);
                            if this.drawn != Some(drawn)
                                || this.rendered.as_ref() != Some(&rendered)
                            {
                                this.clear_preview(cx);
                            }
                            this.drawn = Some(drawn);
                            this.rendered = Some(rendered);
                        })
                        .ok();
                        data
                    },
                    move |bounds, data, window, _| {
                        // A drag started on the map continues if the pointer leaves the panel.
                        window.on_mouse_event({
                            let target = drag_target.clone();
                            move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture
                                    && target
                                        .update(cx, |this, cx| {
                                            // A move over the editor can be intercepted by its
                                            // hitbox before a regular hover-exit is delivered.
                                            if this.hover.is_some()
                                                && !bounds.contains(&event.position)
                                            {
                                                this.clear_preview(cx);
                                            }
                                            this.move_drag(event, cx)
                                        })
                                        .unwrap_or(false)
                                {
                                    cx.stop_propagation();
                                }
                            }
                        });
                        for (row, bars) in data.lines.iter().enumerate() {
                            let y = bounds.top() + px(row as f32 * LINE_HEIGHT);
                            for (columns, color) in bars {
                                let x = bounds.left() + px(columns.start as f32 * COLUMN_WIDTH);
                                let width = px(columns.len() as f32 * COLUMN_WIDTH);
                                let color: Hsla = rgb(*color).into();
                                window.paint_quad(fill(
                                    Bounds::new(point(x, y), size(width, px(BAR_HEIGHT))),
                                    color.opacity(0.75),
                                ));
                            }
                        }
                        let top = bounds.top() + px(data.frame.start as f32 * LINE_HEIGHT);
                        let height = px(data.frame.len().max(1) as f32 * LINE_HEIGHT);
                        let frame =
                            Bounds::new(point(bounds.left(), top), size(bounds.size.width, height));
                        window.paint_quad(
                            fill(frame, theme::paint(theme::ui().accent.with_alpha(0x22)))
                                .border_widths(px(1.))
                                .border_color(theme::paint(theme::ui().accent.with_alpha(0x88))),
                        );
                    },
                )
                .size_full(),
            )
            .children(preview)
            .into_any_element()
    }
}
