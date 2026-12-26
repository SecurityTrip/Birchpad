//! Publish small index batches without replacing the editor's current text.
use super::*;
use crate::buffer::LogWindow;
use birchpad_io::large_file::LineIndex;

#[derive(Default)]
pub(super) struct Indexing {
    pub lines: LineIndex,
    pub running: bool,
    pub stop: Arc<AtomicBool>,
    #[cfg(feature = "test-support")]
    pub pause: Option<futures::channel::oneshot::Receiver<()>>,
    #[cfg(feature = "test-support")]
    pub pause_first: bool,
}

impl Drop for Indexing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl LargeFileViewer {
    pub fn line_field(&self) -> Entity<InputState> {
        self.line.clone()
    }

    #[cfg(feature = "test-support")]
    pub fn pause_after_index_prefix(&mut self) -> futures::channel::oneshot::Sender<()> {
        let (send, wait) = futures::channel::oneshot::channel();
        self.index.pause = Some(wait);
        send
    }

    #[cfg(feature = "test-support")]
    pub fn pause_before_first_index_batch(&mut self) -> futures::channel::oneshot::Sender<()> {
        self.index.pause_first = true;
        self.pause_after_index_prefix()
    }

    pub fn cancel_index(&mut self, cx: &mut Context<Self>) {
        self.index.stop.store(true, Ordering::Relaxed);
        self.index.running = false;
        self.resume_navigation(cx);
        cx.notify();
    }

    pub(super) fn start_index(&mut self, file: Arc<LargeFile>, cx: &mut Context<Self>) {
        self.index.running = true;
        let stop = self.index.stop.clone();
        cx.spawn(async move |this, cx| {
            let mut start = 0;
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let source = file.clone();
                let cancelled = stop.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { source.index_batch(start, &cancelled) })
                    .await;
                #[cfg(feature = "test-support")]
                if let Ok(Some(wait)) = this.update(cx, |viewer, _| {
                    if !Arc::ptr_eq(&stop, &viewer.index.stop)
                        || (start == 0 && !viewer.index.pause_first)
                    {
                        return None;
                    }
                    viewer.index.pause.take()
                }) {
                    let _ = wait.await;
                }
                let Ok(Some(next)) = this.update(cx, |viewer, cx| {
                    if stop.load(Ordering::Relaxed) || !Arc::ptr_eq(&stop, &viewer.index.stop) {
                        return None;
                    }
                    let batch = match result {
                        Ok(batch) => batch,
                        Err(error) => {
                            viewer.invalidate(cx);
                            viewer.notice = Some(t!("large-file.open-failed", error = error));
                            cx.notify();
                            return None;
                        }
                    };
                    viewer.index.lines.extend(batch);
                    let scanned = viewer.index.lines.scanned();
                    viewer.index.running = scanned < file.len();
                    viewer.update_coordinates(cx);
                    viewer.resume_navigation(cx);
                    cx.notify();
                    viewer.index.running.then_some(scanned)
                }) else {
                    break;
                };
                start = next;
            }
        })
        .detach();
    }

    pub(super) fn update_coordinates(&self, cx: &mut Context<Self>) {
        let window = self.page.as_ref().map_or_else(LogWindow::default, |page| {
            self.index.lines.window(page.bytes.start)
        });
        self.buffer
            .update(cx, |buffer, cx| buffer.set_log_window(window, cx));
    }

    pub(crate) fn scroll_to_end(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.go_to_line(self.index.lines.tail_start(rows), cx);
    }

    pub(crate) fn go_to_line(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(file) = &self.file else { return };
        if number == 0 {
            self.notice = Some(t!("find.lines-are-numbered-from-1"));
            cx.notify();
        } else if let Some(start) = self.index.lines.line_start(number) {
            self.go_to(start, cx);
        } else {
            self.notice = Some(if self.index.lines.scanned() < file.len() {
                t!("large-file.not-indexed")
            } else {
                t!("large-file.invalid-line")
            });
            cx.notify();
        }
    }

    pub(super) fn line_jump(&mut self, cx: &mut Context<Self>) {
        let number = self.line.read(cx).value().trim().parse().unwrap_or(0);
        self.go_to_line(number, cx);
    }

    pub(super) fn progress(&self, len: u64) -> String {
        let count = self.index.lines.available();
        if self.index.running {
            let percent = (self.index.lines.scanned() as f64 / len.max(1) as f64 * 100.) as u64;
            t!("large-file.indexing", percent = percent)
        } else if self.index.lines.scanned() < len {
            t!("large-file.cancelled")
        } else {
            t!("large-file.lines", count = count)
        }
    }
}
