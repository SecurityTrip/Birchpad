//! Tools > Compare Files: a read-only diff with separate on-disk inputs, no editor tabs.

mod model;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::{
    App, AppContext as _, Context, Entity, ExternalPaths, FontWeight, HighlightStyle,
    ListAlignment, ListState, StyledText, Window, div, list, prelude::*, px,
};

use crate::app_state::AppState;
use crate::theme::{editor, paint, ui};

use self::model::Diff;

const MAX_FILES: usize = 4;
const SIDE_NAMES: [&str; 2] = ["file-comparison.left", "file-comparison.right"];
const PICK_LABELS: [&str; 2] = [
    "file-comparison.choose-left",
    "file-comparison.choose-right",
];

pub(super) fn open(window: &mut Window, cx: &mut App) -> Entity<FileComparison> {
    let compare = cx.new(|_| FileComparison::default());
    let body = compare.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title(t!("file-comparison.title"))
            .w((window.viewport_size().width * 0.94).min(px(1500.)))
            .child(body.clone())
    });
    compare
}

enum Status {
    Choosing,
    Comparing,
    Failed(String),
    Shown(Rc<Diff>),
}

struct FileInput {
    path: PathBuf,
    canonical: PathBuf,
}

pub(super) struct FileComparison {
    files: [Option<FileInput>; MAX_FILES],
    pair: [usize; 2],
    status: Status,
    revision: usize,
    rows: ListState,
    change: usize,
}

impl Default for FileComparison {
    fn default() -> Self {
        Self {
            files: Default::default(),
            pair: [0, 1],
            status: Status::Choosing,
            revision: 0,
            rows: ListState::new(0, ListAlignment::Top, px(120.)),
            change: 0,
        }
    }
}

fn pairs<T>(files: &[Option<T>; MAX_FILES]) -> Vec<[usize; 2]> {
    (0..files.len())
        .filter(|&left| files[left].is_some())
        .flat_map(|left| {
            (left + 1..files.len())
                .filter(|&right| files[right].is_some())
                .map(move |right| [left, right])
        })
        .collect()
}

fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn short_label(path: &Path) -> String {
    let name = label(path);
    if name.chars().count() > 38 {
        let start = name.chars().take(17).collect::<String>();
        let end = name
            .chars()
            .rev()
            .take(17)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>();
        format!("{start}…{end}")
    } else {
        name
    }
}

impl FileComparison {
    fn pick(&self, slot: usize, side: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self.files[slot]
            .as_ref()
            .or_else(|| self.files.iter().flatten().next())
            .and_then(|file| file.path.parent())
            .unwrap_or(Path::new("."))
            .to_owned();
        let title = side.map_or_else(
            || t!("file-comparison.add-file"),
            |side| t!(PICK_LABELS[side]),
        );
        cx.spawn_in(window, async move |this, cx| {
            let Some(chosen) = crate::path_dialog::ask_open_file(directory, title.into(), cx).await
            else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.accept(vec![chosen], Some(slot), side.is_none(), window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn accept(
        &mut self,
        paths: Vec<PathBuf>,
        replace: Option<usize>,
        select_added: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.len() > MAX_FILES {
            crate::workspace::report_error(
                &anyhow::anyhow!("{}", t!("file-comparison.file-limit")),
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
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let added =
                    inputs.and_then(|inputs| this.apply_inputs(inputs, replace, select_added));
                match added {
                    Ok(true) => this.refresh(window, cx),
                    Ok(false) => {}
                    Err(error) => crate::workspace::report_error(&error, window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_inputs(
        &mut self,
        mut inputs: Vec<FileInput>,
        replace: Option<usize>,
        select_added: bool,
    ) -> anyhow::Result<bool> {
        if let Some(slot) = replace {
            let Some(chosen) = inputs.pop() else {
                return Ok(false);
            };
            if self.files.iter().enumerate().any(|(i, file)| {
                i != slot
                    && file
                        .as_ref()
                        .is_some_and(|file| file.canonical == chosen.canonical)
            }) {
                anyhow::bail!("{}", t!("file-comparison.same-file"));
            }
            self.files[slot] = Some(chosen);
            if select_added {
                self.pair[1] = slot;
            }
        } else {
            // Validate capacity and identity before changing any slot.
            let mut unique = Vec::<FileInput>::new();
            for chosen in inputs {
                if self
                    .files
                    .iter()
                    .flatten()
                    .chain(&unique)
                    .all(|file| file.canonical != chosen.canonical)
                {
                    unique.push(chosen);
                }
            }
            if unique.is_empty() {
                return Ok(false);
            }
            if unique.len() > self.files.iter().filter(|file| file.is_none()).count() {
                anyhow::bail!("{}", t!("file-comparison.file-limit"));
            }
            for (slot, file) in self
                .files
                .iter_mut()
                .filter(|slot| slot.is_none())
                .zip(unique)
            {
                *slot = Some(file);
            }
        }
        Ok(true)
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        let [left, right] = self
            .pair
            .map(|slot| self.files[slot].as_ref().map(|file| file.path.clone()));
        let (Some(left), Some(right)) = (left, right) else {
            self.status = Status::Choosing;
            cx.notify();
            return;
        };
        self.status = Status::Comparing;
        cx.notify();
        let options = AppState::global(cx).load_options(None);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { model::load([&left, &right], options) })
                .await;
            this.update(cx, |this, cx| {
                if this.revision != revision {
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

    fn input(&self, side: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let slot = self.pair[side];
        let current = self.files[slot].as_ref().map(|file| file.path.as_path());
        let button_id = if side == 0 {
            "compare-pick-left"
        } else {
            "compare-pick-right"
        };
        let choice = current.map_or_else(
            || t!(PICK_LABELS[side]),
            |path| format!("{} · {}", slot + 1, short_label(path)),
        );
        let path = current.map(|p| p.display().to_string()).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!(SIDE_NAMES[side])),
            )
            .child(
                Button::new(button_id)
                    .debug_selector(move || button_id.into())
                    .outline()
                    .small()
                    .label(choice)
                    .disabled(matches!(self.status, Status::Comparing))
                    .when(!path.is_empty(), |button| button.tooltip(path))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick(slot, Some(side), window, cx)
                    })),
            )
    }
}

fn row(diff: &Diff, index: usize, active: Option<usize>) -> gpui_kit::AnyElement {
    let row = &diff.rows[index];
    let colors = editor();
    let ui = ui();
    let anchor = row.marks.iter().flatten().map(|mark| mark.start).min();
    div()
        .flex()
        .w_full()
        .min_h(px(21.))
        .border_b_1()
        .border_color(paint(ui.border.with_alpha(0x24)))
        .children((0..2).map(|side| {
            let ink = if side == 0 {
                colors.git_deleted
            } else {
                colors.git_added
            };
            let missing = row.lines[side].is_none();
            let line = row.lines[side].map_or("", |line| diff.line(side, line));
            let (text, spans) = model::visible_line(line, &row.marks[side], anchor);
            let marks = spans.into_iter().map(|span| {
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
                .when(row.changed, |line| {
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
                .child(StyledText::new(text).with_highlights(marks));
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .when(side == 0, |col| {
                    col.border_r_1().border_color(paint(ui.border))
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
        let mut selected = self.pair;
        selected.sort();
        let all_pairs = pairs(&self.files);
        let comparing = matches!(self.status, Status::Comparing);
        let status = match &self.status {
            Status::Choosing => t!("file-comparison.hint"),
            Status::Comparing => t!("file-comparison.comparing"),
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
        let mut body = div()
            .flex()
            .flex_col()
            .h((window.viewport_size().height * 0.77).min(px(920.)))
            .min_h(px(220.))
            .gap_2()
            .debug_selector(|| "file-compare".into())
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(paint(ui.hovered)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                // Do not open the dropped paths in the editor behind this dialog.
                cx.stop_propagation();
                let paths = paths.paths().iter().take(MAX_FILES + 1).cloned().collect();
                this.accept(paths, None, false, window, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(paint(ui.border))
                    .child(self.input(0, cx))
                    .child(
                        Button::new("compare-swap")
                            .ghost()
                            .small()
                            .label("⇄")
                            .tooltip(t!("file-comparison.swap"))
                            .accessibility_label(t!("file-comparison.swap"))
                            .disabled(all_pairs.is_empty() || comparing)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pair.swap(0, 1);
                                this.refresh(window, cx);
                            })),
                    )
                    .child(self.input(1, cx)),
            );
        if !all_pairs.is_empty() {
            let free = self.files.iter().position(Option::is_none);
            let names = self.files.iter().enumerate().filter_map(|(slot, path)| {
                let file = path.as_ref()?;
                Some(
                    div()
                        .text_sm()
                        .px_1()
                        .text_color(paint(ui.muted))
                        .child(format!("{} · {}", slot + 1, short_label(&file.path))),
                )
            });
            if self.files.iter().flatten().count() > 2 {
                body = body.child(div().flex().flex_wrap().gap_1().children(names));
            }
            let pair_buttons = all_pairs
                .into_iter()
                .map(|pair| {
                    let paths = pair.map(|i| {
                        label(&self.files[i].as_ref().expect("a pair has two files").path)
                    });
                    let title = format!("{} ↔ {}", paths[0], paths[1]);
                    Button::new(("file-compare-pair", pair[0] * MAX_FILES + pair[1]))
                        .small()
                        .when(pair == selected, |button| button.primary())
                        .label(format!("{} ↔ {}", pair[0] + 1, pair[1] + 1))
                        .disabled(comparing)
                        .accessibility_label(title.clone())
                        .tooltip(title)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pair = pair;
                            this.refresh(window, cx);
                        }))
                })
                .collect::<Vec<_>>();
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .items_center()
                    .child(div().text_sm().child(t!("file-comparison.pairs")))
                    .children(pair_buttons)
                    .when_some(free, |bar, slot| {
                        bar.child(
                            Button::new("compare-add")
                                .small()
                                .ghost()
                                .label(t!("file-comparison.add-file"))
                                .disabled(comparing)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pick(slot, None, window, cx)
                                })),
                        )
                    }),
            );
        }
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
        if let Status::Shown(diff) = &self.status {
            let diff = diff.clone();
            let active = diff.changes.get(self.change).copied();
            body = body.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .border_1()
                    .border_color(paint(ui.border))
                    .bg(paint(colors.background))
                    .text_color(paint(colors.text))
                    .font_family("monospace")
                    .text_sm()
                    .line_height(px(19.))
                    .debug_selector(|| "file-compare-result".into())
                    .child(
                        list(self.rows.clone(), move |ix, _, _| row(&diff, ix, active)).size_full(),
                    ),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use birchpad_commands::Invocation;
    use gpui_kit::{TestAppContext, VisualTestContext, WindowOptions};

    use super::*;
    use crate::workspace::Workspace;

    #[test]
    fn pairs_are_unique_and_cover_all_four_inputs() {
        let files = ["a", "b", "c", "d"].map(|file| Some(PathBuf::from(file)));
        assert_eq!(
            pairs(&files),
            [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]]
        );
        let mut files = files;
        files[1] = None;
        assert_eq!(pairs(&files), [[0, 2], [0, 3], [2, 3]]);
        files[3] = None;
        assert_eq!(pairs(&files), [[0, 2]]);
    }

    #[test]
    fn dropping_paths_fills_slots_atomically_and_deduplicates_identity() {
        let input = |path: &str, id: &str| FileInput {
            path: path.into(),
            canonical: id.into(),
        };
        let mut state = FileComparison::default();
        assert!(
            state
                .apply_inputs(
                    vec![input("one", "a"), input("alias", "a"), input("two", "b")],
                    None,
                    false
                )
                .unwrap()
        );
        assert_eq!(pairs(&state.files), [[0, 1]]);
        assert!(
            state
                .apply_inputs(
                    vec![input("three", "c"), input("four", "d"), input("five", "e")],
                    None,
                    false
                )
                .is_err()
        );
        assert_eq!(
            pairs(&state.files),
            [[0, 1]],
            "capacity failure changes no files"
        );
        assert!(
            state
                .apply_inputs(vec![input("three", "c"), input("four", "d")], None, false)
                .unwrap()
        );
        assert_eq!(pairs(&state.files).len(), 6);
        assert!(
            state
                .apply_inputs(vec![input("alias", "b")], Some(0), false)
                .is_err()
        );
        assert_eq!(state.files[0].as_ref().unwrap().path, Path::new("one"));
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
        fs::write(&a, "<a>100</a>\n").unwrap();
        fs::write(&b, "<a>101</a>\n").unwrap();
        let (window, workspace) = test.update(|cx| {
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
            .unwrap()
        });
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
        for (selector, path) in [("compare-pick-left", &a), ("compare-pick-right", &b)] {
            click(visual, selector);
            visual.simulate_input(path.to_str().unwrap());
            visual.simulate_keystrokes("enter");
            visual.run_until_parked();
        }
        crate::path_dialog::NO_SYSTEM_DIALOG.set(false);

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
