//! File > Open Large File Read-Only, outside the mutable editor document and its session.

mod indexing;
mod navigation;
pub(crate) use navigation::Target;
mod search;
use crate::{editor::EditorView, find::FindBar};
use birchpad_core::search::Direction;
use gpui_kit::component::checkbox::Checkbox;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use birchpad_io::large_file::{LargeFile, Page};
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
    pub(crate) fn open_log(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let path = std::path::absolute(&path).unwrap_or(path);
        if self.pending_writes.contains(&path) {
            birchpad_ui::report_error(&anyhow::anyhow!("{}", t!("large-file.saving")), window, cx);
            return None;
        }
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
            return Some(view);
        }
        let buffer = cx.new(|_| Buffer::log(path.clone()));
        let view = self.add_buffer(buffer.clone(), window, cx);

        let viewer = cx.new(|cx| {
            LargeFileViewer::new(
                path,
                buffer.clone(),
                view.downgrade(),
                self.find_bar.clone(),
                self.pending_writes.clone(),
                window,
                cx,
            )
        });
        #[cfg(feature = "test-support")]
        OPENED.with(|opened| *opened.borrow_mut() = Some(viewer.downgrade()));
        cx.subscribe_in(
            &viewer,
            window,
            |workspace, log, _: &FindAll, window, cx| {
                if workspace.active_log(cx).as_ref() == Some(log) {
                    let pattern = log.read(cx).log_query(cx);
                    workspace.find_all_log(pattern, window, cx);
                }
            },
        )
        .detach();
        self.logs.insert(buffer.entity_id(), viewer);
        Some(view)
    }

    pub(crate) fn log_active(&self, cx: &gpui_kit::App) -> bool {
        self.active_view(cx)
            .is_some_and(|view| view.read(cx).buffer.read(cx).log_source().is_some())
    }

    /// A refreshed log may now alias an editable tab, even when that tab
    /// is the first one returned by view_for_path.
    pub(crate) fn log_sources(&self, cx: &gpui_kit::App) -> Vec<LogSource> {
        self.logs
            .values()
            .map(|log| log.read(cx).source())
            .collect()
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

/// Protect both the path (including during loading) and the original file
/// still displayed after rotation, until the user refreshes or closes it.
#[derive(Clone)]
pub(crate) struct LogSource {
    path: PathBuf,
    identity: Arc<std::sync::OnceLock<Arc<LargeFile>>>,
}

impl LogSource {
    pub(crate) fn protects(&self, path: &std::path::Path) -> bool {
        birchpad_io::same_source(&self.path, path)
            || self.identity.get().is_some_and(|file| file.owns_file(path))
    }
}

struct FindAll;
impl gpui_kit::EventEmitter<FindAll> for LargeFileViewer {}

enum Request {
    Reveal(Arc<LargeFile>, std::ops::Range<u64>, std::sync::Weak<()>),
    Refresh(LogSource),
    Page(Arc<LargeFile>, u64),
    Navigate(Arc<LargeFile>, navigation::Jump, u64),
    Find(
        Arc<LargeFile>,
        birchpad_core::search::Query,
        u64,
        Direction,
        bool,
    ),
}

enum Delivery {
    Rejected(String),
    Open(Arc<LargeFile>, Page),
    Page(Page),
    Positioned(
        Page,
        gpui_kit::WeakEntity<EditorView>,
        std::ops::Range<usize>,
        Option<std::sync::Weak<()>>,
    ),
    Match(usize, Page, Option<std::sync::Weak<()>>),
    Missing,
}

impl Request {
    fn read(self, stop: &AtomicBool) -> std::io::Result<Delivery> {
        if stop.load(Ordering::Relaxed) {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        Ok(match self {
            Self::Refresh(source) => {
                let file = Arc::new(LargeFile::open(&source.path, stop)?);
                // Writers may already have this revision's protection record.
                // Pin the identity before any page can reach the UI.
                let _ = source.identity.set(file.clone());
                let page = file.viewport(0)?;
                Delivery::Open(file, page)
            }
            Self::Reveal(file, span, group) => Delivery::Match(
                (span.end - span.start) as usize,
                file.match_viewport(span)?,
                Some(group),
            ),
            Self::Page(file, offset) => Delivery::Page(file.viewport(offset)?),
            Self::Navigate(file, jump, start) => jump.read(&file, start, stop)?,
            Self::Find(file, query, from, direction, wrap) => {
                match file.find_query(&query, from, direction, wrap, stop) {
                    Ok(Some(span)) => Delivery::Match(
                        (span.end - span.start) as usize,
                        file.match_viewport(span)?,
                        None,
                    ),
                    Ok(None) => Delivery::Missing,
                    Err(birchpad_io::large_file::ScanError::Source(error)) => return Err(error),
                    Err(error) => Delivery::Rejected(error.to_string()),
                }
            }
        })
    }
}

/// Kept by the workspace until the last view of this source closes.
pub struct LargeFileViewer {
    pub(crate) buffer: Entity<Buffer>,
    pub(crate) file: Option<Arc<LargeFile>>,
    identity: Arc<std::sync::OnceLock<Arc<LargeFile>>>,
    pub(crate) revision: Arc<()>,
    page: Option<Page>,
    pub(crate) view: gpui_kit::WeakEntity<EditorView>,
    pub(crate) bar: Entity<FindBar>,
    pub(crate) path: PathBuf,
    saves: std::rc::Rc<crate::file_ops::PendingSaves>,
    pending: Option<Request>,
    waiting: Option<navigation::Jump>,
    #[cfg(feature = "test-support")]
    delivery_gate: Option<(
        futures::channel::oneshot::Sender<bool>,
        futures::channel::oneshot::Receiver<()>,
    )>,
    busy: bool,
    results_own_notice: bool,
    notice: Option<String>,
    regex: bool,
    query: Entity<InputState>,
    jump: Entity<InputState>,
    line: Entity<InputState>,
    index: indexing::Indexing,
    searching: Option<(String, gpui_kit::WeakEntity<EditorView>)>,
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
        view: gpui_kit::WeakEntity<EditorView>,
        bar: Entity<FindBar>,
        saves: std::rc::Rc<crate::file_ops::PendingSaves>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t!("large-file.query")));
        let jump = cx.new(|cx| InputState::new(window, cx).placeholder(t!("large-file.offset")));
        let line = cx.new(|cx| InputState::new(window, cx).placeholder(t!("large-file.line")));
        let inputs = vec![
            cx.subscribe_in(
                &line,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.line_jump(cx);
                        if this.notice.is_none()
                            && let Some(view) = this.view.upgrade()
                        {
                            let focus = view.read(cx).focus_handle.clone();
                            window.focus(&focus, cx);
                        }
                    }
                },
            ),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let direction = if this.bar.read(cx).options.backward {
                        Direction::Backward
                    } else {
                        Direction::Forward
                    };
                    this.find(direction, cx);
                } else if matches!(event, InputEvent::Change)
                    && this.searching.as_ref().is_some_and(|(text, _)| {
                        text.as_str() != this.query.read(cx).value().as_ref()
                    })
                {
                    this.cancel_find(cx);
                }
            }),
            cx.subscribe(&jump, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.jump(cx);
                }
            }),
        ];
        let mut viewer = Self {
            path,
            saves,
            pending: None,
            waiting: None,
            #[cfg(feature = "test-support")]
            delivery_gate: None,
            buffer,
            file: None,
            identity: Arc::default(),
            revision: Arc::new(()),
            page: None,
            view,
            bar,
            busy: false,
            results_own_notice: false,
            notice: None,
            regex: false,
            query,
            jump,
            line,
            index: indexing::Indexing::default(),
            searching: None,
            cancelled: Arc::default(),
            _inputs: inputs,
        };
        viewer.refresh(cx);
        viewer
    }

    #[cfg(feature = "test-support")]
    pub fn hold_next_delivery(
        &mut self,
    ) -> (
        futures::channel::oneshot::Receiver<bool>,
        futures::channel::oneshot::Sender<()>,
    ) {
        let (ready, result) = futures::channel::oneshot::channel();
        let (release, wait) = futures::channel::oneshot::channel();
        self.delivery_gate = Some((ready, wait));
        (result, release)
    }

    #[cfg(feature = "e2e")]
    pub(crate) fn busy(&self) -> bool {
        self.busy || self.index.running
    }

    #[cfg(feature = "e2e")]
    pub(crate) fn indexed_bytes(&self) -> Option<(u64, u64)> {
        Some((self.index.lines.scanned(), self.file.as_ref()?.len()))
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

    #[cfg(any(feature = "test-support", feature = "e2e"))]
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    fn show_selection(
        &mut self,
        page: Page,
        view: gpui_kit::WeakEntity<EditorView>,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) {
        if view.upgrade().is_none() {
            return;
        }
        self.show_page(page, cx);
        // Reloading the buffer resets the selection in each clone.
        cx.defer(move |cx| {
            view.update(cx, |v, cx| v.select_range(range, cx)).ok();
        });
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.buffer
            .update(cx, |buffer, cx| buffer.show_log_page(&page.text, cx));
        self.page = Some(page);
        self.update_coordinates(cx);
    }

    fn jump(&mut self, cx: &mut Context<Self>) {
        if self.file.is_none() {
            return;
        }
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

    pub(crate) fn go_to(&mut self, offset: u64, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        self.notice = None;
        self.searching = None;
        self.request(Request::Page(file, offset), cx);
    }

    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.waiting = None;
        self.index = indexing::Indexing::default();
        self.cancelled.store(true, Ordering::Relaxed);
        self.pending = None;
        self.revision = Arc::new(());
        self.file = None;
        self.identity = Arc::default();
        self.searching = None;

        if self.page.take().is_some() {
            self.buffer
                .update(cx, |buffer, cx| buffer.show_log_page("", cx));
            self.update_coordinates(cx);
        }
    }

    fn source(&self) -> LogSource {
        LogSource {
            path: self.path.clone(),
            identity: self.identity.clone(),
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.saves.contains(&self.path) {
            self.notice = Some(t!("large-file.saving"));
            cx.notify();
            return;
        }
        self.invalidate(cx);
        self.notice = Some(t!("large-file.loading"));
        let source = self.source();
        self.saves.protect(&source);
        self.request(Request::Refresh(source), cx);
    }

    /// One worker and one replaceable slot. Superseded deliveries release the
    /// slot without publishing even if cancellation arrived after the read.
    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        if !matches!(request, Request::Refresh(_)) {
            self.waiting = None;
        }
        self.results_own_notice = false;
        cx.notify();
        if self.busy {
            self.cancelled.store(true, Ordering::Relaxed);
            self.pending = Some(request);
            return;
        }
        self.busy = true;
        self.cancelled = Arc::default();
        let stop = self.cancelled.clone();
        let task = cx
            .background_executor()
            .spawn(async move { request.read(&stop) });
        cx.spawn(async move |this, cx| {
            let mut result = task.await;
            #[cfg(feature = "test-support")]
            if let Ok(Some((ready, wait))) =
                this.update(cx, |viewer, _| viewer.delivery_gate.take())
            {
                let _ = ready.send(result.is_ok());
                let _ = wait.await;
            }
            if matches!(
                result,
                Ok(Delivery::Match(..) | Delivery::Positioned(..) | Delivery::Missing)
            ) && let Ok(Some(file)) = this.update(cx, |viewer, _| viewer.file.clone())
                && let Err(error) = cx
                    .background_executor()
                    .spawn(async move { file.verify_revision() })
                    .await
            {
                result = Err(error);
            }
            this.update(cx, |viewer, cx| {
                viewer.busy = false;
                // Only an explicit refresh may recover from a detected source error.
                if let Some(next) = viewer.pending.take()
                    && (matches!(next, Request::Refresh(_))
                        || result
                            .as_ref()
                            .err()
                            .is_none_or(|error| error.kind() == std::io::ErrorKind::Interrupted))
                {
                    viewer.request(next, cx);
                    return;
                }
                if viewer.cancelled.load(Ordering::Relaxed)
                    && result
                        .as_ref()
                        .err()
                        .is_none_or(|e| e.kind() == std::io::ErrorKind::Interrupted)
                {
                    return;
                }
                viewer.deliver(result, cx);
            })
            .ok();
        })
        .detach();
    }

    fn deliver(&mut self, result: std::io::Result<Delivery>, cx: &mut Context<Self>) {
        self.notice = None;
        let search = self.searching.take();
        match result {
            Ok(Delivery::Open(file, page)) => {
                self.start_index(file.clone(), cx);
                self.file = Some(file);
                self.show_page(page, cx);
                self.resume_navigation(cx);
            }
            Ok(Delivery::Page(page)) => self.show_page(page, cx),
            Ok(Delivery::Positioned(page, view, range, group)) => {
                if group.is_some_and(|g| g.upgrade().is_none()) {
                    return;
                }
                self.show_selection(page, view, range, cx);
            }
            Ok(Delivery::Match(len, page, group)) => {
                if group.is_some_and(|g| g.upgrade().is_none()) {
                    return;
                }
                let Some((_, view)) = search else { return };
                let offset = page.bytes.start;
                self.show_selection(page, view, 0..len, cx);
                self.notice = Some(t!("large-file.match", offset = offset));
            }
            Ok(Delivery::Rejected(message)) => self.notice = Some(message),
            Ok(Delivery::Missing) => self.notice = Some(t!("large-file.no-match")),
            Err(error) => {
                self.invalidate(cx);
                self.notice = Some(t!("large-file.open-failed", error = error));
            }
        }
        cx.notify();
    }
}

impl Render for LargeFileViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let len = self.file.as_ref().map_or(0, |file| file.len());
        let unavailable = self.file.is_none();
        let mut layout = div().flex().flex_col().gap_1().p_2().min_w_0().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(t!("large-file.title"))
                .when(self.file.is_some(), |row| row.child(self.progress(len)))
                .when(self.index.running, |row| {
                    row.child(
                        Button::new("log-cancel")
                            .label(t!("common.cancel"))
                            .on_click(cx.listener(|viewer, _, _, cx| viewer.cancel_index(cx))),
                    )
                })
                .child(
                    Button::new("log-refresh")
                        .label(t!("large-file.refresh"))
                        .on_click(cx.listener(|viewer, _, _, cx| viewer.refresh(cx))),
                ),
        );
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
                        .items_center()
                        .child(
                            Checkbox::new("log-regex")
                                .label(t!("find.regular-expression"))
                                .checked(self.regex)
                                .on_click(cx.listener(|v, checked: &bool, _, cx| {
                                    v.cancel_find(cx);
                                    v.results_own_notice = false;
                                    v.regex = *checked;
                                    v.notice = None;
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1().min_w_0().child(Input::new(&self.line)))
                        .child(
                            Button::new("log-line")
                                .label(t!("find.go"))
                                .on_click(cx.listener(|viewer, _, _, cx| viewer.line_jump(cx))),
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
                        .items_center()
                        .child(
                            Checkbox::new("log-wrap")
                                .label(t!("find.wrap-around"))
                                .checked(self.bar.read(cx).options.wrap_around)
                                .on_click(cx.listener(|viewer, checked: &bool, _, cx| {
                                    viewer.bar.update(cx, |bar, cx| {
                                        bar.set_options(
                                            |options| options.wrap_around = *checked,
                                            cx,
                                        )
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("log-previous")
                                .label(t!("find.find-previous"))
                                .on_click(cx.listener(|viewer, _, _, cx| {
                                    viewer.find(Direction::Backward, cx)
                                })),
                        )
                        .child(
                            Button::new("large-file-find")
                                .label(t!("large-file.find-next"))
                                .disabled(unavailable)
                                .on_click(cx.listener(|viewer, _, _, cx| {
                                    viewer.find(Direction::Forward, cx)
                                })),
                        )
                        .child(
                            Button::new("log-find-all")
                                .label(t!("find.find-all"))
                                .tooltip(t!("find.find-all-in-current-document"))
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(FindAll))),
                        ),
                );
        }
        layout.when_some(self.notice.clone(), |layout, text| layout.child(text))
    }
}
