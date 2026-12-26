use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    sync::atomic::AtomicBool,
};

use birchpad_io::large_file::{FileSearchError, LargeFile, MAX_QUERY_BYTES, PAGE_BYTES};

#[cfg(windows)]
#[test]
#[allow(
    unsafe_code,
    reason = "lock a suffix of the test fixture until the handle closes"
)]
fn preview_does_not_read_a_locked_suffix() {
    use std::os::windows::io::AsRawHandle as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("locked");
    fs::write(&path, vec![b'a'; 16384]).unwrap();
    let gate = fs::File::open(&path).unwrap();
    // SAFETY: gate owns a live handle throughout the synchronous call.
    let locked = unsafe {
        windows_sys::Win32::Storage::FileSystem::LockFile(gate.as_raw_handle(), 8192, 0, 8192, 0)
    };
    assert_ne!(locked, 0);
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    assert_eq!(file.page(0).unwrap().text, "a".repeat(PAGE_BYTES as usize));
    assert!(file.page(8192).is_err());
    drop(gate);
    assert!(file.page(8192).is_ok());
}

#[cfg(unix)]
#[test]
fn a_rotated_log_still_owns_a_write_only_alias() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current");
    let alias = dir.path().join("alias");
    fs::write(&path, "original").unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    fs::rename(&path, dir.path().join("previous")).unwrap();
    fs::write(&path, "replacement").unwrap();
    fs::set_permissions(&alias, fs::Permissions::from_mode(0o200)).unwrap();
    assert!(OpenOptions::new().write(true).open(&alias).is_ok());
    assert!(file.owns_file(&alias));
    assert!(!file.owns_file(&path));
}

#[test]
fn file_search_only_reads_the_open_log_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current.log");
    let original = dir.path().join("original");
    fs::write(&path, "\u{feff}sunset").unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    fs::rename(&path, &original).unwrap();
    fs::write(&path, "\u{feff}needle").unwrap();
    let result = file.read_for_search();
    fs::remove_file(&path).unwrap();
    fs::rename(&original, &path).unwrap();
    file.verify_revision().unwrap();
    assert!(matches!(result, Err(FileSearchError::Source(_))));
    assert_eq!(file.read_for_search().unwrap().to_string(), "sunset");
}

#[test]
fn file_search_distinguishes_binary_and_lossy_logs_from_read_errors() {
    use birchpad_io::search_files::Skipped;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("current.log");
    for (bytes, reason) in [(b"a\0b", Skipped::Binary), (b"a\xffb", Skipped::NotExact)] {
        fs::write(&path, bytes).unwrap();
        let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
        assert!(
            matches!(file.read_for_search(), Err(FileSearchError::Skipped(why)) if why == reason)
        );
    }
}

#[test]
fn first_line_file_match_excludes_the_bom_even_before_index_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bom.log");
    fs::write(&path, "\u{feff}abcneedle").unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    for line_start in [0, 3] {
        let page = file.file_match(line_start, 3..9).unwrap();
        assert_eq!(page.bytes, 6..12);
        assert_eq!(page.text, "needle");
    }
}

#[test]
fn file_match_keeps_multiline_spans_up_to_one_viewport_and_checks_byte_boundaries() {
    use birchpad_io::large_file::{ScanError, VIEWPORT_BYTES};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multiline.log");
    let limit = VIEWPORT_BYTES as usize;
    let text = format!("한X\n{}", "Y".repeat(limit * 2));
    fs::write(&path, &text).unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    for len in [4097, limit] {
        let page = file.file_match(0, 3..3 + len).unwrap();
        assert_eq!(&page.text[..len], &text[3..3 + len]);
    }
    for span in [1..4, 0..2, 3..4 + limit] {
        assert!(matches!(file.file_match(0, span), Err(ScanError::Query(_))));
    }
    assert!(file.file_match(u64::MAX, 1..2).is_err());
}

#[test]
fn literal_navigation_matches_the_original_bytes_in_tiny_windows() {
    use birchpad_core::search::Direction::{Backward, Forward};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("raw");
    let data = [
        b"\xef\xbb\xbf\xff\xe2\x82".as_slice(),
        "한💡한💡\r\n�end".as_bytes(),
    ]
    .concat();
    fs::write(&path, &data).unwrap();
    let stop = AtomicBool::new(false);
    let file = LargeFile::open(&path, &stop).unwrap();
    let page = file.viewport(0).unwrap();
    assert_eq!(page.source_offset("��".len()), 6);
    assert_eq!(page.source_offset(page.text.len()), file.len());
    for query in ["한💡", "💡", "�", "\u{feff}", "\r\n", "end", "absent"] {
        let n = query.len() as u64;
        let starts: Vec<_> = data
            .windows(query.len())
            .enumerate()
            .filter(|(i, s)| *i >= 3 && *s == query.as_bytes())
            .map(|(i, _)| i as u64)
            .collect();
        for from in [0, 3, 6, 7, 13, 20, file.len()] {
            for wrap in [false, true] {
                for dir in [Forward, Backward] {
                    let expected = match dir {
                        Forward => starts
                            .iter()
                            .find(|&&i| i >= from)
                            .or_else(|| if wrap { starts.first() } else { None }),
                        Backward => starts
                            .iter()
                            .rev()
                            .find(|&&i| i + n <= from)
                            .or_else(|| if wrap { starts.last() } else { None }),
                    };
                    assert_eq!(
                        birchpad_io::large_file::scan_literal::<2>(
                            3..file.len(),
                            query,
                            from,
                            dir,
                            wrap,
                            &stop,
                            |range| Ok(data[range.start as usize..range.end as usize].to_vec())
                        )
                        .unwrap(),
                        expected.map(|&i| i..i + n)
                    );
                }
            }
        }
    }
}

#[test]
fn a_maximum_length_hit_spanning_a_trimmed_row_is_revealed_in_full() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("max");
    let query = format!("a\r\n{}", "b".repeat(MAX_QUERY_BYTES - 3));
    fs::write(&path, format!("{query}{}", "c".repeat(200000))).unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        file.find(&query, 0, &AtomicBool::new(false)).unwrap(),
        Some(0)
    );
    assert_eq!(
        file.match_viewport(0..query.len() as u64).unwrap().text,
        query
    );
}

#[test]
fn grouped_highlights_stay_in_the_first_lossy_preview_across_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("split.log");
    let boundary = 1 << 20;
    let mut data = vec![b'x'; boundary + 100];
    data[boundary - 140] = 0xff;
    data[boundary - 16] = b'a';
    data[boundary - 3..boundary].copy_from_slice("한".as_bytes());
    data[boundary] = b'a';
    fs::write(&path, data).unwrap();
    let stop = AtomicBool::new(false);
    let file = LargeFile::open(&path, &stop).unwrap();
    let mut scan = file.results("a", true).unwrap();
    let first = scan.next_batch(&stop).unwrap().unwrap().remove(0);
    let next = scan.next_batch(&stop).unwrap().unwrap().remove(0);
    let start = next.preview_start - first.preview_start + next.highlights[0].start;
    assert_eq!(first.text.get(start..start + 1), Some("a"));
    assert_eq!(next.target, boundary..boundary + 1);
}

#[test]
fn dense_log_results_share_the_literal_after_the_preview_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dense.log");
    fs::write(&path, format!("hit{}\n", "x".repeat(509)).repeat(34000)).unwrap();
    let stop = AtomicBool::new(false);
    let file = LargeFile::open(&path, &stop).unwrap();
    let mut scan = file.results("hit", true).unwrap();
    let (mut count, mut bytes, mut shared) = (0, 0, None);
    while let Some(rows) = scan.next_batch(&stop).unwrap() {
        for row in rows {
            assert_eq!(row.line, count);
            assert_eq!(row.target, count * 513..count * 513 + 3);
            if row.text.len() == 3 {
                assert!(std::sync::Arc::ptr_eq(
                    shared.get_or_insert_with(|| row.text.clone()),
                    &row.text
                ));
            } else {
                bytes += row.text.len();
            }
            count += 1;
        }
    }
    assert!(shared.is_some());
    assert!(bytes <= 16 << 20);
    assert_eq!(count, 34000);
}

#[test]
fn streamed_log_hits_match_a_reference_across_reads_and_dense_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ordered");
    let stop = AtomicBool::new(false);
    for (input, query) in [
        (
            format!("{}한💡 한💡\r\n한💡", "x".repeat((1 << 20) - 1)),
            "한💡",
        ),
        (
            format!("{}\r\nfoo foo\rfoo\n", "x".repeat((1 << 20) - 1)),
            "foo",
        ),
        ("abababa\r\naba".repeat(1500), "aba"),
        ("x".repeat(2 << 20), "absent"),
        ("foo\r\nbar foo\r\nbar".into(), "o\r\nb"),
        ("foo foo\n".repeat(2000), "foo"),
        ("foo\r\nbar".to_owned(), "\n"),
    ] {
        fs::write(&path, &input).unwrap();
        let file = LargeFile::open(&path, &stop).unwrap();
        let expected: Vec<_> = input
            .match_indices(query)
            .map(|(i, _)| i..i + query.len())
            .collect();
        let mut stream = file.results(query, false).unwrap();
        let mut actual = Vec::new();
        while let Some(batch) = stream.next_batch(&stop).unwrap() {
            assert!(batch.len() <= 512);
            for row in batch {
                let offset = row.target.start;
                let prefix = &input[..offset];
                let lines = prefix.matches('\n').count() + prefix.matches('\r').count()
                    - prefix.matches("\r\n").count()
                    - usize::from(prefix.ends_with('\r') && input[offset..].starts_with('\n'));
                assert_eq!(row.line, lines);
                assert!(row.text.is_char_boundary(row.highlights[0].end));
                actual.push(row.target);
            }
        }
        assert_eq!(actual, expected);
        let mut grouped = file.results(query, true).unwrap();
        let mut count = 0;
        while let Some(batch) = grouped.next_batch(&stop).unwrap() {
            count += batch.iter().map(|line| line.matches).sum::<usize>();
        }
        assert_eq!(count, expected.len());
        assert!(grouped.next_batch(&AtomicBool::new(true)).is_err());
    }
}

#[test]
fn a_scrolling_fragment_does_not_expose_a_partial_last_row() {
    use birchpad_io::large_file::VIEWPORT_BYTES;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("split.log");
    let exact = format!("{}end", "a".repeat(VIEWPORT_BYTES as usize - 3));
    fs::write(&path, format!("\u{feff}{exact}")).unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    assert!(file.viewport(0).unwrap().text.ends_with("end"));
    for len in [VIEWPORT_BYTES - 2, VIEWPORT_BYTES - 1] {
        let row = "a".repeat(len as usize);
        fs::write(&path, format!("{row}\r\ntail")).unwrap();
        let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(file.viewport(0).unwrap().bytes, 0..len);
        assert_eq!(file.viewport(len + 2).unwrap().text, "tail");
    }
    fs::write(
        &path,
        format!("{}{}", "x\n".repeat(1000), "a".repeat(200000)),
    )
    .unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    assert_eq!(file.viewport(0).unwrap().bytes, 0..1999);
}

#[test]
fn compact_index_tracks_dense_breaks_and_cross_block_crlf() {
    use birchpad_io::large_file::LineIndex;
    let mut bytes = vec![b'\n'; 65535];
    bytes.extend_from_slice(b"\r\n\rX\nlast");
    let index = LineIndex::from_bytes(&bytes);
    assert_eq!(index.available(), 65539);
    for n in 1..=65536 {
        assert_eq!(index.line_start(n), Some(n - 1));
    }
    assert_eq!(index.line_at(65536), Some(65536));
    assert_eq!(index.line_start(65537), Some(65537));
    assert_eq!(index.line_start(65538), Some(65538));
    assert_eq!(index.line_start(65539), Some(65540));
    assert_eq!(index.line_start(65540), None);
    assert_eq!(LineIndex::from_bytes(b"").available(), 1);
    assert_eq!(LineIndex::from_bytes(b"x\n").available(), 2);
}

#[test]
fn index_progress_is_cancellable_and_keeps_original_offsets() {
    use birchpad_io::large_file::LineIndex;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("indexed");
    let mut bytes = b"\xef\xbb\xbf\xff\n".to_vec();
    bytes.resize(8 * 1024 * 1024 - 1, b'a');
    bytes.extend_from_slice("\r\n💡\nlast".as_bytes());
    fs::write(&path, bytes).unwrap();
    let stop = AtomicBool::new(false);
    let source = LargeFile::open(&path, &stop).unwrap();
    let mut index = LineIndex::default();
    index.extend(source.index_batch(0, &stop).unwrap());
    assert_eq!(index.available(), 2);
    assert_eq!(index.line_start(1), Some(3));
    assert_eq!(index.line_start(2), Some(5));
    assert_eq!(index.line_at(source.len()), None);
    assert!(
        source
            .index_batch(index.scanned(), &AtomicBool::new(true))
            .is_err()
    );
    index.extend(source.index_batch(index.scanned(), &stop).unwrap());
    assert_eq!(index.available(), 4);
    assert_eq!(index.line_start(3), Some(8 * 1024 * 1024 + 1));
    assert_eq!(
        source.viewport(index.line_start(4).unwrap()).unwrap().text,
        "last"
    );
    assert_eq!(index.line_at(source.len()), Some(4));
}

#[test]
fn preview_keeps_utf8_scalars_together_in_a_very_long_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long-line");
    let text = format!(
        "{}💡x{}",
        "a".repeat(PAGE_BYTES as usize - 2),
        "b".repeat(9000)
    );
    fs::write(&path, &text).unwrap();
    let file = LargeFile::open(&path, &AtomicBool::new(false)).unwrap();
    let first = file.page(0).unwrap();
    let second = file.page(PAGE_BYTES).unwrap();
    assert_eq!(first.bytes.end, second.bytes.start);
    assert_eq!(first.bytes.end, PAGE_BYTES - 2);
    assert!(second.text.starts_with("💡x"));
    assert_eq!(first.text + &second.text, text[..second.bytes.end as usize]);
    assert!(file.page(u64::MAX).unwrap().text.is_empty());
}

#[test]
fn preview_and_search_read_unaligned_ranges() {
    let boundary = 64 * 1024;
    let marker = "page-64k";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unaligned");
    let text = format!("{}{marker}{}", "x".repeat(boundary), "y".repeat(boundary));
    fs::write(&path, text).unwrap();
    let cancel = AtomicBool::new(false);
    let file = LargeFile::open(&path, &cancel).unwrap();
    for offset in [boundary - 1, boundary, boundary + PAGE_BYTES as usize] {
        let page = file.page(offset as u64).unwrap();
        assert_eq!(page.bytes.start, offset as u64);
        assert!(page.text.starts_with(match offset.cmp(&boundary) {
            std::cmp::Ordering::Less => "xpage-64k",
            std::cmp::Ordering::Equal => marker,
            std::cmp::Ordering::Greater => "y",
        }));
    }
    assert_eq!(
        file.find(marker, (boundary - 1) as u64, &cancel).unwrap(),
        Some(boundary as u64)
    );
}

#[test]
fn literal_search_spans_windows_and_can_continue_at_a_byte_offset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("search");
    let edge = 1024 * 1024 - 2;
    let text = format!("{}éclair éclair", "x".repeat(edge));
    fs::write(&path, text).unwrap();
    let cancel = AtomicBool::new(false);
    let file = LargeFile::open(&path, &cancel).unwrap();
    assert_eq!(file.find("éclair", 0, &cancel).unwrap(), Some(edge as u64));
    let second = edge + "éclair ".len();
    assert_eq!(
        file.find("éclair", edge as u64 + 1, &cancel).unwrap(),
        Some(second as u64)
    );
    assert_eq!(file.find("Éclair", 0, &cancel).unwrap(), None);
    assert_eq!(
        file.find("éclair", second as u64 + 1, &cancel).unwrap(),
        None
    );
}

#[test]
fn detected_changes_invalidate_reads_and_searches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live");
    let cancel = AtomicBool::new(false);
    for change in ["append", "truncate", "rewrite", "replace", "missing"] {
        fs::write(&path, "first").unwrap();
        let file = LargeFile::open(&path, &cancel).unwrap();
        let modified = path.metadata().unwrap().modified().unwrap();
        match change {
            "append" => {
                use std::io::Write as _;
                OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap()
                    .write_all(b" more")
                    .unwrap();
            }
            "truncate" => fs::write(&path, "").unwrap(),
            "rewrite" => {
                fs::write(&path, "other").unwrap();
                OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(modified - std::time::Duration::from_secs(60))
                    .unwrap();
            }
            "replace" => {
                let replacement = dir.path().join("new");
                fs::write(&replacement, "other").unwrap();
                OpenOptions::new()
                    .write(true)
                    .open(&replacement)
                    .unwrap()
                    .set_modified(modified)
                    .unwrap();
                fs::rename(replacement, &path).unwrap();
            }
            _ => fs::remove_file(&path).unwrap(),
        }
        assert!(file.page(0).is_err(), "{change}");
        assert!(file.find("first", 0, &cancel).is_err(), "{change}");
    }
}

#[test]
fn bom_and_malformed_sequences_keep_source_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bytes");
    let cancel = AtomicBool::new(false);
    for bom in [[0xff, 0xfe], [0xfe, 0xff]] {
        fs::write(&path, bom).unwrap();
        assert_eq!(
            LargeFile::open(&path, &cancel).err().unwrap().kind(),
            ErrorKind::InvalidData
        );
    }
    fs::write(&path, b"\xef\xbb\xbfA\r\n\xffB").unwrap();
    let file = LargeFile::open(&path, &cancel).unwrap();
    let page = file.page(1).unwrap();
    assert_eq!(page.bytes, 3..8);
    assert_eq!(page.text, "A\r\n�B");
    assert_eq!(file.find("B", 0, &cancel).unwrap(), Some(7));
    assert_eq!(file.page(8).unwrap().bytes, 8..8);
    let mut bad = vec![b'a'; PAGE_BYTES as usize - 1];
    bad.extend_from_slice(b"\xe2\x82Z");
    fs::write(&path, bad).unwrap();
    let file = LargeFile::open(&path, &cancel).unwrap();
    assert_eq!(file.page(0).unwrap().bytes.end, PAGE_BYTES - 1);
    assert_eq!(file.page(PAGE_BYTES).unwrap().text, "�Z");
}

#[test]
fn refusing_directories_and_cancelled_io_and_handling_empty_and_invalid_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("odd");
    let cancel = AtomicBool::new(false);
    let stopped = AtomicBool::new(true);
    assert_eq!(
        LargeFile::open(dir.path(), &cancel).err().unwrap().kind(),
        ErrorKind::InvalidInput
    );
    fs::write(&path, []).unwrap();
    assert_eq!(
        LargeFile::open(&path, &stopped).err().unwrap().kind(),
        ErrorKind::Interrupted
    );
    let empty = LargeFile::open(&path, &cancel).unwrap();
    assert!(empty.is_empty());
    assert_eq!(empty.page(0).unwrap().bytes, 0..0);
    assert_eq!(empty.find("x", 0, &cancel).unwrap(), None);
    for query in [String::new(), "a".repeat(MAX_QUERY_BYTES + 1)] {
        assert_eq!(
            empty.find(&query, 0, &cancel).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(
        empty.find("x", 0, &stopped).unwrap_err().kind(),
        ErrorKind::Interrupted
    );

    fs::write(&path, b"alpha\xFF\x80omega").unwrap();
    let file = LargeFile::open(&path, &cancel).unwrap();
    assert_eq!(file.page(0).unwrap().text, "alpha��omega");
    assert_eq!(file.find("omega", 0, &cancel).unwrap(), Some(7));
}

#[test]
fn sparse_multigigabyte_file_can_preview_and_search_offsets_past_two_gibibytes() {
    use std::{
        fs::File,
        io::{Seek as _, SeekFrom, Write as _},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sparse");
    let offset = 2 * 1024 * 1024 * 1024 + 8192;
    let mut source = File::create(&path).unwrap();
    source.seek(SeekFrom::Start(offset)).unwrap();
    source.write_all(b"past two gigabytes").unwrap();
    drop(source);
    let cancel = AtomicBool::new(false);
    let file = LargeFile::open(&path, &cancel).unwrap();
    assert_eq!(file.len(), offset + 18);
    assert!(matches!(
        file.read_for_search(),
        Err(FileSearchError::Skipped(
            birchpad_io::search_files::Skipped::Failed
        ))
    ));
    let mut index = birchpad_io::large_file::LineIndex::default();
    while index.scanned() < file.len() {
        index.extend(file.index_batch(index.scanned(), &cancel).unwrap());
    }
    assert_eq!(index.line_at(offset), Some(1));
    assert_eq!(index.available(), 1);
    assert_eq!(file.page(offset).unwrap().text, "past two gigabytes");
    assert_eq!(
        file.find("two", offset - 6, &cancel).unwrap(),
        Some(offset + 5)
    );
}

fn regex_query(pattern: &str) -> birchpad_core::search::Query {
    birchpad_core::search::Query {
        pattern: pattern.into(),
        mode: birchpad_core::search::SearchMode::Regex,
        match_case: true,
        ..Default::default()
    }
}

#[test]
fn log_regex_agrees_with_whole_document_across_splits() {
    use birchpad_core::{
        Rope,
        search::{Direction, Searcher, line_hits},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lines");
    let stop = AtomicBool::new(false);
    for pad in 65521..65538 {
        let text = format!("{}\r\n한💡42 한💡1\rfoo1\n한💡99", "x".repeat(pad));
        fs::write(&path, format!("\u{feff}{text}")).unwrap();
        let file = LargeFile::open(&path, &stop).unwrap();
        let q = regex_query(r"(한💡|foo)\d+\b");
        let rope = Rope::from_str(&text);
        let spans = Searcher::new(&q).unwrap().find_all(&rope);
        for grouped in [false, true] {
            let mut scan = file.scan(&q, grouped).unwrap();
            let mut rows = vec![];
            while let Some(batch) = scan.next_batch(&stop).unwrap() {
                rows.extend(batch);
            }
            if grouped {
                let reference = line_hits(&rope, &spans);
                assert_eq!(rows.len(), reference.len());
                for (a, b) in rows.iter().zip(reference) {
                    let offset = 3 + birchpad_core::motion::line_range(&rope, b.line).start;
                    assert_eq!(
                        (a.line, a.matches, a.target.clone()),
                        (
                            b.line,
                            b.matches,
                            b.target.start + offset..b.target.end + offset
                        )
                    );
                    assert_eq!(a.highlights, b.highlights);
                }
            } else {
                assert_eq!(
                    rows.iter()
                        .map(|r| r.target.start - 3..r.target.end - 3)
                        .collect::<Vec<_>>(),
                    spans
                );
            }
        }
        assert_eq!(
            file.find_query(&q, 0, Direction::Backward, true, &stop)
                .unwrap()
                .unwrap()
                .end,
            file.len()
        );
    }
}

#[test]
fn log_regex_rejects_unsafe_syntax_before_reading_and_reports_partial_failures() {
    use birchpad_io::large_file::ScanError;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad");
    for tail in [vec![0xff], vec![b'x'; 131073]] {
        let stop = AtomicBool::new(false);
        fs::write(&path, [b"foo\n".repeat(20000), tail].concat()).unwrap();
        let file = LargeFile::open(&path, &stop).unwrap();
        for p in [
            r"(?i)foo",
            r"foo(?=o)",
            r"(?<=o)o",
            r"(o)\1",
            r"^foo",
            r"foo$",
            r"foo\s",
            r"[^a]",
            r"(?s).",
            r"a*",
            r"\Afoo",
            r"foo|\r",
        ] {
            assert!(
                matches!(file.scan(&regex_query(p),true),Err(ScanError::Query(m)) if m==birchpad_i18n::t!("large-file.regex-unsupported")),
                "{p}"
            );
        }
        let mut q = regex_query("fo.");
        q.dot_matches_newline = true;
        assert!(file.scan(&q, true).is_err());
        q.dot_matches_newline = false;
        let mut scan = file.scan(&q, true).unwrap();
        assert!(scan.next_batch(&AtomicBool::new(true)).is_err());
        let mut hits = 0;
        loop {
            match scan.next_batch(&stop) {
                Ok(Some(batch)) => hits += batch.len(),
                Err(ScanError::Query(_)) => break,
                _ => panic!("expected a scan error"),
            }
        }
        assert!(hits > 0);
        assert_eq!(file.find("foo", 0, &stop).unwrap(), Some(0));
    }
}

#[test]
fn log_regex_rnti_workload_counts_and_navigates_every_row() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events");
    let block = format!("{:x<1022}\r\n", "RNTI=0xABcd DRX ").repeat(1024);
    let mut out = fs::File::create(&path).unwrap();
    for _ in 0..100 {
        out.write_all(block.as_bytes()).unwrap();
    }
    drop(out);
    let stop = AtomicBool::new(false);
    let file = LargeFile::open(&path, &stop).unwrap();
    let q = regex_query(r"RNTI=0x[0-9A-Fa-f]{4}.*\bDRX\b");
    let mut scan = file.scan(&q, true).unwrap();
    let mut n = 0;
    while let Some(batch) = scan.next_batch(&stop).unwrap() {
        for row in batch {
            assert_eq!(
                (row.line, row.matches, row.target),
                (n, 1, n * 1024..n * 1024 + 15)
            );
            n += 1;
        }
    }
    assert_eq!(n, 102400);
}

#[test]
fn log_regex_find_preserves_cursor_context_and_overlaps() {
    use birchpad_core::{
        Rope,
        search::{Direction, Searcher},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cursor");
    let text = "aaa\r\n漢aaa\nbbb";
    fs::write(&path, text).unwrap();
    let rope = Rope::from_str(text);
    let stop = AtomicBool::new(false);
    let file = LargeFile::open(&path, &stop).unwrap();
    for pattern in ["aa", "a+", r"\baa", r"aa\b", "b+"] {
        let q = regex_query(pattern);
        let engine = Searcher::new(&q).unwrap();
        for from in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            for wrap in [false, true] {
                for dir in [Direction::Forward, Direction::Backward] {
                    let expected = engine
                        .find(&rope, from, dir, wrap)
                        .map(|r| r.start as u64..r.end as u64);
                    assert_eq!(
                        file.find_query(&q, from as u64, dir, wrap, &stop).unwrap(),
                        expected,
                        "{pattern} {from} {dir:?} wrap={wrap}"
                    );
                }
            }
        }
    }
}

#[test]
fn log_regex_preview_limits_keep_exact_destinations() {
    use birchpad_io::large_file::LogScan;
    let stop = AtomicBool::new(false);
    let q = regex_query(".+");
    let input = format!(
        "{}\r\n{}💡\n{}",
        "a".repeat(131072),
        "b".repeat(127),
        "x".repeat(128)
    );
    let mut scan = LogScan::from_bytes(input.as_bytes(), &q, true, 65536).unwrap();
    let mut rows = Vec::new();
    while let Some(batch) = scan.next_batch(&stop).unwrap() {
        rows.extend(batch);
    }
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].target, 0..131072);
    assert_eq!(rows[0].text.len(), 128);
    assert_eq!(rows[0].clipped_end, Some(131072));
    assert_eq!(rows[1].text.len(), 127);
    assert_eq!(rows[1].target.len(), 131);
    assert_eq!(rows[2].text.len(), 128);
    assert_eq!(rows[2].clipped_end, None);
    let input = format!("{}\n", "x".repeat(128)).repeat(131073);
    let mut scan = LogScan::from_bytes(input.as_bytes(), &q, true, 65536).unwrap();
    let mut n = 0;
    while let Some(batch) = scan.next_batch(&stop).unwrap() {
        for row in batch {
            assert_eq!(row.target, n * 129..n * 129 + 128);
            if n < 131072 {
                assert_eq!(row.text.len(), 128);
            } else {
                assert_eq!(row.text.as_ref(), "…");
            }
            n += 1;
        }
    }
    assert_eq!(n, 131073);
}

#[test]
fn log_regex_tiny_reads_keep_split_crlf_and_unicode() {
    let q = regex_query("한[0-9]");
    let stop = AtomicBool::new(false);
    for block in 1..=8 {
        let mut scan = birchpad_io::large_file::LogScan::from_bytes(
            "한1\r\n한2한3".as_bytes(),
            &q,
            true,
            block,
        )
        .unwrap();
        let mut rows = Vec::new();
        while let Some(batch) = scan.next_batch(&stop).unwrap() {
            rows.extend(batch);
        }
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[1].line, rows[1].matches, rows[1].target.clone()),
            (1, 2, 6..10)
        );
    }
}

#[test]
fn log_regex_query_and_delivery_limits_are_inclusive() {
    use birchpad_io::large_file::{LogScan, ScanError};
    let stop = AtomicBool::new(false);
    let q = regex_query(&"a".repeat(MAX_QUERY_BYTES));
    let input = q.pattern.as_bytes();
    let mut scan = LogScan::from_bytes(input, &q, true, 65536).unwrap();
    assert!(scan.next_batch(&stop).unwrap().unwrap().is_empty());
    assert_eq!(
        scan.next_batch(&stop).unwrap().unwrap()[0].target,
        0..MAX_QUERY_BYTES
    );
    assert!(scan.next_batch(&stop).unwrap().is_none());
    let over = regex_query(&"a".repeat(MAX_QUERY_BYTES + 1));
    assert!(matches!(
        LogScan::from_bytes(input, &over, true, 65536),
        Err(ScanError::Query(_))
    ));
    let q = regex_query("a");
    for grouped in [false, true] {
        for count in [512, 513] {
            let data = if grouped { "a\n" } else { "a" }.repeat(count);
            let mut scan = LogScan::from_bytes(data.as_bytes(), &q, grouped, 65536).unwrap();
            let mut sizes = Vec::new();
            let mut n = 0;
            while let Some(rows) = scan.next_batch(&stop).unwrap() {
                if !rows.is_empty() {
                    sizes.push(rows.len());
                }
                for row in rows {
                    let start = n * if grouped { 2 } else { 1 };
                    assert_eq!(row.target, start..start + 1);
                    n += 1;
                }
            }
            assert_eq!(n, count);
            assert_eq!(
                sizes,
                if count == 512 {
                    vec![512]
                } else {
                    vec![512, 1]
                }
            );
        }
    }
}
