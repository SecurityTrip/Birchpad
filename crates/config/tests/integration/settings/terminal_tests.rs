//! The settings of Preferences > Terminal (ADR 0067).

use birchpad_config::*;
use toml::Table;

fn table(toml: &str) -> Option<Table> {
    Some(toml::from_str(toml).unwrap())
}

#[test]
fn the_systems_shell_and_ten_thousand_lines_by_default() {
    let settings = Settings::default();
    assert_eq!(settings.terminal.shell, "");
    assert_eq!(settings.terminal.scrollback, 10_000);
    assert_eq!(settings.terminal.scrollback_lines(), 10_000);
    let settings: Settings = toml::from_str("[terminal]\nshell = 'pwsh -NoLogo'\n").unwrap();
    assert_eq!(settings.terminal.shell, "pwsh -NoLogo");
    assert_eq!(
        settings.terminal.scrollback, 10_000,
        "the rest keeps its default"
    );
}

#[test]
fn the_scrollback_has_a_limit() {
    for (lines, kept) in [
        (0, 0),
        (1, 1),
        (MAX_SCROLLBACK, MAX_SCROLLBACK as usize),
        (MAX_SCROLLBACK + 1, MAX_SCROLLBACK as usize),
        (u32::MAX, MAX_SCROLLBACK as usize),
    ] {
        let settings = TerminalSettings {
            scrollback: lines,
            ..TerminalSettings::default()
        };
        assert_eq!(settings.scrollback_lines(), kept, "{lines}");
    }
}

#[test]
fn terminal_settings_are_checked() {
    check_setting("terminal.shell", &toml::Value::String("bash -l".into())).unwrap();
    check_setting("terminal.scrollback", &toml::Value::Integer(500)).unwrap();
    for (key, value) in [
        ("terminal.shell", toml::Value::Integer(1)),
        ("terminal.scrollback", toml::Value::Integer(-1)),
        ("terminal.scrollback", toml::Value::String("many".into())),
    ] {
        assert!(check_setting(key, &value).is_err(), "{key} = {value}");
    }
    let resolved = resolve(Sources {
        user: table("terminal.scrollback = -5\nterminal.shell = 'zsh'"),
        ..Sources::default()
    });
    assert_eq!(resolved.settings.terminal.scrollback, 10_000);
    assert_eq!(resolved.settings.terminal.shell, "zsh");
    assert_eq!(resolved.diagnostics.len(), 1);
}

#[test]
fn terminal_typography_is_optional_independent_and_round_trips() {
    let defaults = Settings::default();
    assert!(defaults.terminal.font_family.is_empty());
    assert_eq!(defaults.terminal.font_size, 0);
    for (source, family, size) in [
        ("[terminal]\nshell = 'sh'\n", "", 0),
        (
            "[terminal]\nfont-family = ' Noto Sans Mono '\n",
            "Noto Sans Mono",
            0,
        ),
        ("[terminal]\nfont-size = 11\n", "", 11),
        (
            "[terminal]\nfont-family = ' Iosevka '\nfont-size = 72\n",
            "Iosevka",
            72,
        ),
    ] {
        let settings: Settings = toml::from_str(source).unwrap();
        assert_eq!(settings.terminal.font_family, family);
        assert_eq!(settings.terminal.font_size, size);
        assert_eq!(settings.editor, defaults.editor);
        assert_eq!(settings.preview, defaults.preview);
        assert_eq!(settings.appearance, defaults.appearance);
        let round_trip: Settings = toml::from_str(&toml::to_string(&settings).unwrap()).unwrap();
        assert_eq!(round_trip.terminal, settings.terminal);
    }
}

#[test]
fn terminal_typography_checks_boundaries_and_keeps_other_layer_values() {
    for size in [0, 4, 11, 72] {
        check_setting("terminal.font-size", &toml::Value::Integer(size)).unwrap();
    }
    for size in [-1, 1, 2, 3, 73, i64::MAX] {
        assert!(check_setting("terminal.font-size", &toml::Value::Integer(size)).is_err());
    }
    for name in ["", "   ", "Iosevka", "Noto Sans Mono CJK JP", "Шрифт"] {
        check_setting("terminal.font-family", &toml::Value::String(name.into())).unwrap();
    }
    for name in [
        "one\ntwo",
        "one\rtwo",
        "one\0two",
        "one\u{2028}two",
        "one\u{2029}two",
    ] {
        assert!(check_setting("terminal.font-family", &toml::Value::String(name.into())).is_err());
    }
    assert!(check_setting("terminal.font-family", &toml::Value::Boolean(false)).is_err());
    assert!(check_setting("terminal.font-size", &toml::Value::Float(12.5)).is_err());
    let resolved = resolve(Sources {
        user: table(
            "terminal.font-size = 3\nterminal.font-family = 'Iosevka'\nterminal.scrollback = 300",
        ),
        ..Sources::default()
    });
    assert_eq!(resolved.settings.terminal.font_size, 0);
    assert_eq!(resolved.settings.terminal.font_family, "Iosevka");
    assert_eq!(resolved.settings.terminal.scrollback, 300);
    assert_eq!(resolved.diagnostics.len(), 1);
}
