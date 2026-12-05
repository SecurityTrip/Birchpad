use birchpad_config::InterfaceMode;
use birchpad_theme::{DARK, DEFAULT, Theme};

use birchpad::themes::interface;

#[test]
fn the_interface_apart_from_the_theme() {
    let light = Theme::builtin(DEFAULT).unwrap().ui;
    let dark = Theme::builtin(DARK).unwrap().ui;
    assert_eq!(interface(InterfaceMode::Theme, true, false), (true, None));
    assert_eq!(interface(InterfaceMode::Theme, false, true), (false, None));
    assert_eq!(
        interface(InterfaceMode::Dark, false, false),
        (true, Some(dark))
    );
    assert_eq!(
        interface(InterfaceMode::Light, true, true),
        (false, Some(light))
    );
    assert_eq!(
        interface(InterfaceMode::System, false, true),
        (true, Some(dark))
    );
    assert_eq!(
        interface(InterfaceMode::System, true, false),
        (false, Some(light))
    );
}

#[gpui_kit::test]
fn a_dark_interface_with_a_light_theme(cx: &mut gpui_kit::TestAppContext) {
    let (_workspace, cx) = crate::workspace::open_workspace(cx);
    cx.update(|_, cx| {
        birchpad::themes::apply(Theme::builtin(DEFAULT).unwrap().clone(), cx);
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .appearance
            .interface = InterfaceMode::Dark;
        birchpad::themes::reapply(cx);
    });
    assert_eq!(birchpad::theme::ui(), Theme::builtin(DARK).unwrap().ui);
    assert_eq!(
        birchpad::theme::current().name,
        DEFAULT,
        "the editor keeps its theme"
    );
    assert_eq!(
        birchpad::theme::editor(),
        Theme::builtin(DEFAULT).unwrap().editor
    );
    cx.update(|_, cx| {
        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .appearance
            .interface = InterfaceMode::Theme;
        birchpad::themes::reapply(cx);
    });
    assert_eq!(birchpad::theme::ui(), Theme::builtin(DEFAULT).unwrap().ui);
}

#[gpui_kit::test]
fn workbench_components_follow_the_selected_palette_and_classic_can_restore(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::component::{Theme as ComponentTheme, ThemeMode};

    let (_, cx) = crate::workspace::open_workspace(cx);
    cx.update(|_, cx| {
        let forest = Theme::builtin("Forest").unwrap();
        birchpad::themes::apply(forest.clone(), cx);
        assert_eq!(
            ComponentTheme::global(cx).colors.background,
            birchpad::theme::paint(forest.ui.background).into()
        );
        assert_eq!(ComponentTheme::global(cx).radius_lg, gpui_kit::px(9.));

        cx.global_mut::<birchpad::app_state::AppState>()
            .settings
            .appearance
            .workbench = false;
        ComponentTheme::change(ThemeMode::Dark, None, cx);
        let classic_background = ComponentTheme::global(cx).colors.background;
        let classic_radius = ComponentTheme::global(cx).radius_lg;
        birchpad::themes::apply(forest.clone(), cx);
        assert_eq!(
            ComponentTheme::global(cx).colors.background,
            classic_background
        );
        assert_eq!(ComponentTheme::global(cx).radius_lg, classic_radius);
    });
}
