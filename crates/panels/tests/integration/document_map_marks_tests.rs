use birchpad_core::motion::line_range;
use birchpad_core::{LineMarkers, RangeSet, Rope};
use birchpad_editor::DiagnosticLevel;
use birchpad_panels::document_map_marks::{MAX_ROWS, MarkKind, overview};

#[test]
fn the_three_lanes_show_search_bookmarks_and_severe_diagnostics() {
    let text = Rope::from("a\r\n日本語\r\nlast");
    let marked = RangeSet::from_sorted([(3..6, ())]);
    let incremental = RangeSet::from_sorted([(6..9, ()), (14..18, ())]);
    let mut bookmarks = LineMarkers::new();
    bookmarks.set_lines(&text, [0, 1, 2]);
    let diagnostics = [
        (14..18, DiagnosticLevel::Information),
        (9..12, DiagnosticLevel::Error),
        (6..9, DiagnosticLevel::Warning),
        (0..1, DiagnosticLevel::Warning),
    ];
    let map = overview(&text, &[&marked, &incremental], &bookmarks, &diagnostics);
    assert_eq!(map.rows, 3);
    assert_eq!(
        map.marks
            .into_iter()
            .map(|mark| (mark.row, mark.line, mark.kind, mark.target))
            .collect::<Vec<_>>(),
        [
            (0, 0, MarkKind::Bookmark, 0..0),
            (0, 0, MarkKind::Warning, 0..0),
            (1, 1, MarkKind::Search, 3..6),
            (1, 1, MarkKind::Bookmark, 3..3),
            (1, 1, MarkKind::Error, 9..9),
            (2, 2, MarkKind::Search, 14..18),
            (2, 2, MarkKind::Bookmark, 14..14),
        ]
    );
}

#[test]
fn long_documents_keep_both_ends_and_bound_paint_work() {
    let text = Rope::from("x\n".repeat(10_000));
    let search = RangeSet::from_sorted((0..10_000).map(|line| (line * 2..line * 2 + 1, ())));
    let mut bookmarks = LineMarkers::new();
    bookmarks.set_lines(&text, 0..=10_000);
    let diagnostics = [
        (0..1, DiagnosticLevel::Error),
        (20_000..20_000, DiagnosticLevel::Warning),
    ];
    let map = overview(&text, &[&search], &bookmarks, &diagnostics);
    assert_eq!(map.rows, MAX_ROWS);
    assert_eq!(map.marks.len(), MAX_ROWS * 2 + 2);
    assert_eq!(map.marks.first().unwrap().line, 0);
    assert_eq!(map.marks.last().unwrap().line, 10_000);
    assert_eq!(map.marks.last().unwrap().row, MAX_ROWS - 1);
    assert_eq!(map.marks.last().unwrap().kind, MarkKind::Warning);
}

#[test]
fn absent_and_out_of_date_marks_are_not_painted() {
    let empty = Rope::new();
    let marks = LineMarkers::new();
    let map = overview(&empty, &[], &marks, &[]);
    assert_eq!(map.rows, 1);
    assert!(map.marks.is_empty());

    let text = Rope::from("東京");
    let ranges = RangeSet::from_sorted([(1..3, ()), (3..99, ())]);
    let map = overview(
        &text,
        &[&ranges],
        &marks,
        &[
            (1..3, DiagnosticLevel::Warning),
            (8..9, DiagnosticLevel::Error),
            (0..3, DiagnosticLevel::Hint),
        ],
    );
    assert!(map.marks.is_empty());
}

#[test]
fn a_multiline_match_has_one_marker_where_the_match_starts() {
    let text = Rope::from("a\nb\nc\nd");
    let later = line_range(&text, 3);
    let search = RangeSet::from_sorted([(0..5, ()), (later.clone(), ())]);
    assert_eq!(
        overview(&text, &[&search], &LineMarkers::new(), &[])
            .marks
            .into_iter()
            .map(|mark| (mark.line, mark.target))
            .collect::<Vec<_>>(),
        [(0, 0..5), (3, later)]
    );
}

#[test]
fn diagnostic_tooltips_drop_controls_and_limit_unicode_text() {
    use birchpad_panels::document_map_marks::short_diagnostic;

    assert_eq!(
        short_diagnostic("  type\t mismatch\n\u{202e}at\u{7} 日本語\u{200b}  "),
        "type mismatch at 日本語",
    );
    let long = short_diagnostic(&"界".repeat(900));
    assert_eq!(long.chars().count(), 300);
    assert!(long.ends_with('…'));
    assert!(short_diagnostic(" \n\u{202a}\u{1b} ").is_empty());
}

#[test]
fn uneven_overview_bands_keep_the_first_match_at_each_boundary() {
    // Split marks across two sets; neither alone covers all bands.
    for total in [MAX_ROWS - 1, MAX_ROWS, MAX_ROWS + 1, MAX_ROWS * 2 + 17] {
        let text = Rope::from("a\r\n".repeat(total - 1) + "a");
        let matches = |parity| {
            RangeSet::from_sorted(
                (parity..total)
                    .step_by(2)
                    .map(|line| (3 * line..3 * line + 1, ())),
            )
        };
        let odd = matches(1);
        let even = matches(0);
        let map = overview(&text, &[&odd, &even], &LineMarkers::new(), &[]);
        let rows = total.min(MAX_ROWS);
        assert_eq!(map.rows, rows);
        assert_eq!(map.marks.len(), rows);
        for (row, mark) in map.marks.iter().enumerate() {
            let first_line = (row * total).div_ceil(rows);
            assert_eq!(mark.row, row);
            assert_eq!(mark.line, first_line);
            assert_eq!(mark.target, 3 * first_line..3 * first_line + 1);
            assert_eq!(mark.kind, MarkKind::Search);
        }
    }
}
