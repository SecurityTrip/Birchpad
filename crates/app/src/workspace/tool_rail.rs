//! Workbench's launchers dispatch the same commands as the menus. The rail itself owns no
//! tool instances, so moving a button neither moves a dock nor restarts a terminal.

use birchpad_commands::Invocation;
use birchpad_ui::ui_size;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Icon, IconName, Selectable as _, Sizable as _, Size};
use gpui_kit::{AnyElement, App, Context, Window, div, prelude::*, px};

use crate::app_state::AppState;
use crate::commands::CommandRegistry;
use crate::panels::PanelKind;
use crate::theme::{paint, ui};
use crate::workspace::Workspace;

pub(crate) const SETTING: &str = "appearance.workbench-tools";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tool {
    Panel(PanelKind),
    Find,
    Terminal,
}

impl Tool {
    pub(crate) const ALL: [Self; 9] = [
        Self::Panel(PanelKind::FolderWorkspace),
        Self::Panel(PanelKind::DocumentList),
        Self::Find,
        Self::Terminal,
        Self::Panel(PanelKind::Commits),
        Self::Panel(PanelKind::FunctionList),
        Self::Panel(PanelKind::DocumentMap),
        Self::Panel(PanelKind::ClipboardHistory),
        Self::Panel(PanelKind::CharacterPanel),
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Find => "find",
            Self::Terminal => "terminal",
            Self::Panel(PanelKind::FolderWorkspace) => "folders",
            Self::Panel(PanelKind::DocumentList) => "documents",
            Self::Panel(panel) => panel.id(),
        }
    }

    fn invocation(self) -> Invocation {
        match self {
            Self::Find => Invocation::new("search.find"),
            Self::Terminal => Invocation::new("view.terminal"),
            Self::Panel(panel) => panel.invocation(),
        }
    }

    pub(crate) fn title(self) -> String {
        match self {
            Self::Find => crate::menus::command_title("search.find"),
            Self::Terminal => crate::menus::command_title("view.terminal"),
            Self::Panel(panel) => panel.translated_title(),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Terminal => Icon::new(IconName::SquareTerminal),
            Self::Panel(PanelKind::Commits) => {
                Icon::default().data(include_bytes!("../../assets/toolbar/commits.svg"))
            }
            tool => {
                let command = tool.invocation();
                let svg = crate::toolbar::icon(&command.command).or_else(|| {
                    let substitute = match tool {
                        Self::Panel(PanelKind::ClipboardHistory) => "edit.copy",
                        Self::Panel(PanelKind::CharacterPanel) => "view.show-all-characters",
                        _ => return None,
                    };
                    crate::toolbar::icon(substitute)
                });
                svg.map_or_else(
                    || Icon::new(IconName::FileText),
                    |svg| Icon::default().data(svg),
                )
            }
        }
    }

    fn shown(self, workspace: &Workspace, cx: &App) -> bool {
        match self {
            Self::Find => {
                workspace.find_bar.read(cx).visible || workspace.find_panel_window().is_some()
            }
            Self::Terminal => workspace.terminal.read(cx).visible,
            Self::Panel(panel) => workspace.docks.shown(panel.side()) == Some(panel),
        }
    }

    fn activate(self, workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
        match self {
            Self::Find if self.shown(workspace, cx) => workspace.close_find(window, cx),
            Self::Panel(panel) if workspace.docks.is_open(panel) && !self.shown(workspace, cx) => {
                workspace.show_panel(panel, cx);
            }
            _ => workspace.run(&self.invocation(), window, cx),
        }
    }
}

/// Ignore duplicates and unknown ids instead of making a missing tool a broken button.
pub(crate) fn pinned(ids: &[String]) -> Vec<Tool> {
    let mut tools = Vec::new();
    for id in ids {
        if let Some(tool) = Tool::ALL.into_iter().find(|tool| tool.id() == id)
            && !tools.contains(&tool)
        {
            tools.push(tool);
        }
    }
    tools
}

impl Workspace {
    pub(super) fn render_tool_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let ids = &AppState::global(cx).settings.appearance.workbench_tools;
        let tools = pinned(ids);
        let registry = cx.global::<CommandRegistry>();
        let buttons = tools.into_iter().map(|tool| {
            let id = tool.id();
            Button::new(format!("workbench-tool-{id}"))
                .ghost()
                .with_size(Size::Small)
                .icon(tool.icon())
                .tooltip(tool.title())
                .selected(tool.shown(self, cx))
                .disabled(!registry.is_enabled(&tool.invocation().command, cx))
                .debug_selector(move || format!("workbench-tool-{id}"))
                .on_click(cx.listener(move |this, _, window, cx| tool.activate(this, window, cx)))
        });
        let gear = Button::new("workbench-tools-settings")
            .ghost()
            .with_size(Size::Small)
            .icon(IconName::Settings)
            .tooltip(t!("preferences.workbench-tool-rail"))
            .debug_selector(|| "workbench-tools-settings".into())
            .on_click(cx.listener(|_, _, window, cx| {
                crate::preferences::open_at(
                    cx.entity().downgrade(),
                    Some("Appearance"),
                    window,
                    cx,
                );
            }));
        div()
            .id("workbench-tool-rail")
            .debug_selector(|| "workbench-tool-rail".into())
            .h_full()
            .min_h(px(0.))
            .w(ui_size(40.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .py_1()
            .rounded(ui_size(9.))
            .border_1()
            .border_color(paint(ui().border))
            .bg(paint(ui().surface))
            .child(
                div()
                    .id("workbench-tool-buttons")
                    .min_h(px(0.))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .overflow_y_scroll()
                    .children(buttons.map(|button| div().flex_none().child(button))),
            )
            .child(div().flex_none().flex().justify_center().child(gear))
            .into_any_element()
    }
}
