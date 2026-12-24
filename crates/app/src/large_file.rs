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
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{AppContext as _, Context, Entity, Subscription, Window, div, prelude::*};
use serde::Deserialize;

use crate::{
    buffer::Buffer,
    commands::{CommandRegistry, Register as _},
    workspace::Workspace,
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
                workspace.open_log(path, window, cx);
            } else {
                let directory = workspace.default_directory(cx);
                cx.spawn_in(window, async move |this, cx| {
                    let Some(paths) = crate::path_dialog::ask_open(directory, cx).await else {
                        return;
                    };
                    if let Some(path) = paths.into_iter().next() {
                        this.update_in(cx, |workspace, window, cx| {
                            workspace.open_log(path, window, cx)
                        })
                        .ok();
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

impl Workspace {
    pub(crate) fn open_log(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if let Some(view) = self.view_for_path(&path, cx).or_else(|| {
            self.all_views(cx).into_iter().find(|view| {
                view.read(cx)
                    .buffer
                    .read(cx)
                    .path()
                    .is_some_and(|open| birchpad_io::same_source(open, &path))
            })
        }) {
            self.activate_view(&view, window, cx);
            return;
        }
        let buffer = cx.new(|_| Buffer::log(path.clone()));
        let viewer = cx.new(|cx| LargeFileViewer::new(path, buffer.clone(), window, cx));
        #[cfg(feature = "test-support")]
        OPENED.with(|opened| *opened.borrow_mut() = Some(viewer.downgrade()));
        self.logs.insert(buffer.entity_id(), viewer);
        self.add_buffer(buffer, window, cx);
    }

    pub(crate) fn log_active(&self, cx: &gpui_kit::App) -> bool {
        self.active_view(cx)
            .is_some_and(|view| view.read(cx).buffer.read(cx).log_source().is_some())
    }

    pub(crate) fn log_blocks(&self, id: &str, cx: &gpui_kit::App) -> bool {
        self.log_active(cx) && Self::log_write(id)
    }

    pub(crate) fn log_write(id: &str) -> bool {
        matches!(
            id,
            "file.save"
                | "file.save-as"
                | "file.save-copy-as"
                | "file.rename"
                | "edit.toggle-read-only"
                | "edit.toggle-read-only-attribute"
                | "edit.clear-read-only-flag"
                | "edit.cut"
                | "edit.paste"
                | "edit.undo"
                | "edit.redo"
                | "edit.cut-binary"
                | "edit.paste-binary"
                | "edit.paste-html"
                | "edit.paste-rtf"
                | "search.replace-text"
                | "search.replace"
                | "view.monitoring"
        )
    }
}

/// Kept by the workspace until the last view of this source closes.
pub struct LargeFileViewer {
    buffer: Entity<Buffer>,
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
    fn new(
        path: PathBuf,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
                        viewer.show_page(page, cx);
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
            buffer,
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

    #[cfg(feature = "e2e")]
    pub(crate) fn busy(&self) -> bool {
        self.busy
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

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.buffer
            .update(cx, |buffer, cx| buffer.show_log_page(&page.text, cx));
        self.page = Some(page);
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
                        viewer.show_page(page, cx);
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
                        viewer.show_page(page, cx);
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
        let mut layout = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .min_w_0()
            .child(t!("large-file.title"));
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
