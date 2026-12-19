//! The pinned list and its up/down controls in Preferences > Appearance.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, Size};
use gpui_kit::{AnyElement, Context, div, prelude::*};
use toml::Value;

use crate::workspace::tool_rail::{SETTING, Tool, pinned};

use super::Preferences;

enum Change {
    Pin,
    Unpin,
    Earlier,
    Later,
}

impl Preferences {
    pub(super) fn render_workbench_tools(
        &self,
        ids: &[String],
        locked: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tools = pinned(ids);
        let available = Tool::ALL.into_iter().filter(|tool| !tools.contains(tool));
        let rows = tools.iter().copied().chain(available).map(|tool| {
            let id = tool.id();
            let position = tools.iter().position(|pinned| *pinned == tool);
            let pin = Checkbox::new(format!("workbench-pin-{id}"))
                .debug_selector(move || format!("workbench-pin-{id}"))
                .label(tool.title())
                .checked(position.is_some())
                .disabled(locked)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let change = if position.is_some() {
                        Change::Unpin
                    } else {
                        Change::Pin
                    };
                    this.change_workbench_tools(tool, change, cx);
                }));
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(pin)
                .when_some(position, |row, index| {
                    row.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new(format!("workbench-tool-earlier-{id}"))
                                    .debug_selector(move || format!("workbench-tool-earlier-{id}"))
                                    .ghost()
                                    .with_size(Size::Small)
                                    .icon(IconName::ChevronUp)
                                    .tooltip(t!("preferences.workbench-tool-move-up"))
                                    .disabled(locked || index == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_workbench_tools(tool, Change::Earlier, cx);
                                    })),
                            )
                            .child(
                                Button::new(format!("workbench-tool-later-{id}"))
                                    .debug_selector(move || format!("workbench-tool-later-{id}"))
                                    .ghost()
                                    .with_size(Size::Small)
                                    .icon(IconName::ChevronDown)
                                    .tooltip(t!("preferences.workbench-tool-move-down"))
                                    .disabled(locked || index + 1 == tools.len())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_workbench_tools(tool, Change::Later, cx);
                                    })),
                            ),
                    )
                })
        });
        crate::workbench::group()
            .debug_selector(|| "preferences-appearance.workbench-tools".into())
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .child(t!("preferences.workbench-tool-rail"))
            .children(rows)
            .child(
                div().flex().child(
                    Button::new("workbench-tools-reset")
                        .debug_selector(|| "workbench-tools-reset".into())
                        .ghost()
                        .with_size(Size::Small)
                        .label(t!("preferences.workbench-tools-reset"))
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, _, cx| this.apply(SETTING, Ok(None), cx))),
                ),
            )
            .into_any_element()
    }

    fn change_workbench_tools(&mut self, tool: Tool, change: Change, cx: &mut Context<Self>) {
        let ids = &crate::app_state::AppState::global(cx)
            .settings
            .appearance
            .workbench_tools;
        let mut tools = pinned(ids);
        let index = tools.iter().position(|pinned| *pinned == tool);
        match (change, index) {
            (Change::Pin, None) => tools.push(tool),
            (Change::Unpin, Some(index)) => {
                tools.remove(index);
            }
            (Change::Earlier, Some(index)) if index > 0 => tools.swap(index, index - 1),
            (Change::Later, Some(index)) if index + 1 < tools.len() => tools.swap(index, index + 1),
            _ => return,
        }
        let value = Value::Array(
            tools
                .into_iter()
                .map(|tool| Value::String(tool.id().into()))
                .collect(),
        );
        self.apply(SETTING, Ok(Some(value)), cx);
    }
}
