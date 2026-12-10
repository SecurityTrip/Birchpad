//! Bounded pretty previews of JSON objects and arrays in decoded CSV cells.
//!
//! The formatter sees a stream of bytes. It preserves value lexemes (including numeric
//! precision, string escapes, key order and duplicate keys), without building a syntax
//! tree, and caches at most one bounded preview for the caller to display in fragments.

use std::{
    error::Error as StdError,
    fmt,
    io::{self, Write},
};

use crate::csv_stream::{CellFragment, Error, Index, MAX_FRAGMENT_BYTES};

pub const PREVIEW_INPUT_BYTES: usize = 8 * 1024 * 1024;
pub const PREVIEW_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 256;

#[derive(Debug)]
pub enum JsonPreview {
    /// Not an object/array, invalid JSON within the scanned bytes, or nesting too deep
    /// for the preview. The caller should keep using the normal decoded CSV viewer.
    Raw,
    Pretty(PrettyPreview),
}

#[derive(Debug)]
pub struct PrettyPreview {
    text: String,
    /// All of the formatted text could be retained.
    pub complete: bool,
    /// The entire input was traversed and accepted; false for a formatted prefix
    /// of an object/array that extends beyond the input budget.
    pub validated: bool,
}

impl PrettyPreview {
    pub fn len(&self) -> u64 {
        self.text.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The offset is in the formatted preview, not the original CSV cell. `more`
    /// refers only to the retained preview; see `complete` for the whole cell.
    pub fn fragment(&self, offset: u64, bytes: usize) -> Result<CellFragment, Error> {
        let start = usize::try_from(offset).map_err(|_| Error::InvalidOffset)?;
        if !self.text.is_char_boundary(start) {
            return Err(Error::InvalidOffset);
        }
        let end = self.text.floor_char_boundary(
            start
                .saturating_add(bytes.clamp(4, MAX_FRAGMENT_BYTES))
                .min(self.text.len()),
        );
        Ok(CellFragment {
            text: self.text[start..end].to_owned(),
            offset,
            next_offset: end as u64,
            more: end < self.text.len(),
        })
    }
}

/// Parse and pretty-format the display of one CSV cell. This uses the decoded CSV
/// byte stream, and never modifies the file or the original Copy/Export result.
/// Like other CSV reads, call this off the UI thread and cancel stale requests.
pub fn preview_cell(
    index: &Index,
    row: u64,
    column: u64,
    mut keep: impl FnMut() -> bool,
) -> Result<JsonPreview, Error> {
    let mut sink = Formatter::new(PREVIEW_INPUT_BYTES, PREVIEW_OUTPUT_BYTES);
    let at_end = match index.copy_cell_to(row, column, &mut sink, &mut keep) {
        Ok(_) => true,
        Err(Error::Io(error)) if error.get_ref().is_some_and(|inner| inner.is::<Stopped>()) => {
            false
        }
        Err(error) => return Err(error),
    };
    if !keep() {
        return Err(Error::Cancelled);
    }
    Ok(sink.finish(at_end))
}

#[derive(Debug)]
struct Stopped;

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CSV JSON preview stopped")
    }
}

impl StdError for Stopped {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    ObjectKeyOrEnd,
    ObjectKey,
    ObjectColon,
    ObjectValue,
    ObjectCommaOrEnd,
    ArrayValueOrEnd,
    ArrayValue,
    ArrayCommaOrEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lex {
    Normal,
    String,
    Escape,
    Unicode(u8),
    Literal(&'static [u8]),
    Number(Number),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    Sign,
    Zero,
    Int,
    Dot,
    Fraction,
    Exp,
    ExpSign,
    ExpDigits,
}

impl Number {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Zero | Self::Int | Self::Fraction | Self::ExpDigits
        )
    }

    /// The next number state, or None when this byte starts a separate token.
    fn digit_or_end(self, byte: u8) -> Result<Option<Self>, Stopped> {
        use Number::*;
        let number = match (self, byte) {
            (Sign, b'0') => Zero,
            (Sign, b'1'..=b'9') | (Int, b'0'..=b'9') => Int,
            (Int | Zero, b'.') => Dot,
            (Dot | Fraction, b'0'..=b'9') => Fraction,
            (Int | Zero | Fraction, b'e' | b'E') => Exp,
            (Exp, b'+' | b'-') => ExpSign,
            (Exp | ExpSign | ExpDigits, b'0'..=b'9') => ExpDigits,
            (Zero, b'0'..=b'9') => return Err(Stopped),
            _ if self.terminal() => return Ok(None),
            _ => return Err(Stopped),
        };
        Ok(Some(number))
    }
}

struct Formatter {
    output: Vec<u8>,
    output_limit: usize,
    output_truncated: bool,
    frames: Vec<Frame>,
    lexer: Lex,
    started: bool,
    rejected: bool,
    remaining: usize,
}

impl Formatter {
    fn new(input_limit: usize, output_limit: usize) -> Self {
        Self {
            output: Vec::new(),
            output_limit,
            output_truncated: false,
            frames: Vec::new(),
            lexer: Lex::Normal,
            started: false,
            rejected: false,
            remaining: input_limit,
        }
    }

    fn emit(&mut self, byte: u8) {
        if self.output.len() < self.output_limit {
            self.output.push(byte);
        } else {
            self.output_truncated = true;
        }
    }

    fn line(&mut self, depth: usize) {
        self.emit(b'\n');
        let indent = depth * 2;
        let n = indent.min(self.output_limit - self.output.len());
        self.output.resize(self.output.len() + n, b' ');
        self.output_truncated |= n < indent;
    }

    fn open(&mut self, byte: u8) -> Result<(), Stopped> {
        if self.frames.len() == MAX_DEPTH {
            return Err(Stopped);
        }
        self.emit(byte);
        self.frames.push(if byte == b'{' {
            Frame::ObjectKeyOrEnd
        } else {
            Frame::ArrayValueOrEnd
        });
        Ok(())
    }

    fn close(&mut self, byte: u8, empty: bool) {
        self.frames.pop();
        if !empty {
            self.line(self.frames.len());
        }
        self.emit(byte);
    }

    fn value(&mut self, byte: u8) -> Result<(), Stopped> {
        self.lexer = match byte {
            b'{' | b'[' => return self.open(byte),
            b'"' => Lex::String,
            b'-' => Lex::Number(Number::Sign),
            b'0' => Lex::Number(Number::Zero),
            b'1'..=b'9' => Lex::Number(Number::Int),
            b't' => Lex::Literal(b"rue"),
            b'f' => Lex::Literal(b"alse"),
            b'n' => Lex::Literal(b"ull"),
            _ => return Err(Stopped),
        };
        self.emit(byte);
        Ok(())
    }

    fn syntax(&mut self, byte: u8) -> Result<(), Stopped> {
        use Frame::*;
        if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            return Ok(());
        }
        let Some(&state) = self.frames.last() else {
            if self.started || !matches!(byte, b'{' | b'[') {
                return Err(Stopped);
            }
            self.started = true;
            return self.open(byte);
        };
        let idx = self.frames.len() - 1;
        match (state, byte) {
            (ObjectKeyOrEnd | ObjectCommaOrEnd, b'}') => self.close(byte, state == ObjectKeyOrEnd),
            (ArrayValueOrEnd | ArrayCommaOrEnd, b']') => self.close(byte, state == ArrayValueOrEnd),
            (ObjectKeyOrEnd | ObjectKey, b'"') => {
                self.frames[idx] = ObjectColon;
                self.line(idx + 1);
                self.emit(byte);
                self.lexer = Lex::String;
            }
            (ObjectColon, b':') => {
                self.frames[idx] = ObjectValue;
                self.emit(byte);
                self.emit(b' ');
            }
            (ObjectCommaOrEnd, b',') => {
                self.frames[idx] = ObjectKey;
                self.emit(byte);
            }
            (ArrayCommaOrEnd, b',') => {
                self.frames[idx] = ArrayValue;
                self.emit(byte);
            }
            (ObjectValue, _) => {
                self.frames[idx] = ObjectCommaOrEnd;
                self.value(byte)?;
            }
            (ArrayValueOrEnd | ArrayValue, _) => {
                self.frames[idx] = ArrayCommaOrEnd;
                self.line(idx + 1);
                self.value(byte)?;
            }
            _ => return Err(Stopped),
        }
        Ok(())
    }

    fn consume(&mut self, byte: u8) -> Result<(), Stopped> {
        self.lexer = match self.lexer {
            Lex::Normal => return self.syntax(byte),
            Lex::String => match byte {
                b'"' => Lex::Normal,
                b'\\' => Lex::Escape,
                0..=0x1f => return Err(Stopped),
                _ => Lex::String,
            },
            Lex::Escape => match byte {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => Lex::String,
                b'u' => Lex::Unicode(4),
                _ => return Err(Stopped),
            },
            Lex::Unicode(remaining) if byte.is_ascii_hexdigit() => {
                if remaining > 1 {
                    Lex::Unicode(remaining - 1)
                } else {
                    Lex::String
                }
            }
            Lex::Literal(next) if next.first() == Some(&byte) => {
                if next.len() > 1 {
                    Lex::Literal(&next[1..])
                } else {
                    Lex::Normal
                }
            }
            Lex::Number(number) => match number.digit_or_end(byte)? {
                Some(next) => Lex::Number(next),
                None => {
                    self.lexer = Lex::Normal;
                    return self.syntax(byte);
                }
            },
            _ => return Err(Stopped),
        };
        self.emit(byte);
        Ok(())
    }

    fn finish(mut self, at_end: bool) -> JsonPreview {
        if !self.started
            || self.rejected
            || (at_end && (!self.frames.is_empty() || self.lexer != Lex::Normal))
        {
            return JsonPreview::Raw;
        }
        if let Err(error) = std::str::from_utf8(&self.output) {
            // A bounded prefix can end in the middle of a decoded UTF-8 scalar.
            self.output.truncate(error.valid_up_to());
        }
        let text = String::from_utf8(self.output).unwrap_or_default();
        JsonPreview::Pretty(PrettyPreview {
            text,
            complete: at_end && !self.output_truncated,
            validated: at_end,
        })
    }
}

impl Write for Formatter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(self.remaining);
        for &byte in &bytes[..n] {
            if self.consume(byte).is_err() {
                self.rejected = true;
                return Err(io::Error::other(Stopped));
            }
        }
        self.remaining -= n;
        if n < bytes.len() {
            Err(io::Error::other(Stopped))
        } else {
            Ok(n)
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    fn run(source: &str, chunk: usize, input: usize, output: usize) -> JsonPreview {
        let mut formatter = Formatter::new(input, output);
        let at_end = source
            .as_bytes()
            .chunks(chunk)
            .all(|piece| formatter.write_all(piece).is_ok());
        formatter.finish(at_end)
    }

    fn pretty(preview: JsonPreview) -> PrettyPreview {
        match preview {
            JsonPreview::Pretty(preview) => preview,
            JsonPreview::Raw => panic!("expected formatted JSON"),
        }
    }

    #[test]
    fn preview_fragments_reject_invalid_offsets_and_keep_utf8_boundaries() {
        let preview = pretty(run(r#"["é", "🧭", -0]"#, 1, 100, 100));
        assert!(!preview.is_empty());
        let at = preview.text.find('é').unwrap() as u64;
        assert!(matches!(
            preview.fragment(at + 1, 4),
            Err(Error::InvalidOffset)
        ));
        assert!(matches!(
            preview.fragment(preview.len() + 1, 4),
            Err(Error::InvalidOffset)
        ));
        assert_eq!(preview.fragment(preview.len(), 4).unwrap().text, "");
        let left = preview.fragment(at, 4).unwrap();
        assert_eq!(left.offset, at);
        assert!(left.text.starts_with('é') && left.more);
        assert!(preview.text.is_char_boundary(left.next_offset as usize));
    }

    #[test]
    fn keeps_lexemes_and_order_across_every_byte_boundary() {
        let original = r#"{ "b":[{},["hello, world","escaped \" quote and \\ slash","\u0411","🧭"]],"a":-12.00E+3,"b":[true,false,null,0]}"#;
        let expected = r#"{
  "b": [
    {},
    [
      "hello, world",
      "escaped \" quote and \\ slash",
      "\u0411",
      "🧭"
    ]
  ],
  "a": -12.00E+3,
  "b": [
    true,
    false,
    null,
    0
  ]
}"#;
        for chunk in 1..=16 {
            let shown = pretty(run(original, chunk, 2048, 2048));
            assert!(shown.complete);
            assert!(shown.validated);
            assert_eq!(shown.text, expected);
        }
    }

    #[test]
    fn leaves_plain_and_invalid_cells_raw() {
        let sources = [
            "",
            "ordinary text",
            "123",
            "\"not a container\"",
            "{wrong:123}",
            "{\"missing\":}",
            "{\"x\":null,}",
            "[1,]",
            "[01]",
            "[-]",
            "[1.]",
            "[1e+]",
            "[falsee]",
            "[1 2]",
            "[\\]",
            "[\"\\w\"]",
            "[\"\\u12x4\"]",
            "[\"control\u{07}\"]",
            "[\"unclosed\"",
            "[1]{}",
            "[{]",
        ];
        for source in sources {
            assert!(
                matches!(run(source, 1, 2048, 2048), JsonPreview::Raw),
                "{source:?}"
            );
        }
        let deep = format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
        assert!(matches!(run(&deep, 16, 2048, 2048), JsonPreview::Raw));
    }

    #[test]
    fn input_and_output_limits_never_masquerade_as_full_json() {
        let data = "[{\"sample\":\"🧭🔍\"},42,43]";
        let input_limited = pretty(run(data, 7, 17, 200));
        assert!(!input_limited.validated);
        assert!(!input_limited.complete);
        assert_eq!(input_limited.text, "[\n  {\n    \"sample\": \"🧭");
        let truncated = pretty(run(data, 7, 200, 21));
        assert!(truncated.validated);
        assert!(!truncated.complete);
        assert!(truncated.len() <= 21);
        // Even when display is full, an error later in the input still forces raw.
        assert!(matches!(run("[0,1,2,3,nope]", 2, 200, 4), JsonPreview::Raw));
        let full = pretty(run(data, 7, data.len(), 200));
        assert!(full.complete && full.validated);

        let mut repeated = String::new();
        let mut offset = 0;
        loop {
            let next = full.fragment(offset, 5).unwrap();
            repeated.push_str(&next.text);
            if !next.more {
                break;
            }
            assert!(next.next_offset > offset);
            offset = next.next_offset;
        }
        assert_eq!(repeated, full.text);
        assert!(matches!(
            full.fragment(u64::MAX, 4),
            Err(Error::InvalidOffset)
        ));
        let inside_emoji = (full.text.find('🧭').unwrap() + 1) as u64;
        assert!(matches!(
            full.fragment(inside_emoji, 8),
            Err(Error::InvalidOffset)
        ));
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "birchpad-csv-json-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn limits_large_streamed_preview_and_reports_missing_or_cancelled_cells() {
        let fixture = Fixture::new();
        let path = fixture.0.join("boundaries.csv");
        let value = format!(r#"["{}"]"#, "x".repeat(PREVIEW_INPUT_BYTES));
        let quoted = value.replace('"', "\"\"");
        fs::write(&path, format!("id,payload\n1,\"{quoted}\"\n")).unwrap();
        let index = Index::scan(path, None, |_| true).unwrap();
        let preview = pretty(preview_cell(&index, 1, 1, || true).unwrap());
        assert!(!preview.complete && !preview.validated);
        assert!(preview.len() <= PREVIEW_OUTPUT_BYTES as u64);
        assert!(
            preview
                .fragment(0, 100)
                .unwrap()
                .text
                .starts_with("[\n  \"")
        );
        assert!(matches!(
            preview_cell(&index, 2, 1, || true),
            Err(Error::CellOutOfRange)
        ));

        let mut checks = 0;
        assert!(matches!(
            preview_cell(&index, 0, 1, || {
                checks += 1;
                checks <= 2
            }),
            Err(Error::Cancelled)
        ));
        assert_eq!(checks, 3);
    }

    #[test]
    fn prettifies_large_decoded_csv_cell_without_changing_copy() {
        let fixture = Fixture::new();
        let path = fixture.0.join("export.csv");
        let old_json = format!(
            r#"{{"deep":[[0,1],{{"note":"this, then that"}}],"data":"{}"}}"#,
            "abcd".repeat(600_000)
        );
        let quoted = old_json.replace('"', "\"\"");
        fs::write(&path, format!("id,payload\n1,\"{quoted}\"\n")).unwrap();
        let index = Index::scan(path, None, |_| true).unwrap();
        let preview = pretty(preview_cell(&index, 1, 1, || true).unwrap());
        assert!(preview.complete && preview.validated);
        assert!(
            preview
                .text
                .starts_with("{\n  \"deep\": [\n    [\n      0,\n      1")
        );
        assert!(preview.len() > 2_400_000);
        let mut bytes = Vec::new();
        let copied = index.copy_cell_to(1, 1, &mut bytes, || true).unwrap();
        assert_eq!(copied, old_json.len() as u64);
        assert_eq!(String::from_utf8(bytes).unwrap(), old_json);

        let mut checks = 0;
        assert!(matches!(
            preview_cell(&index, 1, 1, || {
                checks += 1;
                checks < 5
            }),
            Err(Error::Cancelled)
        ));
        assert_eq!(checks, 5);
    }
}
