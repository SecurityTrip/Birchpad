//! Tools > Compare > Compare Files: a read-only diff with separate on-disk inputs, no editor tabs.

mod model;

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    App, AppContext as _, Context, Entity, ExternalPaths, FontWeight, HighlightStyle,
    ListAlignment, ListState, SharedString, StyledText, Subscription, Window, div, list,
    prelude::*, px,
};

use crate::app_state::AppState;
use crate::theme::{editor, paint, ui};

use self::model::Diff;

const MAX_FILES: usize = 512;
use model::MAX_PANES;
const PICK_NAMES: [&str; MAX_PANES] = [
    "compare-select-left",
    "compare-select-right",
    "compare-select-third",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkMode {
    Whole,
    Inline,
}

#[derive(Clone)]
struct FileOption {
    id: usize,
    name: SharedString,
    directory: SharedString,
    search: String,
}

impl SelectItem for FileOption {
    type Value = usize;

    fn title(&self) -> SharedString {
        self.name.clone()
    }
    fn value(&self) -> &usize {
        &self.id
    }

    fn matches(&self, query: &str) -> bool {
        self.search.contains(&query.to_lowercase())
    }

    fn display_title(&self) -> Option<gpui_kit::AnyElement> {
        Some(
            div()
                .min_w_0()
                .truncate()
                .child(self.name.clone())
                .into_any_element(),
        )
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(div().truncate().child(self.name.clone()))
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(paint(ui().muted))
                    .child(self.directory.clone()),
            )
    }
}

type FileSelector = SelectState<SearchableVec<FileOption>>;

pub(super) fn open(window: &mut Window, cx: &mut App) -> Entity<FileComparison> {
    let compare = cx.new(|cx| FileComparison::new(window, cx));
    let body = compare.clone();
    birchpad_ui::open_dialog(window, cx, move |dialog, window, _| {
        dialog
            .title(t!("file-comparison.title"))
            .w((window.viewport_size().width * 0.94).min(px(1500.)))
            .child(body.clone())
    });
    compare
}

pub(super) fn open_pair(first: PathBuf, second: PathBuf, window: &mut Window, cx: &mut App) {
    open(window, cx).update(cx, |comparison, cx| {
        comparison.accept_paths(vec![first, second], true, window, cx);
    });
}

enum Status {
    Choosing,
    Comparing,
    Cancelled,
    Failed(String),
    Shown(Rc<Diff>),
}

struct FileInput {
    path: PathBuf,
    canonical: PathBuf,
}

pub(super) struct FileComparison {
    files: Vec<FileInput>,
    panes: Vec<Option<usize>>,
    selectors: Vec<Entity<FileSelector>>,
    select_events: Vec<Subscription>,
    mode: MarkMode,
    status: Status,
    revision: Arc<AtomicUsize>,
    rows: ListState,
    change: usize,
}

impl Drop for FileComparison {
    fn drop(&mut self) {
        self.revision.fetch_add(1, Ordering::Relaxed);
    }
}

impl Default for FileComparison {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            panes: vec![None, None],
            selectors: Vec::new(),
            select_events: Vec::new(),
            mode: MarkMode::Inline,
            status: Status::Choosing,
            revision: Arc::default(),
            rows: ListState::new(0, ListAlignment::Top, px(120.)),
            change: 0,
        }
    }
}

fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl FileComparison {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut state = Self::default();
        for pane in 0..MAX_PANES {
            let select = cx.new(|cx| {
                SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true)
            });
            state.select_events.push(cx.subscribe_in(
                &select,
                window,
                move |this, _, event, window, cx| {
                    let SelectEvent::Confirm(Some(file)) = *event else {
                        return;
                    };
                    if this.choose(pane, file) {
                        this.sync_selectors(window, cx);
                        this.refresh(window, cx);
                    }
                },
            ));
            state.selectors.push(select);
        }
        state
    }

    fn available_to(&self, pane: usize, file: usize) -> bool {
        self.panes
            .iter()
            .enumerate()
            .all(|(other, chosen)| other == pane || *chosen != Some(file))
    }

    fn choose(&mut self, pane: usize, file: usize) -> bool {
        if self
            .panes
            .get(pane)
            .is_none_or(|selected| *selected == Some(file))
            || self.files.get(file).is_none()
            || !self.available_to(pane, file)
        {
            return false;
        }
        self.panes[pane] = Some(file);
        true
    }

    fn sync_selectors(&self, window: &mut Window, cx: &mut App) {
        for (pane, current) in self.panes.iter().enumerate() {
            let options: Vec<_> = self
                .files
                .iter()
                .enumerate()
                .filter(|(file, _)| self.available_to(pane, *file))
                .map(|(id, file)| FileOption {
                    id,
                    name: label(&file.path).into(),
                    directory: file
                        .path
                        .parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                        .into(),
                    search: file.path.to_string_lossy().to_lowercase(),
                })
                .collect();
            self.selectors[pane].update(cx, |state, cx| {
                state.set_items(SearchableVec::new(options), window, cx);
                if let Some(selected) = current {
                    state.set_selected_value(selected, window, cx);
                } else {
                    state.set_selected_index(None, window, cx);
                }
            });
        }
    }

    fn open_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .files
            .last()
            .and_then(|file| file.path.parent())
            .unwrap_or(Path::new("."))
            .to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = crate::path_dialog::ask_open_files_named(
                directory,
                t!("file-comparison.add-files").into(),
                cx,
            )
            .await
            else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.accept(paths, window, cx))
                .ok();
        })
        .detach();
    }

    fn accept(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.accept_paths(paths, false, window, cx);
    }

    fn accept_paths(
        &mut self,
        paths: Vec<PathBuf>,
        require_pair: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.len() > MAX_FILES {
            crate::workspace::report_error(
                &anyhow::anyhow!("{}", t!("file-comparison.file-limit", limit = MAX_FILES)),
                window,
                cx,
            );
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let inputs = cx
                .background_spawn(async move {
                    paths
                        .into_iter()
                        .map(|path| {
                            let canonical = model::validated_path(&path)?;
                            Ok::<_, anyhow::Error>(FileInput { path, canonical })
                        })
                        .collect::<Result<Vec<_>, _>>()
                        .and_then(|inputs| {
                            if require_pair
                                && let [first, second] = inputs.as_slice()
                                && first.canonical == second.canonical
                            {
                                anyhow::bail!(
                                    "{}",
                                    t!("compare.a-document-is-the-same-as-itself-open-another-on")
                                );
                            }
                            Ok(inputs)
                        })
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let previous = this.panes.clone();
                match inputs.and_then(|inputs| this.apply_inputs(inputs)) {
                    Ok(true) => {
                        this.sync_selectors(window, cx);
                        if this.panes != previous {
                            this.refresh(window, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Ok(false) => {}
                    Err(error) => crate::workspace::report_error(&error, window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_inputs(&mut self, inputs: Vec<FileInput>) -> anyhow::Result<bool> {
        let mut known = self
            .files
            .iter()
            .map(|file| file.canonical.clone())
            .collect::<std::collections::HashSet<_>>();
        let mut unique = inputs
            .into_iter()
            .filter(|file| known.insert(file.canonical.clone()))
            .collect::<Vec<_>>();
        if unique.is_empty() {
            return Ok(false);
        }
        if self.files.len() + unique.len() > MAX_FILES {
            anyhow::bail!("{}", t!("file-comparison.file-limit", limit = MAX_FILES));
        }

        let first = self.files.len();
        self.files.append(&mut unique);
        let mut ids = first..self.files.len();
        for pane in self.panes.iter_mut().filter(|pane| pane.is_none()) {
            *pane = ids.next();
        }
        Ok(true)
    }

    fn can_add_pane(&self) -> bool {
        self.panes.len() < MAX_PANES && self.files.len() > self.panes.len()
    }

    fn add_pane(&mut self) -> bool {
        if !self.can_add_pane() {
            return false;
        }
        let next = (0..self.files.len()).find(|file| !self.panes.contains(&Some(*file)));
        self.panes.push(next);
        true
    }

    fn close_pane(&mut self, pane: usize) -> bool {
        if self.panes.len() <= 2 || pane >= self.panes.len() {
            return false;
        }
        self.panes.remove(pane);
        true
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let revision = self
            .revision
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let active = self.revision.clone();
        let paths = self
            .panes
            .iter()
            .map(|id| id.map(|id| self.files[id].path.clone()))
            .collect::<Option<Vec<_>>>();
        let Some(paths) = paths else {
            self.status = Status::Choosing;
            cx.notify();
            return;
        };
        self.status = Status::Comparing;
        cx.notify();
        let options = AppState::global(cx).load_options(None);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let paths = paths.iter().map(PathBuf::as_path).collect::<Vec<_>>();
                    model::load_while(&paths, options, || {
                        active.load(Ordering::Relaxed) == revision
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                if this.revision.load(Ordering::Relaxed) != revision {
                    return;
                }
                this.status = match result {
                    Ok(diff) => {
                        this.rows.reset(diff.rows.len());
                        this.change = 0;
                        if let Some(&first) = diff.changes.first() {
                            this.scroll_to(first);
                        }
                        Status::Shown(Rc::new(diff))
                    }
                    Err(error) => Status::Failed(birchpad_i18n::tr_error(&error)),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.revision.fetch_add(1, Ordering::Relaxed);
        self.status = Status::Cancelled;
        cx.notify();
    }

    fn scroll_to(&self, row: usize) {
        self.rows.scroll_to(gpui_kit::ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
    }

    fn navigate(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Status::Shown(diff) = &self.status else {
            return;
        };
        let count = diff.changes.len();
        if count == 0 {
            return;
        }
        self.change = if forward {
            (self.change + 1) % count
        } else {
            (self.change + count - 1) % count
        };
        self.scroll_to(diff.changes[self.change]);
        cx.notify();
    }

    fn pane_header(&self, pane: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.panes[pane].map(|id| &self.files[id].path);
        let title = t!("file-comparison.pane", number = pane + 1);
        let debug = PICK_NAMES[pane];
        let comparing = matches!(self.status, Status::Comparing);
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .p_2()
            .gap_1()
            .items_center()
            .when(pane + 1 < self.panes.len(), |col| {
                col.border_r_1().border_color(paint(ui().border))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(move || debug.into())
                    .child(
                        Select::new(&self.selectors[pane])
                            .w_full()
                            .small()
                            .menu_width(px(350.))
                            .accessibility_label(title)
                            .placeholder(t!("file-comparison.choose-file"))
                            .disabled(self.files.is_empty() || comparing),
                    )
                    .when_some(current.and_then(|path| path.parent()), |column, path| {
                        column.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(paint(ui().muted))
                                .child(path.display().to_string()),
                        )
                    }),
            )
            .when(self.panes.len() > 2, |col| {
                col.child(
                    Button::new(("compare-close-pane", pane))
                        .debug_selector(move || format!("compare-close-pane-{pane}"))
                        .small()
                        .ghost()
                        .label("×")
                        .tooltip(t!("file-comparison.close-pane"))
                        .accessibility_label(t!("file-comparison.close-pane"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.close_pane(pane) {
                                this.sync_selectors(window, cx);
                                this.refresh(window, cx);
                            }
                        })),
                )
            })
            .when(pane + 1 == self.panes.len(), |last| {
                last.child(
                    Button::new("compare-add-pane")
                        .debug_selector(|| "compare-add-pane".into())
                        .small()
                        .ghost()
                        .label("+")
                        .tooltip(t!("file-comparison.add-pane"))
                        .accessibility_label(t!("file-comparison.add-pane"))
                        .disabled(!self.can_add_pane())
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.add_pane() {
                                this.sync_selectors(window, cx);
                                this.refresh(window, cx);
                            }
                        })),
                )
            })
    }
}

fn row(diff: &Diff, index: usize, active: Option<usize>, mode: MarkMode) -> gpui_kit::AnyElement {
    let count = diff.pane_count();
    let row = &diff.rows[index];
    let colors = editor();
    let ui = ui();
    let anchor = row.marks[..count]
        .iter()
        .flatten()
        .map(|mark| mark.start)
        .min();
    div()
        .flex()
        .w_full()
        .min_h(px(21.))
        .border_b_1()
        .border_color(paint(ui.border.with_alpha(0x24)))
        .children((0..count).map(|side| {
            let ink = match side {
                0 => colors.git_deleted,
                1 => colors.git_added,
                _ => colors.git_modified,
            };
            let missing = row.lines[side].is_none();
            let marked = row.marked[side];
            let line = row.lines[side].map_or("", |line| diff.line(side, line));
            let (text, spans) = model::visible_line(line, &row.marks[side], anchor);
            let marks = spans
                .into_iter()
                .filter(|_| mode == MarkMode::Inline)
                .map(|span| {
                    (
                        span,
                        HighlightStyle {
                            background_color: Some(paint(ink.with_alpha(0x65)).into()),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    )
                });
            let gutter = row.lines[side].map_or_else(String::new, |n| (n + 1).to_string());
            let number = div()
                .flex_none()
                .w(px(52.))
                .px_1()
                .text_right()
                .text_color(paint(colors.gutter_text))
                .when(marked, |line| {
                    line.bg(paint(ink.with_alpha(if active == Some(index) {
                        0x4c
                    } else {
                        0x25
                    })))
                })
                .child(gutter);
            let kept = div()
                .flex_1()
                .min_w_0()
                .px_2()
                .when(missing, |line| line.bg(paint(colors.compare_padding)))
                .when(marked && mode == MarkMode::Whole, |line| {
                    line.bg(paint(ink.with_alpha(0x30)))
                })
                .child(StyledText::new(text).with_highlights(marks));
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .when(side + 1 < count, |column| {
                    column.border_r_1().border_color(paint(ui.border))
                })
                .child(number)
                .child(kept)
        }))
        .into_any_element()
}

impl Render for FileComparison {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = ui();
        let colors = editor();
        let status = match &self.status {
            Status::Choosing => t!("file-comparison.hint"),
            Status::Comparing => t!("file-comparison.comparing"),
            Status::Cancelled => t!("file-comparison.cancelled"),
            Status::Failed(error) => error.clone(),
            Status::Shown(diff) if diff.changes.is_empty() => {
                t!("compare.the-documents-are-the-same")
            }
            Status::Shown(diff) => t!(
                "file-comparison.change-count",
                current = self.change + 1,
                total = diff.changes.len()
            ),
        };
        let navigable = matches!(&self.status, Status::Shown(diff) if diff.changes.len() > 1);
        let mode = self.mode;
        let mode_button =
            |id: &'static str, key: &'static str, chosen: MarkMode, cx: &mut Context<Self>| {
                Button::new(id)
                    .debug_selector(move || id.into())
                    .small()
                    .when(mode == chosen, |button| button.primary())
                    .label(t!(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mode = chosen;
                        cx.notify();
                    }))
            };
        let panes = self.panes.len();
        let headers = (0..panes)
            .map(|i| self.pane_header(i, cx))
            .collect::<Vec<_>>();
        let mut body = div()
            .flex()
            .flex_col()
            .h((window.viewport_size().height * 0.77).min(px(920.)))
            .min_h(px(220.))
            .gap_2()
            .debug_selector(|| "file-compare".into())
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(paint(ui.hovered)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                cx.stop_propagation();
                let paths = paths.paths().iter().take(MAX_FILES + 1).cloned().collect();
                this.accept(paths, window, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("compare-add-files")
                            .debug_selector(|| "compare-add-files".into())
                            .small()
                            .outline()
                            .label(t!("file-comparison.add-files"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_files(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(paint(ui.muted))
                            .child(t!("file-comparison.pool-count", count = self.files.len())),
                    )
                    .child(div().flex_1())
                    .child(mode_button(
                        "compare-mode-whole",
                        "file-comparison.whole-line",
                        MarkMode::Whole,
                        cx,
                    ))
                    .child(mode_button(
                        "compare-mode-inline",
                        "file-comparison.inline",
                        MarkMode::Inline,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .border_1()
                    .border_color(paint(ui.border))
                    .children(headers),
            );
        let status_color = if matches!(&self.status, Status::Failed(_)) {
            ui.error
        } else {
            ui.muted
        };
        body = body.child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(paint(status_color))
                        .child(status),
                )
                .when(matches!(self.status, Status::Comparing), |bar| {
                    bar.child(
                        Button::new("compare-cancel")
                            .small()
                            .ghost()
                            .label(t!("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                })
                .when(matches!(self.status, Status::Cancelled), |bar| {
                    bar.child(
                        Button::new("compare-retry")
                            .small()
                            .outline()
                            .label(t!("file-comparison.retry"))
                            .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
                    )
                })
                .when(navigable, |bar| {
                    bar.child(
                        Button::new("compare-prev")
                            .small()
                            .ghost()
                            .label("↑")
                            .tooltip(t!("command.compare.previous"))
                            .accessibility_label(t!("command.compare.previous"))
                            .on_click(cx.listener(|this, _, _, cx| this.navigate(false, cx))),
                    )
                    .child(
                        Button::new("compare-next")
                            .small()
                            .ghost()
                            .label("↓")
                            .tooltip(t!("command.compare.next"))
                            .accessibility_label(t!("command.compare.next"))
                            .on_click(cx.listener(|this, _, _, cx| this.navigate(true, cx))),
                    )
                }),
        );
        let panel = div()
            .flex_1()
            .min_h(px(0.))
            .border_1()
            .border_color(paint(ui.border))
            .bg(paint(colors.background))
            .text_color(paint(colors.text))
            .font_family("monospace")
            .text_sm()
            .line_height(px(19.));
        if let Status::Shown(diff) = &self.status {
            let diff = diff.clone();
            let active = diff.changes.get(self.change).copied();
            body.child(
                panel.debug_selector(|| "file-compare-result".into()).child(
                    list(self.rows.clone(), move |ix, _, _| {
                        row(&diff, ix, active, mode)
                    })
                    .size_full(),
                ),
            )
        } else {
            body.child(panel.flex().children((0..panes).map(|i| {
                div().flex_1().h_full().when(i + 1 < panes, |col| {
                    col.border_r_1().border_color(paint(ui.border))
                })
            })))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use birchpad_commands::Invocation;
    use gpui_kit::{TestAppContext, VisualTestContext, WindowOptions};

    use super::*;
    use crate::workspace::Workspace;

    fn input(id: usize) -> FileInput {
        FileInput {
            path: format!("file-{id}.txt").into(),
            canonical: format!("id-{id}").into(),
        }
    }

    #[test]
    fn loaded_pool_and_visible_panes_are_independent() {
        let mut state = FileComparison::default();
        assert_eq!(state.panes, [None, None]);
        assert!(!state.close_pane(0));
        assert!(!state.add_pane());
        assert!(state.apply_inputs((0..40).map(input).collect()).unwrap());
        assert_eq!(state.files.len(), 40);
        assert_eq!(state.panes, [Some(0), Some(1)]);
        assert!(!state.choose(0, 1));
        assert!(state.choose(1, 21));
        assert!(state.add_pane());
        assert_eq!(state.panes, [Some(0), Some(21), Some(1)]);
        assert!(!state.add_pane());
        assert!(state.close_pane(0));
        assert_eq!(state.panes, [Some(21), Some(1)]);
        assert_eq!(state.files.len(), 40);
        assert!(
            state.choose(1, 0),
            "the closed pane's file is still in the pool"
        );
        assert!(!state.close_pane(0));
    }

    #[test]
    fn dropping_paths_deduplicates_and_enforces_pool_capacity_atomically() {
        let mut state = FileComparison::default();
        assert!(
            state
                .apply_inputs(vec![input(0), input(0), input(1)])
                .unwrap()
        );
        assert_eq!(state.files.len(), 2);
        assert!(!state.apply_inputs(vec![input(1)]).unwrap());
        assert!(
            state
                .apply_inputs((2..=MAX_FILES).map(input).collect())
                .is_err()
        );
        assert_eq!(state.files.len(), 2);
        assert_eq!(state.panes, [Some(0), Some(1)]);
        assert!(
            state
                .apply_inputs((2..MAX_FILES).map(input).collect())
                .unwrap()
        );
        assert_eq!(state.files.len(), MAX_FILES);
        assert_eq!(state.panes, [Some(0), Some(1)]);
    }

    #[test]
    fn file_search_matches_path_and_basename_case_insensitively() {
        let row = FileOption {
            id: 4,
            name: "test.XML".into(),
            directory: "/one/project".into(),
            search: "/one/project/test.xml".into(),
        };
        assert!(row.matches("TEST.xml"));
        assert!(row.matches("PROJECT/"));
        assert!(!row.matches("test.yaml"));
    }

    fn click(visual: &mut VisualTestContext, selector: &'static str) {
        let pos = visual.debug_bounds(selector).expect(selector).center();
        visual.simulate_click(pos, gpui_kit::Modifiers::none());
        visual.run_until_parked();
    }

    #[gpui_kit::test]
    fn command_picks_files_and_shows_diff_without_editor_tabs(test: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let a = folder.path().join("a.xml");
        let b = folder.path().join("b.xml");
        let c = folder.path().join("c.txt");
        fs::write(&c, "<a>102</a>\n").unwrap();
        fs::write(&a, "<a>100</a>\n").unwrap();
        fs::write(&b, "<a>101</a>\n").unwrap();
        let opening = test.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            cx.set_global(AppState::new(
                birchpad_config::resolve(birchpad_config::Sources::default()),
                birchpad_config::ConfigPaths::default(),
            ));
            crate::commands::init(None, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Workspace::new(window, cx))
            })
        });
        let (window, workspace) = test.foreground_executor().block_test(opening).unwrap();
        let visual = VisualTestContext::from_window(window, test).into_mut();
        visual.update(|window, cx| {
            window.activate_window();
            workspace.update(cx, |workspace, cx| {
                workspace
                    .dispatch(&Invocation::new("file.new"), window, cx)
                    .unwrap();
                assert_eq!(workspace.all_views(cx).len(), 1);
                workspace
                    .dispatch(&Invocation::new("tools.compare-files"), window, cx)
                    .unwrap();
            });
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("file-compare").is_some());
        assert!(visual.debug_bounds("file-compare-result").is_none());

        crate::path_dialog::NO_SYSTEM_DIALOG.set(true);
        for path in [&a, &b, &c] {
            click(visual, "compare-add-files");
            visual.simulate_input(path.to_str().unwrap());
            visual.simulate_keystrokes("enter");
            visual.run_until_parked();
        }
        crate::path_dialog::NO_SYSTEM_DIALOG.set(false);

        assert!(visual.debug_bounds("file-compare-result").is_some());
        assert!(visual.debug_bounds("compare-select-third").is_none());
        click(visual, "compare-add-pane");
        assert!(visual.debug_bounds("compare-select-third").is_some());
        assert!(visual.debug_bounds("file-compare-result").is_some());
        click(visual, "compare-mode-whole");
        assert!(visual.debug_bounds("file-compare-result").is_some());
        click(visual, "compare-mode-inline");
        click(visual, "compare-close-pane-1");
        assert!(visual.debug_bounds("compare-select-third").is_none());
        assert!(visual.debug_bounds("file-compare-result").is_some());
        visual.update(|_, cx| {
            let workspace = workspace.read(cx);
            assert_eq!(workspace.all_views(cx).len(), 1);
            assert!(!workspace.is_split(cx));
            assert!(
                workspace
                    .active_view(cx)
                    .unwrap()
                    .read(cx)
                    .buffer
                    .read(cx)
                    .path()
                    .is_none()
            );
        });
        assert_eq!(fs::read_to_string(a).unwrap(), "<a>100</a>\n");
        assert_eq!(fs::read_to_string(b).unwrap(), "<a>101</a>\n");
    }
}
