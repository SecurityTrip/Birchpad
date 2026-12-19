use birchpad_theme::Color;

use birchpad_core::Rope;
use birchpad_theme::EditorColors;
use birchpad_theme::Style;
use birchpad_tools::html::*;

fn style(color: u32) -> Style {
    Style::color(Color(color))
}

fn colors() -> EditorColors {
    birchpad_theme::Theme::default_theme().editor
}

#[test]
fn nested_spans_flatten_with_the_inner_one_winning() {
    let spans = vec![(0..10, style(1)), (2..4, style(2)), (8..20, style(3))];
    assert_eq!(
        flatten(&spans, 12),
        [
            (0..2, Some(0)),
            (2..4, Some(1)),
            (4..8, Some(0)),
            (8..12, Some(2)),
        ]
    );
    assert_eq!(flatten(&[], 3), [(0..3, None)]);
    assert!(flatten(&[], 0).is_empty());
    // Empty and out-of-range spans are left out.
    assert_eq!(
        flatten(&[(5..5, style(1)), (9..12, style(1))], 4),
        [(0..4, None)]
    );
}

#[test]
fn html_escapes_numbers_lines_and_colors() {
    let text = Rope::from_str("if a < b {\r\n  x\n}");
    let spans = vec![(
        0..2,
        Style {
            bold: true,
            ..style(0x0000ffff)
        },
    )];
    let html = to_html("a <b>.rs", &text, &spans, &colors(), false);
    assert!(html.contains("<title>a &lt;b&gt;.rs</title>"), "{html}");
    assert!(
        html.contains("<span style=\"color:#0000ff;font-weight:bold;\">if</span> a &lt; b {\n")
    );
    assert!(html.contains("<span class=\"n\">3</span>}"));
    assert!(!html.contains('\r'));
    assert!(!html.contains("window.print"));
    assert!(to_html("x", &text, &[], &colors(), true).contains("window.print()"));
    // An empty document has its one line.
    assert!(
        to_html("x", &Rope::new(), &[], &colors(), false)
            .contains("<span class=\"n\">1</span></pre>")
    );
}

#[test]
fn export_numbers_lines_across_styles_and_rope_chunks() {
    let long = "α<&".repeat(4096);
    let text = Rope::from_str(&format!("{long}\r\nb\rc\n"));
    let html = to_html(
        "test",
        &text,
        &[(0..long.len() + 2, style(0xff0000ff))],
        &colors(),
        false,
    );
    assert_eq!(html.matches("α&lt;&amp;").count(), 4096);
    assert_eq!(html.matches("class=\"n\"").count(), 3);
    assert!(html.contains("</span>\n<span class=\"n\">2</span>b\n<span class=\"n\">3</span>c\n"));
}

#[test]
fn colors_in_css() {
    let html = |style: Style| {
        to_html(
            "x",
            &Rope::from_str("ab"),
            &[(0..1, style)],
            &colors(),
            false,
        )
    };
    // A color that is not opaque is written with its alpha.
    assert!(html(style(0x12345680)).contains("color:rgba(18,52,86,0.502);"));
    assert!(
        html(Style {
            color: None,
            background: Some(Color(0xffffffff)),
            bold: false,
            italic: true,
            underline: true
        })
        .contains("\"background:#ffffff;font-style:italic;text-decoration:underline;\"")
    );
}
