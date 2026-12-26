//! A log owns its query. Direction and wrap follow the workspace Find options.
use super::{LargeFileViewer, Request, Workspace};
use birchpad_core::search::{Direction, Query, SearchMode};
use gpui_kit::{App, Context, Entity, Window};

impl Workspace {
    pub(crate) fn active_log(&self, cx: &App) -> Option<Entity<LargeFileViewer>> {
        let view = self.active_view(cx)?;
        self.logs.get(&view.read(cx).buffer.entity_id()).cloned()
    }

    pub(crate) fn panel_log_find(
        &self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(log) = self.active_log(cx) else {
            return false;
        };
        let query = self.find_bar.read(cx).query(cx);
        log.update(cx, |log, cx| {
            if !birchpad_io::large_file::supports_log_options(&query) {
                log.cancel_find(cx);
                log.notice = Some(t!("large-file.unsupported"));
                cx.notify();
                return;
            }
            log.regex = query.mode == SearchMode::Regex;
            log.query.update(cx, |input, cx| {
                input.set_value(query.pattern.clone(), window, cx)
            });
            log.run_find(query, direction, cx);
        });
        true
    }
}

impl LargeFileViewer {
    pub(crate) fn reveal_result(
        &mut self,
        view: &Entity<crate::editor::EditorView>,
        target: std::ops::Range<usize>,
        group: std::sync::Weak<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file.clone() else {
            return;
        };
        self.searching = Some((self.query.read(cx).value().to_string(), view.downgrade()));
        self.request(
            Request::Reveal(file, target.start as u64..target.end as u64, group),
            cx,
        );
    }

    pub(crate) fn source_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.invalidate(cx);
        self.search_error(t!("large-file.open-failed", error = message), cx);
    }

    pub(crate) fn prepare_results(&mut self, cx: &mut Context<Self>) {
        self.cancel_find(cx);
        self.results_own_notice = true;
        self.notice = None;
        cx.notify();
    }

    // The panel token already excludes superseded groups. A later Find
    // or navigation can independently take over the viewer's status.
    pub(crate) fn results_error(&mut self, message: String, cx: &mut Context<Self>) {
        if self.results_own_notice && self.notice.is_none() {
            self.search_error(message, cx);
        }
    }

    pub(crate) fn search_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.notice = Some(message);
        cx.notify();
    }
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.query.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn cancel_find(&mut self, cx: &mut Context<Self>) {
        if self.searching.take().is_some() {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self.pending = None;
            self.notice = None;
            cx.notify();
        }
    }

    pub(crate) fn find(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.run_find(self.log_query(cx), direction, cx);
    }

    pub(super) fn log_query(&self, cx: &App) -> Query {
        Query {
            pattern: self.query.read(cx).value().to_string(),
            mode: if self.regex {
                SearchMode::Regex
            } else {
                SearchMode::Normal
            },
            match_case: true,
            ..Default::default()
        }
    }

    pub(crate) fn find_selection(
        &mut self,
        token: String,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.regex = false;
        self.query
            .update(cx, |input, cx| input.set_value(token, window, cx));
        self.find(direction, cx);
    }

    pub(crate) fn find_literal(
        &mut self,
        query: String,
        direction: Direction,
        cx: &mut Context<Self>,
    ) {
        self.run_find(
            Query {
                pattern: query,
                match_case: true,
                ..Default::default()
            },
            direction,
            cx,
        );
    }

    fn run_find(&mut self, query: Query, direction: Direction, cx: &mut Context<Self>) {
        let (Some(file), Some(page), Some(view)) =
            (self.file.clone(), self.page.as_ref(), self.view.upgrade())
        else {
            return;
        };
        let selection = view.read(cx).selection.primary();
        let from = page.source_offset(match direction {
            Direction::Forward => selection.to(),
            Direction::Backward => selection.from(),
        });

        let max = birchpad_io::large_file::MAX_QUERY_BYTES;
        if query.pattern.is_empty() || query.pattern.len() > max {
            self.cancel_find(cx);
            self.notice = Some(t!("large-file.invalid-query", max = max));
            cx.notify();
            return;
        }
        let wrap = self.bar.read(cx).options.wrap_around;
        self.notice = Some(t!("large-file.searching"));
        self.searching = Some((query.pattern.clone(), view.downgrade()));
        self.request(Request::Find(file, query, from, direction, wrap), cx);
    }
}
