//! Find in Files: Find All and Replace in the files of a folder, as Notepad++'s Find in Files
//! tab does.
//!
//! The folder is listed with Notepad++'s filters ([`birchpad_io::files_in`]) and searched in the
//! background, a batch of files at a time, so that the panel counts the files searched and Stop
//! takes effect between batches. The matches go to the search results panel.
//!
//! Files that are open are searched as they are in their tabs, unsaved changes included, and
//! Replace in Files changes them there, as one undo step, without saving them. Other files are
//! read with the encoding detection of File > Open and written back in their own encoding, byte
//! order mark and line endings, through the same safe save as File > Save. Binary files (a zero
//! byte in the first 64 KB of text) are not searched; files that would not save back unchanged,
//! and read-only files, are not changed.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use birchpad_config::FindInFilesState;
use birchpad_core::Rope;
use birchpad_core::search::{Query, Searcher};
use birchpad_io::large_file::FileSearchError;
use birchpad_io::search_files::{Skipped, read_for_search, replace_in_file_if, search_text};
use birchpad_io::{Filters, FolderOptions};
use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, PromptLevel, WeakEntity, Window};

use crate::app_state::AppState;
use crate::editor::EditorView;
use crate::find::{FindTab, plural};
use crate::search_results::{FileResults, ResultLocation, SearchRun};
use crate::workspace::Workspace;

/// Files searched between two progress reports and chances to stop.
const BATCH: usize = 32;
/// Where and how to search, from the tab's fields.
#[derive(Debug, Clone)]
struct Request {
    root: PathBuf,
    filters: Filters,
    options: FolderOptions,
}

/// The files a search goes through.
enum FileSource {
    /// Those a folder holds, listed first.
    Listing(Request),
    /// These.
    Files(Vec<PathBuf>),
}

/// How many files were skipped, and why.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SkipCounts {
    failed: usize,
    binary: usize,
    not_exact: usize,
    read_only: usize,
}

impl SkipCounts {
    pub fn add(&mut self, skipped: Skipped) {
        match skipped {
            Skipped::Failed => self.failed += 1,
            Skipped::Binary => self.binary += 1,
            Skipped::NotExact => self.not_exact += 1,
            Skipped::ReadOnly => self.read_only += 1,
        }
    }

    /// "; 2 binary files and 1 read-only file skipped", or nothing.
    pub fn describe(&self) -> String {
        let parts: Vec<String> = [
            (self.failed, "plural.unreadable-files"),
            (self.binary, "plural.binary-files"),
            (self.not_exact, "plural.not-exactly-decodable-files"),
            (self.read_only, "plural.read-only-files"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, key)| birchpad_i18n::plural(key, count))
        .collect();
        match parts.as_slice() {
            [] => String::new(),
            [one] => format!("; {}", t!("find-in-files.skipped", files = one)),
            [rest @ .., last] => format!(
                "; {}",
                t!(
                    "find-in-files.skipped-several",
                    files = rest.join(", "),
                    last = last
                )
            ),
        }
    }
}

/// Resolve aliases off the UI thread. A hard link is one edit target,
/// and any alias of an open document must use its in-memory text.
async fn unique_files(
    files: Vec<PathBuf>,
    open: Vec<PathBuf>,
    logs: Vec<PathBuf>,
    cancel: &Arc<AtomicBool>,
    cx: &AsyncApp,
) -> Vec<PathBuf> {
    let cancel = cancel.clone();
    cx.background_spawn(async move {
        let open: HashMap<_, _> = open
            .into_iter()
            .map(|p| (birchpad_io::file_key(&p), p))
            .collect();
        // Two log tabs can share a file after rotation but still have
        // independent revisions and F4 targets. Replacement passes no logs.
        let mut log_paths = HashMap::new();
        for path in logs {
            log_paths
                .entry(birchpad_io::file_key(&path))
                .or_insert_with(Vec::new)
                .push(path);
        }
        let mut seen = HashSet::new();
        files
            .into_iter()
            .take_while(|_| !cancel.load(Ordering::Relaxed))
            .filter_map(|p| {
                let key = birchpad_io::file_key(&p);
                let log = if open.contains_key(&key) {
                    None
                } else {
                    log_paths.get(&key).and_then(|paths| {
                        birchpad_io::source_index(&p, paths.iter().map(PathBuf::as_path))
                    })
                };
                let path = open.get(&key).cloned().unwrap_or(p);
                seen.insert((key, log)).then_some(path)
            })
            .collect()
    })
    .await
}

/// Lists the files to search; reports a folder that cannot be listed and ends the run.
async fn list(
    this: &WeakEntity<Workspace>,
    request: &Request,
    search: Option<&SearchRun>,
    cancel: &Arc<AtomicBool>,
    what: &'static str,
    cx: &mut AsyncApp,
) -> Option<Vec<PathBuf>> {
    let (listing, stop) = (request.clone(), cancel.clone());
    let listed = cx
        .background_spawn(async move {
            birchpad_io::files_in(&listing.root, &listing.filters, listing.options, &stop)
        })
        .await;
    match listed {
        Ok(files) => Some(files),
        Err(error) => {
            let root = request.root.display();
            let message = match error.kind() {
                io::ErrorKind::NotFound => t!("find-file-status.not-found", path = root),
                io::ErrorKind::NotADirectory => t!("find-file-status.not-folder", path = root),
                _ => t!("find-file-status.cannot-read", path = root, error = error),
            };
            this.update(cx, |this, cx| {
                this.finish_files(cx);
                if search.is_none_or(|run| this.search_results.read(cx).is_current(run)) {
                    this.report(Some(format!("{}: {message}", t!(what))), true, cx);
                }
            })
            .ok();
            None
        }
    }
}

impl Workspace {
    /// The folder, filters and options of the tab, remembered for the next run. Problems are
    /// reported in the panel.
    fn files_request(
        &mut self,
        what: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Request> {
        self.follow_current_document(window, cx);
        let bar = self.find_bar.read(cx);
        let (filters_text, directory, folder) = (
            bar.filters(cx),
            bar.directory(cx).trim().to_owned(),
            bar.folder,
        );
        if directory.is_empty() {
            self.report(
                Some(format!(
                    "{}: {}",
                    t!(what),
                    t!("find-file-status.choose-folder")
                )),
                true,
                cx,
            );
            return None;
        }
        let filters = match Filters::parse(&filters_text) {
            Ok(filters) => filters,
            Err(error) => {
                self.report(Some(format!("{}: {error}", t!(what))), true, cx);
                return None;
            }
        };
        let root = std::path::absolute(&directory).unwrap_or_else(|_| PathBuf::from(&directory));
        // Checked before anything is asked or started; listing reports what fails later.
        let problem = match std::fs::metadata(&root) {
            Ok(metadata) if metadata.is_dir() => None,
            Ok(_) => Some("find-file-status.not-folder"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Some("find-file-status.not-found")
            }
            Err(_) => None,
        };
        if let Some(problem) = problem {
            let message = format!("{}: {}", t!(what), t!(problem, path = root.display()));
            self.report(Some(message), true, cx);
            return None;
        }
        AppState::update_state(cx, |state, _| {
            state.find_in_files = FindInFilesState {
                filters: filters_text,
                directory: Some(root.clone()),
                subfolders: folder.subfolders,
                hidden: folder.hidden,
                follow_current_document: folder.follow_current_document,
            };
        });
        Some(Request {
            root,
            filters,
            options: FolderOptions {
                subfolders: folder.subfolders,
                hidden: folder.hidden,
            },
        })
    }

    /// The open documents with a file, by path, one view each.
    fn open_files(&self, cx: &App) -> HashMap<PathBuf, Entity<EditorView>> {
        self.document_views(cx)
            .into_iter()
            .filter_map(|view| {
                let buffer = view.read(cx).buffer.read(cx);
                Some((buffer.path()?.to_owned(), view.clone()))
            })
            .collect()
    }

    /// Marks Find in Files as running; the flag stops it.
    fn start_files(&mut self, cx: &mut Context<Self>) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        self.find_bar.update(cx, |bar, cx| {
            bar.files_running = Some(cancel.clone());
            cx.notify();
        });
        cancel
    }

    fn finish_files(&mut self, cx: &mut Context<Self>) {
        self.find_bar.update(cx, |bar, cx| {
            bar.files_running = None;
            cx.notify();
        });
    }

    pub fn files_running(&self, cx: &App) -> bool {
        self.find_bar.read(cx).files_running.is_some()
    }

    /// Suggest the active document's folder for an empty field or an enabled preference.
    /// Only the explicit Follow current doc. checkbox can replace a manually chosen folder.
    pub fn follow_current_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bar = self.find_bar.read(cx);
        let suggest =
            AppState::global(cx).settings.searching.folder_from_document && !bar.directory_chosen();
        if bar.tab != FindTab::FindInFiles
            || !(suggest
                || bar.folder.follow_current_document
                || bar.directory(cx).trim().is_empty())
        {
            return;
        }
        let folder = self.active_view(cx).and_then(|view| {
            let buffer = view.read(cx).buffer.read(cx);
            buffer.path().and_then(Path::parent).map(Path::to_owned)
        });
        if let Some(folder) = folder {
            self.find_bar.update(cx, |bar, cx| {
                bar.set_document_directory(&folder, window, cx)
            });
        }
    }

    /// Find in Files... from a folder (Folder as Workspace): the tab with that folder.
    pub fn find_in_folder(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(
            &birchpad_commands::Invocation::new("search.find-in-files"),
            window,
            cx,
        )
        .ok();
        self.find_bar.update(cx, |bar, cx| {
            bar.set_directory(folder, window, cx);
        });
    }

    /// The "..." button: the folder dialog, starting from the Directory field.
    pub fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = PathBuf::from(self.find_bar.read(cx).directory(cx).trim());
        let start = if typed.is_dir() {
            typed
        } else {
            self.default_directory(cx)
        };
        cx.spawn_in(window, async move |this, cx| {
            let Some(folder) = crate::path_dialog::ask_folder(start, cx).await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.set_directory(&folder, window, cx));
            })
            .ok();
        })
        .detach();
    }

    /// Find All in the files of the folder: their matching lines go to the search results.
    pub fn find_in_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const WHAT: &str = "find-in-files.find-in-files";
        self.stop_document_search(cx);
        if self.files_running(cx) {
            return;
        }
        let Some((searcher, query)) = self.searcher(cx) else {
            return;
        };
        let Some(request) = self.files_request(WHAT, window, cx) else {
            return;
        };
        self.search_files(WHAT, searcher, query, FileSource::Listing(request), cx);
    }

    /// Search > Find in Projects: Find All in the files of the project panels chosen in the
    /// panel, read from their workspace files.
    pub fn find_in_projects(&mut self, cx: &mut Context<Self>) {
        const WHAT: &str = "find.find-in-projects";
        self.stop_document_search(cx);
        if self.files_running(cx) {
            return;
        }
        let Some((searcher, query)) = self.searcher(cx) else {
            return;
        };
        let panels = self.find_bar.read(cx).project_panels;
        let workspaces = AppState::global(cx).state.panels.projects.clone();
        let mut files: Vec<PathBuf> = Vec::new();
        for (index, chosen) in panels.iter().enumerate() {
            let Some(file) = workspaces.get(&(index + 1).to_string()).filter(|_| *chosen) else {
                continue;
            };
            match birchpad_config::ProjectWorkspace::load(file) {
                Ok(workspace) => {
                    for path in workspace.files() {
                        if !files.contains(&path) {
                            files.push(path);
                        }
                    }
                }
                Err(error) => {
                    self.report(Some(format!("{}: {error}", t!(WHAT))), true, cx);
                    return;
                }
            }
        }
        if files.is_empty() {
            self.report(Some(t!("find-in-files.no-project-files")), true, cx);
            return;
        }
        self.search_files(WHAT, searcher, query, FileSource::Files(files), cx);
    }

    /// Searches the files of `source` (open documents as they are in their tabs) and shows
    /// what it finds in the search results.
    fn search_files(
        &mut self,
        what: &'static str,
        searcher: Searcher,
        query: Query,
        source: FileSource,
        cx: &mut Context<Self>,
    ) {
        let mut open = self.open_files(cx);
        open.retain(|_, view| view.read(cx).buffer.read(cx).loading_progress().is_none());
        // Preferences > Searching > Find in Files: Ignore unsaved changes.
        if AppState::global(cx)
            .settings
            .searching
            .ignore_unsaved_changes
        {
            open.retain(|_, view| !view.read(cx).buffer.read(cx).is_modified());
        }
        let texts: Arc<HashMap<PathBuf, Rope>> = Arc::new(
            open.iter()
                .map(|(path, view)| (path.clone(), view.read(cx).text(cx).clone()))
                .collect(),
        );
        let buffers: HashMap<PathBuf, _> = open
            .into_iter()
            .map(|(path, view)| (path, view.read(cx).buffer.downgrade()))
            .collect();
        let ansi = AppState::global(cx).ansi;
        // A file result carries the log revision from the start of the search,
        // even if that tab is refreshed or closed before results are published.
        let logs = Arc::new(
            self.logs
                .values()
                .map(|viewer| {
                    let log = viewer.read(cx);
                    (
                        log.path.clone(),
                        log.file.clone(),
                        ResultLocation::LogFile {
                            group: Default::default(),
                            buffer: log.buffer.downgrade(),
                            revision: Arc::downgrade(&log.revision),
                        },
                    )
                })
                .collect::<Vec<_>>(),
        );
        let cancel = self.start_files(cx);
        let listing = SearchRun::new(&query.pattern, Vec::new(), 0);
        self.report(
            Some(format!("{}: {}", t!(what), t!("find-file-status.listing"))),
            false,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let files = match source {
                FileSource::Listing(request) => {
                    let Some(files) =
                        list(&this, &request, Some(&listing), &cancel, what, cx).await
                    else {
                        return;
                    };
                    files
                }
                FileSource::Files(files) => files,
            };
            let files = unique_files(
                files,
                texts.keys().cloned().collect(),
                logs.iter().map(|(path, ..)| path.clone()).collect(),
                &cancel,
                cx,
            )
            .await;
            let total = files.len();
            let (mut found, mut skipped, mut searched) = (Vec::new(), SkipCounts::default(), 0);
            for batch in files.chunks(BATCH) {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let (batch, searcher, texts) = (batch.to_vec(), searcher.clone(), texts.clone());
                let logs = logs.clone();
                let (results, failures) = cx
                    .background_spawn(async move {
                        let mut failures = Vec::new();
                        let results = batch
                            .into_iter()
                            .map(|path| {
                                if let Some(text) = texts.get(&path) {
                                    return (path, None, Ok(search_text(text, &searcher)));
                                }
                                let log = birchpad_io::source_index(
                                    &path,
                                    logs.iter().map(|(source, ..)| source.as_path()),
                                )
                                .map(|index| &logs[index]);
                                let Some((source, file, location)) = log else {
                                    let result = read_for_search(&path, ansi)
                                        .map(|loaded| search_text(&loaded.text, &searcher));
                                    return (path, None, result);
                                };
                                let Some(file) = file else {
                                    return (path, None, Err(Skipped::Failed));
                                };
                                let result = file.read_for_search().and_then(|text| {
                                    let hits = search_text(&text, &searcher);
                                    file.verify_revision().map_err(FileSearchError::Source)?;
                                    if !birchpad_io::same_source(source, &path) {
                                        return Err(FileSearchError::Skipped(Skipped::Failed));
                                    }
                                    Ok(hits)
                                });
                                let result = result.map_err(|error| match error {
                                    FileSearchError::Skipped(why) => why,
                                    FileSearchError::Source(error) => {
                                        failures.push((location.clone(), error));
                                        Skipped::Failed
                                    }
                                });
                                (path, Some(location.clone()), result)
                            })
                            .collect::<Vec<_>>();
                        (results, failures)
                    })
                    .await;
                for (path, log, result) in results {
                    searched += 1;
                    match result {
                        Ok(Some((lines, hits))) => found.push((path, log, lines, hits)),
                        Ok(None) => {}
                        Err(why) => skipped.add(why),
                    }
                }
                let progress = format!(
                    "{}: {}",
                    t!(what),
                    t!("find-file-status.searched", done = searched, total = total)
                );
                this.update(cx, |this, cx| {
                    for (location, error) in failures {
                        if let ResultLocation::LogFile {
                            buffer, revision, ..
                        } = location
                            && let Some(buffer) = buffer.upgrade()
                            && let Some(log) = this.logs.get(&buffer.entity_id())
                            && let Some(revision) = revision.upgrade()
                            && Arc::ptr_eq(&revision, &log.read(cx).revision)
                        {
                            log.update(cx, |v, cx| v.source_failure(error.to_string(), cx));
                        }
                    }
                    if this.search_results.read(cx).is_current(&listing) {
                        this.report(Some(progress), false, cx);
                    }
                })
                .ok();
            }
            let stopped = cancel.load(Ordering::Relaxed);
            this.update(cx, |this, cx| {
                this.finish_files(cx);
                if searcher.failure().is_some() {
                    if this.search_results.read(cx).is_current(&listing) {
                        this.report_failure(&searcher, cx);
                    }
                    return;
                }
                let files: Vec<FileResults> = found
                    .into_iter()
                    .map(|(path, log, lines, hits)| {
                        let location = match buffers.get(&path) {
                            Some(buffer) => ResultLocation::Buffer(buffer.clone()),
                            None => log.unwrap_or_else(|| ResultLocation::File(path.clone())),
                        };
                        FileResults::new(location, path.display().to_string(), lines, hits)
                    })
                    .collect();
                let run = listing.with_results(files, searched);
                let hits: usize = run.files.iter().map(|file| file.hits).sum();
                let message = format!(
                    "{}: {}{}{}",
                    t!(what),
                    t!(
                        "find-in-files.found",
                        hits = plural(hits, "hit", "hits"),
                        files = plural(run.files.len(), "file", "files"),
                        searched = searched
                    ),
                    skipped.describe(),
                    if stopped {
                        format!(" ({})", t!("find-in-files.stopped"))
                    } else {
                        String::new()
                    }
                );
                let current = this
                    .search_results
                    .update(cx, |results, cx| results.add(run, cx));
                if current {
                    this.report(Some(message), hits == 0, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Replace in Files, after asking: open documents are changed in their tabs, the other
    /// files on disk.
    pub fn replace_in_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_in_files_asking(true, window, cx);
    }

    /// Replace in Files as if the question had been answered Replace.
    #[cfg(feature = "e2e")]
    pub fn replace_in_files_without_asking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_in_files_asking(false, window, cx);
    }

    fn replace_in_files_asking(&mut self, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        const WHAT: &str = "find-in-files.replace-in-files";
        let state = AppState::global(cx);
        if state.saving_forbidden || state.full_read_only {
            self.report(Some(t!("file-ops.saving-is-forbidden")), true, cx);
            return;
        }
        if self.files_running(cx) {
            return;
        }
        let Some((searcher, _)) = self.searcher(cx) else {
            return;
        };
        let Some(request) = self.files_request(WHAT, window, cx) else {
            return;
        };
        let template = self.find_bar.read(cx).replacement(cx);
        let answers = [t!("common.replace"), t!("common.cancel")];
        let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
        let answer = ask.then(|| {
            window.prompt(
            PromptLevel::Warning,
            &t!(
                "find-in-files.replace-question",
                folder = request.root.display()
            ),
            Some(&t!("find-in-files.open-documents-are-changed-in-their-tabs-where-undo-takes-the-change-back-other-files-are-changed-on-disk")),
            &answers,
            cx,
            )
        });
        let ansi = AppState::global(cx).ansi;
        let recovery = AppState::global(cx).recovery_dir();
        cx.spawn(async move |this, cx| {
            if let Some(answer) = answer
                && answer.await != Ok(0)
            {
                return;
            }
            let Ok(Some(cancel)) = this.update(cx, |this, cx| {
                let state = AppState::global(cx);
                (!state.saving_forbidden && !state.full_read_only && !this.files_running(cx))
                    .then(|| this.start_files(cx))
            }) else {
                return;
            };
            let Some(files) = list(&this, &request, None, &cancel, WHAT, cx).await else {
                return;
            };
            let total = files.len();
            let (mut replaced, mut changed, mut done) = (0, 0, 0usize);
            let mut skipped = SkipCounts::default();
            let mut count = |result: Result<usize, Skipped>| match result {
                Ok(0) => {}
                Ok(count) => {
                    replaced += count;
                    changed += 1;
                }
                Err(why) => skipped.add(why),
            };

            // Open documents, as Replace All in All Opened Documents does.
            let open = this
                .update(cx, |this, cx| this.open_files(cx))
                .unwrap_or_default();
            let files = unique_files(
                files,
                open.keys().cloned().collect(),
                Vec::new(),
                &cancel,
                cx,
            )
            .await;
            #[cfg(feature = "test-support")]
            if let Ok(Some(pause)) = this.update(cx, |this, _| this.pause_after_listing.take()) {
                let _ = pause.await;
            }
            let mut closed = Vec::new();
            let mut failed_path = None;
            for path in files {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some(view) = open.get(&path) else {
                    closed.push(path);
                    continue;
                };
                done += 1;
                let result = this.update(cx, |this, cx| {
                    let range = 0..view.read(cx).text(cx).len();
                    match this.replace_all_edits(&searcher, &template, view, range, cx) {
                        None => Ok(0),
                        Some((transaction, replacements)) => {
                            if view.update(cx, |view, cx| view.apply_command_edit(transaction, cx))
                            {
                                Ok(replacements)
                            } else {
                                Err(Skipped::ReadOnly)
                            }
                        }
                    }
                });
                if searcher.failure().is_some() {
                    failed_path = Some(path);
                    break;
                }
                count(result.unwrap_or(Err(Skipped::Failed)));
                if done.is_multiple_of(BATCH) {
                    cx.background_spawn(async {}).await;
                }
            }

            for batch in closed.chunks(BATCH) {
                if failed_path.is_some() || cancel.load(Ordering::Relaxed) {
                    break;
                }
                // Tabs can open while the previous batch is being written.
                // Reserve just this batch until its worker has finished.
                let Ok(batch) = this.read_with(cx, |ws, cx| ws.reserve_writes(batch.to_vec(), cx))
                else {
                    return;
                };
                #[cfg(feature = "test-support")]
                if let Ok(Some(gate)) = this.update(cx, |ws, _| ws.saves.pause.take()) {
                    let _ = gate.await;
                }
                let (searcher, template, recovery, stop) = (
                    searcher.clone(),
                    template.clone(),
                    recovery.clone(),
                    cancel.clone(),
                );
                let (results, failure) = cx
                    .background_spawn(async move {
                        let mut results = Vec::new();
                        for path in &batch.paths {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            if batch.protects(path) {
                                results.push(Err(Skipped::ReadOnly));
                                continue;
                            }
                            let result = replace_in_file_if(
                                path,
                                &searcher,
                                &template,
                                ansi,
                                recovery.as_deref(),
                                || !batch.protects(path),
                            );
                            if searcher.failure().is_some() {
                                return (results, Some(path.clone()));
                            }
                            results.push(result);
                        }
                        (results, None)
                    })
                    .await;
                failed_path = failure;
                done += results.len();
                results.into_iter().for_each(&mut count);
                let progress = format!(
                    "{}: {}",
                    t!(WHAT),
                    t!("find-file-status.processed", done = done, total = total)
                );
                this.update(cx, |this, cx| this.report(Some(progress), false, cx))
                    .ok();
            }
            let stopped = cancel.load(Ordering::Relaxed);
            this.update(cx, |this, cx| {
                this.finish_files(cx);
                if let Some(path) = failed_path
                    && let Some(error) = searcher.failure()
                {
                    let completed = t!(
                        "find-in-files.replaced",
                        replaced = plural(replaced, "occurrence replaced", "occurrences replaced"),
                        files = plural(changed, "file", "files")
                    );
                    this.report(
                        Some(format!("{}: {error}. {completed}", path.display())),
                        true,
                        cx,
                    );
                    return;
                }
                let message = format!(
                    "{}: {}{}{}",
                    t!("find-in-files.replace-in-files"),
                    t!(
                        "find-in-files.replaced",
                        replaced = plural(replaced, "occurrence replaced", "occurrences replaced"),
                        files = plural(changed, "file", "files")
                    ),
                    skipped.describe(),
                    if stopped {
                        format!(" ({})", t!("find-in-files.stopped"))
                    } else {
                        String::new()
                    }
                );
                this.report(Some(message), replaced == 0, cx);
            })
            .ok();
        })
        .detach();
    }
}
