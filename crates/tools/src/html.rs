//! A document as an HTML page, for File > Print... and File > Export to HTML... (ADR 0034): its
//! text in the theme's colors and its highlighting styles, with line numbers.

use std::fmt::Write as _;
use std::ops::Range;

use birchpad_core::{LINE_TYPE, Rope};
use birchpad_theme::{EditorColors, Style};

/// Escapes text for HTML.
fn escape(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn css_color(color: u32) -> String {
    let [r, g, b, a] = color.to_be_bytes();
    if a == 0xff {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r},{g},{b},{:.3})", f32::from(a) / 255.)
    }
}

fn css(style: &Style) -> String {
    let mut css = String::new();
    if let Some(color) = style.color {
        let _ = write!(css, "color:{};", css_color(color.0));
    }
    if let Some(background) = style.background {
        let _ = write!(css, "background:{};", css_color(background.0));
    }
    if style.bold {
        css.push_str("font-weight:bold;");
    }
    if style.italic {
        css.push_str("font-style:italic;");
    }
    if style.underline {
        css.push_str("text-decoration:underline;");
    }
    css
}

/// Pieces of `len` bytes that do not overlap, each with the style of the last span over it:
/// highlights nest, and the inner (later) one wins, as on screen.
pub fn flatten(spans: &[(Range<usize>, Style)], len: usize) -> Vec<(Range<usize>, Option<usize>)> {
    let mut events: Vec<(usize, bool, usize)> = Vec::with_capacity(spans.len() * 2);
    for (index, (range, _)) in spans.iter().enumerate() {
        let (start, end) = (range.start.min(len), range.end.min(len));
        if start < end {
            events.push((start, true, index));
            events.push((end, false, index));
        }
    }
    events.sort_unstable_by_key(|&(pos, starts, index)| (pos, starts, index));
    let mut active = std::collections::BTreeSet::new();
    let mut pieces: Vec<(Range<usize>, Option<usize>)> = Vec::new();
    let mut pos = 0;
    for (at, starts, index) in events {
        if at > pos {
            let style = active.last().copied();
            match pieces.last_mut() {
                Some((last, last_style)) if *last_style == style => last.end = at,
                _ => pieces.push((pos..at, style)),
            }
            pos = at;
        }
        if starts {
            active.insert(index);
        } else {
            active.remove(&index);
        }
    }
    if pos < len {
        match pieces.last_mut() {
            Some((last, None)) => last.end = len,
            _ => pieces.push((pos..len, None)),
        }
    }
    pieces
}

/// The document as an HTML page: `title`, its text in `spans`' styles on the theme's `editor`
/// colors, with line numbers; with `print`, the page opens the browser's print dialog.
pub fn to_html(
    title: &str,
    text: &Rope,
    spans: &[(Range<usize>, Style)],
    editor: &EditorColors,
    print: bool,
) -> String {
    let mut html = String::with_capacity(text.len() * 2 + 1024);
    html.push_str("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>");
    escape(title, &mut html);
    let _ = write!(
        html,
        "</title><style>body{{margin:0;background:{bg};color:{fg}}}\
         pre{{margin:0;padding:8px;font:10pt Consolas,'DejaVu Sans Mono',Menlo,monospace;\
         white-space:pre-wrap;word-wrap:break-word}}\
         .n{{color:{gutter};user-select:none;display:inline-block;min-width:4ch;\
         text-align:right;margin-right:1ch}}</style>",
        bg = css_color(editor.background.0),
        fg = css_color(editor.text.0),
        gutter = css_color(editor.gutter_text.0),
    );
    if print {
        html.push_str("<script>window.addEventListener('load',()=>window.print())</script>");
    }
    html.push_str("</head><body><pre>");
    let mut pieces = flatten(spans, text.len())
        .into_iter()
        .map(|(range, style)| {
            let open = style
                .map(|i| css(&spans[i].1))
                .filter(|css| !css.is_empty());
            (range, open)
        })
        .peekable();
    let count = text.len_lines(LINE_TYPE);
    let trailing = text.len() > 0 && text.line_to_byte_idx(count - 1, LINE_TYPE) == text.len();
    let width = (count - usize::from(trailing)).to_string().len();
    let mut offset = 0;
    if text.len() == 0 {
        html.push_str("<span class=\"n\">1</span>");
    }
    for (index, line) in text.lines(LINE_TYPE).enumerate() {
        if line.len() == 0 {
            break;
        }
        let _ = write!(html, "<span class=\"n\">{:>width$}</span>", index + 1);
        let end = offset
            + line
                .trailing_line_break_idx(LINE_TYPE)
                .unwrap_or(line.len());
        while let Some((range, open)) = pieces.peek() {
            if range.start >= end {
                break;
            }
            if range.end > offset {
                let start = range.start.max(offset) - offset;
                let stop = range.end.min(end) - offset;
                if let Some(css) = open {
                    let _ = write!(html, "<span style=\"{css}\">");
                }
                for chunk in line.slice(start..stop).chunks() {
                    escape(chunk, &mut html);
                }
                if open.is_some() {
                    html.push_str("</span>");
                }
            }
            if range.end > end {
                break;
            }
            pieces.next();
        }
        offset += line.len();
        if end < offset {
            html.push('\n');
        }
    }
    html.push_str("</pre></body></html>\n");
    html
}
