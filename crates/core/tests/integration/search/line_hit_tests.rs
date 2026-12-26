#![allow(
    clippy::single_range_in_vec_init,
    clippy::type_complexity,
    reason = "lists of one expected match, a summary of each line"
)]

use birchpad_core::search::*;
use ropey::Rope;
use std::ops::Range;

#[test]
fn lines_gather_their_matches() {
    let text = Rope::from_str("foo bar foo\r\nbaz\nfoo-\nfoo\nbar");
    let matches = [0..3, 8..11, 17..20, 22..29];
    let hits = line_hits(&text, &matches);
    let summary: Vec<(usize, &str, Vec<Range<usize>>, Range<usize>, usize)> = hits
        .iter()
        .map(|hit| {
            (
                hit.line,
                hit.text.as_ref(),
                hit.highlights.clone(),
                hit.target.clone(),
                hit.matches,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (0, "foo bar foo", vec![0..3, 8..11], 0..3, 2),
            (2, "foo-", vec![0..3], 0..3, 1),
            // A match over a line break shows its first line's part.
            (3, "foo", vec![0..3], 0..7, 1),
        ]
    );
}

#[test]
fn late_matches_are_visible() {
    let long = format!("{}needle", "x".repeat(2000));
    let text = Rope::from_str(&long);
    let hits = line_hits(&text, &[2000..2006]);
    assert_eq!(hits[0].text.as_ref(), long);
    assert_eq!(hits[0].highlights, [2000..2006]);
    assert_eq!(hits[0].target, 2000..2006, "but going there still works");
}

#[test]
fn no_matches_no_lines() {
    assert!(line_hits(&Rope::from_str("abc"), &[]).is_empty());
    let empty = Rope::new();
    let hits = line_hits(&empty, &[0..0]);
    assert_eq!(hits.len(), 1, "an empty match on an empty text");
    assert_eq!(
        (hits[0].line, hits[0].text.as_ref(), hits[0].matches),
        (0, "", 1)
    );
    assert!(hits[0].highlights.is_empty(), "nothing to highlight");
}

#[test]
fn a_line_exactly_as_long_as_shown_is_whole() {
    let line = "y".repeat(MAX_LINE_SHOWN);
    let text = Rope::from_str(&line);
    let hits = line_hits(&text, &[MAX_LINE_SHOWN - 1..MAX_LINE_SHOWN]);
    assert_eq!(hits[0].text.as_ref(), line);
    assert_eq!(hits[0].highlights, [MAX_LINE_SHOWN - 1..MAX_LINE_SHOWN]);
    // A cut never splits a character.
    let wide = format!("{}ж", "x".repeat(MAX_LINE_SHOWN - 1));
    let hits = line_hits(&Rope::from_str(&wide), &[0..1]);
    assert_eq!(hits[0].text.len(), MAX_LINE_SHOWN - 1);
}

#[test]
fn excerpt_keeps_utf8_and_the_source_offset() {
    let prefix = "한🙂".repeat(4000);
    let line = format!("{prefix}hit\thit");
    let start = prefix.len();
    let hits = line_hits(
        &Rope::from_str(&line),
        &[start..start + 3, start + 4..start + 7],
    );
    let row = &hits[0];
    assert_eq!(row.target, start..start + 3);
    assert!(row.text.len() <= MAX_LINE_SHOWN);
    assert_eq!(&line[row.preview_start..], row.text.as_ref());
    assert_eq!(row.highlights.len(), 2);
    for range in &row.highlights {
        assert_eq!(&row.text[range.clone()], "hit");
    }
}

#[test]
fn a_match_straddling_the_preview_limit_is_highlighted() {
    let start = MAX_LINE_SHOWN - 1;
    let line = format!("{}🙂", "x".repeat(start));
    let hits = line_hits(&Rope::from_str(&line), &[start..start + 4]);
    assert_eq!(hits[0].target, start..start + 4);
    assert_eq!(&hits[0].text[hits[0].highlights[0].clone()], "🙂");
}

#[test]
fn separate_rows_keep_empty_and_multiline_targets_and_share_visible_text() {
    let text = Rope::from_str("한x\r\ny");
    let hits = match_hits(&text, &[0..0, 0..3, 3..7, 7..7]);
    assert_eq!(hits.len(), 4);
    assert!(hits[0].highlights.is_empty());
    assert_eq!(hits[0].target, 0..0);
    assert!(std::sync::Arc::ptr_eq(&hits[0].text, &hits[1].text));
    assert_eq!(hits[1].highlights, [0..3]);
    assert_eq!(hits[2].target, 3..7);
    assert_eq!(hits[2].highlights, [3..4]);
    assert_eq!(hits[3].target, 1..1);
    assert!(hits[3].highlights.is_empty());
}

#[test]
fn long_match_on_the_lf_of_crlf_keeps_its_full_target() {
    let text = Rope::from_str(&format!("{}\r\n{}", "a".repeat(16384), "b".repeat(16383)));
    let searcher = Searcher::new(&Query {
        mode: SearchMode::Regex,
        pattern: r"\nb+".into(),
        ..Query::default()
    })
    .unwrap();
    let hits = line_hits(&text, &searcher.find_all(&text));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 0);
    assert_eq!(hits[0].target, 16385..32769);
    assert_eq!(hits[0].preview_start, 16384);
    assert!(hits[0].text.is_empty());
    assert!(hits[0].highlights.is_empty());
}
