//! Linux provides no native `Window::prompt`. Only its in-window fallback uses this chrome.

use birchpad_ui::ui_size;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, PromptButton, PromptLevel,
    PromptResponse, Window, black, div, fallback_prompt_renderer, prelude::*,
};

use crate::theme::{paint, ui};

pub(super) fn init(cx: &mut App) {
    cx.set_prompt_builder(|level, message, detail, actions, handle, window, cx| {
        if !super::enabled(cx) {
            return fallback_prompt_renderer(level, message, detail, actions, handle, window, cx);
        }
        let view = cx.new(|cx| Prompt {
            level,
            message: message.to_owned(),
            detail: detail.map(str::to_owned),
            actions: actions.to_vec(),
            focus: cx.focus_handle(),
        });
        handle.with_view(view, window, cx)
    });
}

struct Prompt {
    level: PromptLevel,
    message: String,
    detail: Option<String>,
    actions: Vec<PromptButton>,
    focus: FocusHandle,
}

impl Focusable for Prompt {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<PromptResponse> for Prompt {}

impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = ui();
        let tone = match self.level {
            PromptLevel::Info => colors.text,
            PromptLevel::Warning | PromptLevel::Critical => colors.error,
        };
        let buttons = self.actions.iter().enumerate().map(|(index, action)| {
            Button::new(("workbench-prompt-action", index))
                .debug_selector(move || format!("workbench-prompt-action-{index}"))
                .small()
                .label(action.label().clone())
                .when(matches!(action, PromptButton::Ok(_)), Button::primary)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(PromptResponse(index));
                    cx.stop_propagation();
                }))
        });
        div()
            .size_full()
            .occlude()
            .bg(black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .p_3()
            .child(
                super::group()
                    .id("workbench-prompt")
                    .debug_selector(|| "workbench-prompt".into())
                    .track_focus(&self.focus)
                    .w_full()
                    .max_w(ui_size(480.))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_color(paint(colors.text))
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(paint(tone))
                            .child(self.message.clone()),
                    )
                    .children(self.detail.as_ref().map(|detail| {
                        div()
                            .text_sm()
                            .text_color(paint(colors.muted))
                            .child(detail.clone())
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .pt_2()
                            .border_t_1()
                            .border_color(paint(colors.border))
                            .children(buttons),
                    ),
            )
    }
}
