//! The Preferences dialog driven as a user drives it: every section drawn, its controls
//! clicked and typed into, locked settings, refused values and the language table.

use birchpad_commands::Invocation;
use gpui_kit::{Entity, MouseButton, TestAppContext, VisualTestContext, px};

use crate::workspace::{click_on, open_workspace, secondary};
use birchpad::app_state::AppState;
use birchpad::preferences::*;
use birchpad::workspace::Workspace;
use birchpad_config::Settings;
use gpui_kit::component::WindowExt as _;
use toml::Value;

/// A workspace with a settings file to write to, and Preferences open.
fn open_preferences(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
    let (workspace, cx) = open_workspace(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "# mine\n").unwrap();
    cx.update(|_, cx| cx.global_mut::<AppState>().paths.user_settings = Some(path));
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.dispatch(&Invocation::new("settings.preferences"), window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    (workspace, cx, dir)
}

/// The dialog opened last.
fn opened() -> Entity<Preferences> {
    OPENED
        .with(|opened| opened.borrow().clone().and_then(|weak| weak.upgrade()))
        .expect("Preferences is open")
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn show_section(name: &str, cx: &mut VisualTestContext) {
    let index = sections().iter().position(|known| *known == name).unwrap();
    opened().update(cx, |preferences, cx| preferences.select_section(index, cx));
    draw(cx);
}

/// Clicks what `selector` marks near its right end (a radio group's last choice).
fn click_right_end(selector: &'static str, cx: &mut VisualTestContext) {
    draw(cx);
    let bounds = cx.debug_bounds(selector).expect(selector);
    let at = gpui_kit::point(
        bounds.origin.x + bounds.size.width - gpui_kit::px(12.),
        bounds.center().y,
    );
    cx.simulate_mouse_down(at, MouseButton::Left, gpui_kit::Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, gpui_kit::Modifiers::none());
    cx.run_until_parked();
}

/// Clicks a field and types `text` over what it holds.
fn type_over(selector: &'static str, text: &str, cx: &mut VisualTestContext) {
    draw(cx);
    click_on(selector, MouseButton::Left, cx);
    cx.simulate_keystrokes(&secondary("a"));
    cx.simulate_keystrokes("backspace");
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn settings(cx: &mut VisualTestContext) -> Settings {
    cx.update(|_, cx| AppState::global(cx).settings.clone())
}

#[gpui_kit::test]
fn sections_are_chosen_from_the_list(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    for index in [1, 0, 2] {
        let selector: &'static str = format!("preferences-section-{index}").leak();
        draw(cx);
        click_on(selector, MouseButton::Left, cx);
        assert_eq!(
            opened().read_with(cx, |preferences, _| preferences.section),
            index
        );
    }
    // Past the last section, the last one shows.
    opened().update(cx, |preferences, cx| {
        preferences.select_section(usize::MAX, cx)
    });
    draw(cx);
    let last = sections().len() - 1;
    let first = ENTRIES
        .iter()
        .find(|entry| entry.section == sections()[last])
        .unwrap();
    let selector: &'static str = format!("preferences-{}", first.key).leak();
    assert!(cx.debug_bounds(selector).is_some(), "{selector}");
}

#[gpui_kit::test]
fn every_section_draws(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    for name in sections() {
        show_section(name, cx);
        // The first control of every section is drawn.
        let first = ENTRIES.iter().find(|entry| entry.section == name).unwrap();
        let selector: &'static str = match first.kind {
            Kind::LanguageTabs => "language-set",
            _ => format!("preferences-{}", first.key).leak(),
        };
        assert!(cx.debug_bounds(selector).is_some(), "{name}: {selector}");
    }
}

#[gpui_kit::test]
fn switches_choices_and_fields_change_settings(cx: &mut TestAppContext) {
    let (_, cx, dir) = open_preferences(cx);
    show_section("Toolbar", cx);
    let shown = settings(cx).toolbar.show;
    click_on("preferences-toolbar.show", MouseButton::Left, cx);
    assert_eq!(settings(cx).toolbar.show, !shown);
    let size = settings(cx).toolbar.size;
    click_right_end("preferences-toolbar.size", cx);
    assert_ne!(settings(cx).toolbar.size, size, "another size was chosen");

    show_section("Editing", cx);
    type_over("preferences-editor.tab-width", "6", cx);
    assert_eq!(settings(cx).editor.tab_width, 6);
    // Past the limits, and not a number: refused, the setting stays.
    for refused in ["0", "six", "-1"] {
        type_over("preferences-editor.tab-width", refused, cx);
        assert_eq!(settings(cx).editor.tab_width, 6, "{refused:?}");
    }
    // Each keystroke applies what reads: of "17", the "1".
    type_over("preferences-editor.tab-width", "17", cx);
    assert_eq!(settings(cx).editor.tab_width, 1);
    // The edges are taken.
    type_over("preferences-editor.tab-width", "16", cx);
    assert_eq!(settings(cx).editor.tab_width, 16);
    type_over("preferences-editor.tab-width", "1", cx);
    assert_eq!(settings(cx).editor.tab_width, 1);

    show_section("Margins", cx);
    type_over("preferences-editor.edge-columns", "80, 120", cx);
    assert_eq!(settings(cx).editor.edge_columns, [80, 120]);
    let written = std::fs::read_to_string(dir.path().join("settings.toml")).unwrap();
    assert!(written.starts_with("# mine\n"), "{written}");
    assert!(written.contains("tab-width = 1"), "{written}");
}

#[gpui_kit::test]
fn locked_settings_cannot_be_changed(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>()
            .policies
            .push(("toolbar.show".into(), "true".into()));
    });
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.dispatch(&Invocation::new("settings.preferences"), window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    show_section("Toolbar", cx);
    let shown = settings(cx).toolbar.show;
    click_on("preferences-toolbar.show", MouseButton::Left, cx);
    assert_eq!(settings(cx).toolbar.show, shown, "disabled");
    // The Language table is locked as a whole.
    cx.update(|_, cx| {
        cx.global_mut::<AppState>()
            .policies
            .push(("languages".into(), "{}".into()));
    });
    show_section("Language", cx);
    type_over("language-id", "python", cx);
    click_on("language-set", MouseButton::Left, cx);
    assert!(settings(cx).languages.is_empty(), "disabled");
}

#[gpui_kit::test]
fn languages_get_their_own_tabs_and_lose_them(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    show_section("Language", cx);
    type_over("language-id", "Python", cx);
    type_over("language-width", "16", cx);
    click_on("language-spaces", MouseButton::Left, cx);
    click_on("language-set", MouseButton::Left, cx);
    let python = settings(cx).languages.get("python").cloned().unwrap();
    assert_eq!(
        (python.tab_width, python.insert_spaces),
        (Some(16), Some(true))
    );

    // An unknown language and widths past the limits change nothing; the dialog stays.
    for (id, width) in [("klingon", "4"), ("rust", "0"), ("rust", "17"), ("", "4")] {
        type_over("language-id", id, cx);
        type_over("language-width", width, cx);
        click_on("language-set", MouseButton::Left, cx);
        assert!(!settings(cx).languages.contains_key("rust"), "{id} {width}");
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
    }
    assert_eq!(settings(cx).languages.len(), 1);

    click_on("language-remove-0", MouseButton::Left, cx);
    let python = settings(cx)
        .languages
        .get("python")
        .cloned()
        .unwrap_or_default();
    assert_eq!((python.tab_width, python.insert_spaces), (None, None));
    assert!(
        cx.debug_bounds("language-remove-0").is_none(),
        "no row left"
    );
}

#[gpui_kit::test]
fn a_settings_file_with_problems_still_takes_a_change(cx: &mut TestAppContext) {
    let (_, cx, dir) = open_preferences(cx);
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[editor]\nno-such-setting = 1\n").unwrap();
    cx.update(|_, cx| {
        set("editor.tab-width", Some(Value::Integer(3)), cx).unwrap();
        assert_eq!(AppState::global(cx).settings.editor.tab_width, 3);
    });
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("no-such-setting = 1"), "kept: {written}");
}

#[gpui_kit::test]
fn the_explorer_menu_switch(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    show_section("Files", cx);
    #[cfg(windows)]
    {
        assert!(!EXPLORER_MENU_ADDED.get());
        click_on("preferences-explorer-menu", MouseButton::Left, cx);
        assert!(EXPLORER_MENU_ADDED.get());
        click_on("preferences-explorer-menu", MouseButton::Left, cx);
        assert!(!EXPLORER_MENU_ADDED.get());
        assert!(!opened().read_with(cx, |preferences, _| {
            preferences.errors.contains_key(EXPLORER_MENU)
        }));
    }
    #[cfg(not(windows))]
    {
        click_on("preferences-explorer-menu", MouseButton::Left, cx);
        assert!(!birchpad_cli::explorer::is_added(), "disabled elsewhere");
        opened().update(cx, |preferences, cx| {
            assert!(!preferences.errors.contains_key(EXPLORER_MENU));
            preferences.switch_explorer_menu(true, cx);
            assert!(preferences.errors.contains_key(EXPLORER_MENU));
        });
    }
}

#[gpui_kit::test]
fn the_plugins_section_sets_the_plugins_own_settings(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_preferences(cx);
    // Without plugins: a line that says so.
    show_section("Plugins", cx);
    assert!(cx.debug_bounds("preferences-plugins.settings").is_some());
    assert!(cx.debug_bounds("plugin-setting-probe-loud").is_none());

    let folder = dir.path().join("plugins/probe");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("plugin.toml"),
        "id = \"probe\"\nname = \"Probe\"\nversion = \"1\"\napi = \"0.2\"\n\n[[settings]]\nkey = \"loud\"\ntitle = \"Loud\"\nkind = \"bool\"\n\n[[settings]]\nkey = \"limit\"\ntitle = \"Limit\"\nkind = \"number\"\ndefault = \"3\"\n",
    )
    .unwrap();
    std::fs::write(
        folder.join("plugin.wasm"),
        include_bytes!("../../../../plugin/tests/fixtures/probe.wasm"),
    )
    .unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.load_plugins(window, cx)
    });
    cx.run_until_parked();
    show_section("Plugins", cx);
    let kept = |cx: &mut VisualTestContext| {
        let _ = cx;
        birchpad_plugin::manager::read_settings(&dir.path().join("plugins"), "probe")
    };
    click_on("plugin-setting-probe-loud", MouseButton::Left, cx);
    assert_eq!(kept(cx)["loud"], "true");
    draw(cx);
    click_on("plugin-setting-probe-loud", MouseButton::Left, cx);
    assert_eq!(kept(cx)["loud"], "false");

    type_over("plugin-setting-probe-limit", "42", cx);
    assert_eq!(kept(cx)["limit"], "42");
    // Not a number: refused and said, the setting stays.
    type_over("plugin-setting-probe-limit", "x", cx);
    assert_eq!(kept(cx)["limit"], "42");
    let errors = opened().read_with(cx, |preferences, _| preferences.plugin_errors.len());
    assert_eq!(errors, 1);
}

#[gpui_kit::test]
fn languages_get_a_server_and_lose_it(cx: &mut TestAppContext) {
    let (_, cx, dir) = open_preferences(cx);
    show_section("Language Servers", cx);
    // Servers are on unless turned off.
    assert!(settings(cx).lsp.enabled);
    click_on("preferences-lsp.enabled", MouseButton::Left, cx);
    assert!(!settings(cx).lsp.enabled);
    click_on("preferences-lsp.enabled", MouseButton::Left, cx);
    assert!(settings(cx).lsp.enabled);
    // By the language's name or id; the command line as typed, trimmed.
    type_over("server-language", "Rust", cx);
    type_over(
        "server-command",
        "  rust-analyzer --log-file \"a b.log\" ",
        cx,
    );
    click_on("server-set", MouseButton::Left, cx);
    assert_eq!(
        settings(cx).lsp.server("rust"),
        Some("rust-analyzer --log-file \"a b.log\"")
    );
    let written = std::fs::read_to_string(dir.path().join("settings.toml")).unwrap();
    assert!(written.contains("rust-analyzer"), "{written}");
    assert!(cx.debug_bounds("server-row-0").is_some(), "listed");

    // Refused, and nothing set: plain text, an unknown language, no command line, an
    // unclosed quote, no language.
    for (language, command) in [
        ("text", "server"),
        ("klingon", "server"),
        ("python", "   "),
        ("python", "pylsp \"--x"),
        ("", "pylsp"),
    ] {
        type_over("server-language", language, cx);
        type_over("server-command", command, cx);
        click_on("server-set", MouseButton::Left, cx);
        assert_eq!(
            settings(cx).lsp.server("python"),
            None,
            "{language} {command}"
        );
        assert!(
            opened().read_with(cx, |preferences, _| preferences
                .errors
                .contains_key("lsp.servers")),
            "{language} {command}: the problem is shown"
        );
    }
    assert_eq!(settings(cx).lsp.servers.len(), 1);
    // Set again: the error goes.
    type_over("server-language", "python", cx);
    type_over("server-command", "pylsp", cx);
    click_on("server-set", MouseButton::Left, cx);
    assert!(!opened().read_with(cx, |preferences, _| {
        preferences.errors.contains_key("lsp.servers")
    }));
    // Removed, the first row (python, in the order of ids).
    click_on("server-remove-0", MouseButton::Left, cx);
    assert_eq!(settings(cx).lsp.server("python"), None);
    assert_eq!(
        settings(cx).lsp.server("rust"),
        Some("rust-analyzer --log-file \"a b.log\"")
    );
    click_on("server-remove-0", MouseButton::Left, cx);
    assert!(settings(cx).lsp.servers.is_empty());
    assert!(cx.debug_bounds("server-remove-0").is_none(), "no row left");
}

#[gpui_kit::test]
fn ui_zoom_resizes_workbench_live_without_changing_editor_or_display_zoom(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_preferences(cx);
    workspace
        .update_in(cx, |workspace, window, cx| {
            workspace.dispatch(&Invocation::new("view.zoom-in"), window, cx)
        })
        .unwrap();
    show_section("Appearance", cx);
    let view = workspace.read_with(cx, |workspace, cx| workspace.active_view(cx).unwrap());
    let editor_metrics = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let metrics = &view.layout().unwrap().metrics;
            (metrics.font_size, metrics.line_height, metrics.cell)
        })
    };
    let original = editor_metrics(cx);
    let display = cx.update(|window, _| window.scale_factor());
    let field = "preferences-appearance.ui-zoom";
    for (percent, rail, tab) in [
        (80, 32., 24.),
        (90, 36., 27.),
        (150, 60., 45.),
        (100, 40., 30.),
    ] {
        type_over(field, &percent.to_string(), cx);
        draw(cx);
        assert_eq!(settings(cx).appearance.ui_zoom, percent);
        assert_eq!(
            cx.debug_bounds("workbench-tool-rail").unwrap().size.width,
            px(rail)
        );
        assert_eq!(
            cx.debug_bounds("pane-0-tab-0").unwrap().size.height,
            px(tab)
        );
        assert_eq!(editor_metrics(cx), original);
        assert_eq!(cx.update(|window, _| window.scale_factor()), display);
    }
    type_over(field, "90", cx);
    type_over(field, "79", cx);
    assert!(opened().read_with(cx, |p, _| p.errors.contains_key("appearance.ui-zoom")));
    assert_eq!(settings(cx).appearance.ui_zoom, 90);
    let file = std::fs::read_to_string(dir.path().join("settings.toml")).unwrap();
    assert_eq!(
        file.parse::<toml::Table>().unwrap()["appearance"]["ui-zoom"].as_integer(),
        Some(90)
    );
    // Another appearance change reapplies the theme without multiplying the zoom again.
    click_on("preferences-appearance.workbench", MouseButton::Left, cx);
    draw(cx);
    assert!(cx.debug_bounds("workbench-tool-rail").is_none());
    assert_eq!(
        cx.debug_bounds("pane-0-tab-0").unwrap().size.height,
        px(27.)
    );
    assert_eq!(editor_metrics(cx), original);
}

#[gpui_kit::test]
fn workbench_rail_gear_opens_appearance_and_persists_pins(cx: &mut TestAppContext) {
    let (_, cx) = open_workspace(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "# mine\n").unwrap();
    cx.update(|_, cx| cx.global_mut::<AppState>().paths.user_settings = Some(path.clone()));
    draw(cx);
    click_on("workbench-tools-settings", MouseButton::Left, cx);
    assert_eq!(
        opened().read_with(cx, |preferences, _| sections()[preferences.section]),
        "Appearance"
    );
    let click = |selector, cx: &mut VisualTestContext| {
        draw(cx);
        click_on(selector, MouseButton::Left, cx);
    };
    assert_eq!(
        settings(cx).appearance.workbench_tools,
        ["folders", "documents", "find", "terminal", "commits"]
    );
    click("workbench-tool-earlier-terminal", cx);
    assert_eq!(
        settings(cx).appearance.workbench_tools,
        ["folders", "documents", "terminal", "find", "commits"]
    );
    click("workbench-pin-documents", cx);
    assert_eq!(
        settings(cx).appearance.workbench_tools,
        ["folders", "terminal", "find", "commits"]
    );
    click("workbench-pin-function-list", cx);
    assert_eq!(
        settings(cx).appearance.workbench_tools,
        ["folders", "terminal", "find", "commits", "function-list"]
    );
    let file = std::fs::read_to_string(&path).unwrap();
    let table = file.parse::<toml::Table>().unwrap();
    assert_eq!(
        table["appearance"]["workbench-tools"].as_array().unwrap(),
        &["folders", "terminal", "find", "commits", "function-list"]
            .map(|tool| Value::String(tool.into())),
    );
    click("workbench-tools-reset", cx);
    assert_eq!(
        settings(cx).appearance.workbench_tools,
        Settings::default().appearance.workbench_tools
    );
}

#[gpui_kit::test]
fn narrow_preferences_keep_number_inputs_inside_the_dialog(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    let narrow = gpui_kit::size(gpui_kit::px(560.), gpui_kit::px(470.));
    cx.simulate_resize(narrow);
    show_section("Editing", cx);
    let bounds = cx
        .debug_bounds("preferences-editor.tab-width")
        .expect("tab width input");
    assert!(bounds.left() >= gpui_kit::px(0.));
    assert!(bounds.right() <= narrow.width);
    assert!(bounds.size.width > gpui_kit::px(0.));
}

#[gpui_kit::test]
fn spelling_languages_help_and_menu_fallback(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    show_section("Spell Checker", cx);
    assert!(
        cx.debug_bounds("preferences-spell-languages-help")
            .is_some()
    );
    cx.update(|_, cx| {
        AppState::update_state(cx, |state, _| {
            state.spell_check.language = Some("en_US".into())
        });
    });
    type_over("preferences-spell.languages", "en_US, ru_RU", cx);
    cx.update(|_, cx| {
        assert_eq!(
            birchpad::spell_check::languages_checked(cx),
            ["en_US", "ru_RU"]
        );
    });
    type_over("preferences-spell.languages", "", cx);
    cx.update(|_, cx| {
        assert_eq!(birchpad::spell_check::languages_checked(cx), ["en_US"]);
    });
}

#[gpui_kit::test]
fn terminal_font_fields_apply_and_validate_independently(cx: &mut TestAppContext) {
    let (_, cx, dir) = open_preferences(cx);
    let defaults = settings(cx);
    show_section("Terminal", cx);
    type_over("preferences-terminal.font-family", "Iosevka", cx);
    assert_eq!(settings(cx).terminal.font_family, "Iosevka");
    assert_eq!(settings(cx).terminal.font_size, 0);
    type_over("preferences-terminal.font-size", "12", cx);
    assert_eq!(settings(cx).terminal.font_size, 12);
    for invalid in ["3", "-1", "large"] {
        type_over("preferences-terminal.font-size", invalid, cx);
        assert_eq!(settings(cx).terminal.font_size, 12);
        assert!(opened().read_with(cx, |preferences, _| {
            preferences.errors.contains_key("terminal.font-size")
        }));
    }
    // Each keystroke is applied separately: 7 is valid, but the final 73 is not.
    type_over("preferences-terminal.font-size", "73", cx);
    assert_eq!(settings(cx).terminal.font_size, 7);
    assert!(opened().read_with(cx, |preferences, _| {
        preferences.errors.contains_key("terminal.font-size")
    }));
    type_over("preferences-terminal.font-size", "72", cx);
    assert_eq!(settings(cx).terminal.font_size, 72);
    type_over("preferences-terminal.font-size", "0", cx);
    assert_eq!(settings(cx).terminal.font_size, 0);
    assert_eq!(settings(cx).terminal.font_family, "Iosevka");
    draw(cx);
    click_on("preferences-terminal.font-family", MouseButton::Left, cx);
    cx.simulate_keystrokes(&secondary("a"));
    cx.simulate_keystrokes("backspace");
    cx.run_until_parked();
    assert!(settings(cx).terminal.font_family.is_empty());
    assert_eq!(settings(cx).editor, defaults.editor);
    assert_eq!(settings(cx).preview, defaults.preview);
    let written = std::fs::read_to_string(dir.path().join("settings.toml")).unwrap();
    let persisted: Settings = toml::from_str(&written).unwrap();
    assert_eq!(persisted.terminal, defaults.terminal);
}

fn customize_toolbar(cx: &mut VisualTestContext) {
    show_section("Toolbar", cx);
    click_on("preferences-toolbar.buttons", MouseButton::Left, cx);
    draw(cx);
}

/// Both clicks reach the same frame's handlers, even if the first changed the draft.
fn toolbar_clicks_before_repaint(selectors: [&'static str; 2], cx: &mut VisualTestContext) {
    use gpui_kit::{InputEvent as _, MouseDownEvent, MouseUpEvent};
    let positions = selectors.map(|selector| cx.debug_bounds(selector).expect(selector).center());
    cx.update(|window, cx| {
        for position in positions {
            window.dispatch_event(
                MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        }
    });
    draw(cx);
}

#[gpui_kit::test]
fn toolbar_remove_before_repaint_can_empty_the_draft_only_once(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    cx.update(|_, cx| set("toolbar.buttons", Some(Value::from(vec!["file.new"])), cx).unwrap());
    customize_toolbar(cx);
    toolbar_clicks_before_repaint(["toolbar-remove-0"; 2], cx);
    click_on("toolbar-apply", MouseButton::Left, cx);
    assert!(settings(cx).toolbar.buttons.is_empty());
}

#[gpui_kit::test]
fn toolbar_row_actions_before_repaint_ignore_stale_indices(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    let moved = &["file.open", "file.new"][..];
    for (clicks, expected) in [
        (["toolbar-remove-0"; 2], &["file.open"][..]),
        (["toolbar-down-0", "toolbar-remove-0"], moved),
        (["toolbar-down-0"; 2], moved),
        (
            ["toolbar-add-|", "toolbar-up-1"],
            &["file.new", "file.open", "|"][..],
        ),
        // Reset replaces the draft even though its first command is still New.
        (
            ["toolbar-reset", "toolbar-remove-0"],
            birchpad_config::DEFAULT_TOOLBAR,
        ),
    ] {
        cx.update(|_, cx| {
            let buttons = vec!["file.new", "file.open"];
            set("toolbar.buttons", Some(Value::from(buttons)), cx).unwrap();
        });
        customize_toolbar(cx);
        toolbar_clicks_before_repaint(clicks, cx);
        click_on("toolbar-apply", MouseButton::Left, cx);
        assert_eq!(settings(cx).toolbar.buttons, expected, "{clicks:?}");
    }
}

#[gpui_kit::test]
fn toolbar_add_before_repaint_cannot_duplicate_a_command(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    cx.update(|_, cx| set("toolbar.buttons", Some(Value::Array(vec![])), cx).unwrap());
    customize_toolbar(cx);
    toolbar_clicks_before_repaint(["toolbar-add-file.new"; 2], cx);
    // Separators, unlike commands, can be added repeatedly.
    click_on("toolbar-add-|", MouseButton::Left, cx);
    click_on("toolbar-add-|", MouseButton::Left, cx);
    click_on("toolbar-apply", MouseButton::Left, cx);
    assert_eq!(settings(cx).toolbar.buttons, ["file.new", "|", "|"]);
}

#[gpui_kit::test]
fn toolbar_preview_does_not_run_or_save_commands_until_applied(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_preferences(cx);
    let path = dir.path().join("settings.toml");
    let original = "# mine\n[toolbar]\nbuttons = ['file.new', 'edit.copy']\nsize = 'large'\n";
    std::fs::write(&path, original).unwrap();
    cx.update(|_, cx| {
        let settings = birchpad_config::resolve(birchpad_config::load(&AppState::global(cx).paths));
        cx.global_mut::<AppState>().set_settings(settings);
    });
    customize_toolbar(cx);
    click_on("toolbar-preview-file.new", MouseButton::Left, cx);
    assert_eq!(crate::workspace::tab_names(&workspace, cx), ["new 1"]);
    click_on("toolbar-remove-1", MouseButton::Left, cx);
    click_on("toolbar-add-|", MouseButton::Left, cx);
    // Only commands that run without arguments can be added, and only once.
    for (filter, selector) in [
        ("file.open-recent", "toolbar-add-file.open-recent"),
        ("file.new", "toolbar-add-file.new"),
    ] {
        type_over("toolbar-filter", filter, cx);
        assert!(cx.debug_bounds(selector).is_none());
    }
    type_over("toolbar-filter", "FILE.RENAME", cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    click_on("toolbar-add-file.rename", MouseButton::Left, cx);
    assert!(cx.debug_bounds("toolbar-add-file.rename").is_none());
    assert!(cx.debug_bounds("toolbar-preview-file.rename").is_some());
    assert!(cx.debug_bounds("toolbar-preview-edit.copy").is_none());
    assert_eq!(settings(cx).toolbar.buttons, ["file.new", "edit.copy"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    click_on("toolbar-apply", MouseButton::Left, cx);
    draw(cx);
    assert!(cx.debug_bounds("toolbar-preview").is_none());
    assert!(cx.debug_bounds("toolbar-file.rename").is_some());
    let saved = settings(cx).toolbar;
    assert_eq!(saved.buttons, ["file.new", "|", "file.rename"]);
    assert_eq!(saved.size, birchpad_config::ToolbarSize::Large);
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.starts_with("# mine\n"));
    assert_eq!(toml::from_str::<Settings>(&written).unwrap().toolbar, saved);
}

#[gpui_kit::test]
fn toolbar_drag_arrows_cancel_and_defaults(cx: &mut TestAppContext) {
    use gpui_kit::Modifiers;
    let (_, cx, dir) = open_preferences(cx);
    let path = dir.path().join("settings.toml");
    let original = settings(cx).toolbar;
    customize_toolbar(cx);
    let from = cx.debug_bounds("toolbar-row-0").unwrap().center();
    let to = cx.debug_bounds("toolbar-row-2").unwrap().center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for step in 1..=4 {
        let at = gpui_kit::point(from.x, from.y + (to.y - from.y) * (step as f32 / 4.));
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    draw(cx);
    let left = |selector, cx: &mut VisualTestContext| cx.debug_bounds(selector).unwrap().left();
    assert!(left("toolbar-preview-file.save", cx) < left("toolbar-preview-file.new", cx));
    click_on("toolbar-up-2", MouseButton::Left, cx);
    assert!(left("toolbar-preview-file.new", cx) < left("toolbar-preview-file.save", cx));
    click_on("toolbar-down-1", MouseButton::Left, cx);
    click_on("toolbar-apply", MouseButton::Left, cx);
    let reordered = settings(cx).toolbar;
    assert_eq!(
        &reordered.buttons[..3],
        ["file.open", "file.save", "file.new"]
    );
    let saved = std::fs::read_to_string(&path).unwrap();

    customize_toolbar(cx);
    click_on("toolbar-reset", MouseButton::Left, cx);
    assert!(left("toolbar-preview-file.new", cx) < left("toolbar-preview-file.open", cx));
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("toolbar-preview").is_none());
    assert_eq!(settings(cx).toolbar, reordered);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);

    customize_toolbar(cx);
    click_on("toolbar-reset", MouseButton::Left, cx);
    click_on("toolbar-apply", MouseButton::Left, cx);
    assert_eq!(settings(cx).toolbar, original);
}

#[gpui_kit::test]
fn toolbar_recovers_from_empty_layout_and_respects_policy(cx: &mut TestAppContext) {
    let (_, cx, dir) = open_preferences(cx);
    cx.update(|_, cx| set("toolbar.buttons", Some(Value::Array(vec![])), cx).unwrap());
    customize_toolbar(cx);
    assert!(cx.debug_bounds("toolbar").is_none());
    click_on("toolbar-add-file.new", MouseButton::Left, cx);
    click_on("toolbar-remove-0", MouseButton::Left, cx);
    assert!(cx.debug_bounds("toolbar-preview-file.new").is_none());
    click_on("toolbar-add-file.new", MouseButton::Left, cx);
    // Recheck policy on Apply, including a change while the editor was open.
    cx.update(|_, cx| {
        cx.global_mut::<AppState>()
            .policies
            .push(("toolbar.buttons".into(), "[]".into()));
    });
    click_on("toolbar-apply", MouseButton::Left, cx);
    draw(cx);
    assert!(cx.debug_bounds("toolbar-error").is_some());
    assert!(cx.debug_bounds("toolbar-preview-file.new").is_some());
    assert!(settings(cx).toolbar.buttons.is_empty());
    let file = std::fs::read_to_string(dir.path().join("settings.toml")).unwrap();
    assert!(
        toml::from_str::<Settings>(&file)
            .unwrap()
            .toolbar
            .buttons
            .is_empty()
    );
    cx.simulate_keystrokes("escape");
    customize_toolbar(cx);
    assert!(cx.debug_bounds("toolbar-preview").is_none(), "locked");
}

#[gpui_kit::test]
fn narrow_toolbar_editor_keeps_existing_entries_and_visibility(cx: &mut TestAppContext) {
    let (_, cx, _dir) = open_preferences(cx);
    let narrow = gpui_kit::size(gpui_kit::px(560.), gpui_kit::px(470.));
    cx.simulate_resize(narrow);
    cx.update(|_, cx| {
        set("toolbar.show", Some(Value::Boolean(false)), cx).unwrap();
        let buttons = vec!["other.platform", " edit.copy ", "|", "file.open"];
        set("toolbar.buttons", Some(Value::from(buttons)), cx).unwrap();
    });
    customize_toolbar(cx);
    for selector in [
        "toolbar-filter",
        "toolbar-row-0",
        "toolbar-preview",
        "toolbar-apply",
    ] {
        let bounds = cx.debug_bounds(selector).expect(selector);
        assert!(
            bounds.left() >= gpui_kit::px(0.) && bounds.right() <= narrow.width,
            "{selector}"
        );
        assert!(bounds.bottom() <= narrow.height, "{selector}");
    }
    assert!(cx.debug_bounds("toolbar-preview-other.platform").is_none());
    assert!(cx.debug_bounds("toolbar-preview-edit.copy").is_some());
    click_on("toolbar-add-file.new", MouseButton::Left, cx);
    click_on("toolbar-apply", MouseButton::Left, cx);
    let toolbar = settings(cx).toolbar;
    assert!(!toolbar.show);
    assert_eq!(
        toolbar.buttons,
        [
            "other.platform",
            " edit.copy ",
            "|",
            "file.open",
            "file.new"
        ]
    );
}
