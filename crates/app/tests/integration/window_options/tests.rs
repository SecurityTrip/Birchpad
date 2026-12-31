//! Preferences left from Notepad++ 8 for the window (roadmap 7.4b): the bars, the tab bar and
//! Dark Mode's tones.

use birchpad::app_state::AppState;
use birchpad::workspace::Workspace;
use birchpad_commands::Invocation;
use birchpad_config::{AppearanceSettings, DarkTone, InterfaceMode, TabSettings};
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use crate::workspace::open_workspace;

fn drawn(selector: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn tabs(cx: &mut VisualTestContext, change: impl FnOnce(&mut TabSettings)) {
    cx.update(|_, cx| change(&mut cx.global_mut::<AppState>().settings.tabs));
}

fn appearance(cx: &mut VisualTestContext, change: impl FnOnce(&mut AppearanceSettings)) {
    cx.update(|_, cx| change(&mut cx.global_mut::<AppState>().settings.appearance));
}

fn command(
    workspace: &Entity<Workspace>,
    id: &str,
    cx: &mut VisualTestContext,
) -> anyhow::Result<()> {
    let result = workspace.update_in(cx, |workspace, window, cx| {
        workspace.dispatch(&Invocation::new(id), window, cx)
    });
    cx.run_until_parked();
    result
}

#[gpui_kit::test]
fn the_status_bar_and_the_menu_bar_hide(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    assert!(drawn("status-eol", cx));
    appearance(cx, |appearance| appearance.status_bar = false);
    assert!(!drawn("status-eol", cx));
    if !cfg!(target_os = "macos") {
        assert!(drawn("menu-title-0", cx));
        appearance(cx, |appearance| appearance.menu_bar = false);
        assert!(!drawn("menu-title-0", cx));
        // F10 opens it again, as long as a menu is open.
        cx.simulate_keystrokes("f10");
        assert!(drawn("menu-title-0", cx));
        cx.simulate_keystrokes("escape");
        assert!(!drawn("menu-title-0", cx));
    }
}

#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn zoomed_menu_titles_stay_above_the_toolbar_in_a_narrow_window(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    let size = gpui_kit::size(gpui_kit::px(800.), gpui_kit::px(700.));
    cx.simulate_resize(size);
    appearance(cx, |appearance| appearance.ui_zoom = 150);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    cx.run_until_parked();
    let toolbar = cx.debug_bounds("toolbar").unwrap();
    let last = birchpad_commands::main_menu().len() - 1;
    let title = cx
        .debug_bounds(format!("menu-title-{last}").leak())
        .unwrap();
    assert!(title.right() <= size.width);
    assert!(title.bottom() <= toolbar.top());
    cx.simulate_click(title.center(), gpui_kit::Modifiers::none());
    assert!(cx.debug_bounds("menu-level-0").is_some());
}

#[gpui_kit::test]
fn tab_buttons_follow_the_tab_bar_options(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    command(&workspace, "file.new", cx).unwrap();
    // The second tab is active; the first has its close button too.
    assert!(drawn("pane-0-close-tab-0", cx));
    tabs(cx, |tabs| tabs.inactive_buttons = false);
    assert!(!drawn("pane-0-close-tab-0", cx));
    assert!(drawn("pane-0-close-tab-1", cx));
    // A pin button on every tab, which pins it.
    tabs(cx, |tabs| {
        tabs.inactive_buttons = true;
        tabs.only_pinned_button = false;
    });
    assert!(drawn("pane-0-pin-tab-0", cx));
    // Pinning turned off: no pin, and Pin Tab is off too.
    tabs(cx, |tabs| tabs.pinning = false);
    assert!(!drawn("pane-0-pin-tab-0", cx));
    assert!(command(&workspace, "view.pin-tab", cx).is_err());
}

#[gpui_kit::test]
fn a_dark_tone_tints_the_dark_interface(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    appearance(cx, |appearance| appearance.interface = InterfaceMode::Dark);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    let black = birchpad::theme::ui().background;
    appearance(cx, |appearance| appearance.dark_tone = DarkTone::Blue);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    let blue = birchpad::theme::ui().background;
    assert_ne!(black, blue);
    let [r, _, b, _] = blue.0.to_be_bytes();
    assert!(b > r, "{blue}");
    // A light interface takes no tone.
    appearance(cx, |appearance| appearance.interface = InterfaceMode::Light);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    let light = birchpad::theme::ui().background;
    appearance(cx, |appearance| appearance.dark_tone = DarkTone::Black);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    assert_eq!(birchpad::theme::ui().background, light);
}

#[gpui_kit::test]
fn a_customized_tone_colors_the_dark_interface(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    appearance(cx, |appearance| {
        appearance.interface = InterfaceMode::Dark;
        appearance.dark_tone = DarkTone::Custom;
    });
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    let plain = birchpad::theme::ui();
    // Customized without colors: the dark interface as it is.
    appearance(cx, |appearance| appearance.dark_tone = DarkTone::Black);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    assert_eq!(birchpad::theme::ui().background, plain.background);
    appearance(cx, |appearance| {
        appearance.dark_tone = DarkTone::Custom;
        appearance.dark_tone_colors.background = "#203040".into();
        appearance.dark_tone_colors.text = "#e0e0a0".into();
    });
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    let ui = birchpad::theme::ui();
    assert_eq!(ui.background.to_string(), "#203040");
    assert_eq!(ui.text.to_string(), "#e0e0a0");
    assert_eq!(ui.accent, plain.accent);
    // A light interface keeps its colors.
    appearance(cx, |appearance| appearance.interface = InterfaceMode::Light);
    cx.update(|_, cx| birchpad::themes::reapply(cx));
    assert_ne!(birchpad::theme::ui().background.to_string(), "#203040");
}

#[gpui_kit::test]
fn smooth_font_draws_text_with_subpixel_smoothing(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    let mode = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.text_rendering_mode());
    assert_eq!(mode(cx), gpui_kit::TextRenderingMode::PlatformDefault);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().settings.editor.smooth_font = true;
        birchpad::themes::reapply(cx);
    });
    assert_eq!(mode(cx), gpui_kit::TextRenderingMode::Subpixel);
    cx.update(|_, cx| {
        cx.global_mut::<AppState>().settings.editor.smooth_font = false;
        birchpad::themes::reapply(cx);
    });
    assert_eq!(mode(cx), gpui_kit::TextRenderingMode::PlatformDefault);
    assert_eq!(
        birchpad::themes::text_rendering(true),
        gpui_kit::TextRenderingMode::Subpixel
    );
}
