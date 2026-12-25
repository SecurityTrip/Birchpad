use birchpad_tools::spell::*;
use std::path::Path;

/// A tiny dictionary: "walk" with its -s, -ed and -ing forms, "the", "cat", "don't".
const AFF: &str = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n\nSFX S Y 1\nSFX S 0 s .\n\nSFX D Y 1\nSFX D 0 ed .\n\nSFX G Y 1\nSFX G 0 ing .\n";
const DIC: &str = "5\nwalk/SDG\nthe\ncat/S\ndon't\nмир\n";

fn speller() -> Speller {
    Speller::new(AFF, DIC).unwrap()
}

fn found(text: &str) -> Vec<&str> {
    words(text).map(|range| &text[range]).collect()
}

#[test]
fn checks_words_and_their_forms() {
    let speller = speller();
    for word in [
        "walk", "walks", "walked", "walking", "cats", "The", "don't", "мир",
    ] {
        assert!(speller.check(word), "{word}");
    }
    for word in ["wlak", "dog", "catss", "walkd"] {
        assert!(!speller.check(word), "{word}");
    }
}

#[test]
fn suggests_close_words() {
    let speller = speller();
    assert!(speller.suggest("wlak").contains(&"walk".to_owned()));
    assert!(speller.suggest("zzzzzzzzzz").is_empty());
}

#[test]
fn finds_misspelled_words_by_range() {
    let speller = speller();
    let text = "The cat wlaks, the dgo walked.";
    let wrong: Vec<&str> = speller
        .misspelled(text)
        .into_iter()
        .map(|range| &text[range])
        .collect();
    assert_eq!(wrong, ["wlaks", "dgo"]);
    assert!(speller.misspelled("").is_empty());
}

#[test]
fn takes_added_words() {
    let mut speller = speller();
    assert!(!speller.check("Birchpad"));
    speller.add("Birchpad");
    speller.add("  ");
    speller.add("gpui");
    assert!(speller.check("Birchpad"));
    assert!(speller.check("gpui"));
    assert!(speller.check("GPUI".to_lowercase().as_str()));
}

#[test]
fn leaves_code_and_addresses_alone() {
    assert_eq!(
        found("don't stop l'eau ’tis rock'n'roll it's'"),
        ["don't", "stop", "l'eau", "tis", "rock'n'roll", "it's"]
    );
    assert_eq!(
        found("NASA camelCase snake_case x2 a I ok go2 HTTP"),
        ["ok"]
    );
    assert_eq!(
        found("see https://example.com/wrongg mail me@hostt.org or www.sitte.com now"),
        ["see", "mail", "or", "now"]
    );
    assert_eq!(found(""), Vec::<&str>::new());
    assert_eq!(found("  ...  "), Vec::<&str>::new());
    assert_eq!(found("Мир, привет!"), ["Мир", "привет"]);
    // A combining accent stays in its word.
    assert_eq!(found("cafe\u{301} x"), ["cafe\u{301}"]);
}

#[test]
fn refuses_a_broken_dictionary() {
    assert!(matches!(
        Speller::new("FLAG long\nSFX AB Y 1\nSFX AB 0 s .\n", "1\nword/A\n"),
        Err(SpellError::Parse(_))
    ));
    let missing = Path::new("no/such.aff");
    assert!(matches!(
        Speller::open(missing, missing),
        Err(SpellError::Read { .. })
    ));
}

#[test]
fn finds_dictionaries_in_folders() {
    let dir = std::env::temp_dir().join(format!("birchpad-spell-{}", std::process::id()));
    let first = dir.join("first");
    let second = dir.join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(first.join("en_US.dic"), DIC).unwrap();
    std::fs::write(second.join("en_US.aff"), AFF).unwrap();
    std::fs::write(second.join("en_US.dic"), DIC).unwrap();
    std::fs::write(second.join("de_DE.aff"), AFF).unwrap();
    std::fs::write(second.join("de_DE.dic"), DIC).unwrap();
    std::fs::write(second.join("notes.txt"), "").unwrap();
    let folders = vec![dir.join("missing"), first.clone(), second.clone()];
    let (aff, dic) = find_dictionary(&folders, "en_US").unwrap();
    assert_eq!(aff, second.join("en_US.aff"));
    let speller = Speller::open(&aff, &dic).unwrap();
    assert!(speller.check("walking"));
    assert_eq!(find_dictionary(&folders, "fr_FR"), None);
    assert_eq!(languages(&folders), ["de_DE", "en_US"]);
    assert!(languages(&[]).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
    // The system's folders are only places to look.
    let _ = system_folders();
}

fn found_by(text: &str, rules: Rules) -> Vec<&str> {
    words_by(text, rules).map(|range| &text[range]).collect()
}

#[test]
fn rules_say_which_words_are_left_alone() {
    let text = "a Bob NASA camelCase snake_case word2 http://x.org/path me@host plain";
    assert_eq!(found_by(text, Rules::default()), found(text));
    assert_eq!(found_by(text, Rules::default()), ["Bob", "plain"]);
    let none = Rules {
        ignore_numbers: false,
        ignore_all_caps: false,
        ignore_capitals_inside: false,
        ignore_capital_start: false,
        ignore_underscores: false,
        ignore_one_letter: false,
        ignore_addresses: false,
    };
    assert_eq!(
        found_by(text, none),
        [
            "a",
            "Bob",
            "NASA",
            "camelCase",
            "snake_case",
            "word2",
            "http",
            "x",
            "org",
            "path",
            "me",
            "host",
            "plain"
        ]
    );
    let names = Rules {
        ignore_capital_start: true,
        ..Rules::default()
    };
    assert_eq!(found_by(text, names), ["plain"]);
    // A word of digits alone is no word, whatever the rules.
    assert!(found_by("123 4_5", none).is_empty());
    assert!(found_by("", none).is_empty());
}

#[test]
fn checks_with_several_dictionaries() {
    let mut speller = speller();
    assert_eq!(speller.dictionaries(), 1);
    assert!(!speller.check("hund"));
    speller
        .add_dictionary("SET UTF-8\n", "2\nhund\nkatze\n")
        .unwrap();
    assert_eq!(speller.dictionaries(), 2);
    assert!(speller.check("hund") && speller.check("walked"));
    assert!(!speller.check("vogel"));
    // Suggestions from both, the first dictionary's first, none twice.
    let suggestions = speller.suggest("hunf");
    assert!(suggestions.contains(&"hund".to_owned()), "{suggestions:?}");
    let unique: std::collections::HashSet<_> = suggestions.iter().collect();
    assert_eq!(unique.len(), suggestions.len());
    // A dictionary that cannot be read is refused, the others kept.
    let missing = Path::new("missing.aff");
    assert!(speller.open_dictionary(missing, missing).is_err());
    assert_eq!(speller.dictionaries(), 2);
}

#[test]
fn the_speller_finds_by_its_rules() {
    let mut speller = speller();
    let text = "Cat wlak NASAA";
    let wrong = |speller: &Speller| -> Vec<String> {
        speller
            .misspelled(text)
            .into_iter()
            .map(|range| text[range].to_owned())
            .collect()
    };
    assert_eq!(wrong(&speller), ["wlak"]);
    speller.set_rules(Rules {
        ignore_all_caps: false,
        ..Rules::default()
    });
    assert!(!speller.rules().ignore_all_caps);
    assert_eq!(wrong(&speller), ["wlak", "NASAA"]);
}

#[test]
fn reads_encoded_dictionaries_and_preserves_case_rules() {
    use encoding_rs::{KOI8_R, UTF_8, WINDOWS_1251};
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("ru_RU.aff");
    let dic = dir.path().join("ru_RU.dic");
    for encoding in [UTF_8, KOI8_R, WINDOWS_1251] {
        let rules = format!(
            "SET {}\r\nTRY абвгдежзийклмнопрст\r\nKEEPCASE K\r\nFORBIDDENWORD ?\r\nSFX F Y 1\r\nSFX F ь и ь\r\n",
            encoding.name()
        );
        let words = "5\nобувь/F\nклавиатура\nМосква\nстрого/K\nзапрет/?\n";
        let (aff_bytes, _, aff_errors) = encoding.encode(&rules);
        let (dic_bytes, _, dic_errors) = encoding.encode(words);
        assert!(!aff_errors && !dic_errors);
        std::fs::write(&aff, aff_bytes).unwrap();
        std::fs::write(&dic, dic_bytes).unwrap();
        let speller = Speller::open(&aff, &dic).unwrap();
        for word in [
            "обувь",
            "Обувь",
            "обуви",
            "Обуви",
            "клавиатура",
            "Клавиатура",
            "Москва",
            "строго",
        ] {
            assert!(speller.check(word), "{}: {word}", encoding.name());
        }
        for word in ["Абувь", "москва", "Строго", "запрет", "Запрет"] {
            assert!(!speller.check(word), "{}: {word}", encoding.name());
        }
        let text = "Обувь, Клавиатура, обувь, клавиатура, Абувь";
        assert_eq!(
            speller
                .misspelled(text)
                .into_iter()
                .map(|word| &text[word])
                .collect::<Vec<_>>(),
            ["Абувь"]
        );
        let mut multi = Speller::new(AFF, DIC).unwrap();
        multi.open_dictionary(&aff, &dic).unwrap();
        assert!(multi.check("walking") && multi.check("Обувь"));
        assert!(!multi.check("Строго"));
    }
}

#[test]
fn invalid_or_unsupported_dictionary_encoding_is_not_silently_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    std::fs::write(&dic, b"1\nword\n").unwrap();
    for header in ["SET NOT-AN-ENCODING\n", "SET UTF-16LE\n", "SET\n"] {
        std::fs::write(&aff, header).unwrap();
        assert!(
            matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedEncoding { path, .. }) if path == aff)
        );
    }
    std::fs::write(&aff, b"\xff\xfeS\0E\0T\0").unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedEncoding { path, .. }) if path == aff)
    );
    std::fs::write(&aff, b"\xef\xbb\xbfSET KOI8-R\n").unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::InvalidEncoding { path, .. }) if path == aff)
    );
    std::fs::write(&aff, b"SET UTF-8\nSET KOI8-R\n").unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::InvalidEncoding { path, .. }) if path == aff)
    );
    std::fs::write(&aff, b"SET UTF-8\nTRY \xff\n").unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::InvalidEncoding { path, .. }) if path == aff)
    );
    std::fs::write(&aff, b"SET UTF-8\n").unwrap();
    std::fs::write(&dic, b"1\n\xff\n").unwrap();
    let mut speller = Speller::new(AFF, DIC).unwrap();
    assert!(
        matches!(speller.open_dictionary(&aff, &dic), Err(SpellError::InvalidEncoding { path, .. }) if path == dic)
    );
    assert_eq!(speller.dictionaries(), 1);
    assert!(speller.check("walked"));
}

#[test]
fn utf8_dictionary_without_set_and_with_bom_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    std::fs::write(&aff, b"\xef\xbb\xbfTRY abc\n").unwrap();
    std::fs::write(&dic, "\u{feff}1\nслово\n").unwrap();
    let speller = Speller::open(&aff, &dic).unwrap();
    assert!(speller.check("Слово"));
    assert!(!speller.check("Слава"));
}

#[test]
fn legacy_short_flags_keep_distinct_identities() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    // è and é have the same leading byte when transcoded to UTF-8; Hunspell's
    // original short flags are distinct single bytes.
    for mode in [b"".as_slice(), b"FLAG short\n".as_slice()] {
        let mut rules = b"SET ISO8859-1\n".to_vec();
        rules.extend_from_slice(mode);
        rules.extend_from_slice(b"FORBIDDENWORD \xe9\nSFX \xe8 Y 1\nSFX \xe8 0 s .\n");
        std::fs::write(&aff, rules).unwrap();
        std::fs::write(&dic, b"2\ncat/\xe8\ndog/\xe9\n").unwrap();
        let speller = Speller::open(&aff, &dic).unwrap();
        assert!(speller.check("cat") && speller.check("cats"));
        assert!(!speller.check("dog") && !speller.check("dogs"));
    }
}

#[test]
fn legacy_flags_work_in_aliases_continuations_and_compounds() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    std::fs::write(&aff, b"SET ISO8859-1\nFORBIDDENWORD \xe9\nAF 2\nAF \xe8\nAF \xe9\nSFX \xe8 Y 1\nSFX \xe8 0 s .\n").unwrap();
    std::fs::write(&dic, b"2\ncat/1\ndog/2\n").unwrap();
    let speller = Speller::open(&aff, &dic).unwrap();
    assert!(speller.check("cat") && speller.check("cats"));
    assert!(!speller.check("dog"));
    std::fs::write(
        &aff,
        b"SET ISO8859-1\nSFX \xe8 Y 1\nSFX \xe8 le ilidad/\xe9 ble\nSFX \xe9 Y 1\nSFX \xe9 0 es d\n",
    )
    .unwrap();
    std::fs::write(&dic, b"1\nperdurable/\xe8\n").unwrap();
    let speller = Speller::open(&aff, &dic).unwrap();
    assert!(speller.check("perdurabilidad") && speller.check("perdurabilidades"));
    assert!(!speller.check("perdurables"));
    std::fs::write(
        &aff,
        b"SET ISO8859-1\nCOMPOUNDMIN 3\nCOMPOUNDRULE 1\nCOMPOUNDRULE \xe8\xe9\n",
    )
    .unwrap();
    std::fs::write(&dic, b"2\nsun/\xe8\nmoon/\xe9\n").unwrap();
    let speller = Speller::open(&aff, &dic).unwrap();
    assert!(speller.check("sunmoon"));
    assert!(!speller.check("moonsun") && !speller.check("sunsun"));
}

#[test]
fn ascii_and_latin1_are_not_windows_1252_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    for label in ["US-ASCII", "ASCII", "ansi_x3.4-1968"] {
        std::fs::write(&aff, format!("SET {label}\n")).unwrap();
        std::fs::write(&dic, b"1\ncat\n").unwrap();
        assert!(Speller::open(&aff, &dic).unwrap().check("cat"));
        std::fs::write(&dic, b"1\ncaf\xe9\n").unwrap();
        assert!(
            matches!(Speller::open(&aff, &dic), Err(SpellError::InvalidEncoding { path, .. }) if path == dic)
        );
        let mut invalid_aff = format!("SET {label}\nTRY ").into_bytes();
        invalid_aff.push(0x80);
        std::fs::write(&aff, invalid_aff).unwrap();
        std::fs::write(&dic, b"1\ncat\n").unwrap();
        assert!(
            matches!(Speller::open(&aff, &dic), Err(SpellError::InvalidEncoding { path, .. }) if path == aff)
        );
    }
    std::fs::write(&dic, b"1\na\x80b\n").unwrap();
    std::fs::write(&aff, b"SET ISO8859-1\n").unwrap();
    let latin1 = Speller::open(&aff, &dic).unwrap();
    assert!(latin1.check("a\u{80}b"));
    assert!(!latin1.check("a€b"));
    std::fs::write(&aff, b"SET windows-1252\n").unwrap();
    let windows = Speller::open(&aff, &dic).unwrap();
    assert!(windows.check("a€b"));
    assert!(!windows.check("a\u{80}b"));
}

#[test]
fn unsupported_byte_flag_combinations_fail_instead_of_changing_rules() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    std::fs::write(&dic, b"1\ncaf\xe9/AB\n").unwrap();
    // Non-ASCII word text remains valid with ASCII two-byte flags.
    std::fs::write(
        &aff,
        b"SET ISO8859-1\nFLAG long\nSFX AB Y 1\nSFX AB 0 s .\n",
    )
    .unwrap();
    assert!(Speller::open(&aff, &dic).unwrap().check("cafés"));
    for directive in [
        b"FORBIDDENWORD A\xe9\n".as_slice(),
        b"SFX A\xe9 Y 1\nSFX A\xe9 0 s .\n",
        b"SFX AB Y 1\nSFX AB 0 s/A\xe9 .\n",
        b"AF 1\nAF A\xe9\n",
        b"COMPOUNDRULE 1\nCOMPOUNDRULE (A\xe9)\n",
        b"CHECKCOMPOUNDPATTERN 1\nCHECKCOMPOUNDPATTERN a/A\xe9 b/AB\n",
    ] {
        let mut rules = b"SET ISO8859-1\nFLAG long\n".to_vec();
        rules.extend_from_slice(directive);
        std::fs::write(&aff, rules).unwrap();
        assert!(
            matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == aff)
        );
    }
    std::fs::write(&aff, b"SET ISO8859-1\nFLAG long\n").unwrap();
    // Slash escaped in the word is not the flag delimiter; the following slash is.
    std::fs::write(&dic, b"1\ncaf\xe9\\/bar/A\xe9\n").unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == dic)
    );
    // Non-ASCII bytes in a flag that decode as whitespace cannot be represented safely.
    std::fs::write(&aff, b"SET ISO8859-1\nSFX \xa0 Y 1\nSFX \xa0 0 s .\n").unwrap();
    std::fs::write(&dic, b"1\ncat\n").unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == aff)
    );
    // A multibyte codec can still carry non-ASCII text and ASCII short flags.
    let (bytes, _, errors) = encoding_rs::SHIFT_JIS.encode("1\n猫/A\n");
    assert!(!errors);
    std::fs::write(&aff, b"SET Shift_JIS\nSFX A Y 1\nSFX A 0 s .\n").unwrap();
    std::fs::write(&dic, bytes).unwrap();
    assert!(Speller::open(&aff, &dic).unwrap().check("猫s"));
    let (bytes, _, errors) = encoding_rs::SHIFT_JIS.encode("1\n猫/犬\n");
    assert!(!errors);
    std::fs::write(&dic, bytes).unwrap();
    assert!(
        matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == dic)
    );
}

#[test]
fn legacy_flag_declarations_allow_comments_not_extra_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    let words = "1\ncat/AB\n";
    std::fs::write(&dic, words).unwrap();
    for encoding in ["KOI8-R", "ISO8859-1"] {
        let rules =
            format!("SET {encoding}\nFLAG long # two-byte flags\nSFX AB Y 1\nSFX AB 0 s .\n");
        std::fs::write(&aff, &rules).unwrap();
        let speller = Speller::open(&aff, &dic).unwrap();
        let direct = spellbook::Dictionary::new(&rules, words).unwrap();
        for word in ["cat", "cats", "dog", "catss"] {
            assert_eq!(
                speller.check(word),
                direct.check(word),
                "{encoding}: {word}"
            );
        }
        assert!(speller.check("cats"));
        for invalid in [
            "FLAG long unexpected\n",
            "FLAG long\nFLAG long # repeated\n",
            "SFX AB Y 1\nSFX AB 0 s .\nFLAG long # late\n",
        ] {
            std::fs::write(&aff, format!("SET {encoding}\n{invalid}")).unwrap();
            assert!(
                matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == aff)
            );
        }
    }
}

#[test]
fn legacy_whitespace_is_checked_only_in_flag_spans() {
    let dir = tempfile::tempdir().unwrap();
    let aff = dir.path().join("test.aff");
    let dic = dir.path().join("test.dic");
    let rules =
        b"SET ISO8859-1\nSFX A Y 1 # legal\xa0notice\nSFX A 0 s . po:noun is:common\xa0noun\n";
    let decoded_rules: String = rules.iter().copied().map(char::from).collect();
    std::fs::write(&aff, rules).unwrap();
    for words in [
        b"1\n/ legal\xa0notice\ncat/A\n".as_slice(),
        b"1\ncat/A\tpo:noun is:common\xa0noun\n",
        b"1\n \xa0/ legal\xa0notice\ncat/A\n",
        b"1\n# legal\xa0notice /\xe9\ncat/A\n",
        b"1\ncat/A po:noun is:common\xa0noun\n",
        b"1\ncat po:common\xa0noun/\xe9\n",
    ] {
        std::fs::write(&dic, words).unwrap();
        let decoded: String = words.iter().copied().map(char::from).collect();
        let direct = spellbook::Dictionary::new(&decoded_rules, &decoded).unwrap();
        let speller = Speller::open(&aff, &dic).unwrap();
        for word in ["cat", "cats", "dog", "catss"] {
            assert_eq!(
                speller.check(word),
                direct.check(word),
                "{decoded:?}: {word}"
            );
        }
        assert!(speller.check("cat"));
        assert_eq!(speller.check("cats"), words.contains(&b'A'));
    }
    for words in [
        b"1\ncat/A\xa0B\n".as_slice(),
        b"1\ncat/\xa0A\n",
        b"1\ncat/A\xa0\n",
        b"1\ncat\\/bar/A\xa0B\n",
    ] {
        std::fs::write(&dic, words).unwrap();
        assert!(
            matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == dic)
        );
    }
    std::fs::write(&dic, b"1\ncat/A\n").unwrap();
    for invalid in [
        b"SFX A\xa0B Y 1\nSFX A\xa0B 0 s .\n".as_slice(),
        b"SFX A Y 1\nSFX A 0 s/A\xa0B .\n",
        b"FORBIDDENWORD \xa0A\n",
    ] {
        let mut rules = b"SET ISO8859-1\n".to_vec();
        rules.extend_from_slice(invalid);
        std::fs::write(&aff, rules).unwrap();
        assert!(
            matches!(Speller::open(&aff, &dic), Err(SpellError::UnsupportedFlags { path, .. }) if path == aff)
        );
    }
}
