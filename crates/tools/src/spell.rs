//! Spell checking with Hunspell dictionaries (`.aff` and `.dic`), as Notepad++'s DSpellCheck
//! plugin does, through `spellbook`.
//!
//! Only words are checked: runs of letters, with apostrophes inside. By default words with
//! digits or underscores, words in capitals (acronyms), words with a capital inside
//! (`camelCase`), single letters, and anything in an address (`https://...`, `name@host`) are
//! left alone, as they are mostly code and names; [`Rules`] says which of these are. A speller
//! may hold several dictionaries: a word is right if one of them has it.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// A dictionary that does not read.
#[derive(Debug, thiserror::Error)]
pub enum SpellError {
    #[error("{}", birchpad_i18n::t!("tools.spell.cannot-read", path = .path.display(), error = .error))]
    Read {
        path: PathBuf,
        error: std::io::Error,
    },
    #[error("{}", birchpad_i18n::t!("tools.spell.does-not-read", reason = .0))]
    Parse(String),
    #[error("{}", birchpad_i18n::t!("tools.spell.unsupported-encoding", path = .path.display(), encoding = .encoding))]
    UnsupportedEncoding { path: PathBuf, encoding: String },
    #[error("{}", birchpad_i18n::t!("tools.spell.invalid-encoding", path = .path.display(), encoding = .encoding))]
    InvalidEncoding { path: PathBuf, encoding: String },
    #[error("{}", birchpad_i18n::t!("tools.spell.unsupported-flags", path = .path.display(), encoding = .encoding))]
    UnsupportedFlags { path: PathBuf, encoding: String },
}

/// Which words are left alone, as DSpellCheck's options say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    pub ignore_numbers: bool,
    pub ignore_all_caps: bool,
    pub ignore_capitals_inside: bool,
    pub ignore_capital_start: bool,
    pub ignore_underscores: bool,
    pub ignore_one_letter: bool,
    pub ignore_addresses: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            ignore_numbers: true,
            ignore_all_caps: true,
            ignore_capitals_inside: true,
            ignore_capital_start: false,
            ignore_underscores: true,
            ignore_one_letter: true,
            ignore_addresses: true,
        }
    }
}

/// Dictionaries and the words the user added to them.
pub struct Speller {
    dictionaries: Vec<spellbook::Dictionary>,
    /// Words added by the user, checked as they are written and in lower case.
    personal: HashSet<String>,
    rules: Rules,
}

fn read_file(path: &Path) -> Result<Vec<u8>, SpellError> {
    std::fs::read(path).map_err(|error| SpellError::Read {
        path: path.to_owned(),
        error,
    })
}

/// The WHATWG labels for ASCII and ISO-8859-1 resolve to Windows-1252 in encoding_rs.
/// Hunspell uses the actual named repertoire, so keep these two codecs distinct.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DictionaryEncoding {
    Ascii,
    Latin1,
    Rs(&'static encoding_rs::Encoding),
}

impl DictionaryEncoding {
    fn for_label(label: &[u8]) -> Option<Self> {
        match label.to_ascii_lowercase().as_slice() {
            b"ascii" | b"us-ascii" | b"ansi_x3.4-1968" | b"ansi_x3.4-1986" | b"iso-ir-6"
            | b"iso646-us" | b"us" | b"ibm367" | b"cp367" | b"csascii" => Some(Self::Ascii),
            b"iso-8859-1" | b"iso8859-1" | b"iso88591" | b"iso_8859-1" | b"iso_8859-1:1987"
            | b"iso-ir-100" | b"latin1" | b"l1" | b"cp819" | b"ibm819" | b"csisolatin1" => {
                Some(Self::Latin1)
            }
            _ => encoding_rs::Encoding::for_label_no_replacement(label)
                .filter(|encoding| encoding.is_ascii_compatible())
                .map(Self::Rs),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Ascii => "US-ASCII",
            Self::Latin1 => "ISO-8859-1",
            Self::Rs(encoding) => encoding.name(),
        }
    }

    fn is_utf8(self) -> bool {
        self == Self::Rs(encoding_rs::UTF_8)
    }

    fn is_single_byte(self) -> bool {
        match self {
            Self::Ascii | Self::Latin1 => true,
            Self::Rs(encoding) => encoding.is_single_byte(),
        }
    }

    fn decode(self, bytes: &[u8]) -> Option<String> {
        match self {
            Self::Ascii => bytes
                .is_ascii()
                .then(|| String::from_utf8_lossy(bytes).into_owned()),
            Self::Latin1 => Some(bytes.iter().copied().map(char::from).collect()),
            Self::Rs(encoding) => encoding
                .decode_without_bom_handling_and_without_replacement(bytes)
                .map(|text| text.into_owned()),
        }
    }
}

fn ascii_fields(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty())
}

/// Hunspell's SET directive names the shared encoding of the affix and word-list files.
/// Its directive is ASCII even when the data is not; absent SET means UTF-8 as before.
fn dictionary_encoding(aff: &[u8], path: &Path) -> Result<DictionaryEncoding, SpellError> {
    let mut encoding = None;
    if aff.starts_with(b"\xff\xfe") || aff.starts_with(b"\xfe\xff") {
        return Err(SpellError::UnsupportedEncoding {
            path: path.to_owned(),
            encoding: "UTF-16".to_owned(),
        });
    }
    let aff = aff.strip_prefix(b"\xef\xbb\xbf").unwrap_or(aff);
    for line in aff.split(|byte| *byte == b'\n') {
        let mut fields = ascii_fields(line);
        if fields.next() != Some(b"SET".as_slice()) {
            continue;
        }
        let label = fields.next().unwrap_or_default();
        let found = DictionaryEncoding::for_label(label).ok_or_else(|| {
            SpellError::UnsupportedEncoding {
                path: path.to_owned(),
                encoding: String::from_utf8_lossy(label).into_owned(),
            }
        })?;
        if encoding.is_some_and(|previous| previous != found) {
            return Err(SpellError::InvalidEncoding {
                path: path.to_owned(),
                encoding: found.name().to_owned(),
            });
        }
        encoding = Some(found);
    }
    Ok(encoding.unwrap_or(DictionaryEncoding::Rs(encoding_rs::UTF_8)))
}

fn decode_dictionary(
    bytes: &[u8],
    path: &Path,
    encoding: DictionaryEncoding,
) -> Result<String, SpellError> {
    let invalid = || SpellError::InvalidEncoding {
        path: path.to_owned(),
        encoding: encoding.name().to_owned(),
    };
    if bytes.contains(&0) || (!encoding.is_utf8() && bytes.starts_with(b"\xef\xbb\xbf")) {
        return Err(invalid());
    }
    // Strip a BOM only from UTF-8 data, never from a legacy dictionary.
    let bytes = if encoding.is_utf8() {
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
    } else {
        bytes
    };
    encoding.decode(bytes).ok_or_else(invalid)
}

/// Every flag-bearing affix directive handled by spellbook. Text fields (TRY, REP, suffix
/// text, conditions, etc.) are intentionally not treated as flags.
fn slash_flag(field: &str) -> Option<&str> {
    field.split_once('/').map(|(_, flag)| flag)
}

fn aff_flags<'a>(mut fields: impl Iterator<Item = &'a str>) -> [Option<&'a str>; 2] {
    match fields.next() {
        Some("PFX" | "SFX") => [fields.next(), fields.nth(1).and_then(slash_flag)],
        Some("CHECKCOMPOUNDPATTERN") => [
            fields.next().and_then(slash_flag),
            fields.next().and_then(slash_flag),
        ],
        Some(
            "FORBIDDENWORD" | "CIRCUMFIX" | "KEEPCASE" | "NEEDAFFIX" | "NOSUGGEST" | "SUBSTANDARD"
            | "WARN" | "COMPOUNDFLAG" | "COMPOUNDBEGIN" | "COMPOUNDMIDDLE" | "COMPOUNDEND"
            | "ONLYINCOMPOUND" | "COMPOUNDPERMITFLAG" | "COMPOUNDFORBIDFLAG" | "COMPOUNDROOT"
            | "FORCEUCASE" | "AF" | "COMPOUNDRULE",
        ) => [fields.next(), None],
        _ => [None, None],
    }
}

/// Locate only the flag span, following spellbook's dictionary word/flag parser. Escaped
/// slashes belong to the word; tabs and morphological fields end it. Comparing ASCII and
/// Unicode delimiters identifies transcoded whitespace that would alter an actual flag.
fn dic_flags(line: &str, is_space: impl Fn(char) -> bool + Copy) -> Option<&str> {
    let line = line.trim_matches(is_space);
    let start = line.find(['/', '\\', ' ', '\t'])?;
    let tail = &line[start..];
    if let Some(rest) = tail.strip_prefix('/')
        && start != 0
    {
        return rest.split(is_space).find(|field| !field.is_empty());
    }
    if tail.starts_with('\t') {
        return None;
    }
    let mut previous = None;
    for (idx, ch) in tail.char_indices() {
        match ch {
            '/' if previous != Some('\\') && idx != 0 => {
                return tail[idx + 1..]
                    .split(is_space)
                    .next()
                    .filter(|flags| !flags.is_empty());
            }
            '\t' => return None,
            ' ' if previous != Some(' ') => {
                let mut field = tail[idx + 1..].trim_start_matches(is_space).chars();
                if field.next().is_some_and(char::is_lowercase)
                    && field.next().is_some_and(char::is_lowercase)
                    && field.next() == Some(':')
                {
                    return None;
                }
            }
            _ => {}
        }
        previous = Some(ch);
    }
    None
}

/// A short flag in a legacy single-byte dictionary is one *byte*, not one UTF-8 byte.
/// On transcoding, use Unicode flags (one BMP code point per original byte), preserving
/// identities in all directives and aliases. Long byte-pair flags and multibyte short
/// flags cannot in general be reinterpreted, so accept those only if flags are ASCII.
fn normalize_legacy_flags(
    aff: &mut String,
    dic: &str,
    aff_path: &Path,
    dic_path: &Path,
    encoding: DictionaryEncoding,
) -> Result<(), SpellError> {
    if encoding.is_utf8() || encoding == DictionaryEncoding::Ascii {
        return Ok(());
    }
    let unsupported = |path: &Path| SpellError::UnsupportedFlags {
        path: path.to_owned(),
        encoding: encoding.name().to_owned(),
    };
    let mut mode = None;
    let mut seen_rules = false;
    for line in aff.lines() {
        let mut fields = line.split_whitespace();
        if fields.next() == Some("FLAG") {
            // Spellbook interprets the declaration in order. Reject ambiguous late or
            // repeated definitions instead of normalizing different flag grammars together.
            if mode.is_some() || seen_rules {
                return Err(unsupported(aff_path));
            }
            mode = Some(fields.next().ok_or_else(|| unsupported(aff_path))?);
            if fields.next().is_some_and(|field| !field.starts_with('#')) {
                return Err(unsupported(aff_path));
            }
            let mut ascii = line.split_ascii_whitespace();
            if ascii.next() != Some("FLAG") || ascii.next() != mode {
                return Err(unsupported(aff_path));
            }
        } else if aff_flags(line.split_whitespace())
            .iter()
            .any(Option::is_some)
        {
            seen_rules = true;
        }
    }
    let short = mode.is_none() || mode == Some("short");
    let unicode_short = encoding.is_single_byte() && short;
    // ASCII-compatible single-byte codecs preserve ASCII delimiter boundaries. Inspect
    // decoded spans in both grammars so non-ASCII whitespace in an actual byte flag is
    // rejected, but comments, morphological fields and ordinary text are irrelevant.
    let ascii_space = |ch: char| ch.is_ascii_whitespace();
    let valid_flag =
        |flag: &str| flag.is_ascii() || (unicode_short && !flag.chars().any(char::is_whitespace));
    for line in aff.lines() {
        let flags = aff_flags(line.split_whitespace());
        if flags != aff_flags(line.split_ascii_whitespace())
            || !flags.into_iter().flatten().all(valid_flag)
        {
            return Err(unsupported(aff_path));
        }
    }
    // Skip the count header and any leading # comments, just as spellbook does.
    for line in dic
        .lines()
        .skip_while(|line| line.trim_start().starts_with('#'))
        .skip(1)
    {
        // Spellbook skips # lines and slash-prefixed nonempty comments after trimming.
        let trimmed = line.trim();
        if trimmed.starts_with('#') || (trimmed.starts_with('/') && trimmed.len() > 1) {
            continue;
        }
        let flags = dic_flags(line, char::is_whitespace);
        if flags != dic_flags(line, ascii_space) || flags.is_some_and(|flag| !valid_flag(flag)) {
            return Err(unsupported(dic_path));
        }
    }
    if short && (unicode_short || mode == Some("short")) {
        if mode == Some("short") {
            // Explicit legacy short mode has the same meaning as the implicit default.
            *aff = aff
                .lines()
                .filter(|line| line.split_whitespace().next() != Some("FLAG"))
                .collect::<Vec<_>>()
                .join("\n");
        }
        aff.insert_str(0, "FLAG UTF-8\n");
    }
    Ok(())
}

fn read_dictionary(aff: &Path, dic: &Path) -> Result<(String, String), SpellError> {
    let aff_bytes = read_file(aff)?;
    let encoding = dictionary_encoding(&aff_bytes, aff)?;
    let mut aff_text = decode_dictionary(&aff_bytes, aff, encoding)?;
    let dic_bytes = read_file(dic)?;
    let dic_text = decode_dictionary(&dic_bytes, dic, encoding)?;
    normalize_legacy_flags(&mut aff_text, &dic_text, aff, dic, encoding)?;
    Ok((aff_text, dic_text))
}

impl Speller {
    /// A speller from the text of an `.aff` file and of its `.dic` file.
    pub fn new(aff: &str, dic: &str) -> Result<Self, SpellError> {
        let dictionary = spellbook::Dictionary::new(aff, dic)
            .map_err(|error| SpellError::Parse(error.to_string()))?;
        Ok(Self {
            dictionaries: vec![dictionary],
            personal: HashSet::new(),
            rules: Rules::default(),
        })
    }

    /// A speller from `<name>.aff` and `<name>.dic`.
    pub fn open(aff: &Path, dic: &Path) -> Result<Self, SpellError> {
        let (aff, dic) = read_dictionary(aff, dic)?;
        Self::new(&aff, &dic)
    }

    /// Checks with another dictionary too, from the text of its `.aff` and `.dic` files.
    pub fn add_dictionary(&mut self, aff: &str, dic: &str) -> Result<(), SpellError> {
        let dictionary = spellbook::Dictionary::new(aff, dic)
            .map_err(|error| SpellError::Parse(error.to_string()))?;
        self.dictionaries.push(dictionary);
        Ok(())
    }

    /// Checks with the dictionary of `<name>.aff` and `<name>.dic` too.
    pub fn open_dictionary(&mut self, aff: &Path, dic: &Path) -> Result<(), SpellError> {
        let (aff, dic) = read_dictionary(aff, dic)?;
        self.add_dictionary(&aff, &dic)
    }

    /// How many dictionaries it checks with.
    pub fn dictionaries(&self) -> usize {
        self.dictionaries.len()
    }

    /// Leaves the words `rules` says alone.
    pub fn set_rules(&mut self, rules: Rules) {
        self.rules = rules;
    }

    pub fn rules(&self) -> Rules {
        self.rules
    }

    /// Whether `word` is spelled right: added by the user, or in one of the dictionaries.
    pub fn check(&self, word: &str) -> bool {
        self.personal.contains(word)
            || self.personal.contains(&word.to_lowercase())
            || self
                .dictionaries
                .iter()
                .any(|dictionary| dictionary.check(word))
    }

    /// Words `word` may have been meant as, the likeliest first: the first dictionary's, then
    /// the others' not given yet.
    pub fn suggest(&self, word: &str) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for dictionary in &self.dictionaries {
            let mut out = Vec::new();
            dictionary.suggest(word, &mut out);
            for suggestion in out {
                if !all.contains(&suggestion) {
                    all.push(suggestion);
                }
            }
        }
        all
    }

    /// Takes `word` as spelled right from now on.
    pub fn add(&mut self, word: &str) {
        let word = word.trim();
        if !word.is_empty() {
            self.personal.insert(word.to_owned());
        }
    }

    /// The words of `text` that are spelled wrong, as byte ranges, by its rules.
    pub fn misspelled(&self, text: &str) -> Vec<Range<usize>> {
        words_by(text, self.rules)
            .filter(|range| !self.check(&text[range.clone()]))
            .collect()
    }
}

/// The words of `text` worth checking by the default rules, as byte ranges.
pub fn words(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    words_by(text, Rules::default())
}

/// The words of `text` worth checking by `rules`, as byte ranges.
pub fn words_by(text: &str, rules: Rules) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        while at < text.len() {
            let rest = &text[at..];
            let skip = rest
                .char_indices()
                .find(|(_, c)| is_word_char(*c))
                .map_or(rest.len(), |(offset, _)| offset);
            at += skip;
            if at >= text.len() {
                return None;
            }
            let start = at;
            let rest = &text[start..];
            let mut end = rest.len();
            let mut chars = rest.char_indices().peekable();
            while let Some((offset, c)) = chars.next() {
                if is_word_char(c) {
                    continue;
                }
                // An apostrophe between letters belongs to the word: don't, l'eau.
                let inside = matches!(c, '\'' | '\u{2019}')
                    && offset > 0
                    && chars.peek().is_some_and(|(_, next)| next.is_alphabetic());
                if !inside {
                    end = offset;
                    break;
                }
            }
            at = start + end;
            if worth_checking(text, start..at, rules) {
                return Some(start..at);
            }
        }
        None
    })
}

/// Letters, digits, underscores, and combining accents typed after their letter.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || ('\u{0300}'..='\u{036F}').contains(&c)
}

fn worth_checking(text: &str, range: Range<usize>, rules: Rules) -> bool {
    let word = &text[range.clone()];
    let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() || (rules.ignore_one_letter && letters.len() < 2) {
        return false;
    }
    if rules.ignore_numbers && word.chars().any(char::is_numeric) {
        return false;
    }
    if rules.ignore_underscores && word.contains('_') {
        return false;
    }
    let all_caps = letters.len() > 1 && letters.iter().all(|c| !c.is_lowercase());
    if rules.ignore_all_caps && all_caps {
        return false;
    }
    let capital_inside = letters[1..].iter().any(|c| c.is_uppercase()) && !all_caps;
    if rules.ignore_capitals_inside && capital_inside {
        return false;
    }
    if rules.ignore_capital_start && letters[0].is_uppercase() {
        return false;
    }
    if !rules.ignore_addresses {
        return true;
    }
    // Part of an address: the run of non-blank text around it holds "://", "@" or "www.".
    let start = text[..range.start]
        .rfind(char::is_whitespace)
        .map_or(0, |at| at + 1);
    let end = text[range.end..]
        .find(char::is_whitespace)
        .map_or(text.len(), |at| range.end + at);
    let around = &text[start..end];
    !(around.contains("://") || around.contains('@') || around.contains("www."))
}

/// The `.aff` and `.dic` files of `language` (`en_US`) in the first of `folders` that has
/// them.
pub fn find_dictionary(folders: &[PathBuf], language: &str) -> Option<(PathBuf, PathBuf)> {
    folders.iter().find_map(|folder| {
        let aff = folder.join(format!("{language}.aff"));
        let dic = folder.join(format!("{language}.dic"));
        (aff.is_file() && dic.is_file()).then_some((aff, dic))
    })
}

/// The languages (`en_US`, `ru_RU`) of the dictionaries in `folders`, sorted, without repeats.
pub fn languages(folders: &[PathBuf]) -> Vec<String> {
    let mut found: Vec<String> = folders
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "dic" || !path.with_extension("aff").is_file() {
                return None;
            }
            Some(path.file_stem()?.to_str()?.to_owned())
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Where the system keeps Hunspell dictionaries.
pub fn system_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if cfg!(target_os = "linux") {
        folders.push(PathBuf::from("/usr/share/hunspell"));
        folders.push(PathBuf::from("/usr/share/myspell/dicts"));
        folders.push(PathBuf::from("/usr/share/myspell"));
    }
    if cfg!(target_os = "macos") {
        folders.push(PathBuf::from("/Library/Spelling"));
        if let Some(home) = std::env::var_os("HOME") {
            folders.push(PathBuf::from(home).join("Library/Spelling"));
        }
    }
    if cfg!(windows)
        && let Some(programs) = std::env::var_os("ProgramFiles")
    {
        // Where Notepad++'s DSpellCheck keeps the dictionaries it downloads.
        folders.push(PathBuf::from(programs).join("Notepad++/plugins/config/Hunspell"));
    }
    folders
}
