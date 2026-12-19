use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    sync::atomic::AtomicBool,
};

use birchpad_io::large_file::{LargeFile, MAX_QUERY_BYTES, PAGE_BYTES};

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
fn preview_and_search_remap_unaligned_read_only_windows() {
    // A view starting one byte before a Windows 64 KiB mapping boundary
    // exercises the library's offset adjustment on each remap.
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
fn source_truncation_overwrite_and_replacement_do_not_change_mapped_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live");
    fs::write(&path, "original contents").unwrap();
    let cancel = AtomicBool::new(false);
    let file = LargeFile::open(&path, &cancel).unwrap();

    OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&path)
        .unwrap();
    assert_eq!(file.page(0).unwrap().text, "original contents");
    fs::write(&path, "overwritten").unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "replacement").unwrap();

    assert_eq!(file.page(0).unwrap().text, "original contents");
    assert_eq!(file.find("contents", 0, &cancel).unwrap(), Some(9));
    assert_eq!(file.find("replacement", 0, &cancel).unwrap(), None);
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

// Other platforms may allocate dense temporary snapshots; Unix CI uses local sparse-capable
// filesystems. This fixture exceeds the regular editor-open limit without allocating gigabytes.
#[cfg(unix)]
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
    assert_eq!(file.page(offset).unwrap().text, "past two gigabytes");
    assert_eq!(
        file.find("two", offset - 6, &cancel).unwrap(),
        Some(offset + 5)
    );
}
