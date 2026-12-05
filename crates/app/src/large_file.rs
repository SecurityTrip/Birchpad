//! File > Open Large File Read-Only, outside the mutable editor document and its session.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use birchpad_io::large_file::{LargeFile, PAGE_BYTES, Page};
use gpui_kit::component::{
    Disableable as _,
    button::Button,
    dialog::DialogFooter,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{App, AppContext as _, Context, Entity, Subscription, Window, div, prelude::*, px};
use serde::Deserialize;

use crate::{
    commands::{CommandRegistry, Register as _},
    theme::{paint, ui},
};

#[derive(Deserialize)]
struct OpenArgs {
    path: Option<PathBuf>,
}

pub fn register_commands(registry: &mut CommandRegistry) {
    registry.workspace(
        "file.open-large",
        |workspace, args: OpenArgs, window, cx| {
            if let Some(path) = args.path {
                open(path, window, cx);
            } else {
                let directory = workspace.default_directory(cx);
                cx.spawn_in(window, async move |_, cx| {
                    let Some(paths) = crate::path_dialog::ask_open(directory, cx).await else {
                        return;
                    };
                    if let Some(path) = paths.into_iter().next() {
                        cx.update(|window, cx| open(path, window, cx)).ok();
                    }
                })
                .detach();
            }
            Ok(())
        },
    );
}

#[cfg(feature = "test-support")]
thread_local! {
    pub static OPENED: std::cell::RefCell<Option<gpui_kit::WeakEntity<LargeFileViewer>>>
        = const { std::cell::RefCell::new(None) };
}

fn open(path: PathBuf, window: &mut Window, cx: &mut App) {
    let title = path.display().to_string();
    let viewer = cx.new(|cx| LargeFileViewer::new(path, window, cx));
    let cancelled = viewer.read(cx).cancelled.clone();
    #[cfg(feature = "test-support")]
    OPENED.with(|opened| *opened.borrow_mut() = Some(viewer.downgrade()));
    birchpad_ui::open_dialog(window, cx, move |dialog, _, _| {
        let cancelled = cancelled.clone();
        dialog
            .title(t!("large-file.title"))
            .w(px(760.))
            .child(div().min_w_0().truncate().child(title.clone()))
            .child(viewer.clone())
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, _| {
                cancelled.store(true, Ordering::Relaxed);
            })
            .footer(DialogFooter::new().child(crate::workspace::dialog_close("common.close")))
    });
}

/// Lives as long as the dialog does. Async work holds weak references and cancellation state.
pub struct LargeFileViewer {
    file: Option<Arc<LargeFile>>,
    page: Option<Page>,
    /// Logical offset before snapping to a UTF-8 scalar.
    offset: u64,
    busy: bool,
    notice: Option<String>,
    query: Entity<InputState>,
    jump: Entity<InputState>,
    last_match: Option<(String, u64)>,
    cancelled: Arc<AtomicBool>,
    _inputs: Vec<Subscription>,
}

impl Drop for LargeFileViewer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl LargeFileViewer {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t!("large-file.query")));
        let jump = cx.new(|cx| InputState::new(window, cx).placeholder(t!("large-file.offset")));
        let inputs = vec![
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.find(cx);
                }
            }),
            cx.subscribe(&jump, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.jump(cx);
                }
            }),
        ];
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let task = cx.background_executor().spawn(async move {
            let file = LargeFile::open(&path, &stop)?;
            let page = file.page(0)?;
            std::io::Result::Ok((Arc::new(file), page))
        });
        cx.spawn(async move |this, cx| {
            let opened = task.await;
            this.update(cx, |viewer, cx| {
                viewer.busy = false;
                match opened {
                    Ok((file, page)) => {
                        viewer.file = Some(file);
                        viewer.page = Some(page);
                        viewer.notice = None;
                    }
                    Err(error) => {
                        viewer.notice = Some(t!("large-file.open-failed", error = error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            file: None,
            page: None,
            offset: 0,
            busy: true,
            notice: Some(t!("large-file.snapshot")),
            query,
            jump,
            last_match: None,
            cancelled,
            _inputs: inputs,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn preview_text(&self) -> Option<&str> {
        self.page.as_ref().map(|page| page.text.as_str())
    }

    #[cfg(feature = "test-support")]
    pub fn search_field(&self) -> Entity<InputState> {
        self.query.clone()
    }

    #[cfg(feature = "test-support")]
    pub fn jump_field(&self) -> Entity<InputState> {
        self.jump.clone()
    }

    #[cfg(feature = "test-support")]
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone().filter(|_| !self.busy) else {
            return;
        };
        let query = self.query.read(cx).value().to_string();
        let from = self
            .last_match
            .as_ref()
            .filter(|(previous, _)| previous == &query)
            .map_or(self.offset, |(_, found)| found + 1);
        let stop = self.cancelled.clone();
        let task = cx.background_executor().spawn(async move {
            let offset = file.find(&query, from, &stop)?;
            offset
                .map(|offset| Ok::<_, std::io::Error>((query, offset, file.page(offset)?)))
                .transpose()
        });
        self.busy = true;
        self.notice = Some(t!("large-file.searching"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |viewer, cx| {
                viewer.busy = false;
                viewer.notice = Some(match result {
                    Ok(Some((query, offset, page))) => {
                        viewer.offset = offset;
                        viewer.page = Some(page);
                        viewer.last_match = Some((query, offset));
                        t!("large-file.match", offset = offset)
                    }
                    Ok(None) => t!("large-file.no-match"),
                    Err(error) => error.to_string(),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn jump(&mut self, cx: &mut Context<Self>) {
        let found = self
            .jump
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|offset| self.file.as_ref().is_some_and(|file| *offset <= file.len()));
        if let Some(offset) = found {
            self.go_to(offset, cx);
        } else {
            self.notice = Some(t!("large-file.invalid-offset"));
            cx.notify();
        }
    }

    fn go_to(&mut self, offset: u64, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone().filter(|_| !self.busy) else {
            return;
        };
        let stop = self.cancelled.clone();
        let task = cx.background_executor().spawn(async move {
            if stop.load(Ordering::Relaxed) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            file.page(offset)
        });
        self.busy = true;
        self.notice = None;
        self.last_match = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let page = task.await;
            this.update(cx, |viewer, cx| {
                viewer.busy = false;
                match page {
                    Ok(page) => {
                        viewer.page = Some(page);
                        viewer.offset = offset;
                    }
                    Err(error) => viewer.notice = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for LargeFileViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let len = self.file.as_ref().map_or(0, |file| file.len());
        let next = self.offset.saturating_add(PAGE_BYTES);
        let unavailable = self.file.is_none() || self.busy;
        let mut layout = div().flex().flex_col().gap_2().min_w_0();
        if let Some(page) = self.page.as_ref() {
            layout = layout
                .child(t!(
                    "large-file.range",
                    start = page.bytes.start,
                    end = page.bytes.end,
                    size = len
                ))
                .child(
                    div()
                        .id(("large-file-preview", self.offset))
                        .h(px(320.))
                        .overflow_scroll()
                        .p_2()
                        .border_1()
                        .border_color(paint(ui().border))
                        .when(crate::workbench::enabled(cx), |page| {
                            page.rounded(px(7.)).bg(paint(ui().surface))
                        })
                        .font_family(crate::MONOSPACE)
                        .text_sm()
                        .children(page.text.split('\n').map(|line| {
                            let line: String = line
                                .trim_end_matches('\r')
                                .chars()
                                .map(|chr| match chr {
                                    '\t' => ' ',
                                    other if other.is_control() => '�',
                                    other => other,
                                })
                                .collect();
                            div().whitespace_nowrap().child(if line.is_empty() {
                                " ".into()
                            } else {
                                line
                            })
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("large-file-previous")
                                .label(t!("large-file.previous"))
                                .disabled(unavailable || self.offset == 0)
                                .on_click(cx.listener(|viewer, _, _, cx| {
                                    viewer.go_to(viewer.offset.saturating_sub(PAGE_BYTES), cx);
                                })),
                        )
                        .child(
                            Button::new("large-file-next")
                                .label(t!("large-file.next"))
                                .disabled(unavailable || next >= len)
                                .on_click(
                                    cx.listener(move |viewer, _, _, cx| viewer.go_to(next, cx)),
                                ),
                        )
                        .child(div().flex_1().min_w_0().child(Input::new(&self.jump)))
                        .child(
                            Button::new("large-file-jump")
                                .label(t!("find.go"))
                                .disabled(unavailable)
                                .on_click(cx.listener(|viewer, _, _, cx| viewer.jump(cx))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.query)))
                        .child(
                            Button::new("large-file-find")
                                .label(t!("large-file.find-next"))
                                .disabled(unavailable)
                                .on_click(cx.listener(|viewer, _, _, cx| viewer.find(cx))),
                        ),
                );
        }
        layout.when_some(self.notice.clone(), |layout, text| layout.child(text))
    }
}
