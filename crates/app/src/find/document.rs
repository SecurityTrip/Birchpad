//! Find All in Current Document. One worker and one replaceable pending snapshot per window.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use birchpad_core::search::{LineHit, Query, Searcher, line_hits, match_hits};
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
    completed: Option<Completed>,
    #[cfg(feature = "test-support")]
    cache_hit: bool,
    #[cfg(feature = "test-support")]
    frame: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(feature = "test-support")]
    first_delivery: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(feature = "test-support")]
    pause: Option<futures::channel::oneshot::Receiver<()>>,
}

// One completed sparse result per window. Keep independent rows so that
// removing or folding history cannot change what a repeat search delivers.
struct Completed {
    buffer: WeakEntity<Buffer>,
    revision: RevisionId,
    query: Query,
    range: Range<usize>,
    // Preserve the reference stream's batch boundaries: its first line can
    // continue at the start of the next batch.
    batches: Arc<Vec<Vec<LineHit>>>,
    count: usize,
    bytes: usize,
}

impl Completed {
    fn eligible(scope: usize, pattern: usize) -> bool {
        scope >= 1024 * 1024 && pattern <= 4096
    }

    fn fits(count: usize, bytes: usize) -> bool {
        count <= 8192 && bytes <= 8 * 1024 * 1024
    }

    fn retain(&mut self, rows: &[LineHit]) -> bool {
        self.bytes += rows
            .iter()
            .map(|r| {
                size_of::<LineHit>() + r.text.len() + r.highlights.len() * size_of::<Range<usize>>()
            })
            .sum::<usize>();
        self.count += rows.len();
        if !Self::fits(self.count, self.bytes) {
            return false;
        }
        Arc::make_mut(&mut self.batches).push(rows.to_vec());
        true
    }
}

struct Source {
    log: Option<std::sync::Weak<()>>,
    collecting: Option<Completed>,
    buffer: WeakEntity<Buffer>,
    revision: RevisionId,
    token: Arc<AtomicBool>,
    pending_status: String,
}

enum Input {
    Log(Arc<birchpad_io::large_file::LargeFile>, Query),
    Text {
        cached: Option<Arc<Vec<Vec<LineHit>>>>,
        text: Rope,
        range: Range<usize>,
        searcher: Searcher,
    },
}

struct Job {
    input: Input,
    grouped: bool,
    window: AnyWindowHandle,
    cancel: Arc<AtomicBool>,
    #[cfg(feature = "test-support")]
    pause: Option<futures::channel::oneshot::Receiver<()>>,
}

impl Workspace {
    #[cfg(feature = "test-support")]
    pub fn document_cache_fits(scope: usize, pattern: usize, count: usize, bytes: usize) -> bool {
        Completed::eligible(scope, pattern) && Completed::fits(count, bytes)
    }
    #[cfg(feature = "test-support")]
    pub fn used_document_cache(&self) -> bool {
        self.document_search.cache_hit
    }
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

    #[cfg(feature = "test-support")]
    pub fn hold_first_delivery(&mut self) -> futures::channel::oneshot::Sender<()> {
        let (send, wait) = futures::channel::oneshot::channel();
        self.document_search.first_delivery = Some(wait);
        send
    }

    pub(crate) fn find_all_log(&mut self, query: Query, window: &Window, cx: &mut Context<Self>) {
        self.stop_document_search(cx);
        let Some(log) = self.active_log(cx) else {
            return;
        };
        let Some(file) = log.read(cx).file.clone() else {
            return;
        };
        let max = birchpad_io::large_file::MAX_QUERY_BYTES;
        if query.pattern.is_empty() || query.pattern.len() > max {
            log.update(cx, |log, cx| {
                log.search_error(t!("large-file.invalid-query", max = max), cx)
            });
            return;
        }
        log.update(cx, |log, cx| log.prepare_results(cx));
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let buffer = view.read(cx).buffer.clone();
        let buffer = buffer.downgrade();
        self.submit_search(buffer, Input::Log(file, query), window, cx);
    }

    fn submit_search(
        &mut self,
        buffer: WeakEntity<Buffer>,
        mut input: Input,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = buffer.upgrade() else {
            return;
        };
        let revision = source.read(cx).doc().revision();
        let grouped = cx
            .try_global::<birchpad_ui::AppState>()
            .is_none_or(|s| s.settings.searching.one_entry_per_line);
        let mut collecting = None;
        let (pattern, rows, epoch) = match &mut input {
            Input::Log(_, query) => {
                let Some(log) = self.logs.get(&source.entity_id()) else {
                    return;
                };
                let epoch = Arc::downgrade(&log.read(cx).revision);
                let rows = FileResults::log(
                    buffer.clone(),
                    epoch.clone(),
                    source.read(cx).display_name(),
                );
                (query.pattern.as_str(), rows, Some(epoch))
            }
            Input::Text {
                range,
                searcher,
                cached,
                ..
            } => {
                let name = source.read(cx).path().map_or_else(
                    || source.read(cx).display_name(),
                    |path| path.display().to_string(),
                );
                let file =
                    FileResults::new(ResultLocation::Buffer(buffer.clone()), name, Vec::new(), 0);
                let range = &*range;
                *cached = self
                    .document_search
                    .completed
                    .as_ref()
                    .filter(|entry| {
                        grouped
                            && entry.buffer == buffer
                            && entry.revision == revision
                            && &entry.range == range
                            && &entry.query == searcher.query()
                    })
                    .map(|entry| entry.batches.clone());
                #[cfg(feature = "test-support")]
                {
                    self.document_search.cache_hit = cached.is_some();
                }
                collecting = (grouped
                    && cached.is_none()
                    && Completed::eligible(range.len(), searcher.query().pattern.len()))
                .then(|| Completed {
                    buffer: buffer.clone(),
                    revision,
                    query: searcher.query().clone(),
                    range: range.clone(),
                    batches: Default::default(),
                    count: 0,
                    bytes: 0,
                });
                (searcher.query().pattern.as_str(), file, None)
            }
        };
        let token = self
            .search_results
            .update(cx, |panel, cx| panel.begin(pattern, rows, cx));
        let pending_status = format!("{}: …", t!("find.find-all"));
        self.report(Some(pending_status.clone()), false, cx);

        self.document_search.active = Some(Source {
            log: epoch,
            collecting,
            buffer,
            revision,
            token: token.clone(),
            pending_status,
        });
        self.document_search.pending = Some(Job {
            input,
            grouped,
            window: window.window_handle(),
            cancel: token,
            #[cfg(feature = "test-support")]
            pause: self.document_search.pause.take(),
        });
        cx.notify();
        self.start_pending_search(cx);
    }

    pub(crate) fn same_log_search(&self, buffer: &Entity<Buffer>, cx: &App) -> bool {
        self.document_search.active.as_ref().is_some_and(|s| {
            s.buffer == buffer.downgrade()
                && s.log
                    .as_ref()
                    .and_then(|epoch| epoch.upgrade())
                    .is_some_and(|epoch| {
                        self.logs
                            .get(&buffer.entity_id())
                            .is_some_and(|log| Arc::ptr_eq(&log.read(cx).revision, &epoch))
                    })
        })
    }

    pub(super) fn search_document(
        &mut self,
        searcher: Searcher,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let range = self.scope(&view, cx).range;
        let view = view.read(cx);
        let text = view.text(cx).clone();
        let buffer = view.buffer.downgrade();
        self.submit_search(
            buffer,
            Input::Text {
                cached: None,
                text,
                range,
                searcher,
            },
            window,
            cx,
        );
    }

    pub(crate) fn invalidate_search(&mut self, buffer: &Entity<Buffer>, cx: &mut Context<Self>) {
        if self
            .document_search
            .completed
            .as_ref()
            .is_some_and(|entry| entry.buffer == buffer.downgrade())
        {
            self.document_search.completed = None;
        }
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
                    (if s.log.is_some() {
                        self.same_log_search(&buffer, cx)
                    } else {
                        buffer.read(cx).doc().revision() == s.revision
                    }) && self.view_of_buffer(&buffer, cx).is_some()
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
        let mut first_delivery = self.document_search.first_delivery.take();
        #[cfg(feature = "test-support")]
        let single_hits = withheld.is_some();
        let (mut sender, mut receiver) = mpsc::channel(4);
        let worker = cx.background_spawn(async move {
            #[cfg(feature = "test-support")]
            let mut pause = job.pause;
            #[cfg(not(feature = "test-support"))]
            let single_hits = false;
            let (cached, text, range, searcher) = match job.input {
                Input::Log(file, query) => {
                    let mut scan = match file.scan(&query, job.grouped) {
                        Ok(scan) => scan,
                        Err(e) => return Some(e),
                    };
                    loop {
                        match scan.next_batch(&job.cancel) {
                            Ok(Some(lines)) if lines.is_empty() => continue,
                            Ok(Some(lines)) => {
                                if sender.send(lines).await.is_err() {
                                    return None;
                                }
                                #[cfg(feature = "test-support")]
                                if let Some(resume) = pause.take() {
                                    let _ = resume.await;
                                }
                            }
                            Ok(None) => return None,
                            Err(e) => return Some(e),
                        }
                    }
                }
                Input::Text {
                    cached,
                    text,
                    range,
                    searcher,
                } => (cached, text, range, searcher),
            };
            if let Some(batches) = cached {
                for batch in batches.iter() {
                    if job.cancel.load(Ordering::Relaxed)
                        || sender.send(batch.to_vec()).await.is_err()
                    {
                        break;
                    }
                }
                return None;
            }
            if job.grouped
                && !single_hits
                && let Some(blocks) =
                    searcher.document_blocks(&text, range.clone(), job.cancel.clone())
            {
                for block in blocks {
                    let rows = match block {
                        Ok(rows) => rows,
                        Err(error) => {
                            return Some(birchpad_io::large_file::ScanError::Query(
                                error.to_string(),
                            ));
                        }
                    };
                    if rows.is_empty() {
                        continue;
                    }
                    if job.cancel.load(Ordering::Relaxed) || sender.send(rows).await.is_err() {
                        return None;
                    }
                    #[cfg(feature = "test-support")]
                    if let Some(resume) = pause.take() {
                        let _ = resume.await;
                    }
                }
                return None;
            }
            let input = searcher.input(&text, range);
            let batches = input.batches(&job.cancel);
            #[cfg(feature = "test-support")]
            let batches: Box<dyn Iterator<Item = _> + Send + '_> = if single_hits {
                Box::new(batches.flatten().map(|hit| vec![hit]))
            } else {
                Box::new(batches)
            };
            for matches in batches {
                let lines = if job.grouped {
                    line_hits(&text, &matches)
                } else {
                    match_hits(&text, &matches)
                };
                if sender.send(lines).await.is_err() {
                    break;
                }
                #[cfg(feature = "test-support")]
                if let Some(resume) = pause.take() {
                    let _ = resume.await;
                }
            }
            searcher
                .failure()
                .map(|e| birchpad_io::large_file::ScanError::Query(e.to_string()))
        });
        cx.spawn(async move |this, cx| {
            // Charge deliveries to the actual frame. If production is slower than
            // rendering, the acknowledgement will already be ready at the limit.
            let mut deliveries = 0;
            let mut frame = None;
            while let Some(lines) = receiver.next().await {
                #[cfg(feature = "test-support")]
                if let Some(ready) = first_delivery.take() {
                    let _ = ready.await;
                }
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
                        if let Some(source) = &mut this.document_search.active
                            && let Some(entry) = &mut source.collecting
                            && !entry.retain(&lines)
                        {
                            source.collecting = None;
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
        error: Option<birchpad_io::large_file::ScanError>,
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
        if let Some(message) = &error
            && let Some(source) = &self.document_search.active
            && source.log.is_some()
            && let Some(buffer) = source.buffer.upgrade()
            && let Some(log) = self.logs.get(&buffer.entity_id())
        {
            log.update(cx, |log, cx| match message {
                birchpad_io::large_file::ScanError::Source(e) => {
                    log.source_failure(e.to_string(), cx)
                }
                birchpad_io::large_file::ScanError::Query(message) => {
                    log.results_error(message.clone(), cx)
                }
            });
        }
        let error = error.map(|e| e.to_string());
        let Some(hits) = self
            .search_results
            .update(cx, |panel, cx| panel.finish(token, error.clone(), cx))
        else {
            return;
        };
        if error.is_none()
            && let Some(entry) = self
                .document_search
                .active
                .as_mut()
                .and_then(|s| s.collecting.take())
        {
            self.document_search.completed = Some(entry);
        }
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
