//! The toolbar under the menus, as Notepad++'s: a button for each command of
//! `toolbar.buttons`, with its title as tooltip, pressed while its switch is on (word wrap, a
//! panel, synchronized scrolling...) and disabled when the command is. Small or large icons
//! (`toolbar.size`); hidden with `toolbar.show = false`. The icons are Lucide's (ISC license,
//! `assets/toolbar/LICENSE`); a command without one shows its title.

use birchpad_commands::Invocation;
use birchpad_config::{ToolbarSettings, ToolbarSize};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable as _, Size};
use gpui_kit::{AnyElement, Context, Div, ElementId, div, prelude::*, px, rems};

use crate::commands::CommandRegistry;
use crate::editor::widgets::{BarColors, Line, bar};
use crate::theme::{paint, ui};
use crate::workspace::Workspace;

/// The icon of each command that has one.
pub const ICONS: &[(&str, &[u8])] = &[
    (
        "file.new",
        include_bytes!("../assets/toolbar/file-plus.svg"),
    ),
    (
        "file.open",
        include_bytes!("../assets/toolbar/folder-open.svg"),
    ),
    ("file.save", include_bytes!("../assets/toolbar/save.svg")),
    (
        "file.save-all",
        include_bytes!("../assets/toolbar/save-all.svg"),
    ),
    ("file.close", include_bytes!("../assets/toolbar/file-x.svg")),
    (
        "file.close-all",
        include_bytes!("../assets/toolbar/copy-x.svg"),
    ),
    (
        "file.print",
        include_bytes!("../assets/toolbar/printer.svg"),
    ),
    ("edit.cut", include_bytes!("../assets/toolbar/scissors.svg")),
    ("edit.copy", include_bytes!("../assets/toolbar/copy.svg")),
    (
        "edit.paste",
        include_bytes!("../assets/toolbar/clipboard-paste.svg"),
    ),
    ("edit.undo", include_bytes!("../assets/toolbar/undo-2.svg")),
    ("edit.redo", include_bytes!("../assets/toolbar/redo-2.svg")),
    (
        "search.find",
        include_bytes!("../assets/toolbar/search.svg"),
    ),
    (
        "search.replace",
        include_bytes!("../assets/toolbar/replace.svg"),
    ),
    (
        "view.zoom-in",
        include_bytes!("../assets/toolbar/zoom-in.svg"),
    ),
    (
        "view.zoom-out",
        include_bytes!("../assets/toolbar/zoom-out.svg"),
    ),
    (
        "view.sync-vertical-scroll",
        include_bytes!("../assets/toolbar/arrow-down-up.svg"),
    ),
    (
        "view.sync-horizontal-scroll",
        include_bytes!("../assets/toolbar/arrow-left-right.svg"),
    ),
    (
        "view.word-wrap",
        include_bytes!("../assets/toolbar/text-wrap.svg"),
    ),
    (
        "view.show-all-characters",
        include_bytes!("../assets/toolbar/pilcrow.svg"),
    ),
    (
        "view.indent-guides",
        include_bytes!("../assets/toolbar/list-indent-increase.svg"),
    ),
    (
        "panel.document-map",
        include_bytes!("../assets/toolbar/map.svg"),
    ),
    (
        "panel.document-list",
        include_bytes!("../assets/toolbar/list.svg"),
    ),
    (
        "panel.function-list",
        include_bytes!("../assets/toolbar/list-tree.svg"),
    ),
    (
        "panel.folder-as-workspace",
        include_bytes!("../assets/toolbar/folder-tree.svg"),
    ),
    (
        "view.monitoring",
        include_bytes!("../assets/toolbar/scan-eye.svg"),
    ),
    (
        "macro.start-recording",
        include_bytes!("../assets/toolbar/circle-dot.svg"),
    ),
    (
        "macro.stop-recording",
        include_bytes!("../assets/toolbar/square.svg"),
    ),
    (
        "macro.playback",
        include_bytes!("../assets/toolbar/play.svg"),
    ),
    (
        "macro.run-multiple",
        include_bytes!("../assets/toolbar/repeat.svg"),
    ),
    ("macro.save", include_bytes!("../assets/toolbar/disc.svg")),
];

/// The icon of `command`, if it has one.
pub fn icon(command: &str) -> Option<&'static [u8]> {
    ICONS
        .iter()
        .find(|(id, _)| *id == command)
        .map(|(_, svg)| *svg)
}

/// What the toolbar shows: a button for a command, or a separator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Button(String),
    Separator,
}

/// The items of `settings.buttons` that can show: commands the catalog knows, separators not
/// at either end nor two in a row.
pub fn items(settings: &ToolbarSettings) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for entry in &settings.buttons {
        let entry = entry.trim();
        if entry == "|" {
            if matches!(items.last(), Some(Item::Button(_))) {
                items.push(Item::Separator);
            }
        } else if birchpad_commands::find(entry).is_some() {
            items.push(Item::Button(entry.to_owned()));
        }
    }
    if items.last() == Some(&Item::Separator) {
        items.pop();
    }
    items
}

/// The same icon or label in the toolbar and its preview.
pub(crate) fn button(id: ElementId, command: &str, size: ToolbarSize) -> Button {
    let title = crate::menus::command_title(command);
    let button = Button::new(id)
        .ghost()
        .with_size(match size {
            ToolbarSize::Small => Size::Small,
            ToolbarSize::Large => Size::Medium,
        })
        .tooltip(title.clone());
    match icon(command) {
        Some(svg) => button.icon(Icon::default().data(svg)),
        None => button.label(title),
    }
}

pub(crate) fn separator(size: ToolbarSize) -> Div {
    div()
        .debug_selector(|| "toolbar-separator".into())
        .flex_none()
        .mx_1()
        .w(px(1.))
        .h(rems(if size == ToolbarSize::Large { 1.5 } else { 1. }))
        .bg(paint(ui().border))
}

impl Workspace {
    /// The toolbar, or nothing when it is hidden or has no buttons.
    pub fn render_toolbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let settings = &crate::app_state::AppState::global(cx).settings.toolbar;
        if !settings.show {
            return None;
        }
        let items = items(settings);
        if items.is_empty() {
            return None;
        }
        let registry = cx.global::<CommandRegistry>();
        let buttons = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| match item {
                Item::Separator => separator(settings.size).into_any_element(),
                Item::Button(id) => {
                    let selector = format!("toolbar-{id}");
                    button(("toolbar", index).into(), &id, settings.size)
                        .selected(self.toolbar_checked.contains(&id))
                        .disabled(self.log_blocks(&id, cx) || !registry.is_enabled(&id, cx))
                        .debug_selector(move || selector.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(&Invocation::new(&id), window, cx);
                        }))
                        .into_any_element()
                }
            });
        // One row even in a narrow window. GPUI maps a vertical wheel onto the
        // single scroll axis. Keep the draggable track clear of the buttons.
        let track = px(6.);
        let row = div()
            .id("toolbar-buttons")
            .w_full()
            .flex()
            .items_center()
            .gap_0p5()
            .px_1()
            .pt_0p5()
            .pb(track)
            .when(crate::workbench::enabled(cx), |row| row.px_2())
            .overflow_x_scroll()
            .track_scroll(&self.toolbar_scroll)
            .children(buttons);
        // Reveal focused buttons when navigating the row with Tab.
        let row = Scrollbar::bind_scroll_parent(
            row,
            std::rc::Rc::new(self.toolbar_scroll.clone()),
            ScrollbarAxis::Horizontal,
        );
        let scroll = Scrollbar::horizontal(&self.toolbar_scroll)
            .id("toolbar-scrollbar")
            .mode(ScrollbarMode::Always)
            .styles(|styles| {
                styles
                    .track(|style| style.width(track))
                    .thumb(|style| style.width(px(4.)).inset(px(1.)))
            })
            .viewport_from_layout();
        Some(
            bar(BarColors::surface(), Line::Under)
                .id("toolbar")
                .debug_selector(|| "toolbar".into())
                .relative()
                .w_full()
                .child(row)
                .child(div().absolute().inset_0().child(scroll))
                .into_any_element(),
        )
    }
}
