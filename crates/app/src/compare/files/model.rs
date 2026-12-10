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

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
const INLINE_TIME: Duration = Duration::from_millis(250);
const INLINE_CORE_BYTES: usize = 1024;

#[derive(Default)]
pub(super) struct Row {
    pub lines: [Option<usize>; 2],
    pub marks: [Vec<Range<usize>>; 2],
    pub changed: bool,
}

pub(super) struct Diff {
    pub text: [String; 2],
    pub lines: [Vec<Range<usize>>; 2],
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

pub(super) fn load(paths: [&Path; 2], options: LoadOptions) -> Result<Diff> {
    if paths[0] == paths[1]
        || paths[0]
            .canonicalize()
            .ok()
            .zip(paths[1].canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
    {
        bail!("{}", t!("file-comparison.same-file"));
    }
    Ok(Diff::from_text([
        read(paths[0], options)?,
        read(paths[1], options)?,
    ]))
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

impl Diff {
    fn from_text(text: [String; 2]) -> Self {
        let [a, b] = &text;
        let lines = [line_ranges(a), line_ranges(b)];
        let differences = compare::compare(a, b, Options::default());
        let mut rows = Vec::with_capacity(lines[0].len().max(lines[1].len()));
        let mut changes = Vec::with_capacity(differences.len());
        let mut at = [0, 0];
        let inline_until = Instant::now() + INLINE_TIME;
        for diff in differences {
            rows.extend(
                (at[0]..diff.old.start)
                    .zip(at[1]..diff.new.start)
                    .map(|(a, b)| Row {
                        lines: [Some(a), Some(b)],
                        ..Row::default()
                    }),
            );
            changes.push(rows.len());
            for offset in 0..diff.old.len().max(diff.new.len()) {
                let left = diff.old.start + offset;
                let right = diff.new.start + offset;
                let left = (left < diff.old.end).then_some(left);
                let right = (right < diff.new.end).then_some(right);
                let a = left.map_or("", |line| &a[lines[0][line].clone()]);
                let b = right.map_or("", |line| &b[lines[1][line].clone()]);
                rows.push(Row {
                    lines: [left, right],
                    marks: changed_spans(a, b, Instant::now() < inline_until),
                    changed: true,
                });
            }
            at = [diff.old.end, diff.new.end];
        }
        rows.extend(
            (at[0]..lines[0].len())
                .zip(at[1]..lines[1].len())
                .map(|(a, b)| Row {
                    lines: [Some(a), Some(b)],
                    ..Row::default()
                }),
        );
        Self {
            text,
            lines,
            rows,
            changes,
        }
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
        assert_eq!(row.lines, [Some(0), Some(0)]);
        assert_eq!(row.marks.each_ref().map(Vec::len), [1, 1]);
        assert_eq!(
            row.marks.each_ref().map(|marks| marks[0].clone()),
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
            .set_len(MAX_BYTES + 1)
            .unwrap();
        let options = LoadOptions::new(birchpad_core::Encoding::Utf8);
        assert!(validated_path(dir.path()).is_err());
        assert!(load([&text, &text], options).is_err());
        assert!(load([&text, &binary], options).is_err());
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
            [[Some(0), Some(0)], [None, Some(1)], [Some(1), Some(2)],]
        );
        assert_eq!(diff.changes, [1]);
        assert_eq!(diff.rows[1].marks[1], [0..3]);
        assert_eq!(diff.line(0, 0), "a");
    }
}
