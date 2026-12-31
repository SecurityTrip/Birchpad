//! Side panels, docked as in Notepad++: Folder as Workspace, the project panels, Document
//! List, Clipboard History and the Character Panel on the left; Function List and Document Map
//! on the right.
//!
//! Each side is a dock beside the documents, with a splitter. A dock with several open panels
//! shows them as tabs; the close button closes the panel shown. The View and Edit menus open
//! and close each panel, with a check mark on those open. Document Map is embedded in the
//! active text pane, not a dock tab. Open panels are remembered in `state.toml`.

mod commits;
pub mod folder_workspace;
// Open Containing Folder > Terminal; tests only note it (`file_commands::Shell`).
#[cfg_attr(feature = "test-support", allow(unused_imports))]
pub use folder_workspace::open_terminal;
pub mod plugin_panel;
pub mod project;

use std::collections::HashMap;

use anyhow::{Result, bail};
use birchpad_commands::Invocation;
use birchpad_ui::ui_size;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{IconName, Sizable, h_resizable, resizable_panel};
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Context, Entity, Pixels, Window, div, prelude::*, px,
};
use serde::Deserialize;

use crate::app_state::AppState;
use crate::commands::{CommandRegistry, Register as _};
use crate::editor::widgets::{BarColors, Line, bar};
use crate::workspace::Workspace;

pub use birchpad_panels::{
    CharacterPanel, ClipboardHistory, CsvViewer, DocumentList, DocumentMap, FollowView,
    FunctionList, JsonViewer, character_panel, clipboard_history, document_list, document_map,
    function_list, json_viewer,
};
pub use folder_workspace::FolderWorkspace;
pub use plugin_panel::PluginPanel;
pub use project::ProjectPanel;

/// The project panels, as Notepad++'s Project Panel 1 to 3.
pub const PROJECT_PANELS: u8 = 3;

/// A side of the documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// A panel that docks beside the documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelKind {
    FolderWorkspace,
    /// Project Panel 1, 2 or 3.
    Project(u8),
    DocumentList,
    ClipboardHistory,
    CharacterPanel,
    FunctionList,
    DocumentMap,
    /// What a plugin or a script shows.
    PluginPanel,
    /// Plugins > JSON Viewer's tree.
    JsonViewer,
    CsvViewer,
    Commits,
}

impl PanelKind {
    pub const ALL: [Self; 13] = [
        Self::FolderWorkspace,
        Self::Project(1),
        Self::Project(2),
        Self::Project(3),
        Self::DocumentList,
        Self::ClipboardHistory,
        Self::CharacterPanel,
        Self::FunctionList,
        Self::DocumentMap,
        Self::PluginPanel,
        Self::JsonViewer,
        Self::CsvViewer,
        Self::Commits,
    ];

    /// The name kept in `state.toml`.
    pub fn id(self) -> &'static str {
        match self {
            Self::FolderWorkspace => "folder-as-workspace",
            Self::Project(1) => "project-1",
            Self::Project(2) => "project-2",
            Self::Project(_) => "project-3",
            Self::DocumentList => "document-list",
            Self::ClipboardHistory => "clipboard-history",
            Self::CharacterPanel => "character-panel",
            Self::FunctionList => "function-list",
            Self::DocumentMap => "document-map",
            Self::PluginPanel => "plugin-panel",
            Self::JsonViewer => "json-viewer",
            Self::CsvViewer => "csv-viewer",
            Self::Commits => "commits",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::FolderWorkspace => "Folder as Workspace",
            Self::Project(1) => "Project Panel 1",
            Self::Project(2) => "Project Panel 2",
            Self::Project(_) => "Project Panel 3",
            Self::DocumentList => "Document List",
            Self::ClipboardHistory => "Clipboard History",
            Self::CharacterPanel => "Character Panel",
            Self::FunctionList => "Function List",
            Self::DocumentMap => "Document Map",
            Self::PluginPanel => "Plugin Panel",
            Self::JsonViewer => "JSON Viewer",
            Self::CsvViewer => "CSV Viewer",
            Self::Commits => "Commits",
        }
    }

    pub fn side(self) -> Side {
        match self {
            Self::FunctionList
            | Self::DocumentMap
            | Self::PluginPanel
            | Self::JsonViewer
            | Self::CsvViewer => Side::Right,
            _ => Side::Left,
        }
    }

    /// The title in the interface's language: `panel.<id>`.
    pub fn translated_title(self) -> String {
        crate::i18n::get_or(&format!("panel.{}", self.id()), self.title())
    }

    /// The id of the command that opens and closes the panel.
    fn command(self) -> &'static str {
        match self {
            Self::FolderWorkspace => "panel.folder-as-workspace",
            Self::Project(_) => "panel.project",
            Self::DocumentList => "panel.document-list",
            Self::ClipboardHistory => "panel.clipboard-history",
            Self::CharacterPanel => "panel.character-panel",
            Self::FunctionList => "panel.function-list",
            Self::DocumentMap => "panel.document-map",
            Self::PluginPanel => "panel.plugin",
            Self::JsonViewer => "panel.json-viewer",
            Self::CsvViewer => "panel.csv-viewer",
            Self::Commits => "panel.commits",
        }
    }

    /// The command that opens and closes the panel.
    pub fn invocation(self) -> Invocation {
        match self {
            Self::Project(panel) => {
                Invocation::with_args(self.command(), serde_json::json!({ "panel": panel }))
            }
            _ => Invocation::new(self.command()),
        }
    }

    /// The panel `invocation` opens and closes, if it is one of their commands.
    pub fn of_invocation(invocation: &Invocation) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.invocation() == *invocation)
    }
}

/// `{ "panel": 1..3 }`.
#[derive(Deserialize)]
struct ProjectArgs {
    panel: u8,
}

pub fn register_commands(registry: &mut CommandRegistry) {
    for kind in PanelKind::ALL {
        if let PanelKind::Project(_) = kind {
            continue;
        }
        registry.workspace(kind.command(), move |this, (), window, cx| {
            this.toggle_panel(kind, window, cx);
            Ok(())
        });
    }
    registry.workspace("file.open-folder-as-workspace", |this, (), window, cx| {
        this.open_folder_as_workspace(window, cx);
        Ok(())
    });
    registry.workspace("panel.project", |this, args: ProjectArgs, window, cx| {
        let kind = project_panel(args.panel)?;
        this.toggle_panel(kind, window, cx);
        Ok(())
    });
}

pub fn project_panel(panel: u8) -> Result<PanelKind> {
    if !(1..=PROJECT_PANELS).contains(&panel) {
        bail!(
            "{}",
            t!(
                "panels.there-is-no-project-panel-they-are-numbered-1-to",
                panel = panel,
                PROJECT_PANELS = PROJECT_PANELS
            )
        );
    }
    Ok(PanelKind::Project(panel))
}

/// The open panels and the dock each is shown in.
#[derive(Default)]
pub struct Docks {
    /// Open panels, in the order they were opened.
    pub open: Vec<PanelKind>,
    /// The panel each side shows (left, right).
    shown: [Option<PanelKind>; 2],
    pub(crate) views: HashMap<PanelKind, AnyView>,
    widths: [Option<u16>; 2],
    pub(crate) document_map_marks: Option<Entity<birchpad_panels::DocumentMapMarks>>,
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

const DOCK_DEFAULT: u16 = 300;
// Leave room for the filter, toolbar buttons and translated labels in a side panel.
const DOCK_MIN: u16 = 200;
const DOCK_MAX: u16 = 1200;

fn dock_width(width: Pixels) -> u16 {
    f32::from(width).round().clamp(0., f32::from(DOCK_MAX)) as u16
}

impl Docks {
    pub fn is_open(&self, kind: PanelKind) -> bool {
        self.open.contains(&kind)
    }

    /// The dock tabs of `side`, in the order they were opened.
    pub fn on_side(&self, side: Side) -> Vec<PanelKind> {
        self.open
            .iter()
            .copied()
            .filter(|kind| *kind != PanelKind::DocumentMap && kind.side() == side)
            .collect()
    }

    pub fn shown(&self, side: Side) -> Option<PanelKind> {
        self.shown[side_index(side)]
    }

    pub fn view(&self, kind: PanelKind) -> Option<&AnyView> {
        self.views.get(&kind)
    }
}

impl Workspace {
    /// The View and Edit menu commands: opens the panel, or closes it if it is open.
    pub fn toggle_panel(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.docks.is_open(kind) {
            self.close_panel(kind, cx);
        } else {
            self.open_panel(kind, window, cx);
        }
    }

    /// Opens `kind`, or brings it forward in its dock.
    pub fn open_panel(&mut self, kind: PanelKind, window: &mut Window, cx: &mut Context<Self>) {
        if !self.docks.views.contains_key(&kind) {
            let view = self.new_panel(kind, window, cx);
            self.docks.views.insert(kind, view);
            if kind == PanelKind::DocumentMap {
                let host = std::rc::Rc::new(WindowHost(cx.entity().downgrade()));
                self.docks.document_map_marks =
                    Some(cx.new(|cx| birchpad_panels::DocumentMapMarks::new(host, cx)));
            }
        }
        if !self.docks.is_open(kind) {
            self.docks.open.push(kind);
        }
        if kind != PanelKind::DocumentMap {
            self.docks.shown[side_index(kind.side())] = Some(kind);
        }
        self.panels_changed(cx);
        if kind == PanelKind::Commits {
            self.refresh_commits(cx);
        }
    }

    pub fn close_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        if !self.docks.is_open(kind) {
            return;
        }
        self.docks.open.retain(|open| *open != kind);
        if kind == PanelKind::DocumentMap {
            // Drop ephemeral pointer/preview state rather than restoring an old hover on open.
            self.docks.views.remove(&kind);
            self.docks.document_map_marks = None;
            self.panels_changed(cx);
            return;
        }
        let side = kind.side();
        if self.docks.shown(side) == Some(kind) {
            // The panel opened last on that side takes its place.
            self.docks.shown[side_index(side)] = self.docks.on_side(side).last().copied();
        }
        self.panels_changed(cx);
    }

    /// Shows `kind` in its dock: a click on its tab.
    pub fn show_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        if kind != PanelKind::DocumentMap && self.docks.is_open(kind) {
            self.docks.shown[side_index(kind.side())] = Some(kind);
            if kind == PanelKind::Commits {
                self.refresh_commits(cx);
            }
            cx.notify();
        }
    }

    fn panels_changed(&mut self, cx: &mut Context<Self>) {
        let open: Vec<String> = self
            .docks
            .open
            .iter()
            .map(|kind| kind.id().to_owned())
            .collect();
        if remembers_panels(cx) {
            AppState::update_state(cx, |state, _| state.panels.open = open);
        }
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Opens the panels that were open when Birchpad last quit.
    pub fn restore_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !remembers_panels(cx) {
            return;
        }
        let state = &AppState::global(cx).state.panels;
        self.docks.widths = [state.left_width, state.right_width].map(|width| {
            // Older releases allowed 120 px. Keep the closest usable width on restore.
            width
                .filter(|width| (120..=DOCK_MAX).contains(width))
                .map(|width| width.max(DOCK_MIN))
        });
        let ids = state.open.clone();
        for kind in ids.iter().filter_map(|id| PanelKind::from_id(id)) {
            self.open_panel(kind, window, cx);
        }
    }

    fn new_panel(
        &mut self,
        kind: PanelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyView {
        let workspace = cx.entity().downgrade();
        let host: std::rc::Rc<dyn birchpad_panels::Host> =
            std::rc::Rc::new(WindowHost(workspace.clone()));
        match kind {
            PanelKind::DocumentList => cx.new(|cx| DocumentList::new(host, window, cx)).into(),
            PanelKind::FunctionList => cx.new(|cx| FunctionList::new(host, window, cx)).into(),
            PanelKind::DocumentMap => cx.new(|cx| DocumentMap::new(host, window, cx)).into(),
            PanelKind::FolderWorkspace => cx
                .new(|cx| FolderWorkspace::new(workspace, window, cx))
                .into(),
            PanelKind::ClipboardHistory => {
                cx.new(|cx| ClipboardHistory::new(host, window, cx)).into()
            }
            PanelKind::CharacterPanel => cx.new(|cx| CharacterPanel::new(host, window, cx)).into(),
            PanelKind::PluginPanel => cx.new(|cx| PluginPanel::new(workspace, window, cx)).into(),
            PanelKind::JsonViewer => cx.new(|cx| JsonViewer::new(host, window, cx)).into(),
            PanelKind::CsvViewer => cx.new(|cx| CsvViewer::new(host, cx)).into(),
            PanelKind::Commits => cx
                .new(|cx| commits::CommitPanel::new(workspace, window, cx))
                .into(),
            PanelKind::Project(panel) => cx
                .new(|cx| ProjectPanel::new(panel, workspace, window, cx))
                .into(),
        }
    }

    /// The documents and search results, with the docks on either side.
    pub fn render_with_docks(
        &self,
        center: AnyElement,
        workbench: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let left = self.render_dock(Side::Left, workbench, cx);
        let right = self.render_dock(Side::Right, workbench, cx);
        let shown = [left.is_some(), right.is_some()];
        if shown == [false, false] {
            return center;
        }
        // Leave a usable editor on small screens, without replacing the saved widths.
        let fraction = if shown == [true, true] { 0.4 } else { 0.7 };
        let maximum = dock_width(window.viewport_size().width * fraction).max(1);
        let minimum = DOCK_MIN.min(maximum);
        let wide = [Side::Left, Side::Right]
            .map(|side| workbench && self.docks.shown(side) == Some(PanelKind::CharacterPanel));
        let preferred = [0, 1].map(|i| {
            // Scale the defaults. A width the user chose stays in logical pixels.
            let width = match (workbench, wide[i]) {
                (true, true) => 312.,
                (true, false) => 236.,
                (false, _) => f32::from(DOCK_DEFAULT),
            };
            // Compare drags against the same minimum the splitter uses. At 80% zoom
            // a 236 px default would otherwise look like a manual resize to 200 px.
            self.docks.widths[i].unwrap_or_else(|| {
                dock_width(ui_size(width).to_pixels(window.rem_size())).max(DOCK_MIN)
            })
        });
        let fitted = preferred.map(|width| width.min(maximum));
        // On a very narrow window, discard the splitter's compressed measurement when
        // there is room again, so the owner's preferred width is used as the basis.
        let constrained =
            [0, 1].map(|i| (shown[i] && fitted[i] != preferred[i]).then_some(fitted[i]));
        let id = format!(
            "docks-{shown:?}-{constrained:?}-{workbench}-{wide:?}-{}",
            window.rem_size()
        );
        let dock = |element: AnyElement, i: usize| {
            resizable_panel()
                .size(px(f32::from(fitted[i])))
                .fixed()
                .size_range(px(f32::from(minimum))..px(f32::from(maximum)))
                .child(element)
        };
        h_resizable(id)
            .when_some(left, |group, left| group.child(dock(left, 0)))
            .child(resizable_panel().child(center))
            .when_some(right, |group, right| group.child(dock(right, 1)))
            .on_resize(
                cx.listener(move |this, state: &Entity<ResizableState>, _, cx| {
                    let sizes = state.read(cx).sizes();
                    let indices = [
                        shown[0].then_some(0),
                        shown[1].then_some(sizes.len().saturating_sub(1)),
                    ];
                    let mut widths = this.docks.widths;
                    for (i, index) in indices.into_iter().enumerate() {
                        if let Some(size) = index.and_then(|index| sizes.get(index)).copied() {
                            let width = dock_width(size);
                            if width != fitted[i] && (DOCK_MIN..=DOCK_MAX).contains(&width) {
                                widths[i] = Some(width);
                            }
                        }
                    }
                    if widths != this.docks.widths {
                        this.docks.widths = widths;
                        if remembers_panels(cx) {
                            AppState::update_state(cx, |state, _| {
                                [state.panels.left_width, state.panels.right_width] = widths;
                            });
                        }
                        cx.notify();
                    }
                }),
            )
            .into_any_element()
    }

    fn render_dock(
        &self,
        side: Side,
        workbench: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.docks.shown(side)?;
        let view = self.docks.view(shown)?.clone();
        let open = self.docks.on_side(side);
        let header = if open.len() > 1 {
            let selected = open.iter().position(|kind| *kind == shown).unwrap_or(0);
            let kinds = open.clone();
            TabBar::new(("dock-tabs", side_index(side)))
                .small()
                .underline()
                .selected_index(selected)
                .on_click(cx.listener(move |this, index: &usize, _, cx| {
                    if let Some(kind) = kinds.get(*index) {
                        this.show_panel(*kind, cx);
                    }
                }))
                .children(
                    open.iter()
                        .map(|kind| Tab::new().label(kind.translated_title())),
                )
                .into_any_element()
        } else {
            div()
                .px_2()
                .flex_1()
                .child(shown.translated_title())
                .into_any_element()
        };
        let close = Button::new(("close-panel", side_index(side)))
            .small()
            .ghost()
            .icon(IconName::Close)
            .on_click(cx.listener(move |this, _, _, cx| this.close_panel(shown, cx)));
        let border = crate::theme::paint(crate::theme::ui().border);
        let frame = if workbench {
            crate::workbench::surface()
                .debug_selector(move || format!("workbench-dock-{}", side_index(side)))
        } else {
            let frame = match side {
                Side::Left => div().border_r_1().border_color(border),
                Side::Right => div().border_l_1().border_color(border),
            };
            frame.debug_selector(move || format!("dock-{}", side_index(side)))
        };
        let dock = frame
            .id(("dock", side_index(side)))
            .size_full()
            .flex()
            .flex_col()
            .bg(crate::theme::paint(crate::theme::ui().background))
            .text_size(ui_size(13.))
            .child(
                bar(BarColors::surface(), Line::Under)
                    .h(ui_size(30.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .pl_1()
                            .overflow_hidden()
                            .child(header),
                    )
                    .child(close),
            )
            .child(div().flex_1().min_h(px(0.)).child(view));
        Some(if workbench {
            let margin = div().size_full();
            let margin = match side {
                Side::Left => margin.pr(crate::workbench::GAP),
                Side::Right => margin.pl(crate::workbench::GAP),
            };
            margin.child(dock).into_any_element()
        } else {
            dock.into_any_element()
        })
    }
}

impl Workspace {
    /// Adds `folder` to Folder as Workspace, opening the panel.
    pub fn add_workspace_folder(
        &mut self,
        folder: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_panel(PanelKind::FolderWorkspace, window, cx);
        if let Some(panel) = self
            .docks
            .view(PanelKind::FolderWorkspace)
            .and_then(|view| view.clone().downcast::<FolderWorkspace>().ok())
        {
            panel.update(cx, |panel, cx| panel.add_root(folder.to_owned(), cx));
        }
    }

    /// Puts `text` into the active document as a paste would, and goes back to the text
    /// (Clipboard History, Character Panel).
    pub fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let invocation =
            Invocation::with_args("edit.insert-text", serde_json::json!({ "text": text }));
        self.run(&invocation, window, cx);
        if let Some(view) = self.active_view(cx) {
            let focus = view.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        }
    }

    /// File > Open Folder as Workspace...: the folder dialog.
    fn open_folder_as_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.default_directory(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(folder) = crate::path_dialog::ask_folder(start, cx).await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.add_workspace_folder(&folder, window, cx);
            })
            .ok();
        })
        .detach();
    }
}

/// Whether a panel's menu item shows a check mark.
pub fn is_checked(docks: &Docks, invocation: &Invocation) -> Option<bool> {
    PanelKind::of_invocation(invocation).map(|kind| docks.is_open(kind))
}

/// Without a session (`-nosession`), panels are remembered only if Preferences >
/// Multi-Instance says so.
fn remembers_panels(cx: &gpui_kit::App) -> bool {
    let app = AppState::global(cx);
    !app.no_session || app.settings.instances.nosession_panels
}

/// The window as the panels of `birchpad-panels` see it.
struct WindowHost(gpui_kit::WeakEntity<Workspace>);

impl birchpad_panels::Host for WindowHost {
    fn view_saved_csv(&self, window: &mut Window, cx: &mut gpui_kit::App) {
        self.0
            .update(cx, |workspace, cx| {
                workspace.run(&Invocation::new("file.view-saved-csv"), window, cx);
            })
            .ok();
    }

    fn diagnostic_message(
        &self,
        buffer: gpui_kit::EntityId,
        at: usize,
        level: birchpad_editor::DiagnosticLevel,
        cx: &gpui_kit::App,
    ) -> Option<String> {
        crate::language_servers::diagnostics(buffer, cx)
            .into_iter()
            .find(|diagnostic| diagnostic.level == level && diagnostic.range.start == at)
            .map(|diagnostic| diagnostic.message)
    }

    fn active_view(
        &self,
        cx: &gpui_kit::App,
    ) -> Option<gpui_kit::Entity<crate::editor::EditorView>> {
        self.0.upgrade()?.read(cx).active_view(cx)
    }

    fn peeked(&self, cx: &gpui_kit::App) -> Option<gpui_kit::Entity<crate::editor::EditorView>> {
        self.0.upgrade()?.read(cx).peeked.as_ref()?.upgrade()
    }

    fn views(
        &self,
        cx: &gpui_kit::App,
    ) -> Vec<(gpui_kit::Entity<crate::editor::EditorView>, bool)> {
        let Some(workspace) = self.0.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let split = workspace.is_split(cx);
        workspace
            .all_views(cx)
            .into_iter()
            .map(|view| {
                let second = split && workspace.pane_of(&view, cx) == Some(1);
                (view, second)
            })
            .collect()
    }

    fn activate(
        &self,
        view: &gpui_kit::Entity<crate::editor::EditorView>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        self.0
            .update(cx, |workspace, cx| {
                workspace.activate_view(view, window, cx)
            })
            .ok();
    }

    fn close(
        &self,
        view: &gpui_kit::Entity<crate::editor::EditorView>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        self.0
            .update(cx, |workspace, cx| {
                workspace
                    .close_with_confirmation(vec![view.clone()], window, cx)
                    .detach();
            })
            .ok();
    }

    fn insert_text(&self, text: &str, window: &mut Window, cx: &mut gpui_kit::App) {
        self.0
            .update(cx, |workspace, cx| workspace.insert_text(text, window, cx))
            .ok();
    }
}
