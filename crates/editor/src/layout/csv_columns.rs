//! CSV field boundaries in editor coordinates, without changing the displayed text.
//!
//! The index is cached by revision. Visible rows binary-search it; a cursor blink,
//! scroll, or theme change therefore does not reparse the document.

use std::ops::Range;

use birchpad_core::{RevisionId, Rope};
use birchpad_theme::Color;
use birchpad_tools::csv::{Delimiter, detect_delimiter};
use gpui_kit::{App, Bounds, EntityId, Pixels, point};

use super::Layout;
use crate::{EditorView, theme};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_SPANS: usize = 65_536;
const MAX_FRAME_SPANS: usize = 4_096;
const PALETTE: [u32; 4] = [0x35b994, 0x6593d9, 0xcf9d51, 0xab80cf];

#[derive(Debug, PartialEq, Eq)]
struct Span {
    bytes: Range<usize>,
    column: usize,
    separator: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Csv,
    Tsv,
}

pub(crate) struct Cache {
    key: (EntityId, RevisionId, Format),
    spans: Vec<Span>,
}

impl EditorView {
    pub(super) fn csv_column_bounds(
        &mut self,
        layout: &Layout,
        text: &Rope,
        enabled: bool,
        cx: &App,
    ) -> Vec<(Bounds<Pixels>, Color)> {
        if !enabled || text.len() > MAX_BYTES {
            self.csv_columns = None;
            return Vec::new();
        }
        let buffer = self.buffer.read(cx);
        let extension = buffer.path().and_then(|path| path.extension()?.to_str());
        let format = match extension {
            Some(ext) if ext.eq_ignore_ascii_case("csv") => Format::Csv,
            Some(ext) if ext.eq_ignore_ascii_case("tsv") => Format::Tsv,
            _ => {
                self.csv_columns = None;
                return Vec::new();
            }
        };
        let key = (self.buffer.entity_id(), buffer.doc().revision(), format);
        if self
            .csv_columns
            .as_ref()
            .is_none_or(|cache| cache.key != key)
        {
            let text: std::borrow::Cow<'_, str> = text.into();
            let delimiter = match format {
                Format::Csv => detect_delimiter(&text),
                Format::Tsv => Delimiter::Tab,
            };
            self.csv_columns = Some(Cache {
                key,
                spans: index(&text, delimiter).unwrap_or_default(),
            });
        }
        let Some(cache) = &self.csv_columns else {
            return Vec::new();
        };
        let dark = theme::editor().background.is_dark();
        let mut result = Vec::new();
        for row in layout.rows.iter().filter(|row| !row.row.padding) {
            let start = row.display.doc_start();
            let end = row.display.doc_end();
            let first = cache.spans.partition_point(|span| span.bytes.end <= start);
            for span in cache.spans[first..]
                .iter()
                .take_while(|span| span.bytes.start < end)
            {
                let from = span.bytes.start.max(start);
                let to = span.bytes.end.min(end);
                let color = Color::rgb(PALETTE[span.column % PALETTE.len()]).with_alpha(
                    match (dark, span.separator) {
                        (false, false) => 37,
                        (true, false) => 47,
                        (false, true) => 78,
                        (true, true) => 105,
                    },
                );
                let mut push = |left: Pixels, right: Pixels| {
                    let left_to_right = (left.min(right), left.max(right));
                    let left = left_to_right.0.max(layout.text_bounds.left());
                    let right = left_to_right.1.min(layout.text_bounds.right());
                    if left < right && result.len() < MAX_FRAME_SPANS {
                        result.push((
                            Bounds::from_corners(
                                point(left, row.y),
                                point(right, row.y + layout.metrics.line_height),
                            ),
                            color,
                        ));
                    }
                };
                if let Some(bidi) = &row.bidi {
                    let logical = row.display.to_display(from)..row.display.to_display(to);
                    for visual in bidi.visual_spans(logical) {
                        push(
                            row.x + row.shaped.x_for_index(visual.start),
                            row.x + row.shaped.x_for_index(visual.end),
                        );
                    }
                } else if let (Some(left), Some(right)) = (row.x_for(from), row.x_for(to)) {
                    push(left, right);
                }
                if result.len() >= MAX_FRAME_SPANS {
                    return result;
                }
            }
        }
        result
    }
}

/// Index raw byte ranges instead of the normalized records returned by the CSV reader.
/// A doubled quote stays inside the field, and a quoted newline is not a new record.
/// Unclosed quotes are treated as part of the unfinished field while editing.
fn index(text: &str, delimiter: Delimiter) -> Option<Vec<Span>> {
    let source = text.as_bytes();
    let mut spans = Vec::new();
    let mut offset = usize::from(text.starts_with('\u{feff}')) * '\u{feff}'.len_utf8();
    let mut field = offset;
    let mut column = 0;
    let mut quoted = false;
    let mut has_separator = false;

    while offset < source.len() {
        let byte = source[offset];
        if quoted {
            if byte == b'"' {
                if source.get(offset + 1) == Some(&b'"') {
                    offset += 2;
                    continue;
                }
                quoted = false;
            }
        } else if offset == field && byte == b'"' {
            quoted = true;
        } else if byte == delimiter.byte() || matches!(byte, b'\r' | b'\n') {
            if field < offset {
                spans.push(Span {
                    bytes: field..offset,
                    column,
                    separator: false,
                });
            }
            if byte == delimiter.byte() {
                has_separator = true;
                spans.push(Span {
                    bytes: offset..offset + 1,
                    column,
                    separator: true,
                });
                column += 1;
            } else {
                column = 0;
                if byte == b'\r' && source.get(offset + 1) == Some(&b'\n') {
                    offset += 1;
                }
            }
            field = offset + 1;
            if spans.len() >= MAX_SPANS {
                return None;
            }
        }
        offset += 1;
    }
    if field < offset {
        spans.push(Span {
            bytes: field..offset,
            column,
            separator: false,
        });
    }
    // A one-column file needs no differentiation (also avoids tinting non-CSV prose
    // accidentally stored with a .csv extension).
    has_separator.then_some(spans)
}

#[cfg(test)]
mod tests {
    use super::{Delimiter, MAX_SPANS, index};

    #[test]
    fn only_unquoted_separators_advance_columns_and_crlf_resets() {
        let source = "\u{feff}id;value;note\r\nα;\"one;two\r\nthree\"\"\";;ζ\n";
        let spans = index(source, Delimiter::Semicolon).unwrap();
        let fields = spans
            .iter()
            .filter(|span| !span.separator)
            .map(|span| (&source[span.bytes.clone()], span.column))
            .collect::<Vec<_>>();
        assert_eq!(
            fields,
            [
                ("id", 0),
                ("value", 1),
                ("note", 2),
                ("α", 0),
                ("\"one;two\r\nthree\"\"\"", 1),
                ("ζ", 3)
            ]
        );
        assert_eq!(spans.iter().filter(|span| span.separator).count(), 5);
    }

    #[test]
    fn an_unclosed_quoted_field_remains_one_field() {
        let source = "1\t\"2\t3\n4";
        let spans = index(source, Delimiter::Tab).unwrap();
        assert_eq!(spans.len(), 3);
        assert_eq!(&source[spans[2].bytes.clone()], "\"2\t3\n4");
        assert_eq!(spans[2].column, 1);
    }

    #[test]
    fn avoids_unbounded_or_useless_highlights() {
        assert!(index(&",".repeat(MAX_SPANS), Delimiter::Comma).is_none());
        assert!(index("nothing to separate", Delimiter::Comma).is_none());
    }
}
