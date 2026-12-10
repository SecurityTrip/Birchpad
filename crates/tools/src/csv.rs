//! Bounded parsing for the CSV viewer.

pub const MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_COLUMNS: usize = 128;
pub const MAX_ROWS: usize = 50_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delimiter {
    #[default]
    Comma,
    Semicolon,
    Tab,
}

impl Delimiter {
    pub const fn byte(self) -> u8 {
        match self {
            Self::Comma => b',',
            Self::Semicolon => b';',
            Self::Tab => b'\t',
        }
    }
}

/// Pick a separator from a bounded sample of logical records, not physical lines:
/// quoted separators and line breaks don't count. Prefer matching record widths;
/// if the sample is ambiguous, keep the ordinary comma interpretation.
pub fn detect_delimiter(text: &str) -> Delimiter {
    let end = text.floor_char_boundary(text.len().min(64 * 1024));
    let mut best = (0, 0);
    let mut winner = Delimiter::Comma;
    for delimiter in [Delimiter::Comma, Delimiter::Semicolon, Delimiter::Tab] {
        let mut reader = ::csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(delimiter.byte())
            .from_reader(&text.as_bytes()[..end]);
        let mut widths: Vec<_> = reader
            .records()
            .take(17)
            .filter_map(Result::ok)
            .map(|r| r.len())
            .collect();
        if end < text.len() && widths.len() < 17 && widths.len() > 1 {
            widths.pop();
        }
        let matching = widths
            .iter()
            .filter(|&&width| width > 1)
            .map(|width| widths.iter().filter(|other| *other == width).count())
            .max()
            .unwrap_or_default();
        let score = (
            usize::from(matching > 0 && matching == widths.len()),
            matching,
        );
        if score > best {
            best = score;
            winner = delimiter;
        }
    }
    winner
}

#[derive(Debug)]
pub enum TableError {
    TooManyBytes,
    TooManyColumns,
    TooManyRows,
    Invalid(::csv::Error),
}

/// Reads comma-separated UTF-8 records of equal width. The first record is data, too.
pub fn parse(text: &str) -> Result<Vec<::csv::StringRecord>, TableError> {
    parse_with_delimiter(text, Delimiter::Comma)
}

/// Reads UTF-8 records of equal width with the selected separator.
pub fn parse_with_delimiter(
    text: &str,
    delimiter: Delimiter,
) -> Result<Vec<::csv::StringRecord>, TableError> {
    if text.len() > MAX_BYTES {
        return Err(TableError::TooManyBytes);
    }
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .delimiter(delimiter.byte())
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(TableError::Invalid)?;
        if record.len() > MAX_COLUMNS {
            return Err(TableError::TooManyColumns);
        }
        if rows.len() == MAX_ROWS {
            return Err(TableError::TooManyRows);
        }
        rows.push(record);
    }
    Ok(rows)
}

pub use ::csv::StringRecord;
