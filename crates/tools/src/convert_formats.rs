//! Local conversion between JSON and the JSON-compatible data model of YAML 1.2 Core.
//! Use events instead of YAML alias expansion and keep decimal numbers as text so large
//! integers and precise fractions never pass through a fixed-width number or a float.

use std::{borrow::Cow, collections::HashSet, fmt::Write as _};

use birchpad_i18n::t;
use yaml_rust2::{
    parser::{Event, Parser},
    scanner::{Marker, Scanner, TScalarStyle, TokenType},
};

use crate::json::{self, Kind, Token};

pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 8 * MAX_INPUT_BYTES;
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 100_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    JsonToYaml,
    YamlToJson,
}

#[derive(Debug, thiserror::Error)]
pub enum ConversionError {
    #[error("{}", t!("convert-formats.input-limit"))]
    InputLimit,
    #[error("{}", t!("convert-formats.output-limit"))]
    OutputLimit,
    #[error("{}", t!("convert-formats.structure-limit"))]
    StructureLimit,
    #[error("{}", t!("convert-formats.position", line = .line, column = .column, reason = .reason.as_str()))]
    Invalid {
        line: usize,
        column: usize,
        reason: String,
    },
}

impl ConversionError {
    fn at_yaml(mark: Marker, reason: impl Into<String>) -> Self {
        Self::Invalid {
            line: mark.line().max(1),
            column: mark.col() + 1,
            reason: reason.into(),
        }
    }

    fn at_json(input: &str, error: crate::SyntaxError) -> Self {
        let (line, column) = error.line_column(input);
        Self::Invalid {
            line,
            column,
            reason: error.message,
        }
    }
}

type Result<T> = std::result::Result<T, ConversionError>;

enum Value<'a> {
    // Keep exact decimal spellings and unescaped JSON strings in the input.
    Scalar(Cow<'a, str>),
    String(Cow<'a, str>),
    Array(Vec<Value<'a>>),
    Object(Vec<(Cow<'a, str>, Value<'a>)>),
}

/// Convert a complete document, returning an error rather than discarding values or keys.
pub fn convert(input: &str, direction: Direction) -> Result<String> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(ConversionError::InputLimit);
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut budget = Budget::default();
    let value = match direction {
        Direction::JsonToYaml => {
            let tokens =
                json::lex(input).map_err(|error| ConversionError::at_json(input, error))?;
            json::check(input, &tokens).map_err(|error| ConversionError::at_json(input, error))?;
            parse_json(input, &mut tokens.into_iter(), &mut budget, 0)?
        }
        Direction::YamlToJson => {
            // The event API intentionally ignores YAML version directives. Do not silently
            // reinterpret a document that explicitly opts out of 1.2 Core scalar resolution.
            for token in Scanner::new(input.chars()) {
                match token.1 {
                    TokenType::VersionDirective(1, 2)
                    | TokenType::TagDirective(..)
                    | TokenType::StreamStart(_) => {}
                    TokenType::VersionDirective(..) => {
                        return Err(ConversionError::at_yaml(
                            token.0,
                            t!("convert-formats.yaml-version"),
                        ));
                    }
                    _ => break,
                }
            }
            let mut parser = Parser::new_from_str(input);
            read_event(&mut parser)?; // StreamStart
            let (start, mark) = read_event(&mut parser)?;
            if start != Event::DocumentStart {
                return Err(ConversionError::at_yaml(mark, t!("convert-formats.empty")));
            }
            let node = read_event(&mut parser)?;
            let value = parse_yaml(&mut parser, node, &mut budget, 0)?;
            read_event(&mut parser)?; // DocumentEnd
            let (end, mark) = read_event(&mut parser)?;
            if end != Event::StreamEnd {
                return Err(ConversionError::at_yaml(
                    mark,
                    t!("convert-formats.one-document"),
                ));
            }
            value
        }
    };
    let mut out = Output(String::new());
    match direction {
        Direction::JsonToYaml => out.yaml(&value, 0)?,
        Direction::YamlToJson => out.json(&value, 0)?,
    }
    out.push("\n")?;
    Ok(out.0)
}

#[derive(Default)]
struct Budget(usize);

impl Budget {
    fn bump(&mut self, depth: usize) -> Result<()> {
        self.0 += 1;
        if depth > MAX_DEPTH || self.0 > MAX_NODES {
            Err(ConversionError::StructureLimit)
        } else {
            Ok(())
        }
    }
}

fn json_string(input: &str, token: Token) -> Result<Cow<'_, str>> {
    // The lexer already checked the quotes, escapes and control characters.
    let quoted = &input[token.start..token.end];
    if !quoted.contains('\\') {
        return Ok(Cow::Borrowed(&quoted[1..quoted.len() - 1]));
    }
    serde_json::from_str(quoted).map(Cow::Owned).map_err(|_| {
        ConversionError::at_json(
            input,
            crate::SyntaxError::new(token.start, t!("convert-formats.invalid-string")),
        )
    })
}

fn parse_json<'a>(
    input: &'a str,
    tokens: &mut std::vec::IntoIter<Token>,
    budget: &mut Budget,
    depth: usize,
) -> Result<Value<'a>> {
    budget.bump(depth)?;
    let token = tokens.next().expect("checked JSON token");
    match token.kind {
        Kind::String => json_string(input, token).map(Value::String),
        Kind::Scalar => Ok(Value::Scalar(Cow::Borrowed(&input[token.start..token.end]))),
        Kind::OpenArray => {
            let mut entries = Vec::new();
            while tokens.as_slice()[0].kind != Kind::CloseArray {
                entries.push(parse_json(input, tokens, budget, depth + 1)?);
                if tokens.as_slice()[0].kind == Kind::Comma {
                    tokens.next();
                }
            }
            tokens.next(); // ]
            Ok(Value::Array(entries))
        }
        Kind::OpenObject => {
            let mut entries = Vec::new();
            let mut keys = HashSet::new();
            while tokens.as_slice()[0].kind != Kind::CloseObject {
                let key = tokens.next().expect("checked JSON member");
                let name = json_string(input, key)?;
                if !keys.insert(name.clone()) {
                    return Err(ConversionError::at_json(
                        input,
                        crate::SyntaxError::new(key.start, t!("convert-formats.duplicate-key")),
                    ));
                }
                tokens.next(); // :
                entries.push((name, parse_json(input, tokens, budget, depth + 1)?));
                if tokens.as_slice()[0].kind == Kind::Comma {
                    tokens.next();
                }
            }
            tokens.next(); // }
            Ok(Value::Object(entries))
        }
        _ => unreachable!("checked JSON value"),
    }
}

fn read_event<I: Iterator<Item = char>>(parser: &mut Parser<I>) -> Result<(Event, Marker)> {
    parser
        .next_token()
        .map_err(|error| ConversionError::at_yaml(*error.marker(), error.info()))
}

fn require_unadorned(anchor: usize, tagged: bool, mark: Marker) -> Result<()> {
    if anchor != 0 || tagged {
        Err(ConversionError::at_yaml(
            mark,
            t!("convert-formats.yaml-metadata"),
        ))
    } else {
        Ok(())
    }
}

fn parse_yaml<I: Iterator<Item = char>>(
    parser: &mut Parser<I>,
    (event, mark): (Event, Marker),
    budget: &mut Budget,
    depth: usize,
) -> Result<Value<'static>> {
    budget.bump(depth)?;
    match event {
        Event::Scalar(text, style, anchor, tag) => {
            require_unadorned(anchor, tag.is_some(), mark)?;
            yaml_scalar(text, style, mark)
        }
        Event::SequenceStart(anchor, tag) => {
            require_unadorned(anchor, tag.is_some(), mark)?;
            let mut entries = Vec::new();
            loop {
                let next = read_event(parser)?;
                if next.0 == Event::SequenceEnd {
                    return Ok(Value::Array(entries));
                }
                entries.push(parse_yaml(parser, next, budget, depth + 1)?);
            }
        }
        Event::MappingStart(anchor, tag) => {
            require_unadorned(anchor, tag.is_some(), mark)?;
            let mut entries = Vec::new();
            let mut keys = HashSet::new();
            loop {
                let (event, mark) = read_event(parser)?;
                if event == Event::MappingEnd {
                    return Ok(Value::Object(entries));
                }
                let Event::Scalar(text, style, anchor, tag) = event else {
                    return Err(ConversionError::at_yaml(
                        mark,
                        t!("convert-formats.string-keys"),
                    ));
                };
                require_unadorned(anchor, tag.is_some(), mark)?;
                if text == "<<" && style == TScalarStyle::Plain {
                    return Err(ConversionError::at_yaml(
                        mark,
                        t!("convert-formats.yaml-metadata"),
                    ));
                }
                let Value::String(key) = yaml_scalar(text, style, mark)? else {
                    return Err(ConversionError::at_yaml(
                        mark,
                        t!("convert-formats.string-keys"),
                    ));
                };
                if !keys.insert(key.clone()) {
                    return Err(ConversionError::at_yaml(
                        mark,
                        t!("convert-formats.duplicate-key"),
                    ));
                }
                let next = read_event(parser)?;
                entries.push((key, parse_yaml(parser, next, budget, depth + 1)?));
            }
        }
        Event::Alias(_) => Err(ConversionError::at_yaml(
            mark,
            t!("convert-formats.yaml-metadata"),
        )),
        _ => Err(ConversionError::at_yaml(
            mark,
            t!("convert-formats.expected-value"),
        )),
    }
}

fn yaml_scalar(text: String, style: TScalarStyle, mark: Marker) -> Result<Value<'static>> {
    if style != TScalarStyle::Plain {
        return Ok(Value::String(text.into()));
    }
    let ordinary = match text.as_str() {
        "" | "~" | "null" | "Null" | "NULL" => Some("null"),
        "true" | "True" | "TRUE" => Some("true"),
        "false" | "False" | "FALSE" => Some("false"),
        _ => None,
    };
    if let Some(ordinary) = ordinary {
        return Ok(Value::Scalar(ordinary.into()));
    }
    if matches!(
        text.trim_start_matches(['+', '-']),
        ".inf" | ".Inf" | ".INF" | ".nan" | ".NaN" | ".NAN"
    ) {
        return Err(ConversionError::at_yaml(
            mark,
            t!("convert-formats.non-finite"),
        ));
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8)] {
        if let Some(digits) = text.strip_prefix(prefix)
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_digit(radix))
        {
            let value = u128::from_str_radix(digits, radix).map_err(|_| {
                ConversionError::at_yaml(mark, t!("convert-formats.based-number-limit"))
            })?;
            return Ok(Value::Scalar(value.to_string().into()));
        }
    }
    Ok(match decimal_as_json(&text) {
        Some(number) => Value::Scalar(number.into()),
        None => Value::String(text.into()),
    })
}

/// YAML 1.2's decimal variants (plus sign, leading zeros, leading or trailing point)
/// become valid JSON without changing precision, including the exponent.
fn decimal_as_json(text: &str) -> Option<String> {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let unsigned = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
            if unsigned.is_empty() || !digits(unsigned) {
                return None;
            }
            (mantissa, Some(exponent))
        }
        None => (text, None),
    };
    let negative = mantissa.starts_with('-');
    let mantissa = mantissa.strip_prefix(['+', '-']).unwrap_or(mantissa);
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    if !digits(whole)
        || fraction.is_some_and(|fraction| !digits(fraction))
        || (whole.is_empty() && fraction.is_none_or(str::is_empty))
    {
        return None;
    }
    let mut result = String::new();
    if negative {
        result.push('-');
    }
    let whole = whole.trim_start_matches('0');
    result.push_str(if whole.is_empty() { "0" } else { whole });
    if let Some(fraction) = fraction {
        result.push('.');
        result.push_str(if fraction.is_empty() { "0" } else { fraction });
    }
    if let Some(exponent) = exponent {
        result.push('e');
        result.push_str(exponent);
    }
    Some(result)
}

struct Output(String);

impl Output {
    fn push(&mut self, text: &str) -> Result<()> {
        if text.len() > MAX_OUTPUT_BYTES - self.0.len() {
            return Err(ConversionError::OutputLimit);
        }
        self.0.push_str(text);
        Ok(())
    }

    fn next_line(&mut self, depth: usize) -> Result<()> {
        self.push("\n")?;
        self.push(&" ".repeat(2 * depth))
    }

    fn string(&mut self, value: &str, yaml: bool) -> Result<()> {
        let quoted = serde_json::to_string(value).expect("a string always serializes");
        if !yaml {
            return self.push(&quoted);
        }
        // YAML treats some raw Unicode code points as line breaks, BOMs or control characters.
        // Escaping them prevents the YAML scanner from rejecting or normalizing the strings.
        let mut start = 0;
        for (i, c) in quoted.char_indices() {
            if matches!(
                c,
                '\u{7f}'
                    ..='\u{9f}' | '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
            ) {
                self.push(&quoted[start..i])?;
                let mut escaped = String::with_capacity(6);
                write!(escaped, "\\u{:04x}", u32::from(c)).expect("writing to a string");
                self.push(&escaped)?;
                start = i + c.len_utf8();
            }
        }
        self.push(&quoted[start..])
    }

    fn json(&mut self, value: &Value<'_>, depth: usize) -> Result<()> {
        match value {
            Value::Scalar(s) => self.push(s),
            Value::String(s) => self.string(s, false),
            Value::Array(values) => {
                self.push("[")?;
                for (i, v) in values.iter().enumerate() {
                    if i != 0 {
                        self.push(",")?;
                    }
                    self.next_line(depth + 1)?;
                    self.json(v, depth + 1)?;
                }
                if !values.is_empty() {
                    self.next_line(depth)?;
                }
                self.push("]")
            }
            Value::Object(entries) => {
                self.push("{")?;
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i != 0 {
                        self.push(",")?;
                    }
                    self.next_line(depth + 1)?;
                    self.string(k, false)?;
                    self.push(": ")?;
                    self.json(v, depth + 1)?;
                }
                if !entries.is_empty() {
                    self.next_line(depth)?;
                }
                self.push("}")
            }
        }
    }

    fn yaml(&mut self, value: &Value<'_>, depth: usize) -> Result<()> {
        match value {
            Value::Scalar(s) => self.push(s),
            Value::String(s) => self.string(s, true),
            Value::Array(values) if values.is_empty() => self.push("[]"),
            Value::Object(entries) if entries.is_empty() => self.push("{}"),
            Value::Array(values) => {
                for (i, v) in values.iter().enumerate() {
                    if i != 0 {
                        self.next_line(depth)?;
                    }
                    self.push("-")?;
                    self.yaml_child(v, depth)?;
                }
                Ok(())
            }
            Value::Object(entries) => {
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i != 0 {
                        self.next_line(depth)?;
                    }
                    self.string(k, true)?;
                    self.push(":")?;
                    self.yaml_child(v, depth)?;
                }
                Ok(())
            }
        }
    }

    fn yaml_child(&mut self, value: &Value<'_>, depth: usize) -> Result<()> {
        match value {
            Value::Array(values) if !values.is_empty() => self.next_line(depth + 1)?,
            Value::Object(entries) if !entries.is_empty() => self.next_line(depth + 1)?,
            _ => self.push(" ")?,
        }
        self.yaml(value, depth + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_escaped_json_strings_need_decoding() {
        let input = r#"{"key":[123,"plain","\u0041"]}"#;
        let tokens = json::lex(input).unwrap();
        let Value::Object(entries) =
            parse_json(input, &mut tokens.into_iter(), &mut Budget::default(), 0).unwrap()
        else {
            panic!()
        };
        assert!(matches!(entries[0].0, Cow::Borrowed("key")));
        let Value::Array(values) = &entries[0].1 else {
            panic!()
        };
        assert!(matches!(values[0], Value::Scalar(Cow::Borrowed("123"))));
        assert!(matches!(values[1], Value::String(Cow::Borrowed("plain"))));
        assert!(matches!(&values[2], Value::String(Cow::Owned(s)) if s == "A"));
    }

    #[test]
    fn converts_data_without_rounding_numbers_or_changing_strings() {
        let json = r#"{"00123":"yes","null":null,"enabled":false,"id":"00123","nested":[[],{},[1,"a:b"]],"big":123456789012345678901234567890,"small":123.456789012345678901e-900}"#;
        let yaml = convert(json, Direction::JsonToYaml).unwrap();
        assert!(yaml.contains("\"00123\": \"yes\""));
        assert!(yaml.contains("\"big\": 123456789012345678901234567890"));
        assert!(yaml.contains("\"small\": 123.456789012345678901e-900"));
        let round_trip = convert(&yaml, Direction::YamlToJson).unwrap();
        assert_eq!(json::minify(&round_trip).unwrap(), json);
    }

    #[test]
    fn string_escapes_remain_lossless_across_yaml() {
        let original = "line\n\t\r\"\u{0}\u{85}\u{2028}\u{2029}\u{feff}\u{ffff}🥰";
        let input = serde_json::to_string(original).unwrap();
        let yaml = convert(&input, Direction::JsonToYaml).unwrap();
        let json = convert(&yaml, Direction::YamlToJson).unwrap();
        assert_eq!(serde_json::from_str::<String>(&json).unwrap(), original);
    }

    #[test]
    fn yaml_core_spellings_and_literal_blocks() {
        let yaml = "name: example\nempty: \nyes: TRUE\nno: False\ncount: +00123\npi: .14\nwhole: 1.\nexp: -.2E+023\nhex: 0xFF\noct: 0o10\ntext: |\n  a\n  b\n";
        let json = convert(yaml, Direction::YamlToJson).unwrap();
        assert_eq!(
            json::minify(&json).unwrap(),
            r#"{"name":"example","empty":null,"yes":true,"no":false,"count":123,"pi":0.14,"whole":1.0,"exp":-0.2e+023,"hex":255,"oct":8,"text":"a\nb\n"}"#,
        );
        assert_eq!(convert("---\n", Direction::YamlToJson).unwrap(), "null\n");
    }

    #[test]
    fn refuses_ambiguous_or_incompatible_documents() {
        for yaml in [
            "",
            "# no content\n",
            "34: hello\n",
            "[]: key\n",
            "foo: a\n'foo': b\n",
            "%YAML 1.1\n---\nx: on\n",
            "x: a\n---\nx: b\n",
            "data: !!binary SGVsbG8=\n",
            "first: &x [1]\nsecond: *x\n",
            "object: {<<: {foo: true}}\n",
            "n: .NaN\n",
            "n: -.inf\n",
            "n: 0x100000000000000000000000000000000\n",
            "a: [\n",
        ] {
            assert!(convert(yaml, Direction::YamlToJson).is_err(), "{yaml:?}");
        }
        for json in ["", "false false", r#"{"a":1,"\u0061":2}"#, r#""\ud800""#] {
            assert!(convert(json, Direction::JsonToYaml).is_err(), "{json:?}");
        }
    }

    #[test]
    fn size_and_depth_limits_are_checked_in_both_directions() {
        for direction in [Direction::JsonToYaml, Direction::YamlToJson] {
            assert!(matches!(
                convert(&"0".repeat(MAX_INPUT_BYTES + 1), direction),
                Err(ConversionError::InputLimit)
            ));
            let nested = format!(
                "{}1{}",
                "[".repeat(MAX_DEPTH + 1),
                "]".repeat(MAX_DEPTH + 1)
            );
            assert!(matches!(
                convert(&nested, direction),
                Err(ConversionError::StructureLimit)
            ));
            let broad = format!("[{}0]", "0,".repeat(MAX_NODES));
            assert!(matches!(
                convert(&broad, direction),
                Err(ConversionError::StructureLimit)
            ));
            let padded = format!(
                "{}{}0{}",
                "[".repeat(MAX_DEPTH),
                "0,".repeat(75_000),
                "]".repeat(MAX_DEPTH)
            );
            assert!(matches!(
                convert(&padded, direction),
                Err(ConversionError::OutputLimit)
            ));
        }
    }
}
