//! Preferences > Toolbar > Customize Toolbar. Only Apply writes the draft.
//! Keep the original entries (even commands from another platform) editable,
//! and use the toolbar's own filtering and buttons for the preview.

use std::collections::HashSet;

use birchpad_config::ToolbarSettings;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    App, AppContext as _, Context, CursorStyle, Entity, ScrollHandle, UniformListScrollHandle,
    WeakEntity, Window, div, prelude::*, px, uniform_list,
};
use toml::Value;

use crate::app_state::AppState;
use crate::commands::CommandRegistry;
use crate::menus::command_title;
use crate::theme::{paint, ui};
use crate::toolbar::{self, Item};
use crate::workspace::{Workspace, dialog_action, dialog_close};

pub(super) fn open(workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut App) {
    let editor = cx.new(|cx| ToolbarEditor::new(workspace, window, cx));
    let filter = editor.read(cx).filter.clone();
    birchpad_ui::open_dialog(window, cx, move |dialog, _, _| {
        let apply = editor.clone();
        let reset = editor.clone();
        dialog
            .title(t!("preferences.customize-toolbar"))
            .w(px(760.))
            .child(editor.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("toolbar-reset")
                            .debug_selector(|| "toolbar-reset".into())
                            .ghost()
                            .label(t!("preferences.toolbar-reset"))
                            .on_click(move |_, _, cx| {
                                reset.update(cx, |this, cx| {
                                    this.draft.buttons = ToolbarSettings::default().buttons;
                                    this.draft_changed(Some(0), cx);
                                });
                            }),
                    )
                    .child(div().flex_1())
                    .child(dialog_close("common.cancel"))
                    .child(dialog_action(
                        Button::new("toolbar-apply")
                            .debug_selector(|| "toolbar-apply".into())
                            .label(t!("preferences.toolbar-apply")),
                    )),
            )
            .on_ok(move |_, _, cx| apply.update(cx, |this, cx| this.apply(cx)))
    });
    filter.update(cx, |input, cx| input.focus(window, cx));
}

struct ToolbarEditor {
    workspace: WeakEntity<Workspace>,
    draft: ToolbarSettings,
    revision: usize,
    filter: Entity<InputState>,
    commands: Vec<(&'static str, String)>,
    available: UniformListScrollHandle,
    current: ScrollHandle,
    preview: ScrollHandle,
    error: Option<String>,
}

#[derive(Clone)]
struct DraggedButton {
    revision: usize,
    index: usize,
    title: String,
}

impl Render for DraggedButton {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::workbench::group()
            .px_2()
            .py_1()
            .shadow_md()
            .text_sm()
            .child(self.title.clone())
    }
}

impl ToolbarEditor {
    fn new(workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t!("common.search")));
        cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.available = UniformListScrollHandle::new();
                cx.notify();
            }
        })
        .detach();
        // A toolbar button invokes its command without arguments.
        let registry = cx.global::<CommandRegistry>();
        let commands = std::iter::once(("|", t!("preferences.toolbar-separator")))
            .chain(
                birchpad_commands::COMMANDS
                    .iter()
                    .filter(|spec| registry.runs_bare(spec.id))
                    .map(|spec| (spec.id, command_title(spec.id))),
            )
            .collect();
        Self {
            workspace,
            draft: AppState::global(cx).settings.toolbar.clone(),
            revision: 0,
            filter,
            commands,
            available: UniformListScrollHandle::new(),
            current: ScrollHandle::new(),
            preview: ScrollHandle::new(),
            error: None,
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) -> bool {
        if self.draft.buttons == AppState::global(cx).settings.toolbar.buttons {
            return true;
        }
        let buttons = Value::from(self.draft.buttons.clone());
        if let Err(error) = super::set("toolbar.buttons", Some(buttons), cx) {
            self.error = Some(format!("{error:#}"));
            cx.notify();
            return false;
        }
        self.workspace
            .update(cx, |workspace, cx| workspace.refresh_views(cx))
            .ok();
        true
    }

    fn draft_changed(&mut self, reveal: Option<usize>, cx: &mut Context<Self>) {
        // Until repaint, a second click can still reach the old row at this index.
        self.revision = self.revision.wrapping_add(1);
        cx.notify();
        let Some(index) = reveal else { return };
        self.current.scroll_to_item(index);
        // Hidden entries and adjacent separators can make the preview shorter.
        if let Some(id) = self.draft.buttons.get(index)
            && let Some(position) = toolbar::items(&self.draft)
                .iter()
                .position(|item| matches!(item, Item::Button(command) if command == id.trim()))
        {
            self.preview.scroll_to_item(position);
        }
    }

    fn add_button(&mut self, id: &str, cx: &mut Context<Self>) {
        let buttons = &mut self.draft.buttons;
        if id != "|" && buttons.iter().any(|entry| entry.trim() == id) {
            return;
        }
        let index = buttons.len();
        buttons.push(id.to_owned());
        self.draft_changed(Some(index), cx);
    }

    fn move_button(&mut self, revision: usize, from: usize, to: usize, cx: &mut Context<Self>) {
        let buttons = &mut self.draft.buttons;
        if self.revision == revision && from != to && from < buttons.len() && to < buttons.len() {
            let entry = buttons.remove(from);
            buttons.insert(to, entry);
            self.draft_changed(Some(to), cx);
        }
    }

    fn render_available(&self, cx: &Context<Self>) -> gpui_kit::AnyElement {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let current: HashSet<_> = self.draft.buttons.iter().map(|id| id.trim()).collect();
        let shown: Vec<_> = self
            .commands
            .iter()
            .filter(|(id, title)| {
                (*id == "|" || !current.contains(id))
                    && (id.contains(&query) || title.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        if shown.is_empty() {
            return div()
                .p_2()
                .text_color(paint(ui().muted))
                .child(t!("preferences.toolbar-no-matches"))
                .into_any_element();
        }
        let editor = cx.entity().downgrade();
        uniform_list("toolbar-available", shown.len(), move |range, _, _| {
            range
                .map(|index| {
                    let (id, title) = &shown[index];
                    let id = *id;
                    let editor = editor.clone();
                    Button::new(("toolbar-add", index))
                        .debug_selector(move || format!("toolbar-add-{id}"))
                        .ghost()
                        .small()
                        .w_full()
                        .icon(IconName::Plus)
                        .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                        .tooltip(format!(
                            "{} · {title} ({id})",
                            t!("preferences.toolbar-add")
                        ))
                        .on_click(move |_, _, cx| {
                            editor.update(cx, |this, cx| this.add_button(id, cx)).ok();
                        })
                })
                .collect()
        })
        .track_scroll(&self.available)
        .flex_1()
        .into_any_element()
    }

    fn render_row(&self, index: usize, id: &str, cx: &Context<Self>) -> impl IntoElement {
        let title = if id == "|" {
            t!("preferences.toolbar-separator")
        } else {
            command_title(id)
        };
        let tooltip = format!("{title} ({id})");
        let revision = self.revision;
        let dragged = DraggedButton {
            revision,
            index,
            title: title.clone(),
        };
        div()
            .id(("toolbar-row", index))
            .debug_selector(move || format!("toolbar-row-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(26.))
            .pl_1()
            .pr_2()
            .cursor(CursorStyle::OpenHand)
            .hover(|style| style.bg(paint(ui().hovered)))
            .drag_over::<DraggedButton>(|style, _, _, _| style.bg(paint(ui().selected)))
            .on_drag(dragged, |button, _, _, cx| cx.new(|_| button.clone()))
            .on_drop(cx.listener(move |this, button: &DraggedButton, _, cx| {
                if button.revision == revision {
                    this.move_button(revision, button.index, index, cx);
                }
            }))
            .children(toolbar::icon(id).map(|svg| Icon::default().data(svg).small()))
            .child(
                div()
                    .id(("toolbar-title", index))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(title)
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
            )
            .child(
                Button::new(("toolbar-up", index))
                    .debug_selector(move || format!("toolbar-up-{index}"))
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronUp)
                    .tooltip(t!("preferences.workbench-tool-move-up"))
                    .disabled(index == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.move_button(revision, index, index.saturating_sub(1), cx)
                    })),
            )
            .child(
                Button::new(("toolbar-down", index))
                    .debug_selector(move || format!("toolbar-down-{index}"))
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronDown)
                    .tooltip(t!("preferences.workbench-tool-move-down"))
                    .disabled(index + 1 == self.draft.buttons.len())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.move_button(revision, index, index + 1, cx)
                    })),
            )
            .child(
                Button::new(("toolbar-remove", index))
                    .debug_selector(move || format!("toolbar-remove-{index}"))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(t!("common.remove"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.revision == revision {
                            this.draft.buttons.remove(index);
                            this.draft_changed(None, cx);
                        }
                    })),
            )
    }

    fn render_preview(&self) -> impl IntoElement {
        let items = toolbar::items(&self.draft);
        let size = self.draft.size;
        crate::workbench::group()
            .id("toolbar-preview")
            .debug_selector(|| "toolbar-preview".into())
            .flex()
            .items_center()
            .h(px(48.))
            .px_1()
            .gap_0p5()
            .overflow_x_scroll()
            .track_scroll(&self.preview)
            .when(items.is_empty(), |row| {
                row.child(t!("preferences.toolbar-empty"))
            })
            .children(items.into_iter().enumerate().map(|(index, item)| {
                match item {
                    Item::Separator => toolbar::separator(size).into_any_element(),
                    Item::Button(id) => {
                        toolbar::button(("preview-button", index).into(), &id, size)
                            .tab_stop(false)
                            .debug_selector(move || format!("toolbar-preview-{id}"))
                            .into_any_element()
                    }
                }
            }))
            .horizontal_scrollbar(&self.preview)
    }
}

impl Render for ToolbarEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self
            .draft
            .buttons
            .iter()
            .enumerate()
            .map(|(index, id)| self.render_row(index, id.trim(), cx));
        let column = || div().flex().flex_col().min_w_0().flex_1().gap_2();
        let height = (window.viewport_size().height - px(280.)).clamp(px(140.), px(310.));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .h(height)
                    .child(
                        column()
                            .child(t!("preferences.toolbar-available"))
                            .child(
                                div()
                                    .debug_selector(|| "toolbar-filter".into())
                                    // Searching must not confirm the dialog.
                                    .on_action(|_: &Enter, _, cx| cx.stop_propagation())
                                    .child(Input::new(&self.filter).small()),
                            )
                            .child(
                                crate::workbench::group()
                                    .flex()
                                    .flex_col()
                                    .min_h_0()
                                    .flex_1()
                                    .child(self.render_available(cx))
                                    .vertical_scrollbar(&self.available),
                            ),
                    )
                    .child(
                        column()
                            .child(t!("preferences.toolbar-buttons"))
                            .child(
                                div()
                                    .text_color(paint(ui().muted))
                                    .child(t!("preferences.toolbar-reorder")),
                            )
                            .child(
                                crate::workbench::group()
                                    .id("toolbar-current")
                                    .flex()
                                    .flex_col()
                                    .min_h_0()
                                    .flex_1()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.current)
                                    .children(rows)
                                    .vertical_scrollbar(&self.current),
                            ),
                    ),
            )
            .child(t!("preferences.preview"))
            .child(self.render_preview())
            .children(self.error.as_ref().map(|error| {
                div()
                    .debug_selector(|| "toolbar-error".into())
                    .text_color(paint(ui().error))
                    .child(error.clone())
            }))
    }
}
