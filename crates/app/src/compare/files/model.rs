//! Bounded on-disk text comparison. This model never asks the editor for an editable buffer.

use std::{
    ops::Range,
    path::Path,
    sync::atomic::AtomicU64,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail};
use birchpad_io::{LoadOptions, ReadError};
use birchpad_tools::compare::{self, Options};

pub(super) const MAX_PANES: usize = 3;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
const INLINE_TIME: Duration = Duration::from_millis(250);
const INLINE_CORE_BYTES: usize = 1024;

#[derive(Default)]
pub(super) struct Row {
    pub lines: [Option<usize>; MAX_PANES],
    pub marks: [Vec<Range<usize>>; MAX_PANES],
    /// A pane differs from the left-hand file, or is that file and differs from another.
    pub marked: [bool; MAX_PANES],
    pub changed: bool,
}

pub(super) struct Diff {
    text: Vec<String>,
    lines: Vec<Vec<Range<usize>>>,
    pub rows: Vec<Row>,
    pub changes: Vec<usize>,
}

pub(super) fn validated_path(path: &Path) -> Result<std::path::PathBuf> {
    let path_on_disk = path
        .canonicalize()
        .with_context(|| t!("file-comparison.cannot-read", path = path.display()))?;
    let metadata = path_on_disk
        .metadata()
        .with_context(|| t!("file-comparison.cannot-read", path = path.display()))?;
    if !metadata.is_file() {
        return Err(ReadError::NotAFile(path.to_owned()).into());
    }
    Ok(path_on_disk)
}

fn read(path: &Path, options: LoadOptions) -> Result<String> {
    let path_on_disk = validated_path(path)?;
    let (bytes, info) =
        birchpad_io::read_file_within(&path_on_disk, &AtomicU64::new(0), MAX_BYTES)?;
    let loaded = birchpad_io::decode_file(bytes, info, options);
    if matches!(
        loaded.problem,
        Some(birchpad_io::DecodeProblem::Malformed { .. })
    ) || loaded.text.chunks().any(|chunk| chunk.contains('\0'))
    {
        bail!("{}", t!("file-comparison.not-text", path = path.display()));
    }
    if loaded.text.len() as u64 > MAX_BYTES {
        return Err(ReadError::TooLarge {
            path: path.to_owned(),
            size: loaded.text.len() as u64,
            limit: MAX_BYTES,
        }
        .into());
    }
    let text = loaded.text.to_string();
    let lines = text
        .bytes()
        .filter(|&b| b == b'\n')
        .take(MAX_ROWS + 1)
        .count()
        + usize::from(!text.is_empty() && !text.ends_with('\n'));
    if lines > MAX_ROWS {
        bail!(
            "{}",
            t!(
                "file-comparison.too-many-lines",
                path = path.display(),
                limit = MAX_ROWS
            )
        );
    }
    Ok(text)
}

#[cfg(test)]
fn load(paths: &[&Path], options: LoadOptions) -> Result<Diff> {
    load_while(paths, options, || true)
}

pub(super) fn load_while(
    paths: &[&Path],
    options: LoadOptions,
    current: impl Fn() -> bool,
) -> Result<Diff> {
    anyhow::ensure!(
        (2..=MAX_PANES).contains(&paths.len()),
        "expected two or three visible files"
    );
    let mut ids = Vec::with_capacity(paths.len());
    let mut text = Vec::with_capacity(paths.len());
    for path in paths {
        check_current(&current)?;
        let id = validated_path(path)?;
        if ids.contains(&id) {
            bail!("{}", t!("file-comparison.same-file"));
        }
        ids.push(id);
        text.push(read(path, options)?);
    }
    Diff::from_text_while(text, &current)
}

fn check_current(current: &impl Fn() -> bool) -> Result<()> {
    anyhow::ensure!(current(), "comparison cancelled");
    Ok(())
}

fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    text.split_inclusive('\n')
        .map(|line| {
            let start = at;
            at += line.len();
            let content = line
                .strip_suffix('\n')
                .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line));
            start..start + content.len()
        })
        .collect()
}

/// Strip the common ends first: a changed value stays exact even within a long XML line.
/// For bounded changed regions use the same Unicode-aware character diff as the editor.
fn changed_spans(a: &str, b: &str, use_inline: bool) -> [Vec<Range<usize>>; 2] {
    let prefix = a
        .chars()
        .zip(b.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let suffix = a[prefix..]
        .chars()
        .rev()
        .zip(b[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let ends = [a.len() - suffix, b.len() - suffix];
    if use_inline
        && ends.iter().all(|&end| end - prefix <= INLINE_CORE_BYTES)
        && let Some((mut left, mut right)) =
            compare::inline(&a[prefix..ends[0]], &b[prefix..ends[1]], Options::default())
    {
        for span in left.iter_mut().chain(&mut right) {
            span.start += prefix;
            span.end += prefix;
        }
        return [left, right];
    }
    ends.map(|end| (end > prefix).then_some(prefix..end).into_iter().collect())
}

/// Left/other indices for each row in the existing two-way alignment. Ranges may
/// name slices of a file, in which case return indices in the original file.
fn align_pair(a: &str, b: &str, old: Range<usize>, new: Range<usize>) -> Vec<[Option<usize>; 2]> {
    let differences = compare::compare(a, b, Options::default());
    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    let mut at = [0, 0];
    for difference in differences {
        rows.extend(
            (at[0]..difference.old.start)
                .zip(at[1]..difference.new.start)
                .map(|(i, j)| [Some(old.start + i), Some(new.start + j)]),
        );
        for offset in 0..difference.old.len().max(difference.new.len()) {
            let i = difference.old.start + offset;
            let j = difference.new.start + offset;
            rows.push([
                (i < difference.old.end).then_some(old.start + i),
                (j < difference.new.end).then_some(new.start + j),
            ]);
        }
        at = [difference.old.end, difference.new.end];
    }
    rows.extend(
        (at[0]..old.len())
            .zip(at[1]..new.len())
            .map(|(i, j)| [Some(old.start + i), Some(new.start + j)]),
    );
    rows
}

/// One column aligned against the left pane. Inserted ranges belong to the gap before
/// the next anchor (including the gap at the end).
struct Anchored {
    lines: Vec<Option<usize>>,
    gaps: Vec<Range<usize>>,
}

impl Anchored {
    fn new(rows: Vec<[Option<usize>; 2]>, anchors: usize) -> Self {
        let mut lines = vec![None; anchors];
        let mut gaps = vec![0..0; anchors + 1];
        let mut next = 0;
        for [left, other] in rows {
            if let Some(left) = left {
                lines[left] = other;
                next = left + 1;
            } else if let Some(other) = other {
                let gap = &mut gaps[next];
                if gap.start == gap.end {
                    gap.start = other;
                }
                gap.end = other + 1;
            }
        }
        Self { lines, gaps }
    }
}

fn line_slice<'a>(text: &'a str, lines: &[Range<usize>], indices: Range<usize>) -> &'a str {
    if indices.is_empty() {
        return "";
    }
    let byte = |line: usize| lines.get(line).map_or(text.len(), |range| range.start);
    &text[byte(indices.start)..byte(indices.end)]
}

fn align(
    text: &[String],
    lines: &[Vec<Range<usize>>],
    current: &impl Fn() -> bool,
) -> Result<Vec<[Option<usize>; MAX_PANES]>> {
    let count = lines[0].len();
    let pair = |side: usize| align_pair(&text[0], &text[side], 0..count, 0..lines[side].len());
    if text.len() == 2 {
        return Ok(pair(1).into_iter().map(|[a, b]| [a, b, None]).collect());
    }
    let second = Anchored::new(pair(1), count);
    check_current(current)?;
    let third = Anchored::new(pair(2), count);
    let mut rows = Vec::with_capacity(lines.iter().map(Vec::len).max().unwrap_or_default());
    let until = Instant::now() + INLINE_TIME;
    for anchor in 0..=count {
        if anchor.is_multiple_of(256) {
            check_current(current)?;
        }
        let b = second.gaps[anchor].clone();
        let c = third.gaps[anchor].clone();
        // Keep shared insertions together, even when one variant inserted extra lines.
        // Fall back to ordered padding if the work budget has been exhausted.
        if !b.is_empty() && !c.is_empty() && Instant::now() < until {
            let b_text = line_slice(&text[1], &lines[1], b.clone());
            let c_text = line_slice(&text[2], &lines[2], c.clone());
            rows.extend(
                align_pair(b_text, c_text, b, c)
                    .into_iter()
                    .map(|[b, c]| [None, b, c]),
            );
        } else {
            for offset in 0..b.len().max(c.len()) {
                rows.push([
                    None,
                    (offset < b.len()).then_some(b.start + offset),
                    (offset < c.len()).then_some(c.start + offset),
                ]);
            }
        }
        if anchor < count {
            rows.push([Some(anchor), second.lines[anchor], third.lines[anchor]]);
        }
    }
    Ok(rows)
}

fn union_marks(marks: &mut Vec<Range<usize>>, new: Vec<Range<usize>>) {
    marks.extend(new);
    marks.sort_unstable_by_key(|range| range.start);
    let mut count = 0;
    for i in 0..marks.len() {
        let range = marks[i].clone();
        if count > 0 && marks[count - 1].end >= range.start {
            marks[count - 1].end = marks[count - 1].end.max(range.end);
        } else {
            marks[count] = range;
            count += 1;
        }
    }
    marks.truncate(count);
}

impl Diff {
    #[cfg(test)]
    fn from_text(text: impl IntoIterator<Item = String>) -> Self {
        Self::from_text_while(text, &|| true).unwrap()
    }

    fn from_text_while(
        text: impl IntoIterator<Item = String>,
        current: &impl Fn() -> bool,
    ) -> Result<Self> {
        let text: Vec<_> = text.into_iter().collect();
        let lines: Vec<_> = text.iter().map(|source| line_ranges(source)).collect();
        check_current(current)?;
        let alignment = align(&text, &lines, current)?;
        check_current(current)?;
        let mut rows = Vec::with_capacity(alignment.len());
        let mut changes = Vec::new();
        let mut previous_changed = false;
        let inline_until = Instant::now() + INLINE_TIME;
        for (index, indices) in alignment.into_iter().enumerate() {
            if index.is_multiple_of(256) {
                check_current(current)?;
            }
            let content =
                |side: usize| indices[side].map(|index| &text[side][lines[side][index].clone()]);
            let mut row = Row {
                lines: indices,
                ..Row::default()
            };
            for side in 1..text.len() {
                let (base, other) = (content(0), content(side));
                if base == other {
                    continue;
                }
                row.marked[0] = true;
                row.marked[side] = true;
                let [left, right] = changed_spans(
                    base.unwrap_or(""),
                    other.unwrap_or(""),
                    Instant::now() < inline_until,
                );
                union_marks(&mut row.marks[0], left);
                row.marks[side] = right;
            }
            row.changed = row.marked[0];
            if row.changed && !previous_changed {
                changes.push(rows.len());
            }
            previous_changed = row.changed;
            rows.push(row);
        }
        Ok(Self {
            text,
            lines,
            rows,
            changes,
        })
    }

    pub(super) fn pane_count(&self) -> usize {
        self.text.len()
    }

    pub(super) fn line(&self, side: usize, index: usize) -> &str {
        &self.text[side][self.lines[side][index].clone()]
    }
}

/// Keep even minified XML readable without shaping megabytes in one virtual row. Show changed
/// spans with nearby context; ellipses separate the omitted parts of the original line.
pub(super) fn visible_line(
    line: &str,
    marks: &[Range<usize>],
    anchor: Option<usize>,
) -> (String, Vec<Range<usize>>) {
    const PREVIEW_BYTES: usize = 4096;
    const MAX_SNIPPETS: usize = 16;
    if line.len() <= PREVIEW_BYTES {
        return (line.replace('\t', " "), marks.to_vec());
    }
    let count = marks.len().clamp(1, MAX_SNIPPETS);
    let slice_bytes = PREVIEW_BYTES / count;
    let mut snippets = Vec::<Range<usize>>::with_capacity(count);
    let anchors = if marks.is_empty() {
        vec![anchor.unwrap_or(0)]
    } else {
        marks
            .iter()
            .take(MAX_SNIPPETS)
            .map(|mark| mark.start)
            .collect()
    };
    for at in anchors {
        let start = line.floor_char_boundary(at.saturating_sub(96).min(line.len() - slice_bytes));
        let end = line.floor_char_boundary((start + slice_bytes).min(line.len()));
        if let Some(last) = snippets.last_mut()
            && last.end >= start
        {
            last.end = last.end.max(end);
        } else {
            snippets.push(start..end);
        }
    }
    let mut preview = String::new();
    let mut spans = Vec::new();
    let mut at = 0;
    for snippet in snippets {
        if at < snippet.start {
            preview.push('…');
        }
        let base = preview.len();
        preview.push_str(&line[snippet.clone()].replace('\t', " "));
        spans.extend(marks.iter().filter_map(|mark| {
            let first = mark.start.max(snippet.start);
            let last = mark.end.min(snippet.end);
            (first < last).then(|| first - snippet.start + base..last - snippet.start + base)
        }));
        at = snippet.end;
    }
    if at < line.len() {
        preview.push('…');
    }
    (preview, spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_changed_xml_value_is_highlighted() {
        let diff = Diff::from_text(["<amount>100</amount>".into(), "<amount>101</amount>".into()]);
        let row = &diff.rows[0];
        assert_eq!(row.lines, [Some(0), Some(0), None]);
        assert_eq!(row.marks.each_ref().map(Vec::len), [1, 1, 0]);
        assert_eq!(
            [row.marks[0][0].clone(), row.marks[1][0].clone()],
            [10..11, 10..11]
        );
        assert_eq!(&diff.line(0, 0)[row.marks[0][0].clone()], "0");
        assert_eq!(&diff.line(1, 0)[row.marks[1][0].clone()], "1");
    }

    #[test]
    fn independent_changes_keep_the_tags_between_them_unpainted() {
        let a = "<a>я</a><b>д</b>";
        let b = "<a>ю</a><b>н</b>";
        let [left, right] = changed_spans(a, b, true);
        let selected = |text: &str, ranges: Vec<Range<usize>>| {
            ranges
                .into_iter()
                .map(|range| &text[range])
                .collect::<Vec<_>>()
                .join("")
        };
        assert_eq!(selected(a, left), "яд");
        assert_eq!(selected(b, right), "юн");
    }

    #[test]
    fn long_xml_keeps_the_changed_character_precise() {
        let a = format!("<x>{}0</x>", "a".repeat(12_000));
        let b = format!("<x>{}1</x>", "a".repeat(12_000));
        let [left, right] = changed_spans(&a, &b, false);
        assert_eq!(&a[left[0].clone()], "0");
        assert_eq!(&b[right[0].clone()], "1");
    }

    #[test]
    fn long_line_preview_visits_far_apart_changes_at_utf8_boundaries() {
        let text = format!(
            "<a>{}中{}日{}</a>",
            "é".repeat(4_000),
            "ä".repeat(4_000),
            "ö".repeat(4_000)
        );
        let first = text.find('中').unwrap();
        let second = text.find('日').unwrap();
        let (shown, spans) =
            visible_line(&text, &[first..first + 3, second..second + 3], Some(first));
        assert!(shown.starts_with('…') && shown.ends_with('…'));
        assert_eq!(&shown[spans[0].clone()], "中");
        assert_eq!(&shown[spans[1].clone()], "日");
        assert!(shown.len() <= 4105);
    }

    #[test]
    fn rejects_non_file_and_binary_data_and_unbounded_reads() {
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("text");
        let binary = dir.path().join("binary");
        let huge = dir.path().join("huge");
        fs::write(&text, "plain").unwrap();
        fs::write(&binary, b"x\0\x01yz").unwrap();
        fs::File::create(&huge)
            .unwrap()
            .set_len(2 * 1024 * 1024 * 1024 + 1)
            .unwrap();
        let options = LoadOptions::new(birchpad_core::Encoding::Utf8);
        assert!(validated_path(dir.path()).is_err());
        assert!(load(&[&text, &text], options).is_err());
        assert!(load(&[&text, &binary], options).is_err());
        assert!(matches!(
            read(&huge, options)
                .unwrap_err()
                .downcast_ref::<ReadError>(),
            Some(ReadError::TooLarge { .. })
        ));
    }

    #[test]
    fn aligns_different_row_counts_and_ignores_line_ending_style() {
        let diff = Diff::from_text(["a\r\nb\r\n".into(), "a\nnew\nb\n".into()]);
        assert_eq!(
            diff.rows.iter().map(|row| row.lines).collect::<Vec<_>>(),
            [
                [Some(0), Some(0), None],
                [None, Some(1), None],
                [Some(1), Some(2), None]
            ]
        );
        assert_eq!(diff.changes, [1]);
        assert_eq!(diff.rows[1].marks[1].len(), 1);
        assert_eq!(diff.rows[1].marks[1][0], 0..3);
        assert_eq!(diff.line(0, 0), "a");
    }
    #[test]
    fn aligns_insertions_from_two_variants_without_losing_or_reordering_lines() {
        let diff = Diff::from_text([
            "begin\nend\n".into(),
            "begin\nextra\nshared\nend\n".into(),
            "begin\nshared\nend\n".into(),
        ]);
        assert_eq!(diff.pane_count(), 3);
        assert_eq!(
            diff.rows.iter().map(|row| row.lines).collect::<Vec<_>>(),
            [
                [Some(0), Some(0), Some(0)],
                [None, Some(1), None],
                [None, Some(2), Some(1)],
                [Some(1), Some(3), Some(2)],
            ]
        );
        assert_eq!(diff.changes, [1]);
    }

    #[test]
    fn compares_any_text_and_combines_reference_spans_for_two_variants() {
        let diff = Diff::from_text([
            "timeout = 30; retries = 3".into(),
            "timeout = 50; retries = 3".into(),
            "timeout = 30; retries = 7".into(),
        ]);
        let row = &diff.rows[0];
        let changes = |pane: usize| {
            row.marks[pane][..]
                .iter()
                .map(|range: &Range<usize>| &diff.line(pane, 0)[range.clone()])
                .collect::<Vec<_>>()
        };
        assert_eq!(changes(0), ["3", "3"]);
        assert_eq!(changes(1), ["5"]);
        assert_eq!(changes(2), ["7"]);
        assert_eq!(row.marked, [true, true, true]);
    }

    #[test]
    fn aligns_each_pane_in_file_order_across_empty_and_repeated_lines() {
        let cases = ["", "\n", "a", "a\n", "b", "a\nb", "b\na", "a\na", "\nb"];
        for a in cases {
            for b in cases {
                for c in cases {
                    let diff = Diff::from_text([a.to_owned(), b.to_owned(), c.to_owned()]);
                    for (side, source) in [a, b, c].into_iter().enumerate() {
                        let logical = diff
                            .rows
                            .iter()
                            .filter_map(|row| row.lines[side])
                            .collect::<Vec<_>>();
                        assert_eq!(logical, (0..line_ranges(source).len()).collect::<Vec<_>>());
                    }
                }
            }
        }
    }

    #[test]
    fn compares_local_text_regardless_of_filename_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("notes.txt");
        let b = dir.path().join("sample.ini");
        let c = dir.path().join("no-extension");
        for (path, value) in [(&a, "name=blue"), (&b, "name=green"), (&c, "name=red")] {
            std::fs::write(path, value).unwrap();
        }
        let diff = load(
            &[&a, &b, &c],
            LoadOptions::new(birchpad_core::Encoding::Utf8),
        )
        .unwrap();
        assert_eq!(diff.pane_count(), 3);
        assert_eq!(diff.changes, [0]);
        assert_eq!(diff.rows[0].marked, [true; 3]);
    }

    #[test]
    fn identical_pane_is_not_marked_and_blank_removal_is_a_difference() {
        let diff = Diff::from_text(["a\n\nb".into(), "a\n\nb".into(), "a\nb".into()]);
        let row = &diff.rows[1];
        assert_eq!(row.lines, [Some(1), Some(1), None]);
        assert_eq!(row.marked, [true, false, true]);
        assert!(row.changed);
    }
    #[test]
    fn cancelled_comparison_does_not_read_the_source() {
        let options = LoadOptions::new(birchpad_core::Encoding::Utf8);
        let missing = Path::new("not-a-file-to-open");
        let failure = load_while(&[missing, missing], options, || false);
        assert!(matches!(failure, Err(err) if err.to_string() == "comparison cancelled"));
    }
}
