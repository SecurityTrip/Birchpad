//! Plugins > Spell Checker (ADR 0039), as Notepad++'s DSpellCheck: misspelled words
//! underlined while Spell Check Document Automatically is on, the next and the previous one,
//! suggestions in the completion list, the user's own words, and the dictionary's language.
//!
//! Dictionaries are Hunspell's `.aff` and `.dic`, from the `dictionaries` folder next to the
//! settings, then the system's folders; US English is built in (SCOWL's, under its permissive
//! license: `crates/app/assets/dictionaries`), for when neither has it. Preferences > Spell Checker (`spell`) checks several
//! languages together, says which words are left alone, and what of a document with a language
//! is checked: its comments and strings by default.

#[macro_use]
extern crate birchpad_i18n;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context as _, Result, anyhow, bail};
use birchpad_commands::Invocation;
use birchpad_config::{SpellScope, SpellSettings};
use birchpad_core::{Edit, Rope, Transaction};
use birchpad_tools::spell::{self, Rules, Speller};
use gpui_kit::{App, Context, EntityId};

use birchpad_buffer::{Buffer, DocumentVersion};
use birchpad_editor::EditorView;
use birchpad_ui::AppState;
use birchpad_ui::CommandRegistry;

/// The file of the user's own words, in the dictionaries folder.
const USER_WORDS: &str = "user.txt";

/// The language of the dictionary built in.
pub const BUILT_IN_LANGUAGE: &str = "en_US";
// The files stay in the application's folder: the online catalog names them there.
const BUILT_IN_AFF: &str = include_str!("../../app/assets/dictionaries/en_US.aff");
const BUILT_IN_DIC: &str = include_str!("../../app/assets/dictionaries/en_US.dic");

/// A dictionary read, or why it could not be.
type Loaded = Result<Rc<RefCell<Speller>>, String>;

/// The dictionary in use, the words found in the frames drawn last.
#[derive(Default)]
struct Spelling {
    /// The language loaded, and its speller (or why it did not load).
    loaded: Option<(String, Loaded)>,
    /// Misspelled words of each document's last checked range.
    cache: HashMap<EntityId, Cached>,
    /// Changes when the dictionary does: words added, another language.
    generation: u64,
}

struct Cached {
    version: DocumentVersion,
    /// The syntax tree's version: comments and strings move as it is parsed.
    syntax: Option<u64>,
    range: Range<usize>,
    generation: u64,
    /// The options the words were found with.
    settings: SpellSettings,
    words: Rc<Vec<Range<usize>>>,
}

thread_local! {
    static SPELLING: RefCell<Spelling> = RefCell::default();
}

/// The folders dictionaries are looked for in, the user's first.
pub fn folders(cx: &App) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = dictionaries_dir(cx).into_iter().collect();
    folders.extend(spell::system_folders());
    folders
}

pub fn dictionaries_dir(cx: &App) -> Option<PathBuf> {
    AppState::global(cx)
        .paths
        .user_config_dir()
        .map(|dir| dir.join("dictionaries"))
}

/// The language checked: the one chosen, or the system's (`en_US`).
pub fn language(cx: &App) -> String {
    AppState::global(cx)
        .state
        .spell_check
        .language
        .clone()
        .unwrap_or_else(|| {
            sys_locale::get_locale()
                .map(|locale| locale.replace('-', "_"))
                .filter(|locale| locale.contains('_'))
                .unwrap_or_else(|| "en_US".to_owned())
        })
}

pub fn is_enabled(cx: &App) -> bool {
    AppState::global(cx).state.spell_check.enabled
}

/// The languages checked: those of `spell.languages`, or the one chosen.
pub fn languages_checked(cx: &App) -> Vec<String> {
    let list = AppState::global(cx).settings.spell.language_list();
    if list.is_empty() {
        vec![language(cx)]
    } else {
        list
    }
}

/// The rules of `settings`.
fn rules(settings: &SpellSettings) -> Rules {
    Rules {
        ignore_numbers: settings.ignore_numbers,
        ignore_all_caps: settings.ignore_all_caps,
        ignore_capitals_inside: settings.ignore_capitals_inside,
        ignore_capital_start: settings.ignore_capital_start,
        ignore_underscores: settings.ignore_underscores,
        ignore_one_letter: settings.ignore_one_letter,
        ignore_addresses: settings.ignore_addresses,
    }
}

/// The speller of the languages checked, read once, with the rules of the settings.
pub fn speller(cx: &App) -> Result<Rc<RefCell<Speller>>> {
    let result = loaded_speller(cx);
    if let Ok(speller) = &result {
        speller
            .borrow_mut()
            .set_rules(rules(&AppState::global(cx).settings.spell));
    }
    result
}

fn loaded_speller(cx: &App) -> Result<Rc<RefCell<Speller>>> {
    let language = languages_checked(cx).join(" ");
    let cached = SPELLING.with(|spelling| {
        spelling
            .borrow()
            .loaded
            .as_ref()
            .filter(|(loaded, _)| *loaded == language)
            .map(|(_, speller)| speller.clone())
    });
    let result = match cached {
        Some(result) => result,
        None => {
            let result = load(&language, cx).map(|speller| Rc::new(RefCell::new(speller)));
            let result = result.map_err(|error| format!("{error:#}"));
            SPELLING.with(|spelling| {
                let mut spelling = spelling.borrow_mut();
                spelling.loaded = Some((language, result.clone()));
                spelling.generation += 1;
            });
            result
        }
    };
    result.map_err(|error| anyhow!(error))
}

/// The speller of `languages`, separated by spaces: each one's dictionary.
fn load(languages: &str, cx: &App) -> Result<Speller> {
    let folders = folders(cx);
    let mut speller: Option<Speller> = None;
    for language in languages.split(' ') {
        let found = spell::find_dictionary(&folders, language);
        if found.is_none() && language == BUILT_IN_LANGUAGE {
            match &mut speller {
                None => speller = Some(Speller::new(BUILT_IN_AFF, BUILT_IN_DIC)?),
                Some(speller) => speller.add_dictionary(BUILT_IN_AFF, BUILT_IN_DIC)?,
            }
            continue;
        }
        let Some((aff, dic)) = found else {
            let user = dictionaries_dir(cx)
                .map(|dir| dir.display().to_string())
                .unwrap_or_default();
            bail!(
                "{}",
                t!(
                    "spell-check.there-is-no-dictionary-put-aff-and-dic-hunspell",
                    language = language,
                    user = user
                )
            );
        };
        match &mut speller {
            None => speller = Some(Speller::open(&aff, &dic)?),
            Some(speller) => speller.open_dictionary(&aff, &dic)?,
        }
    }
    let mut speller = speller.ok_or_else(|| anyhow!("{}", t!("spell-check.no-language")))?;
    if let Some(dir) = dictionaries_dir(cx)
        && let Ok(words) = std::fs::read_to_string(dir.join(USER_WORDS))
    {
        for word in words.lines() {
            speller.add(word);
        }
    }
    Ok(speller)
}

/// Reads the dictionary again (another language, a new file).
pub fn forget(cx: &mut App) {
    SPELLING.with(|spelling| {
        let mut spelling = spelling.borrow_mut();
        spelling.loaded = None;
        spelling.cache.clear();
        spelling.generation += 1;
    });
    redraw(cx);
}

pub fn redraw(cx: &mut App) {
    cx.refresh_windows();
}

/// The parts of `range` worth checking: in a document with a language, its text of the styles
/// `scope` names; all of it otherwise.
fn checkable(
    buffer: &Buffer,
    text: &Rope,
    range: Range<usize>,
    scope: SpellScope,
) -> Vec<Range<usize>> {
    let Some(syntax) = buffer.syntax() else {
        return vec![range];
    };
    if scope == SpellScope::Everything {
        return vec![range];
    }
    let mut parts: Vec<Range<usize>> = Vec::new();
    for (span, highlight) in syntax.highlights(text, range) {
        let name = highlight.name();
        let (comment, string) = (name.starts_with("comment"), name.starts_with("string"));
        let wanted = match scope {
            SpellScope::CommentsAndStrings => comment || string,
            SpellScope::Comments => comment,
            SpellScope::Strings => string,
            SpellScope::Everything => true,
        };
        if !wanted {
            continue;
        }
        match parts.last_mut() {
            Some(last) if last.end >= span.start => last.end = last.end.max(span.end),
            _ => parts.push(span),
        }
    }
    parts
}

/// The misspelled words in `range`.
fn find_misspelled(
    speller: &Speller,
    buffer: &Buffer,
    text: &Rope,
    range: Range<usize>,
    scope: SpellScope,
) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for part in checkable(buffer, text, range, scope) {
        let piece = text.slice(part.clone()).to_string();
        found.extend(
            speller
                .misspelled(&piece)
                .into_iter()
                .map(|word| part.start + word.start..part.start + word.end),
        );
    }
    found
}

/// The misspelled words in `range` of `buffer`'s text, to underline: none when spell checking
/// is off or has no dictionary.
pub fn underlined(
    buffer: &Buffer,
    id: EntityId,
    range: Range<usize>,
    cx: &App,
) -> Rc<Vec<Range<usize>>> {
    if !is_enabled(cx) {
        return Rc::default();
    }
    let Ok(speller) = speller(cx) else {
        return Rc::default();
    };
    let version = buffer.document_version();
    let text = buffer.doc().text();
    if range.start > range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return Rc::default();
    }
    let syntax = buffer.syntax().map(|syntax| syntax.version());
    let generation = SPELLING.with(|spelling| spelling.borrow().generation);
    let settings = AppState::global(cx).settings.spell.clone();
    let cached = SPELLING.with(|spelling| {
        spelling.borrow().cache.get(&id).and_then(|cached| {
            (cached.version == version
                && cached.syntax == syntax
                && cached.range == range
                && cached.generation == generation
                && cached.settings == settings)
                .then(|| cached.words.clone())
        })
    });
    if let Some(words) = cached {
        return words;
    }
    let words = Rc::new(find_misspelled(
        &speller.borrow(),
        buffer,
        buffer.doc().text(),
        range.clone(),
        settings.check,
    ));
    SPELLING.with(|spelling| {
        spelling.borrow_mut().cache.insert(
            id,
            Cached {
                version,
                syntax,
                range,
                generation,
                settings,
                words: words.clone(),
            },
        );
    });
    words
}

/// Registers the commands that run in an editor: the next and the previous misspelled word,
/// the suggestions for the word at the caret, and adding it to the user's words.
pub fn register_commands(registry: &mut CommandRegistry) {
    registry.register("spell.next", |this: &mut EditorView, (), _, cx| {
        go_to_misspelled(this, true, cx)
    });
    registry.register("spell.previous", |this: &mut EditorView, (), _, cx| {
        go_to_misspelled(this, false, cx)
    });
    registry.register("spell.suggestions", |this: &mut EditorView, (), _, cx| {
        let speller = speller(cx)?;
        let (range, word) = word_at_caret(this, cx)?;
        let speller = speller.borrow();
        if speller.check(&word) {
            bail!("{}", t!("spell-check.is-spelled-right", word = word));
        }
        let suggestions = speller.suggest(&word);
        if suggestions.is_empty() {
            bail!(
                "{}",
                t!("spell-check.there-are-no-suggestions-for", word = word)
            );
        }
        this.show_choices(range, suggestions, cx);
        Ok(())
    });
    registry.register("spell.add-word", |this: &mut EditorView, (), _, cx| {
        let (_, word) = word_at_caret(this, cx)?;
        add_word(&word, cx)
    });
}

/// Adds exactly the chosen word to the persistent personal dictionary.
fn add_word(word: &str, cx: &mut App) -> Result<()> {
    let speller = speller(cx)?;
    let dir = dictionaries_dir(cx)
        .ok_or_else(|| anyhow!("{}", t!("spell-check.there-is-no-settings-folder")))?;
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = dir.join(USER_WORDS);
    let mut words = match std::fs::read_to_string(&path) {
        Ok(words) => words,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    if !words.lines().any(|entry| entry == word) {
        if !words.is_empty() && !words.ends_with('\n') {
            words.push('\n');
        }
        words.push_str(word);
        words.push('\n');
        std::fs::write(&path, words).with_context(|| format!("cannot write {}", path.display()))?;
    }
    speller.borrow_mut().add(word);
    SPELLING.with(|spelling| {
        let mut spelling = spelling.borrow_mut();
        spelling.generation += 1;
        spelling.cache.clear();
    });
    redraw(cx);
    Ok(())
}

fn valid_word_range(text: &Rope, range: &Range<usize>) -> bool {
    range.start < range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end)
}

/// A word from the right-click menu, tied to its exact document version and byte range.
#[derive(Clone)]
pub struct ContextWord {
    buffer: EntityId,
    version: DocumentVersion,
    range: Range<usize>,
    word: String,
}

impl ContextWord {
    pub fn at_click(view: &EditorView, cx: &App) -> Option<Self> {
        let (id, version, range) = view.spell_context_word.clone()?;
        let buffer = view.buffer.read(cx);
        let doc = buffer.doc();
        if view.buffer.entity_id() != id
            || buffer.document_version() != version
            || !valid_word_range(doc.text(), &range)
        {
            return None;
        }
        let word = Self {
            buffer: view.buffer.entity_id(),
            version,
            word: doc.text().slice(range.clone()).to_string(),
            range,
        };
        word.is_current(view, cx).then_some(word)
    }

    /// Revalidate after the menu opens: the document, spelling scope, or dictionary may change.
    fn is_current(&self, view: &EditorView, cx: &App) -> bool {
        let buffer = view.buffer.read(cx);
        let doc = buffer.doc();
        if view.buffer.entity_id() != self.buffer
            || buffer.document_version() != self.version
            || !valid_word_range(doc.text(), &self.range)
            || !doc
                .text()
                .slice(self.range.clone())
                .chars()
                .eq(self.word.chars())
        {
            return false;
        }
        let line = birchpad_core::motion::line_of(doc.text(), self.range.start);
        let line_range = birchpad_core::motion::line_range(doc.text(), line);
        underlined(buffer, self.buffer, line_range, cx).contains(&self.range)
    }

    pub fn suggestions(&self, cx: &App) -> Vec<String> {
        speller(cx).map_or_else(
            |_| Vec::new(),
            |speller| speller.borrow().suggest(&self.word),
        )
    }

    /// Replace only the clicked word, never the unrelated caret or preserved selection.
    pub fn replace(
        &self,
        view: &mut EditorView,
        replacement: &str,
        cx: &mut Context<EditorView>,
    ) -> bool {
        if !view.is_editable(cx) || !self.is_current(view, cx) {
            return false;
        }
        let text = view.text(cx);
        let Ok(transaction) = Transaction::from_edits(
            text,
            vec![Edit::replace(self.range.clone(), replacement.to_owned())],
        ) else {
            return false;
        };
        view.apply_command_edit(transaction, cx)
    }

    pub fn add(&self, view: &EditorView, cx: &mut App) -> Result<()> {
        if self.is_current(view, cx) {
            add_word(&self.word, cx)?;
        }
        Ok(())
    }
}

/// Whether a Spell Checker item shows a check mark.
pub fn is_checked(invocation: &Invocation, enabled: bool, language: &str) -> Option<bool> {
    match invocation.command.as_str() {
        "spell.auto" => Some(enabled),
        "spell.language" => Some(
            invocation
                .args
                .get("language")
                .and_then(|value| value.as_str())
                == Some(language),
        ),
        _ => None,
    }
}

/// The languages of the dictionaries found and the one built in, for the Language submenu.
pub fn languages(cx: &App) -> Vec<String> {
    let mut found = spell::languages(&folders(cx));
    if !found.iter().any(|language| language == BUILT_IN_LANGUAGE) {
        found.push(BUILT_IN_LANGUAGE.to_owned());
        found.sort();
    }
    found
}

/// The word at the caret (or touching it), and its range.
fn word_at_caret(view: &EditorView, cx: &App) -> Result<(Range<usize>, String)> {
    let text = view.text(cx);
    let head = view.selection.primary().head;
    let line = birchpad_core::motion::line_of(text, head);
    let line_range = birchpad_core::motion::line_range(text, line);
    let line_text = text.slice(line_range.clone()).to_string();
    let at = head - line_range.start;
    let rules = rules(&AppState::global(cx).settings.spell);
    spell::words_by(&line_text, rules)
        .find(|word| word.start <= at && at <= word.end)
        .map(|word| {
            let range = line_range.start + word.start..line_range.start + word.end;
            (range, line_text[word].to_owned())
        })
        .ok_or_else(|| anyhow!("{}", t!("spell-check.there-is-no-word-at-the-caret")))
}

/// Selects the next (or previous) misspelled word, wrapping around.
fn go_to_misspelled(
    view: &mut EditorView,
    forward: bool,
    cx: &mut Context<EditorView>,
) -> Result<()> {
    let speller = speller(cx)?;
    let text = view.text(cx).clone();
    let scope = AppState::global(cx).settings.spell.check;
    let words = find_misspelled(
        &speller.borrow(),
        view.buffer.read(cx),
        &text,
        0..text.len(),
        scope,
    );
    let primary = view.selection.primary();
    let target = if forward {
        words
            .iter()
            .find(|word| word.start >= primary.to() && word.start != primary.from())
            .or(words.first())
    } else {
        words
            .iter()
            .rev()
            .find(|word| word.end <= primary.from() && word.start != primary.from())
            .or(words.last())
    };
    let target =
        target.ok_or_else(|| anyhow!("{}", t!("spell-check.there-are-no-misspelled-words")))?;
    view.select_range(target.clone(), cx);
    Ok(())
}
