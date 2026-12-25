use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;

use crate::workspace::{active_text, open_workspace};
use anyhow::Result;
use birchpad::app_state::AppState;
use birchpad::spell_check::*;
use birchpad::workspace::Workspace;
use birchpad_commands::Invocation;

/// "walk" with -s, -ed and -ing, "the", "cat", "don't".
const AFF: &str = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n\nSFX S Y 1\nSFX S 0 s .\n\nSFX D Y 1\nSFX D 0 ed .\n\nSFX G Y 1\nSFX G 0 ing .\n";
const DIC: &str = "4\nwalk/SDG\nthe\ncat/S\ndon't\n";

fn setup(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
    let (workspace, cx) = open_workspace(cx);
    let dir = tempfile::tempdir().unwrap();
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().paths.user_settings = Some(dir.path().join("settings.toml"));
    });
    (workspace, cx, dir)
}

fn add_dictionary(dir: &tempfile::TempDir) {
    let folder = dir.path().join("dictionaries");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("xx_TEST.aff"), AFF).unwrap();
    std::fs::write(folder.join("xx_TEST.dic"), DIC).unwrap();
}

fn run(
    workspace: &Entity<Workspace>,
    invocation: Invocation,
    cx: &mut VisualTestContext,
) -> Result<()> {
    let result = workspace.update_in(cx, |workspace, window, cx| {
        workspace.dispatch(&invocation, window, cx)
    });
    cx.run_until_parked();
    result
}

fn type_text(workspace: &Entity<Workspace>, text: &str, cx: &mut VisualTestContext) {
    run(
        workspace,
        Invocation::with_args("edit.insert-text", json!({ "text": text })),
        cx,
    )
    .unwrap();
}

fn use_test_dictionary(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    run(
        workspace,
        Invocation::with_args("spell.language", json!({ "language": "xx_TEST" })),
        cx,
    )
    .unwrap();
}

/// The misspelled words of the active document.
fn underlined_words(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        let buffer = view.read(cx).buffer.clone();
        let text = buffer.read(cx).doc().text().clone();
        underlined(buffer.read(cx), buffer.entity_id(), 0..text.len(), cx)
            .iter()
            .map(|range| text.slice(range.clone()).to_string())
            .collect()
    })
}

fn selected(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        workspace
            .active_view(cx)
            .unwrap()
            .read(cx)
            .selected_text(cx)
            .unwrap_or_default()
    })
}

#[gpui_kit::test]
fn legacy_russian_words_in_both_cases_are_not_underlined(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    let folder = dir.path().join("dictionaries");
    std::fs::create_dir_all(&folder).unwrap();
    // A synthetic KOI8-R dictionary, including a non-ASCII affix directive.
    std::fs::write(
        folder.join("xx_TEST.aff"),
        b"SET KOI8-R\nTRY \xcf\xc2\xd5\xd7\xd8\xcb\xcc\xc1\xd7\xc9\xc1\xd4\xd5\xd2\xc1\n",
    )
    .unwrap();
    std::fs::write(
        folder.join("xx_TEST.dic"),
        b"2\n\xcf\xc2\xd5\xd7\xd8\n\xcb\xcc\xc1\xd7\xc9\xc1\xd4\xd5\xd2\xc1\n",
    )
    .unwrap();
    use_test_dictionary(&workspace, cx);
    set_spell(cx, |spell| spell.languages = "en_US, xx_TEST".into());
    type_text(
        &workspace,
        r#"{"the": "Обувь клавиатура обувь Клавиатура Абувь абувь"}"#,
        cx,
    );
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    assert_eq!(underlined_words(&workspace, cx), ["Абувь", "абувь"]);
    run(
        &workspace,
        Invocation::with_args("language.set", json!({ "language": "json" })),
        cx,
    )
    .unwrap();
    assert_eq!(underlined_words(&workspace, cx), ["Абувь", "абувь"]);
    set_spell(cx, |spell| spell.ignore_capital_start = true);
    assert_eq!(underlined_words(&workspace, cx), ["абувь"]);
}

#[gpui_kit::test]
fn underlines_and_goes_through_misspelled_words(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    type_text(&workspace, "The cat wlaks, the dgo walked.", cx);
    // Nothing is underlined until it is turned on.
    assert!(underlined_words(&workspace, cx).is_empty());
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    assert!(cx.update(|_, cx| is_enabled(cx)));
    assert_eq!(underlined_words(&workspace, cx), ["wlaks", "dgo"]);

    run(&workspace, Invocation::new("cursor.document-start"), cx).unwrap();
    run(&workspace, Invocation::new("spell.next"), cx).unwrap();
    assert_eq!(selected(&workspace, cx), "wlaks");
    run(&workspace, Invocation::new("spell.next"), cx).unwrap();
    assert_eq!(selected(&workspace, cx), "dgo");
    run(&workspace, Invocation::new("spell.next"), cx).unwrap();
    assert_eq!(selected(&workspace, cx), "wlaks");
    run(&workspace, Invocation::new("spell.previous"), cx).unwrap();
    assert_eq!(selected(&workspace, cx), "dgo");

    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    assert!(underlined_words(&workspace, cx).is_empty());
}

#[gpui_kit::test]
fn suggests_and_replaces_a_word(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    type_text(&workspace, "the wlak", cx);
    run(&workspace, Invocation::new("spell.suggestions"), cx).unwrap();
    let first = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        let popup = view.read(cx).completion.clone().unwrap();
        (popup.start, popup.items[0].label.clone())
    });
    assert_eq!(first, (4, "walk".to_owned()));
    workspace.update(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        view.update(cx, |view, cx| view.accept_completion(cx));
    });
    assert_eq!(active_text(&workspace, cx), "the walk");

    // A word spelled right, no word, and a word without suggestions.
    let error = run(&workspace, Invocation::new("spell.suggestions"), cx).unwrap_err();
    assert!(error.to_string().contains("spelled right"), "{error}");
    type_text(&workspace, " ", cx);
    assert!(run(&workspace, Invocation::new("spell.suggestions"), cx).is_err());
    type_text(&workspace, "qqqqqqqqqqqq", cx);
    let error = run(&workspace, Invocation::new("spell.suggestions"), cx).unwrap_err();
    assert!(error.to_string().contains("no suggestions"), "{error}");
}

#[gpui_kit::test]
fn adds_words_to_the_users_dictionary(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    type_text(&workspace, "the Birchpad", cx);
    assert_eq!(underlined_words(&workspace, cx), ["Birchpad"]);
    run(&workspace, Invocation::new("spell.add-word"), cx).unwrap();
    assert!(underlined_words(&workspace, cx).is_empty());
    let words = std::fs::read_to_string(dir.path().join("dictionaries/user.txt")).unwrap();
    assert_eq!(words, "Birchpad\n");
    // Read again with the dictionary.
    use_test_dictionary(&workspace, cx);
    assert!(underlined_words(&workspace, cx).is_empty());
}

#[gpui_kit::test]
fn checks_only_comments_and_strings_in_code(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    run(
        &workspace,
        Invocation::with_args("language.set", json!({ "language": "rust" })),
        cx,
    )
    .unwrap();
    type_text(&workspace, "fn wlak() { let s = \"dgo\"; } // tac\n", cx);
    cx.run_until_parked();
    assert_eq!(underlined_words(&workspace, cx), ["dgo", "tac"]);
}

#[gpui_kit::test]
fn says_when_there_is_no_dictionary(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = setup(cx);
    let error = run(
        &workspace,
        Invocation::with_args("spell.language", json!({ "language": "zz_NONE" })),
        cx,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("no zz_NONE dictionary"),
        "{error}"
    );
    assert!(run(&workspace, Invocation::new("spell.auto"), cx).is_err());
    assert!(!cx.update(|_, cx| is_enabled(cx)));
    assert!(run(&workspace, Invocation::new("spell.next"), cx).is_err());
    assert!(run(&workspace, Invocation::new("spell.add-word"), cx).is_err());
    for bad in ["", "../en_US", "a.b"] {
        let invocation = Invocation::with_args("spell.language", json!({ "language": bad }));
        assert!(run(&workspace, invocation, cx).is_err(), "{bad}");
    }
    assert_eq!(cx.update(|_, cx| language(cx)), "zz_NONE");
}

#[gpui_kit::test]
fn lists_languages_and_marks_the_one_in_use(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    assert!(
        cx.update(|_, cx| languages(cx))
            .contains(&"xx_TEST".to_owned())
    );
    use_test_dictionary(&workspace, cx);
    // Nothing misspelled: nowhere to go.
    type_text(&workspace, "the cat", cx);
    assert!(run(&workspace, Invocation::new("spell.next"), cx).is_err());
    let on = Invocation::with_args("spell.language", json!({ "language": "xx_TEST" }));
    assert_eq!(is_checked(&on, false, "xx_TEST"), Some(true));
    assert_eq!(is_checked(&on, false, "en_US"), Some(false));
    assert_eq!(
        is_checked(&Invocation::new("spell.auto"), true, ""),
        Some(true)
    );
    assert_eq!(is_checked(&Invocation::new("file.new"), true, ""), None);
}

fn set_spell(cx: &mut VisualTestContext, change: impl FnOnce(&mut birchpad_config::SpellSettings)) {
    cx.update(|_, cx| change(&mut cx.global_mut::<AppState>().settings.spell));
}

#[gpui_kit::test]
fn checks_several_languages_together(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    let folder = dir.path().join("dictionaries");
    std::fs::write(folder.join("yy_TEST.aff"), "SET UTF-8\n").unwrap();
    std::fs::write(folder.join("yy_TEST.dic"), "2\nhund\nkatze\n").unwrap();
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    type_text(&workspace, "the hund walked the vogel", cx);
    assert_eq!(underlined_words(&workspace, cx), ["hund", "vogel"]);
    set_spell(cx, |spell| spell.languages = "xx_TEST, yy_TEST".into());
    assert_eq!(
        cx.update(|_, cx| languages_checked(cx)),
        ["xx_TEST", "yy_TEST"]
    );
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    assert_eq!(underlined_words(&workspace, cx), ["vogel"]);
    // A language without a dictionary: nothing underlined, and the reason when asked.
    set_spell(cx, |spell| spell.languages = "xx_TEST zz_NONE".into());
    assert!(underlined_words(&workspace, cx).is_empty());
    let error = run(&workspace, Invocation::new("spell.next"), cx).unwrap_err();
    assert!(error.to_string().contains("zz_NONE"), "{error}");
}

#[gpui_kit::test]
fn the_rules_leave_words_alone(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    type_text(&workspace, "the Wlak NASAA walk2", cx);
    assert_eq!(underlined_words(&workspace, cx), ["Wlak"]);
    set_spell(cx, |spell| {
        spell.ignore_capital_start = true;
        spell.ignore_all_caps = false;
        spell.ignore_numbers = false;
    });
    // NASAA starts with a capital too.
    assert_eq!(underlined_words(&workspace, cx), ["walk2"]);
    set_spell(cx, |spell| spell.ignore_capital_start = false);
    assert_eq!(underlined_words(&workspace, cx), ["Wlak", "NASAA", "walk2"]);
}

#[gpui_kit::test]
fn checks_code_by_style(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    run(
        &workspace,
        Invocation::with_args("language.set", json!({ "language": "rust" })),
        cx,
    )
    .unwrap();
    type_text(&workspace, "// the wlak\nlet dgo = \"the cta\";\n", cx);
    // The parser runs in the background.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    let found = |cx: &mut VisualTestContext| underlined_words(&workspace, cx);
    assert_eq!(found(cx), ["wlak", "cta"]);
    for (scope, expected) in [
        (birchpad_config::SpellScope::Comments, vec!["wlak"]),
        (birchpad_config::SpellScope::Strings, vec!["cta"]),
        (
            birchpad_config::SpellScope::Everything,
            vec!["wlak", "dgo", "cta"],
        ),
    ] {
        set_spell(cx, |spell| spell.check = scope);
        let mut words = found(cx);
        words.retain(|word| word != "let");
        assert_eq!(words, expected, "{scope:?}");
    }
}

#[gpui_kit::test]
fn us_english_is_built_in(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = setup(cx);
    // No dictionaries folder, no system dictionary needed.
    assert!(
        cx.update(|_, cx| languages(cx))
            .contains(&BUILT_IN_LANGUAGE.to_owned())
    );
    run(
        &workspace,
        Invocation::with_args("spell.language", json!({ "language": "en_US" })),
        cx,
    )
    .unwrap();
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    type_text(
        &workspace,
        "The quick brwn fox jumps over the lazy dog's kennel.",
        cx,
    );
    assert_eq!(underlined_words(&workspace, cx), ["brwn"]);
}

/// Open the actual right-click menu over a byte position in the visible first line.
fn right_click_word(workspace: &Entity<Workspace>, byte: usize, cx: &mut VisualTestContext) {
    use gpui_kit::{Modifiers, MouseButton, point, px};
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let at = workspace.read_with(cx, |workspace, cx| {
        let view = workspace.active_view(cx).unwrap();
        let layout = view.read(cx).layout.as_ref().unwrap();
        let row = layout.rows.first().unwrap();
        point(row.x_for(byte).unwrap() + px(1.), row.y + px(4.))
    });
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn context_menu_corrects_the_clicked_word_and_adds_words(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    type_text(&workspace, "the wlak cta", cx);
    // Disabled: no spelling menu.
    right_click_word(&workspace, 4, cx);
    assert!(cx.debug_bounds("spell-context-add-word").is_none());
    cx.simulate_keystrokes("escape");
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();

    // Correct words do not get spelling actions.
    right_click_word(&workspace, 0, cx);
    assert!(cx.debug_bounds("spell-context-add-word").is_none());
    cx.simulate_keystrokes("escape");

    // Preserve an unrelated selection; the correction must still target the clicked word.
    cx.update(|_, cx| {
        cx.global_mut::<AppState>()
            .settings
            .editor
            .keep_selection_on_right_click = true;
    });
    let view = workspace.read_with(cx, |workspace, cx| workspace.active_view(cx).unwrap());
    view.update(cx, |view, cx| view.select_range(9..12, cx));
    right_click_word(&workspace, 5, cx);
    assert!(cx.debug_bounds("spell-context-suggestion-0").is_some());
    crate::workspace::click_on(
        "spell-context-suggestion-0",
        gpui_kit::MouseButton::Left,
        cx,
    );
    assert_eq!(active_text(&workspace, cx), "the walk cta");
    run(&workspace, Invocation::new("edit.undo"), cx).unwrap();
    assert_eq!(active_text(&workspace, cx), "the wlak cta");

    right_click_word(&workspace, 10, cx);
    crate::workspace::click_on("spell-context-add-word", gpui_kit::MouseButton::Left, cx);
    assert_eq!(underlined_words(&workspace, cx), ["wlak"]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("dictionaries/user.txt")).unwrap(),
        "cta\n"
    );
}

#[gpui_kit::test]
fn context_word_refuses_stale_and_read_only_replacements(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();
    type_text(&workspace, "the wlak", cx);
    right_click_word(&workspace, 5, cx);
    let view = workspace.read_with(cx, |workspace, cx| workspace.active_view(cx).unwrap());
    let word = view.read_with(cx, |view, cx| ContextWord::at_click(view, cx).unwrap());
    cx.simulate_keystrokes("escape");
    view.update(cx, |view, cx| {
        view.buffer
            .update(cx, |buffer, cx| buffer.set_requested_read_only(true, cx));
        assert!(!word.replace(view, "walk", cx));
        view.buffer
            .update(cx, |buffer, cx| buffer.set_requested_read_only(false, cx));
    });
    type_text(&workspace, "!", cx);
    view.update(cx, |view, cx| {
        assert!(!word.replace(view, "walk", cx));
        word.add(view, cx).unwrap();
    });
    assert!(!dir.path().join("dictionaries/user.txt").exists());
}

#[gpui_kit::test]
fn context_word_and_underline_cache_are_invalidated_by_reload(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = setup(cx);
    add_dictionary(&dir);
    use_test_dictionary(&workspace, cx);
    run(&workspace, Invocation::new("spell.auto"), cx).unwrap();

    let path = dir.path().join("spell.txt");
    std::fs::write(&path, "wlak").unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&path, window, cx)
    });
    cx.run_until_parked();
    let view = workspace.read_with(cx, |workspace, cx| workspace.active_view(cx).unwrap());
    let buffer = view.read_with(cx, |view, _| view.buffer.clone());

    // A different word of equal length, a shorter document, an equal-length correct word
    // (also exercises the underline cache), and a multibyte boundary at the old range's end.
    for replacement in ["ctaa", "x", "walk", "aéé"] {
        std::fs::write(&path, "wlak").unwrap();
        run(&workspace, Invocation::new("file.reload"), cx).unwrap();
        assert_eq!(underlined_words(&workspace, cx), ["wlak"]);
        right_click_word(&workspace, 1, cx);
        let word = view.read_with(cx, |view, cx| ContextWord::at_click(view, cx).unwrap());
        let (revision, version) = buffer.read_with(cx, |buffer, _| {
            (buffer.doc().revision(), buffer.document_version())
        });
        assert!(cx.debug_bounds("spell-context-add-word").is_some());
        // Reload while the popup is open, then exercise both callbacks captured by it.
        std::fs::write(&path, replacement).unwrap();
        run(&workspace, Invocation::new("file.reload"), cx).unwrap();
        assert_eq!(active_text(&workspace, cx), replacement);
        buffer.read_with(cx, |buffer, _| {
            assert_eq!(
                buffer.doc().revision(),
                revision,
                "reload starts fresh history"
            );
            assert_ne!(buffer.document_version(), version);
        });
        view.update(cx, |view, cx| {
            assert!(!word.replace(view, "walk", cx));
            word.add(view, cx).unwrap();
        });
        assert_eq!(active_text(&workspace, cx), replacement);
        assert!(!dir.path().join("dictionaries/user.txt").exists());
        if replacement == "walk" {
            assert!(underlined_words(&workspace, cx).is_empty());
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn right_click_ignores_a_row_from_before_the_document_was_shortened(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton, point, px};
    let (workspace, cx, _dir) = setup(cx);
    type_text(&workspace, "first\nsecond\nthird", cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let view = workspace.read_with(cx, |workspace, cx| workspace.active_view(cx).unwrap());
    let (old_layout, at) = view.update(cx, |view, _| {
        let layout = view.layout.take().unwrap();
        let row = layout.rows.iter().find(|row| row.row.line == 2).unwrap();
        let at = point(row.x + px(2.), row.y + px(4.));
        (layout, at)
    });
    // Update text, then reproduce the last painted geometry during the edit-to-paint gap.
    run(&workspace, Invocation::new("edit.select-all"), cx).unwrap();
    type_text(&workspace, "x", cx);
    view.update(cx, |view, cx| {
        view.go_to(0, cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_ne!(
            old_layout.document_version,
            view.buffer.read(cx).document_version()
        );
        view.layout = Some(old_layout);
    });
    // Spelling is disabled, but hitting the vanished third row must be harmless.
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.spell_context_word.is_none());
        assert!(view.git_context_lines.is_none());
        assert_eq!(view.selection.primary().head, 0);
    });
}
