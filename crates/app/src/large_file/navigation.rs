//! Resolve source positions before selecting anything in the fragment editor.
use super::{Delivery, EditorView, LargeFile, LargeFileViewer, Request};
use birchpad_cli::CaretTarget;
use birchpad_io::large_file::VIEWPORT_BYTES;
use gpui_kit::{Context, Entity, WeakEntity};
use std::{
    io,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) enum Target {
    End,
    Caret(CaretTarget),
    FileMatch {
        line: usize,
        target: Range<usize>,
        group: std::sync::Weak<()>,
    },
}

pub(super) struct Jump {
    view: WeakEntity<EditorView>,
    target: Target,
    grid: birchpad_view::Grid,
}

impl LargeFileViewer {
    pub(crate) fn navigate(
        &mut self,
        view: &Entity<EditorView>,
        target: Target,
        cx: &mut Context<Self>,
    ) {
        // An initial read or refresh must finish before we can use its file.
        if self.file.is_none() && !self.busy {
            return;
        }
        if self.file.is_some() {
            self.cancelled.store(true, Ordering::Relaxed);
            self.pending = None;
            self.searching = None;
        }
        self.waiting = Some(Jump {
            view: view.downgrade(),
            target,
            grid: view.read(cx).display.config().grid(),
        });
        self.resume_navigation(cx);
    }

    pub(super) fn resume_navigation(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let Some(jump) = self.waiting.take() else {
            return;
        };
        let line = match jump.target {
            Target::Caret(CaretTarget::LineColumn { line, .. }) => Some(line as u64),
            Target::FileMatch {
                line, ref group, ..
            } => {
                if group.upgrade().is_none() {
                    return;
                }
                Some(line as u64 + 1)
            }
            _ => None,
        };
        let index = &self.index.lines;
        let mut start = 0;
        if let Some(line) = line {
            if self.index.running && (index.scanned() == 0 || line > index.available()) {
                self.waiting = Some(jump);
                return;
            }
            if line > index.available() && index.scanned() < file.len() {
                self.search_error(t!("large-file.not-indexed"), cx);
                return;
            }
            if line > index.available() && matches!(jump.target, Target::FileMatch { .. }) {
                self.search_error(t!("io.log-source-changed"), cx);
                return;
            }
            start = index.line_start(line.clamp(1, index.available())).unwrap();
        } else if matches!(jump.target, Target::End) && index.scanned() == file.len() {
            // Keep the last line at the top when it fits. For a trailing
            // empty line retain context from the preceding text.
            start = index
                .line_start(index.available())
                .filter(|&at| at < file.len())
                .unwrap_or(0);
        }
        self.notice = None;
        self.request(Request::Navigate(file, jump, start), cx);
    }
}

impl Jump {
    pub(super) fn read(
        self,
        file: &LargeFile,
        start: u64,
        stop: &AtomicBool,
    ) -> io::Result<Delivery> {
        let mut group = None;
        let (page, range) = match self.target {
            Target::Caret(CaretTarget::Position(byte)) if (byte as u64) < file.len() => {
                (file.viewport(byte as u64)?, 0..0)
            }
            Target::End | Target::Caret(CaretTarget::Position(_)) => {
                let page = file.viewport(start.max(file.len().saturating_sub(VIEWPORT_BYTES)))?;
                let end = page.text.len();
                (page, end..end)
            }
            Target::FileMatch {
                target,
                group: guard,
                ..
            } => {
                group = Some(guard);
                match file.file_match(start, target.clone()) {
                    Ok(page) => (page, 0..target.len()),
                    Err(birchpad_io::large_file::ScanError::Source(error)) => return Err(error),
                    Err(error) => return Ok(Delivery::Rejected(error.to_string())),
                }
            }
            Target::Caret(CaretTarget::LineColumn { column, .. }) => {
                // Carry the visual column across fragments of an unbroken row.
                let mut offset = start;
                let mut col = 0;
                let wanted = column.saturating_sub(1);
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    let page = file.viewport(offset)?;
                    let text = birchpad_core::Rope::from(page.text.as_str());
                    let line = birchpad_core::motion::line_range(&text, 0);
                    let (pos, reached) =
                        birchpad_view::pos_at_column(&text, line, col, wanted, self.grid);
                    if reached >= wanted
                        || pos < text.len()
                        || page.bytes.end == file.len()
                        || text.len() == 0
                    {
                        break (page, pos..pos);
                    }
                    offset = page.bytes.end;
                    col = reached;
                }
            }
        };
        Ok(Delivery::Positioned(page, self.view, range, group))
    }
}
