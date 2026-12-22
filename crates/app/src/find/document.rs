//! Find All in Current Document. One worker and one replaceable pending snapshot per window.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use birchpad_core::search::{SearchError, Searcher, line_hits};
use birchpad_core::{RevisionId, Rope};
use futures::{SinkExt, StreamExt, channel::mpsc};
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Context, Entity, WeakEntity, Window};

use super::plural;
use crate::buffer::Buffer;
use crate::search_results::{FileResults, ResultLocation};
use crate::workspace::Workspace;

#[derive(Default)]
pub(crate) struct DocumentSearch {
    active: Option<Source>,
    pending: Option<Job>,
    busy: bool,
    #[cfg(feature = "test-support")]
    frame: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(feature = "test-support")]
    pause: Option<futures::channel::oneshot::Receiver<()>>,
}

struct Source {
    buffer: WeakEntity<Buffer>,
    revision: RevisionId,
    token: Arc<AtomicBool>,
    pending_status: String,
}

struct Job {
    window: AnyWindowHandle,
    text: Rope,
    range: Range<usize>,
    searcher: Searcher,
    cancel: Arc<AtomicBool>,
    #[cfg(feature = "test-support")]
    pause: Option<futures::channel::oneshot::Receiver<()>>,
}

impl Workspace {
    pub(crate) fn stop_document_search(&mut self, cx: &mut Context<Self>) {
        if self.document_search.active.is_some() {
            self.document_search.pending = None;
            self.search_results.update(cx, |panel, cx| panel.stop(cx));
            self.report_document(t!("find-in-files.stopped"), false, cx);
        }
    }

    #[cfg(feature = "test-support")]
    /// Deliver one hit per batch and manually acknowledge the first frame.
    pub fn withhold_search_frame(&mut self) -> futures::channel::oneshot::Sender<()> {
        let (sender, receiver) = futures::channel::oneshot::channel();
        self.document_search.frame = Some(receiver);
        sender
    }

    #[cfg(feature = "test-support")]
    pub fn pause_after_first_result(&mut self) -> futures::channel::oneshot::Sender<()> {
        let (sender, receiver) = futures::channel::oneshot::channel();
        self.document_search.pause = Some(receiver);
        sender
    }

    pub(super) fn search_document(
        &mut self,
        searcher: Searcher,
        pattern: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let range = self.scope(&view, cx).range;
        let view = view.read(cx);
        let buffer = view.buffer.read(cx);
        let revision = buffer.doc().revision();
        let text = view.text(cx).clone();
        let name = buffer
            .path()
            .map_or_else(|| buffer.display_name(), |path| path.display().to_string());
        let buffer = view.buffer.downgrade();
        let file = FileResults::new(ResultLocation::Buffer(buffer.clone()), name, Vec::new(), 0);
        let token = self
            .search_results
            .update(cx, |panel, cx| panel.begin(pattern, file, cx));
        let pending_status = format!("{}: …", t!("find.find-all"));
        self.report(Some(pending_status.clone()), false, cx);
        self.document_search.active = Some(Source {
            buffer,
            revision,
            token: token.clone(),
            pending_status,
        });
        self.document_search.pending = Some(Job {
            window: window.window_handle(),
            text,
            range,
            searcher,
            cancel: token,
            #[cfg(feature = "test-support")]
            pause: self.document_search.pause.take(),
        });
        cx.notify();
        self.start_pending_search(cx);
    }

    pub(crate) fn invalidate_search(&mut self, buffer: &Entity<Buffer>, cx: &mut Context<Self>) {
        if self
            .document_search
            .active
            .as_ref()
            .is_some_and(|s| s.buffer == buffer.downgrade())
        {
            self.search_results.update(cx, |panel, cx| panel.stop(cx));
        }
    }

    pub(super) fn search_stopped(&mut self, token: &Arc<AtomicBool>, cx: &mut Context<Self>) {
        if self
            .document_search
            .active
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(&s.token, token))
        {
            self.document_search.pending = None;
            self.report_document(t!("find-in-files.stopped"), false, cx);
        }
    }

    fn accepts(&self, token: &Arc<AtomicBool>, cx: &App) -> bool {
        self.document_search.active.as_ref().is_some_and(|s| {
            Arc::ptr_eq(&s.token, token)
                && !token.load(Ordering::Relaxed)
                && s.buffer.upgrade().is_some_and(|buffer| {
                    buffer.read(cx).doc().revision() == s.revision
                        && self.view_of_buffer(&buffer, cx).is_some()
                })
        })
    }

    fn start_pending_search(&mut self, cx: &mut Context<Self>) {
        if self.document_search.busy {
            return;
        }
        let Some(job) = self.document_search.pending.take() else {
            return;
        };
        if job.cancel.load(Ordering::Relaxed) {
            return;
        }
        self.document_search.busy = true;
        let token = job.cancel.clone();
        let window = job.window;
        #[cfg(feature = "test-support")]
        let mut withheld = self.document_search.frame.take();
        #[cfg(feature = "test-support")]
        let single_hits = withheld.is_some();
        let (mut sender, mut receiver) = mpsc::channel(4);
        let worker = cx.background_spawn(async move {
            #[cfg(feature = "test-support")]
            let mut pause = job.pause;
            let input = job.searcher.input(&job.text, job.range);
            let batches = input.batches(&job.cancel);
            #[cfg(feature = "test-support")]
            let batches: Box<dyn Iterator<Item = _> + Send + '_> = if single_hits {
                Box::new(batches.flatten().map(|hit| vec![hit]))
            } else {
                Box::new(batches)
            };
            for matches in batches {
                let lines = line_hits(&job.text, &matches);
                if sender.send(lines).await.is_err() {
                    break;
                }
                #[cfg(feature = "test-support")]
                if let Some(resume) = pause.take() {
                    let _ = resume.await;
                }
            }
            job.searcher.failure()
        });
        cx.spawn(async move |this, cx| {
            // Charge deliveries to the actual frame. If production is slower than
            // rendering, the acknowledgement will already be ready at the limit.
            let mut deliveries = 0;
            let mut frame = None;
            while let Some(lines) = receiver.next().await {
                if deliveries == 0 {
                    let (sent, ready) = futures::channel::oneshot::channel();
                    if cx
                        .update_window(window, |_, window, _| {
                            window.on_next_frame(move |_, _| {
                                let _ = sent.send(());
                            });
                        })
                        .is_err()
                    {
                        break;
                    }
                    #[cfg(feature = "test-support")]
                    let ready = withheld.take().unwrap_or(ready);
                    frame = Some(ready);
                }
                let accepted = this
                    .update(cx, |this, cx| {
                        if !this.accepts(&token, cx) {
                            return false;
                        }
                        this.search_results
                            .update(cx, |panel, cx| panel.append(&token, lines, cx));
                        true
                    })
                    .unwrap_or(false);
                if !accepted {
                    break;
                }
                deliveries += 1;
                if deliveries == 16 {
                    // A minimized window can suspend presentation indefinitely.
                    if let Some(ready) = frame.take() {
                        let timeout = cx.background_executor().timer(Duration::from_millis(100));
                        futures::future::select(ready, timeout).await;
                    }
                    deliveries = 0;
                }
            }
            drop(receiver);
            // Cancelling the UI is immediate. Wait for actual worker exit before
            // taking the newest queued snapshot, even for an uninterruptible regex call.
            let failure = worker.await;
            this.update(cx, |this, cx| {
                this.document_search.busy = false;
                this.complete_search(&token, failure, cx);
                this.start_pending_search(cx);
            })
            .ok();
        })
        .detach();
    }

    fn complete_search(
        &mut self,
        token: &Arc<AtomicBool>,
        failure: Option<SearchError>,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts(token, cx) {
            if self
                .document_search
                .active
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(&s.token, token))
            {
                self.search_results.update(cx, |panel, cx| panel.stop(cx));
            }
            return;
        }
        let error = failure.map(|error| error.to_string());
        let Some(hits) = self
            .search_results
            .update(cx, |panel, cx| panel.finish(token, error.clone(), cx))
        else {
            return;
        };
        let failed = error.is_some() || hits == 0;
        let message = error.unwrap_or_else(|| plural(hits, "hit", "hits"));
        self.report_document(message, failed, cx);
    }

    // Count, Find Next or a new dialog may now own the find bar's status.
    fn report_document(&mut self, message: String, failed: bool, cx: &mut Context<Self>) {
        // Compare with the original prompt even if the user has since changed languages.
        if let Some(source) = self.document_search.active.take()
            && self.find_bar.read(cx).status == Some((source.pending_status, false))
        {
            self.report(
                Some(format!("{}: {message}", t!("find.find-all"))),
                failed,
                cx,
            );
        }
    }
}
