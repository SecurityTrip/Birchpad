//! Read-only, window-independent access to large UTF-8 delimited files.
//!
//! Scanning and reading are blocking and must run off the UI thread. The index never
//! stores field contents or more than a bounded number of byte offsets. Pages retain
//! only a prefix of visible fields; export writes a decoded field to a stream.

use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

use crate::csv::{Delimiter, detect_delimiter};

pub const MAX_PAGE_ROWS: usize = 64;
pub const MAX_PAGE_COLUMNS: usize = 32;
pub const MAX_PREVIEW_BYTES: usize = 512;
pub const MAX_FRAGMENT_BYTES: usize = 64 * 1024;
const BUFFER_BYTES: usize = 64 * 1024;
const MAX_CHECKPOINTS: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("CSV operation cancelled")]
    Cancelled,
    #[error("CSV file changed; reopen it to read the new contents")]
    Changed,
    #[error("CSV source is not a regular file")]
    NotRegular,
    #[error("CSV file is UTF-16 or UTF-32; convert it to UTF-8 before opening")]
    UnsupportedEncoding,
    #[error("CSV source is not valid UTF-8 at byte {offset}; convert it to UTF-8 before opening")]
    InvalidUtf8 { offset: u64 },
    #[error("Invalid CSV at record {row}, byte {offset}: {reason}")]
    Malformed {
        /// One-based logical record number (empty separator lines are skipped).
        row: u64,
        /// Zero-based file byte offset.
        offset: u64,
        reason: &'static str,
    },
    #[error("CSV cell does not exist")]
    CellOutOfRange,
    #[error("CSV cell offset is outside the value or splits a UTF-8 character")]
    InvalidOffset,
    #[error("Cannot read or write CSV data: {0}")]
    Io(#[from] io::Error),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub bytes: u64,
    pub total_bytes: u64,
    pub rows: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// UTF-8-safe decoded prefix of the field (doubled quotes are unescaped).
    pub text: String,
    /// The field has more decoded bytes than `text`.
    pub truncated: bool,
    /// Total decoded UTF-8 bytes, not including CSV quote syntax.
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub first_row: u64,
    pub first_column: u64,
    /// Rows shorter than the requested window have fewer cells; an empty field is
    /// still a cell. Consumers may lay out missing fields as blank placeholders.
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellFragment {
    pub text: String,
    /// Offset in the decoded UTF-8 value.
    pub offset: u64,
    /// Use as the next offset for continued reading.
    pub next_offset: u64,
    pub more: bool,
}

/// A reusable snapshot of the file's metadata and sparse offsets. Readers share one
/// pinned file and serialize seeks; cancel obsolete requests before starting new ones.
#[derive(Debug)]
pub struct Index {
    path: PathBuf,
    file: Mutex<File>,
    stamp: Stamp,
    marks: Checkpoints,
    rows: u64,
    columns: u64,
    delimiter: Delimiter,
}

impl Index {
    /// Scan the file, validating UTF-8 and quoting. The callback receives byte/record
    /// progress between bounded input chunks; return false to cancel.
    pub fn scan(
        path: PathBuf,
        delimiter: Option<Delimiter>,
        mut progress: impl FnMut(Progress) -> bool,
    ) -> Result<Self, Error> {
        // Check before opening as regular file open flags are not portable for FIFOs.
        if !fs::metadata(&path)?.is_file() {
            return Err(Error::NotRegular);
        }
        let mut file = File::open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(Error::NotRegular);
        }
        let stamp = Stamp::new(&metadata)?;
        verify_source(&path, &file, &stamp)?;
        if !progress(Progress {
            total_bytes: stamp.len,
            ..Progress::default()
        }) {
            return Err(Error::Cancelled);
        }

        let mut sample = Vec::new();
        (&mut file)
            .take(BUFFER_BYTES as u64)
            .read_to_end(&mut sample)?;
        if sample.starts_with(&[0xff, 0xfe])
            || sample.starts_with(&[0xfe, 0xff])
            || sample.starts_with(&[0, 0, 0xfe, 0xff])
        {
            return Err(Error::UnsupportedEncoding);
        }
        let data_start = if sample.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        };
        let sniff = &sample[data_start..];
        let sniff = match std::str::from_utf8(sniff) {
            Ok(valid) => valid,
            Err(error) if error.error_len().is_none() && stamp.len > sample.len() as u64 => {
                std::str::from_utf8(&sniff[..error.valid_up_to()]).unwrap_or_default()
            }
            Err(error) => {
                return Err(Error::InvalidUtf8 {
                    offset: (data_start + error.valid_up_to()) as u64,
                });
            }
        };
        let delimiter = delimiter.unwrap_or_else(|| detect_delimiter(sniff));
        let mut input = Input::at(&mut file, data_start as u64, stamp.len)?;
        let mut marks = Checkpoints::new();
        let mut rows = 0;
        let mut columns = 0;
        let scan = (|| {
            while let ReadRecord::Complete(record) = reread(
                &mut input,
                delimiter,
                rows,
                &mut |bytes| {
                    progress(Progress {
                        bytes,
                        total_bytes: stamp.len,
                        rows,
                    })
                },
                &mut |_| Ok(true),
            )? {
                marks.record(rows, record.start);
                rows += 1;
                columns = columns.max(record.columns);
            }
            if !progress(Progress {
                bytes: stamp.len,
                total_bytes: stamp.len,
                rows,
            }) {
                return Err(Error::Cancelled);
            }
            Ok(())
        })();
        // Prefer reporting a changed source over an apparent truncation or bad quoting.
        verify_source(&path, &file, &stamp)?;
        scan?;

        Ok(Self {
            path,
            file: Mutex::new(file),
            stamp,
            marks,
            rows,
            columns,
            delimiter,
        })
    }

    pub const fn rows(&self) -> u64 {
        self.rows
    }

    /// The largest actual field count of any record.
    pub const fn columns(&self) -> u64 {
        self.columns
    }

    pub const fn delimiter(&self) -> Delimiter {
        self.delimiter
    }

    pub const fn total_bytes(&self) -> u64 {
        self.stamp.len
    }

    /// Read a bounded tile of zero-based rows and columns. Extra requested rows or
    /// columns are clamped to `MAX_PAGE_ROWS` and `MAX_PAGE_COLUMNS`.
    pub fn read_page(
        &self,
        first_row: u64,
        row_count: usize,
        first_column: u64,
        column_count: usize,
        mut keep: impl FnMut() -> bool,
    ) -> Result<Page, Error> {
        let mut page = Page {
            first_row,
            first_column,
            rows: Vec::new(),
        };
        if !keep() {
            return Err(Error::Cancelled);
        }
        let mut file = self.file()?;
        let result = (|| {
            let count = u64::try_from(row_count.min(MAX_PAGE_ROWS)).unwrap_or_default();
            let end = first_row.saturating_add(count).min(self.rows);
            if first_row >= end {
                return Ok(());
            }
            let columns = column_count.min(MAX_PAGE_COLUMNS);
            let mut monitor = |_| keep();
            let mut input = self.seek_row(&mut file, first_row, &mut monitor)?;
            for row in first_row..end {
                let mut scratch = (0..columns).map(|_| Prefix::default()).collect::<Vec<_>>();
                let ReadRecord::Complete(record) = reread(
                    &mut input,
                    self.delimiter,
                    row,
                    &mut monitor,
                    &mut |event| {
                        if let FieldEvent::Data { column, text } = event
                            && let Some(local) = column.checked_sub(first_column)
                            && local < columns as u64
                        {
                            scratch[local as usize].add(text);
                        }
                        Ok(true)
                    },
                )?
                else {
                    return Err(Error::Changed);
                };
                let actual = record
                    .columns
                    .saturating_sub(first_column)
                    .min(columns as u64) as usize;
                page.rows.push(
                    scratch
                        .into_iter()
                        .take(actual)
                        .map(Prefix::finish)
                        .collect(),
                );
            }
            Ok(())
        })();
        self.complete_read(&file, result)?;
        Ok(page)
    }

    /// Read part of a field without loading the complete value. Offsets are decoded
    /// UTF-8 bytes and must be at a character boundary. For progressively reading a
    /// value, pass the previous `next_offset`. The request size is clamped to four bytes
    /// to 64 KiB (minimum four bytes so every character can fit).
    pub fn read_cell_fragment(
        &self,
        row: u64,
        column: u64,
        offset: u64,
        bytes: usize,
        mut keep: impl FnMut() -> bool,
    ) -> Result<CellFragment, Error> {
        let limit = bytes.clamp(4, MAX_FRAGMENT_BYTES);
        let mut collected = Vec::new();
        let mut skip = offset;
        let mut ended = false;
        self.visit_cell(row, column, &mut keep, |event| match event {
            CellEvent::Data(mut txt) => {
                let skipped = skip.min(txt.len() as u64) as usize;
                skip -= skipped as u64;
                txt = &txt[skipped..];
                let take = txt.len().min(limit + 1 - collected.len());
                collected.extend_from_slice(&txt[..take]);
                Ok(collected.len() <= limit)
            }
            CellEvent::End => {
                ended = true;
                Ok(false)
            }
        })?;
        if skip != 0 {
            return Err(Error::InvalidOffset);
        }
        let cap = collected.len().min(limit);
        let prefix = match std::str::from_utf8(&collected[..cap]) {
            Ok(prefix) => prefix,
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&collected[..error.valid_up_to()]).unwrap_or_default()
            }
            Err(_) => return Err(Error::InvalidOffset),
        };
        let more = !ended || prefix.len() < collected.len();
        Ok(CellFragment {
            text: prefix.to_owned(),
            offset,
            next_offset: offset + prefix.len() as u64,
            more,
        })
    }

    /// Stream one exact decoded cell value to a writer, returning its UTF-8 byte length.
    /// A caller writing to disk should use a temporary file and publish it only on success:
    /// cancellation or a changed source can be detected after some bytes were written.
    pub fn copy_cell_to(
        &self,
        row: u64,
        column: u64,
        writer: &mut impl Write,
        mut keep: impl FnMut() -> bool,
    ) -> Result<u64, Error> {
        let mut bytes = 0;
        self.visit_cell(row, column, &mut keep, |event| match event {
            CellEvent::Data(text) => {
                writer.write_all(text)?;
                bytes += text.len() as u64;
                Ok(true)
            }
            CellEvent::End => Ok(false),
        })?;
        Ok(bytes)
    }

    fn visit_cell(
        &self,
        row: u64,
        column: u64,
        keep: &mut impl FnMut() -> bool,
        mut visit: impl FnMut(CellEvent<'_>) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        if row >= self.rows || column >= self.columns {
            return Err(Error::CellOutOfRange);
        }
        if !keep() {
            return Err(Error::Cancelled);
        }
        let mut file = self.file()?;
        let result = (|| {
            let mut monitor = |_| keep();
            let mut input = self.seek_row(&mut file, row, &mut monitor)?;
            let mut found = false;
            let record = reread(
                &mut input,
                self.delimiter,
                row,
                &mut monitor,
                &mut |event| match event {
                    FieldEvent::Data { column: at, text } if at == column => {
                        found = true;
                        visit(CellEvent::Data(text))
                    }
                    FieldEvent::End { column: at } if at == column => {
                        found = true;
                        visit(CellEvent::End)
                    }
                    _ => Ok(true),
                },
            )?;
            if matches!(record, ReadRecord::Eof) {
                return Err(Error::Changed);
            }
            if found {
                Ok(())
            } else {
                Err(Error::CellOutOfRange)
            }
        })();
        self.complete_read(&file, result)
    }

    fn seek_row<'a>(
        &self,
        file: &'a mut File,
        row: u64,
        keep: &mut impl FnMut(u64) -> bool,
    ) -> Result<Input<'a>, Error> {
        let (start_row, start_offset) = self.marks.at(row).ok_or(Error::Changed)?;
        let mut input = Input::at(file, start_offset, self.stamp.len)?;
        for row in start_row..row {
            if !matches!(
                reread(&mut input, self.delimiter, row, keep, &mut |_| Ok(true))?,
                ReadRecord::Complete(_)
            ) {
                return Err(Error::Changed);
            }
        }
        Ok(input)
    }

    fn file(&self) -> Result<MutexGuard<'_, File>, Error> {
        let file = self
            .file
            .lock()
            .map_err(|_| io::Error::other("CSV reader was interrupted"))?;
        verify_source(&self.path, &file, &self.stamp)?;
        Ok(file)
    }

    fn complete_read<T>(&self, file: &File, result: Result<T, Error>) -> Result<T, Error> {
        verify_source(&self.path, file, &self.stamp)?;
        result
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    unix_identity: (u64, u64, i64, i64),
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}

impl Stamp {
    fn new(metadata: &Metadata) -> Result<Self, Error> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Ok(Self {
            len: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            unix_identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
        })
    }
}

/// Check the pinned handle and the path at both ends of each operation. This guards
/// normal edits/truncation/replacement, not adversarial changes that preserve metadata.
fn verify_source(path: &Path, file: &File, stamp: &Stamp) -> Result<(), Error> {
    let path_metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            Error::Changed
        } else {
            Error::Io(error)
        }
    })?;
    if !path_metadata.is_file()
        || Stamp::new(&path_metadata)? != *stamp
        || Stamp::new(&file.metadata()?)? != *stamp
    {
        return Err(Error::Changed);
    }
    Ok(())
}

#[derive(Debug)]
struct Checkpoints {
    stride: u64,
    offsets: Vec<u64>,
}

impl Checkpoints {
    fn new() -> Self {
        Self {
            stride: 1,
            offsets: Vec::new(),
        }
    }

    fn record(&mut self, row: u64, offset: u64) {
        if !row.is_multiple_of(self.stride) {
            return;
        }
        if self.offsets.len() == MAX_CHECKPOINTS {
            // Keep the even checkpoints and double the distance to the next.
            for index in 0..MAX_CHECKPOINTS / 2 {
                self.offsets[index] = self.offsets[index * 2];
            }
            self.offsets.truncate(MAX_CHECKPOINTS / 2);
            self.stride *= 2;
        }
        if row.is_multiple_of(self.stride) {
            self.offsets.push(offset);
        }
    }

    fn at(&self, row: u64) -> Option<(u64, u64)> {
        let index = row / self.stride;
        let byte = *self.offsets.get(usize::try_from(index).ok()?)?;
        Some((index * self.stride, byte))
    }
}

#[derive(Default)]
struct Prefix {
    bytes: u64,
    stored: Vec<u8>,
}

impl Prefix {
    fn add(&mut self, text: &[u8]) {
        self.bytes += text.len() as u64;
        let take = text.len().min(MAX_PREVIEW_BYTES - self.stored.len());
        self.stored.extend_from_slice(&text[..take]);
    }

    fn finish(mut self) -> Cell {
        // The entire file was validated; only cutting a trailing character is possible.
        if let Err(error) = std::str::from_utf8(&self.stored) {
            self.stored.truncate(error.valid_up_to());
        }
        let text = String::from_utf8(self.stored).unwrap_or_default();
        Cell {
            truncated: (text.len() as u64) < self.bytes,
            text,
            bytes: self.bytes,
        }
    }
}

struct Input<'a> {
    file: &'a mut File,
    buf: Box<[u8]>,
    base: u64,
    cursor: usize,
    valid: usize,
    carry: usize,
    remaining: u64,
    eof: bool,
}

impl<'a> Input<'a> {
    fn at(file: &'a mut File, byte: u64, end: u64) -> Result<Self, Error> {
        file.seek(SeekFrom::Start(byte))?;
        Ok(Self {
            file,
            buf: vec![0; BUFFER_BYTES].into_boxed_slice(),
            base: byte,
            cursor: 0,
            valid: 0,
            carry: 0,
            remaining: end.saturating_sub(byte),
            eof: false,
        })
    }

    fn position(&self) -> u64 {
        self.base + self.cursor as u64
    }

    fn advance(&mut self, count: usize) {
        self.cursor += count;
    }

    fn chunk(&self) -> &[u8] {
        &self.buf[self.cursor..self.valid]
    }

    fn ensure(&mut self, keep: &mut impl FnMut(u64) -> bool) -> Result<bool, Error> {
        if self.cursor < self.valid {
            return Ok(true);
        }
        if self.eof {
            return Ok(false);
        }
        if !keep(self.position()) {
            return Err(Error::Cancelled);
        }
        self.buf.copy_within(self.valid..self.valid + self.carry, 0);
        self.base += self.valid as u64;
        self.cursor = 0;
        let mut n = self.carry;
        while n < self.buf.len() {
            if self.remaining == 0 {
                self.eof = true;
                break;
            }
            let take = self.remaining.min((self.buf.len() - n) as u64) as usize;
            match self.file.read(&mut self.buf[n..n + take]) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(read) => {
                    n += read;
                    self.remaining -= read as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        self.valid = match std::str::from_utf8(&self.buf[..n]) {
            Ok(_) => n,
            Err(error) if error.error_len().is_none() && !self.eof => error.valid_up_to(),
            Err(error) => {
                return Err(Error::InvalidUtf8 {
                    offset: self.base + error.valid_up_to() as u64,
                });
            }
        };
        self.carry = n - self.valid;
        Ok(self.valid != 0)
    }
}

struct Record {
    start: u64,
    columns: u64,
}

enum ReadRecord {
    Complete(Record),
    Eof,
    Stopped,
}

enum FieldEvent<'a> {
    Data { column: u64, text: &'a [u8] },
    End { column: u64 },
}

enum CellEvent<'a> {
    Data(&'a [u8]),
    End,
}

#[derive(Clone, Copy)]
enum State {
    Start,
    Plain,
    Quoted,
    AfterQuote,
}

/// Reads and optionally visits fields of one logical record. Each field is visited
/// in bounded chunks; the scanner does not materialize strings or rows.
fn reread(
    input: &mut Input<'_>,
    delimiter: Delimiter,
    row: u64,
    keep: &mut impl FnMut(u64) -> bool,
    sink: &mut impl FnMut(FieldEvent<'_>) -> Result<bool, Error>,
) -> Result<ReadRecord, Error> {
    let separator = delimiter.byte();
    let mut start = input.position();
    let mut column = 0;
    let mut state = State::Start;
    let mut record_started = false;
    loop {
        if !input.ensure(keep)? {
            if matches!(state, State::Quoted) {
                return Err(Error::Malformed {
                    row: row + 1,
                    offset: input.position(),
                    reason: "unterminated quoted field",
                });
            }
            if !record_started {
                return Ok(ReadRecord::Eof);
            }
            if !sink(FieldEvent::End { column })? {
                return Ok(ReadRecord::Stopped);
            }
            return Ok(ReadRecord::Complete(Record {
                start,
                columns: column + 1,
            }));
        }
        let chunk = input.chunk();
        let byte = chunk[0];
        let end = matches!(byte, b'\r' | b'\n');
        let is_separator = byte == separator;
        match state {
            State::Start if byte == b'"' => {
                state = State::Quoted;
                record_started = true;
                input.advance(1);
            }
            State::Quoted => {
                let n = find_quote(chunk).unwrap_or(chunk.len());
                if n != 0
                    && !sink(FieldEvent::Data {
                        column,
                        text: &chunk[..n],
                    })?
                {
                    return Ok(ReadRecord::Stopped);
                }
                let quote_found = n < chunk.len();
                input.advance(n + usize::from(quote_found));
                if quote_found {
                    state = State::AfterQuote;
                }
            }
            State::AfterQuote if byte == b'"' => {
                if !sink(FieldEvent::Data {
                    column,
                    text: b"\"",
                })? {
                    return Ok(ReadRecord::Stopped);
                }
                state = State::Quoted;
                input.advance(1);
            }
            State::Start | State::Plain | State::AfterQuote if is_separator || end => {
                if (record_started || is_separator) && !sink(FieldEvent::End { column })? {
                    return Ok(ReadRecord::Stopped);
                }
                input.advance(1);
                if byte == b'\r' && input.ensure(keep)? && input.chunk()[0] == b'\n' {
                    input.advance(1);
                }
                if end {
                    if record_started {
                        return Ok(ReadRecord::Complete(Record {
                            start,
                            columns: column + 1,
                        }));
                    }
                    // Ordinary empty physical lines are not CSV records.
                    start = input.position();
                } else {
                    record_started = true;
                    column += 1;
                    state = State::Start;
                }
            }
            State::Start | State::Plain if byte != b'"' => {
                let n = chunk
                    .iter()
                    .position(|&b| b == separator || matches!(b, b'\r' | b'\n' | b'"'))
                    .unwrap_or(chunk.len());
                if !sink(FieldEvent::Data {
                    column,
                    text: &chunk[..n],
                })? {
                    return Ok(ReadRecord::Stopped);
                }
                input.advance(n);
                record_started = true;
                state = State::Plain;
            }
            State::Plain | State::AfterQuote | State::Start => {
                return Err(Error::Malformed {
                    row: row + 1,
                    offset: input.position(),
                    reason: match state {
                        State::AfterQuote => "expected a delimiter or line ending after quote",
                        _ => "quote inside unquoted field",
                    },
                });
            }
        }
    }
}

// Most bytes of multi-GB database cells are within a quoted run. Skip a machine
// word at a time without allocating or inspecting every byte of those runs.
fn find_quote(s: &[u8]) -> Option<usize> {
    const ONES: u64 = 0x0101_0101_0101_0101;
    const HIGHS: u64 = 0x8080_8080_8080_8080;
    const QUOTES: u64 = ONES * b'"' as u64;
    let groups = s.as_chunks::<8>();
    for (i, chunk) in groups.0.iter().enumerate() {
        let mask = u64::from_ne_bytes(*chunk) ^ QUOTES;
        if mask.wrapping_sub(ONES) & !mask & HIGHS != 0
            && let Some(at) = chunk.iter().position(|&b| b == b'"')
        {
            return Some(i * 8 + at);
        }
    }
    groups
        .1
        .iter()
        .position(|&b| b == b'"')
        .map(|at| groups.0.len() * 8 + at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "birchpad-csv-stream-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> PathBuf {
            self.0.join("export.csv")
        }

        fn write(&self, bytes: impl AsRef<[u8]>) {
            fs::write(self.path(), bytes).unwrap();
        }

        fn scan(&self) -> Index {
            Index::scan(self.path(), None, |_| true).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn logical_records_preserve_multiline_and_decode_quotes() {
        let f = Fixture::new();
        f.write("\u{feff}id;value;note\r\n\r\n1;\"α;\"\"inside\"\"\r\nβ\";\r\n2;;last");
        let index = f.scan();
        assert_eq!(
            (index.rows(), index.columns(), index.delimiter()),
            (3, 3, Delimiter::Semicolon)
        );
        let page = index.read_page(1, 5, 1, 2, || true).unwrap();
        assert_eq!((page.first_row, page.first_column), (1, 1));
        assert_eq!(page.rows[0][0].text, "α;\"inside\"\r\nβ");
        assert_eq!(page.rows[0][1].bytes, 0);
        assert_eq!(page.rows[1][1].text, "last");

        let mut copied = Vec::new();
        let size = index.copy_cell_to(1, 1, &mut copied, || true).unwrap();
        assert_eq!(size, copied.len() as u64);
        assert_eq!(String::from_utf8(copied).unwrap(), "α;\"inside\"\r\nβ");

        let mut offset = 0;
        let mut reassembled = String::new();
        loop {
            let fragment = index.read_cell_fragment(1, 1, offset, 4, || true).unwrap();
            assert_eq!(fragment.offset, offset);
            offset = fragment.next_offset;
            reassembled.push_str(&fragment.text);
            if !fragment.more {
                break;
            }
        }
        assert_eq!(reassembled, "α;\"inside\"\r\nβ");
        assert!(matches!(
            index.read_cell_fragment(1, 1, 1, 10, || true),
            Err(Error::InvalidOffset)
        ));
        assert!(matches!(
            index.read_cell_fragment(1, 1, 500, 10, || true),
            Err(Error::InvalidOffset)
        ));
        assert_eq!(
            index.read_cell_fragment(1, 2, 0, 100, || true).unwrap(),
            CellFragment::default()
        );
    }

    #[test]
    fn indexes_large_json_without_allocating_the_cell() {
        let f = Fixture::new();
        let mut file = File::create(f.path()).unwrap();
        file.write_all(b"id,json\n1,\"{\"\"long\"\":\"\"").unwrap();
        // Put a multibyte character right on the preview boundary.
        // Decoded prefix {"long":" is nine bytes.
        file.write_all(&vec![b'a'; MAX_PREVIEW_BYTES - 10]).unwrap();
        file.write_all("🧭".as_bytes()).unwrap();
        let block = [b'x'; 64 * 1024];
        for _ in 0..96 {
            file.write_all(&block).unwrap();
        }
        file.write_all(b"\"\"}\"\n2,\"{}\"").unwrap();
        drop(file);

        let index = f.scan();
        assert!(index.total_bytes() > crate::csv::MAX_BYTES as u64);
        assert_eq!(index.rows(), 3);
        let page = index.read_page(1, 1, 1, 1, || true).unwrap();
        let cell = &page.rows[0][0];
        assert!(cell.truncated);
        assert!(cell.text.starts_with("{\"long\":\""));
        assert_eq!(cell.text.len(), MAX_PREVIEW_BYTES - 1);
        assert_eq!(
            cell.bytes,
            (MAX_PREVIEW_BYTES - 1 + 4 + 96 * block.len() + 2) as u64
        );
        let leading = index
            .read_cell_fragment(1, 1, 0, MAX_PREVIEW_BYTES, || true)
            .unwrap();
        assert!(leading.more);
        assert_eq!(leading.text, cell.text);
        let next = index
            .read_cell_fragment(1, 1, leading.next_offset, 4, || true)
            .unwrap();
        assert_eq!(next.text, "🧭");
        assert!(next.more);

        let following = index.read_page(2, 1, 1, 1, || true).unwrap();
        assert_eq!(following.rows[0][0].text, "{}");

        struct Count(u64);
        impl Write for Count {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                assert!(data.len() <= BUFFER_BYTES);
                self.0 += data.len() as u64;
                Ok(data.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut writer = Count(0);
        assert_eq!(
            index.copy_cell_to(1, 1, &mut writer, || true).unwrap(),
            cell.bytes
        );
        assert_eq!(writer.0, cell.bytes);
    }

    #[test]
    fn utf8_and_escaped_quotes_can_cross_buffer_boundaries() {
        let f = Fixture::new();
        // Cross the input boundary in a UTF-8 scalar, then in a doubled quote.
        let mut bytes = vec![b'a'; BUFFER_BYTES - 1];
        bytes[0] = b'"';
        bytes.extend("🧭".bytes());
        bytes.resize(2 * BUFFER_BYTES - 1, b'b');
        bytes.extend(b"\"\"c\",end\r\n");
        f.write(&bytes);
        let index = f.scan();
        let frag = index
            .read_cell_fragment(0, 0, BUFFER_BYTES as u64 - 2, 4, || true)
            .unwrap();
        assert_eq!(frag.text, "🧭");
        let quote = index
            .read_cell_fragment(0, 0, 2 * BUFFER_BYTES as u64 - 2, 4, || true)
            .unwrap();
        assert_eq!(quote.text, "\"c");
        assert!(!quote.more);
    }

    #[test]
    fn bounds_tiles_and_seeks_after_checkpoint_compaction() {
        let f = Fixture::new();
        let mut file = File::create(f.path()).unwrap();
        let rows = MAX_CHECKPOINTS * 3 + 3;
        for i in 0..rows {
            writeln!(file, "{i},x").unwrap();
        }
        let wide = ",z".repeat(MAX_PAGE_COLUMNS * 3);
        writeln!(file, "end{wide}").unwrap();
        writeln!(file, "ragged").unwrap();
        drop(file);
        let index = f.scan();
        assert_eq!(index.rows(), (rows + 2) as u64);
        assert_eq!(index.columns(), (MAX_PAGE_COLUMNS * 3 + 1) as u64);
        assert_eq!(index.marks.stride, 4);
        assert!(index.marks.offsets.len() <= MAX_CHECKPOINTS);
        let p = index
            .read_page((rows - 2) as u64, usize::MAX, 0, usize::MAX, || true)
            .unwrap();
        assert_eq!(p.rows[0][0].text, (rows - 2).to_string());
        assert_eq!(p.rows[1][0].text, (rows - 1).to_string());
        assert_eq!(p.rows[2].len(), MAX_PAGE_COLUMNS);
        assert_eq!(p.rows[3].len(), 1);
        let p = index.read_page(20, usize::MAX, 0, 1, || true).unwrap();
        assert_eq!(p.rows.len(), MAX_PAGE_ROWS);
        assert_eq!(p.rows[63][0].text, "83");
        assert!(matches!(
            index.read_cell_fragment((rows + 1) as u64, 15, 0, 10, || true),
            Err(Error::CellOutOfRange)
        ));
    }

    #[test]
    fn invalid_source_and_cancellation_are_recoverable() {
        let f = Fixture::new();
        f.write(b"x,\"bad");
        assert!(matches!(
            Index::scan(f.path(), Some(Delimiter::Comma), |_| true),
            Err(Error::Malformed {
                row: 1,
                offset: 6,
                ..
            })
        ));
        f.write(b"x,\"bad\"bad");
        assert!(matches!(
            Index::scan(f.path(), Some(Delimiter::Comma), |_| true),
            Err(Error::Malformed {
                row: 1,
                offset: 7,
                ..
            })
        ));
        let mut invalid = vec![b'x'; BUFFER_BYTES + 9];
        invalid[BUFFER_BYTES + 7] = 0xff;
        f.write(invalid);
        assert!(matches!(
            Index::scan(f.path(), Some(Delimiter::Comma), |_| true),
            Err(Error::InvalidUtf8 { offset }) if offset == (BUFFER_BYTES + 7) as u64
        ));
        f.write(b"\xff\xfe1\0,\0x\0");
        assert!(matches!(
            Index::scan(f.path(), None, |_| true),
            Err(Error::UnsupportedEncoding)
        ));
        let total = BUFFER_BYTES * 4;
        f.write(vec![b'x'; total]);
        assert!(matches!(
            Index::scan(f.path(), None, |progress| {
                assert_eq!(progress.total_bytes, total as u64);
                progress.bytes <= BUFFER_BYTES as u64
            }),
            Err(Error::Cancelled)
        ));

        let index = f.scan();
        assert!(matches!(
            index.read_page(0, 1, 0, 1, || false),
            Err(Error::Cancelled)
        ));
        let mut polls = 0;
        let mut written = Vec::new();
        assert!(matches!(
            index.copy_cell_to(0, 0, &mut written, || {
                polls += 1;
                polls <= 2
            }),
            Err(Error::Cancelled)
        ));
        assert_eq!(written.len(), BUFFER_BYTES);
        f.write(b"replacement");
        assert!(matches!(
            index.read_page(0, 1, 0, 1, || true),
            Err(Error::Changed)
        ));
    }

    #[test]
    fn rejects_missing_or_ragged_cells_and_invalid_fragment_offsets() {
        let f = Fixture::new();
        assert!(matches!(
            Index::scan(f.path().parent().unwrap().to_owned(), None, |_| true),
            Err(Error::NotRegular)
        ));
        assert!(matches!(
            Index::scan(f.path(), None, |_| true),
            Err(Error::Io(_))
        ));

        f.write("name,value\nalpha,éx\nbeta\n");
        assert!(matches!(
            Index::scan(f.path(), None, |_| false),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            Index::scan(f.path(), None, |progress| progress.rows == 0),
            Err(Error::Cancelled)
        ));
        let index = f.scan();
        let fragment = |row, col, offset| index.read_cell_fragment(row, col, offset, 4, || true);
        assert!(matches!(fragment(1, 1, 1), Err(Error::InvalidOffset)));
        assert!(matches!(fragment(1, 1, 4), Err(Error::InvalidOffset)));
        assert!(matches!(fragment(2, 1, 0), Err(Error::CellOutOfRange)));
        assert!(matches!(
            index.copy_cell_to(1, 1, &mut Vec::new(), || false),
            Err(Error::Cancelled)
        ));
        assert!(
            index
                .read_page(3, 10, 0, 2, || true)
                .unwrap()
                .rows
                .is_empty()
        );
        fs::remove_file(f.path()).unwrap();
        assert!(matches!(
            index.read_page(0, 1, 0, 2, || true),
            Err(Error::Changed)
        ));
    }

    #[test]
    fn cancellation_and_prefix_limits_apply_during_reads() {
        let f = Fixture::new();
        let data = "a".repeat(BUFFER_BYTES * 2);
        let quoted = format!("\"abcd\"\"{data}\"");
        f.write(format!("header\n{data}\n{quoted}\n"));
        let index = f.scan();

        let mut calls = 0;
        assert!(matches!(
            index.read_page(1, 1, 0, 1, || {
                calls += 1;
                calls <= 2
            }),
            Err(Error::Cancelled)
        ));
        assert_eq!(calls, 3);

        let plain = index.read_cell_fragment(1, 0, 0, 4, || true).unwrap();
        assert_eq!(plain.text, "aaaa");
        assert!(plain.more);
        let escaped = index.read_cell_fragment(2, 0, 0, 4, || true).unwrap();
        assert_eq!(escaped.text, "abcd");
        assert!(escaped.more);
        let next = index
            .read_cell_fragment(2, 0, escaped.next_offset, 4, || true)
            .unwrap();
        assert_eq!(next.text, "\"aaa");
    }

    #[test]
    fn validates_sample_boundaries_and_stray_unquoted_quotes() {
        let f = Fixture::new();
        f.write(b"x,\xff");
        assert!(matches!(
            Index::scan(f.path(), None, |_| true),
            Err(Error::InvalidUtf8 { offset: 2 })
        ));
        f.write(b"ab\"c,ok");
        assert!(matches!(
            Index::scan(f.path(), Some(Delimiter::Comma), |_| true),
            Err(Error::Malformed {
                row: 1,
                offset: 2,
                ..
            })
        ));
        let text = format!("{}💡,tail", "a".repeat(BUFFER_BYTES - 2));
        f.write(text);
        let index = f.scan();
        let mut dest = Vec::new();
        index.copy_cell_to(0, 1, &mut dest, || true).unwrap();
        assert_eq!(dest, b"tail");
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(
        not(target_os = "linux"),
        ignore = "run the sparse 2 GiB regression explicitly on other Unix systems"
    )]
    fn sparse_multi_gib_cell_can_be_indexed() {
        let f = Fixture::new();
        let mut file = File::create(f.path()).unwrap();
        file.write_all(b"id,payload\n1,\"head").unwrap();
        let end = 2 * 1024 * 1024 * 1024 + 137;
        file.seek(SeekFrom::Start(end)).unwrap();
        file.write_all(b"\"\n2,last\n").unwrap();
        drop(file);
        let index = f.scan();
        assert_eq!(index.rows(), 3);
        assert!(index.total_bytes() > end);
        let fragment = index.read_cell_fragment(1, 1, 0, 4, || true).unwrap();
        assert_eq!(fragment.text, "head");
        assert!(fragment.more);
        let last = index.read_page(2, 1, 1, 1, || true).unwrap();
        assert_eq!(last.rows[0][0].text, "last");
    }
}
