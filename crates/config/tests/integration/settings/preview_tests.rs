//! The settings of the previews: the background of PlantUML diagrams.

use birchpad_config::{DiagramBackground, DiagramLayout, Settings, check_setting};

#[test]
fn diagrams_are_drawn_on_white_by_default() {
    let settings = Settings::default();
    assert_eq!(
        settings.preview.plantuml_background,
        DiagramBackground::White
    );
    assert_eq!(settings.preview.plantuml, "plantuml");
}

#[test]
fn the_diagram_background_reads_both_values_and_nothing_else() {
    let settings: Settings =
        toml::from_str("[preview]\nplantuml-background = \"theme\"\n").unwrap();
    assert_eq!(
        settings.preview.plantuml_background,
        DiagramBackground::Theme
    );
    assert_eq!(
        settings.preview.plantuml, "plantuml",
        "the rest as it comes"
    );
    for value in ["white", "theme"] {
        check_setting(
            "preview.plantuml-background",
            &toml::Value::String(value.into()),
        )
        .unwrap();
    }
    for value in ["black", "", "White"] {
        assert!(
            check_setting(
                "preview.plantuml-background",
                &toml::Value::String(value.into())
            )
            .is_err(),
            "{value}"
        );
    }
    assert!(check_setting("preview.plantuml-background", &toml::Value::Boolean(true)).is_err());
    assert!(check_setting("preview.background", &toml::Value::String("white".into())).is_err());
}

#[test]
fn diagrams_are_exported_at_twice_their_size_by_default() {
    assert_eq!(Settings::default().preview.plantuml_png_scale, 2);
    let settings: Settings = toml::from_str("[preview]\nplantuml-png-scale = 8\n").unwrap();
    assert_eq!(settings.preview.plantuml_png_scale, 8);
    check_setting("preview.plantuml-png-scale", &toml::Value::Integer(1)).unwrap();
    assert!(
        check_setting(
            "preview.plantuml-png-scale",
            &toml::Value::String("2".into())
        )
        .is_err()
    );
    assert!(check_setting("preview.plantuml-png-scale", &toml::Value::Integer(-1)).is_err());
}

#[test]
fn the_include_path_is_empty_by_default_and_text() {
    assert_eq!(Settings::default().preview.plantuml_include_path, "");
    let settings: Settings = toml::from_str(
        "[preview]
plantuml-include-path = \"lib;../shared\"
",
    )
    .unwrap();
    assert_eq!(settings.preview.plantuml_include_path, "lib;../shared");
    check_setting(
        "preview.plantuml-include-path",
        &toml::Value::String(String::new()),
    )
    .unwrap();
    assert!(check_setting("preview.plantuml-include-path", &toml::Value::Integer(1)).is_err());
    assert!(
        check_setting(
            "preview.plantuml-include-path",
            &toml::Value::Array(Vec::new())
        )
        .is_err()
    );
}

#[test]
fn the_layout_is_automatic_by_default_and_one_of_three() {
    assert_eq!(
        Settings::default().preview.plantuml_layout,
        DiagramLayout::Automatic
    );
    for (value, layout) in [
        ("automatic", DiagramLayout::Automatic),
        ("smetana", DiagramLayout::Smetana),
        ("graphviz", DiagramLayout::Graphviz),
        ("elk", DiagramLayout::Elk),
    ] {
        let settings: Settings =
            toml::from_str(&format!("[preview]\nplantuml-layout = \"{value}\"\n")).unwrap();
        assert_eq!(settings.preview.plantuml_layout, layout);
        check_setting(
            "preview.plantuml-layout",
            &toml::Value::String(value.into()),
        )
        .unwrap();
    }
    for value in ["dot", "", "Graphviz", "ELK", "orthogonal"] {
        assert!(
            check_setting(
                "preview.plantuml-layout",
                &toml::Value::String(value.into())
            )
            .is_err(),
            "{value}"
        );
    }
    assert!(check_setting("preview.plantuml-layout", &toml::Value::Boolean(true)).is_err());
}

#[test]
fn preview_typography_is_optional_and_independent() {
    let defaults = Settings::default();
    assert!(defaults.preview.font_family.is_empty());
    assert_eq!(defaults.preview.font_size, 0);
    let settings: Settings =
        toml::from_str("[preview]\nfont-family = \" Noto Sans \"\nfont-size = 22\n").unwrap();
    assert_eq!(settings.preview.font_family, "Noto Sans");
    assert_eq!(settings.preview.font_size, 22);
    assert_eq!(settings.editor, defaults.editor);
    assert_eq!(settings.appearance, defaults.appearance);
    let round_trip: Settings = toml::from_str(&toml::to_string(&settings).unwrap()).unwrap();
    assert_eq!(round_trip.preview, settings.preview);
}

#[test]
fn preview_typography_validates_the_boundary_and_rejects_multiline_names() {
    for size in [0, 4, 72] {
        check_setting("preview.font-size", &toml::Value::Integer(size)).unwrap();
    }
    for size in [-1, 1, 3, 73] {
        assert!(check_setting("preview.font-size", &toml::Value::Integer(size)).is_err());
    }
    for name in ["Noto Sans CJK JP", "Шрифт", ""] {
        check_setting("preview.font-family", &toml::Value::String(name.into())).unwrap();
    }
    for name in ["one\ntwo", "one\rtwo", "one\0two", "one\u{2028}two"] {
        assert!(check_setting("preview.font-family", &toml::Value::String(name.into())).is_err());
    }
    assert!(check_setting("preview.font-family", &toml::Value::Boolean(false)).is_err());
}
