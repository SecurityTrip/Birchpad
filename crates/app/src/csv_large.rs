//! A paged, read-only CSV view of an on-disk file, independent of editor tabs.

use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use birchpad_tools::{
    csv::Delimiter,
    csv_json::{JsonPreview, PrettyPreview, preview_cell},
    csv_stream::{Cell, CellFragment, Error, Index, MAX_PAGE_ROWS, Page, Progress},
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Subscription, UniformListScrollHandle, Window,
    component::{
        dialog::DialogFooter,
        input::{InputEvent, InputState},
    },
    prelude::*,
    px,
};
use serde::Deserialize;

use crate::commands::{CommandRegistry, Register as _};

mod view;

const PAGE_COLUMNS: usize = 6;
const FRAGMENT_BYTES: usize = 4096;

#[cfg(test)]
thread_local! {
    static TEST_VIEW: std::cell::RefCell<Option<gpui_kit::WeakEntity<Viewer>>>
        = const { std::cell::RefCell::new(None) };
}

#[derive(Deserialize)]
struct OpenArgs {
    path: Option<PathBuf>,
}

pub(super) fn register_commands(registry: &mut CommandRegistry) {
    registry.workspace(
        "file.open-large-csv",
        |workspace, args: OpenArgs, window, cx| {
            if let Some(path) = args.path {
                open(path, window, cx);
            } else {
                let directory = workspace.default_directory(cx);
                cx.spawn_in(window, async move |_, cx| {
                    let Some(path) = crate::path_dialog::ask_open_file(
                        directory,
                        t!("command.file.open-large-csv").into(),
                        cx,
                    )
                    .await
                    else {
                        return;
                    };
                    cx.update(|window, cx| open(path, window, cx)).ok();
                })
                .detach();
            }
            Ok(())
        },
    );
    registry.workspace("file.view-saved-csv", |workspace, (), window, cx| {
        let path = workspace
            .active_view(cx)
            .and_then(|view| view.read(cx).buffer.read(cx).path().map(Path::to_owned))
            .ok_or_else(|| anyhow::anyhow!("{}", t!("csv-large.save-document-first")))?;
        open(path, window, cx);
        Ok(())
    });
}

fn open(path: PathBuf, window: &mut Window, cx: &mut App) {
    let viewer = cx.new(|cx| Viewer::new(path, window, cx));
    #[cfg(test)]
    TEST_VIEW.with(|test| *test.borrow_mut() = Some(viewer.downgrade()));
    let closed = viewer.read(cx).closed.clone();
    birchpad_ui::open_dialog(window, cx, {
        let viewer = viewer.clone();
        move |dialog, window, _| {
            let closed = closed.clone();
            dialog
                .title(t!("csv-large.title"))
                .w((window.viewport_size().width * 0.94).min(px(1300.)))
                .child(viewer.clone())
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, _| closed.store(true, Ordering::Relaxed))
                .footer(DialogFooter::new().child(crate::workspace::dialog_close("common.close")))
        }
    });
    viewer.update(cx, |viewer, cx| viewer.scan(cx));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Scan,
    Page,
    Fragment,
    Json,
    Export,
}

#[derive(Clone)]
struct Stop {
    closed: Arc<AtomicBool>,
    replaced: Arc<AtomicBool>,
}

impl Stop {
    fn active(&self) -> bool {
        !self.closed.load(Ordering::Relaxed) && !self.replaced.load(Ordering::Relaxed)
    }
}

#[derive(Default)]
struct ScanCount {
    bytes: u64,
    total: u64,
    rows: u64,
}

struct ShownPage {
    table: Page,
    header: Vec<Cell>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Coordinates {
    row: u64,
    column: u64,
}

struct Detail {
    at: Coordinates,
    bytes: u64,
    piece: Option<CellFragment>,
    previous: Vec<u64>,
    json_checked: bool,
    json: Option<Formatted>,
}

struct Formatted {
    preview: PrettyPreview,
    piece: CellFragment,
    previous: Vec<u64>,
    shown: bool,
}

impl Detail {
    fn shown_fragment(&self) -> Option<&CellFragment> {
        self.json
            .as_ref()
            .filter(|json| json.shown)
            .map(|json| &json.piece)
            .or(self.piece.as_ref())
    }

    fn shown_history(&self) -> &[u64] {
        self.json
            .as_ref()
            .filter(|json| json.shown)
            .map_or(&self.previous, |json| &json.previous)
    }
}

struct Viewer {
    path: PathBuf,
    delimiter: Option<Delimiter>,
    header: bool,
    index: Option<Arc<Index>>,
    page: Option<Rc<ShownPage>>,
    detail: Option<Detail>,
    progress: Option<Arc<Mutex<ScanCount>>>,
    phase: Phase,
    revision: usize,
    closed: Arc<AtomicBool>,
    replaced: Arc<AtomicBool>,
    notice: Option<(String, bool)>,
    jump: Entity<InputState>,
    scroll: UniformListScrollHandle,
    _jump_event: Subscription,
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

impl Viewer {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let jump = cx.new(|cx| InputState::new(window, cx).placeholder(t!("csv-large.jump")));
        let jump_event = cx.subscribe(&jump, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.jump(cx);
            }
        });
        Self {
            path,
            delimiter: None,
            header: false,
            index: None,
            page: None,
            detail: None,
            progress: None,
            phase: Phase::Idle,
            revision: 0,
            closed: Arc::new(AtomicBool::new(false)),
            replaced: Arc::new(AtomicBool::new(false)),
            notice: None,
            jump,
            scroll: UniformListScrollHandle::new(),
            _jump_event: jump_event,
        }
    }

    fn begin(&mut self, phase: Phase, cx: &mut Context<Self>) -> (usize, Stop) {
        self.revision = self.revision.wrapping_add(1);
        self.replaced.store(true, Ordering::Relaxed);
        self.replaced = Arc::default();
        self.phase = phase;
        self.notice = None;
        self.progress = None;
        cx.notify();
        (
            self.revision,
            Stop {
                closed: self.closed.clone(),
                replaced: self.replaced.clone(),
            },
        )
    }

    fn current(&self, revision: usize) -> bool {
        self.revision == revision && !self.closed.load(Ordering::Relaxed)
    }

    fn failed(&mut self, error: Error) {
        self.phase = Phase::Idle;
        if matches!(error, Error::Changed) {
            self.index = None;
            self.page = None;
            self.detail = None;
        }
        if !matches!(error, Error::Cancelled) {
            self.notice = Some((t!("csv-large.failed", error = error), true));
        }
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        let (revision, stop) = self.begin(Phase::Scan, cx);
        self.index = None;
        self.page = None;
        self.detail = None;
        let progress = Arc::<Mutex<ScanCount>>::default();
        self.progress = Some(progress.clone());
        let path = self.path.clone();
        let delimiter = self.delimiter;
        let header = self.header;
        let task = cx.background_executor().spawn(async move {
            let index = Index::scan(path, delimiter, |p: Progress| {
                if let Ok(mut shown) = progress.try_lock() {
                    *shown = ScanCount {
                        bytes: p.bytes,
                        total: p.total_bytes,
                        rows: p.rows,
                    };
                }
                stop.active()
            })?;
            let first = first_data_row(header, index.rows());
            let page = page(&index, first, 0, header, &stop)?;
            Ok::<_, Error>((Arc::new(index), page))
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                let active = this.update(cx, |this, cx| {
                    let active = this.current(revision) && this.phase == Phase::Scan;
                    if active {
                        cx.notify();
                    }
                    active
                });
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if !this.current(revision) {
                    return;
                }
                this.progress = None;
                match result {
                    Ok((index, page)) => {
                        this.index = Some(index);
                        this.set_page(page);
                    }
                    Err(error) => this.failed(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_page(&mut self, page: ShownPage) {
        self.scroll = UniformListScrollHandle::new();
        self.page = Some(Rc::new(page));
        self.phase = Phase::Idle;
    }

    fn request_page(&mut self, first_row: u64, first_column: u64, cx: &mut Context<Self>) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let (revision, stop) = self.begin(Phase::Page, cx);
        self.detail = None;
        let header = self.header;
        let task = cx
            .background_executor()
            .spawn(async move { page(&index, first_row, first_column, header, &stop) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if !this.current(revision) {
                    return;
                }
                match result {
                    Ok(page) => this.set_page(page),
                    Err(error) => this.failed(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn jump(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.index.as_ref().filter(|_| self.phase == Phase::Idle) else {
            return;
        };
        let row = row_input(self.jump.read(cx).value().as_ref())
            .filter(|&n| n >= first_data_row(self.header, index.rows()) && n < index.rows());
        if let Some(row) = row {
            let column = self.page.as_ref().map_or(0, |p| p.table.first_column);
            self.request_page(row, column, cx);
        } else {
            self.notice = Some((t!("csv-large.invalid-row"), true));
            cx.notify();
        }
    }

    fn toggle_header(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.index.as_ref().filter(|_| self.phase == Phase::Idle) else {
            return;
        };
        self.header = !self.header;
        let (row, column) = self
            .page
            .as_ref()
            .map_or((0, 0), |p| (p.table.first_row, p.table.first_column));
        let start = first_data_row(self.header, index.rows());
        let row = if !self.header && row == 1 {
            0
        } else {
            row.max(start)
        };
        self.request_page(row, column, cx);
    }

    fn browse(&mut self, rows: bool, forward: bool, cx: &mut Context<Self>) {
        let Some(index) = self.index.as_ref().filter(|_| self.phase == Phase::Idle) else {
            return;
        };
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let (mut row, mut col) = (page.table.first_row, page.table.first_column);
        if rows {
            row = if forward {
                row.saturating_add(MAX_PAGE_ROWS as u64)
            } else {
                row.saturating_sub(MAX_PAGE_ROWS as u64)
                    .max(first_data_row(self.header, index.rows()))
            };
        } else {
            col = if forward {
                col.saturating_add(PAGE_COLUMNS as u64)
            } else {
                col.saturating_sub(PAGE_COLUMNS as u64)
            };
        }
        if row <= index.rows() && col < index.columns() {
            self.request_page(row, col, cx);
        }
    }

    fn select_cell(&mut self, at: Coordinates, bytes: u64, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Idle | Phase::Fragment | Phase::Json) {
            return;
        }
        self.detail = Some(Detail {
            at,
            bytes,
            piece: None,
            previous: Vec::new(),
            json_checked: false,
            json: None,
        });
        self.request_fragment(0, Vec::new(), cx);
    }

    fn request_fragment(&mut self, offset: u64, previous: Vec<u64>, cx: &mut Context<Self>) {
        let (Some(index), Some(detail)) = (self.index.clone(), self.detail.as_ref()) else {
            return;
        };
        let at = detail.at;
        let (revision, stop) = self.begin(Phase::Fragment, cx);
        let task = cx.background_executor().spawn(async move {
            index.read_cell_fragment(at.row, at.column, offset, FRAGMENT_BYTES, || stop.active())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if !this.current(revision) {
                    return;
                }
                match result {
                    Ok(piece) => {
                        let detect = this.detail.as_mut().is_some_and(|detail| {
                            let detect =
                                !detail.json_checked && offset == 0 && looks_like_json(&piece);
                            detail.json_checked = true;
                            detail.piece = Some(piece);
                            detail.previous = previous;
                            detect
                        });
                        this.phase = Phase::Idle;
                        if detect {
                            this.request_json(cx);
                        }
                    }
                    Err(error) => this.failed(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn request_json(&mut self, cx: &mut Context<Self>) {
        let (Some(index), Some(detail)) = (self.index.clone(), self.detail.as_ref()) else {
            return;
        };
        let at = detail.at;
        let (revision, stop) = self.begin(Phase::Json, cx);
        let task = cx
            .background_executor()
            .spawn(async move { preview_cell(&index, at.row, at.column, || stop.active()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if !this.current(revision) {
                    return;
                }
                this.phase = Phase::Idle;
                match result {
                    Ok(JsonPreview::Pretty(preview)) => {
                        if let Ok(piece) = preview.fragment(0, FRAGMENT_BYTES)
                            && let Some(detail) = &mut this.detail
                        {
                            detail.json = Some(Formatted {
                                preview,
                                piece,
                                previous: Vec::new(),
                                shown: true,
                            });
                        }
                    }
                    Ok(JsonPreview::Raw) => {}
                    Err(error) => this.failed(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn step_fragment(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut().filter(|_| self.phase == Phase::Idle) else {
            return;
        };
        if let Some(json) = detail.json.as_mut().filter(|json| json.shown) {
            let Some((offset, previous)) = fragment_step(&json.piece, &json.previous, forward)
            else {
                return;
            };
            if let Ok(piece) = json.preview.fragment(offset, FRAGMENT_BYTES) {
                json.piece = piece;
                json.previous = previous;
                cx.notify();
            }
        } else if let Some(piece) = &detail.piece
            && let Some((offset, previous)) = fragment_step(piece, &detail.previous, forward)
        {
            self.request_fragment(offset, previous, cx);
        }
    }

    fn show_formatted(&mut self, shown: bool, cx: &mut Context<Self>) {
        if let Some(json) = self.detail.as_mut().and_then(|detail| detail.json.as_mut()) {
            json.shown = shown;
            cx.notify();
        }
    }

    fn close_detail(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Fragment | Phase::Json) {
            self.begin(Phase::Idle, cx);
        }
        if self.phase != Phase::Export {
            self.detail = None;
            cx.notify();
        }
    }

    fn save_cell(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_ref().filter(|_| self.phase == Phase::Idle) else {
            return;
        };
        let at = detail.at;
        let revision = self.revision;
        let name = format!("cell-{}-{}.txt", at.row + 1, at.column + 1);
        let directory = self.path.parent().unwrap_or(Path::new(".")).to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let Some(destination) = crate::path_dialog::ask_save(directory, name, cx).await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.current(revision) {
                    this.export_cell(at, destination, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn export_cell(&mut self, at: Coordinates, destination: PathBuf, cx: &mut Context<Self>) {
        let Some(index) = self.index.clone() else {
            return;
        };
        let (revision, stop) = self.begin(Phase::Export, cx);
        let task = cx.background_executor().spawn(async move {
            save_new(
                &destination,
                || stop.active(),
                |out| {
                    index.copy_cell_to(at.row, at.column, out, || stop.active())?;
                    Ok(())
                },
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if !this.current(revision) {
                    return;
                }
                this.phase = Phase::Idle;
                this.notice = Some(match result {
                    Ok(()) => (t!("csv-large.saved"), false),
                    Err(error)
                        if error
                            .downcast_ref::<io::Error>()
                            .is_some_and(|error| error.kind() == io::ErrorKind::AlreadyExists) =>
                    {
                        (t!("csv-large.destination-exists"), true)
                    }
                    Err(error) => (t!("csv-large.save-failed", error = error), true),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn looks_like_json(piece: &CellFragment) -> bool {
    let beginning = piece.text.trim_start();
    beginning.starts_with(['{', '[']) || (beginning.is_empty() && piece.more)
}

fn fragment_step(piece: &CellFragment, previous: &[u64], forward: bool) -> Option<(u64, Vec<u64>)> {
    let mut previous = previous.to_vec();
    let offset = if forward && piece.more {
        // Keep navigation memory bounded even for fields encoded in many GiB.
        if previous.len() >= 256 {
            previous.remove(0);
        }
        previous.push(piece.offset);
        piece.next_offset
    } else if !forward {
        previous.pop()?
    } else {
        return None;
    };
    Some((offset, previous))
}

fn row_input(value: &str) -> Option<u64> {
    value
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .try_fold(0_u64, |number, ch| {
            let digit = u64::from(ch.to_digit(10)?);
            number.checked_mul(10)?.checked_add(digit)
        })?
        .checked_sub(1)
}

fn first_data_row(header: bool, rows: u64) -> u64 {
    u64::from(header && rows > 0)
}

fn page(
    index: &Index,
    first_row: u64,
    first_column: u64,
    header: bool,
    stop: &Stop,
) -> Result<ShownPage, Error> {
    let table = if index.rows() > first_row && index.columns() > first_column {
        index.read_page(first_row, MAX_PAGE_ROWS, first_column, PAGE_COLUMNS, || {
            stop.active()
        })?
    } else {
        Page {
            first_row,
            first_column,
            rows: Vec::new(),
        }
    };
    let header = if header && index.rows() > 0 && index.columns() > first_column {
        index
            .read_page(0, 1, first_column, PAGE_COLUMNS, || stop.active())?
            .rows
            .into_iter()
            .next()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(ShownPage { table, header })
}

fn save_new(
    destination: &Path,
    keep: impl FnOnce() -> bool,
    write: impl FnOnce(&mut std::fs::File) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let parent = destination
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match std::fs::symlink_metadata(destination) {
        Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists).into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    write(temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    if !keep() {
        return Err(io::Error::from(io::ErrorKind::Interrupted).into());
    }
    // A selected source file, alias, or any other existing destination cannot be clobbered.
    temporary.persist_noclobber(destination)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write as _};

    use birchpad_commands::Invocation;
    use gpui_kit::{TestAppContext, VisualTestContext, WindowOptions};

    use super::*;
    use crate::{app_state::AppState, workspace::Workspace};

    #[test]
    fn row_jump_uses_one_based_u64_records_and_accepts_grouped_numbers() {
        assert_eq!(row_input("12\u{202f}804 201"), Some(12_804_200));
        assert_eq!(row_input("1"), Some(0));
        assert_eq!(row_input("0"), None);
        assert_eq!(row_input(""), None);
        assert_eq!(row_input("18446744073709551616"), None);
    }

    #[test]
    fn fragment_history_keeps_only_recent_offsets_and_stops_at_the_end() {
        let history: Vec<u64> = (0..256).collect();
        let mut piece = CellFragment {
            offset: 256,
            next_offset: 260,
            more: true,
            ..CellFragment::default()
        };
        let (offset, advanced) = fragment_step(&piece, &history, true).unwrap();
        assert_eq!(offset, 260);
        assert!(advanced.iter().copied().eq(1..=256));
        piece.more = false;
        assert!(fragment_step(&piece, &advanced, true).is_none());
        let (offset, back) = fragment_step(&piece, &advanced, false).unwrap();
        assert_eq!(offset, 256);
        assert!(back.iter().copied().eq(1..256));
        assert!(fragment_step(&piece, &[], false).is_none());
    }

    #[test]
    fn export_never_replaces_existing_file_and_does_not_publish_partial_data() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.csv");
        let output = dir.path().join("cell.txt");
        fs::write(&original, b"source").unwrap();
        assert!(
            save_new(
                &original,
                || true,
                |_| panic!("existing path must fail early")
            )
            .is_err()
        );
        assert_eq!(fs::read(&original).unwrap(), b"source");

        assert!(
            save_new(
                &output,
                || true,
                |file| {
                    file.write_all(b"partial")?;
                    anyhow::bail!("simulated failure")
                }
            )
            .is_err()
        );
        assert!(!output.exists());
        assert!(save_new(&output, || false, |file| Ok(file.write_all(b"cancelled")?)).is_err());
        assert!(!output.exists());
        save_new(
            &output,
            || true,
            |file| Ok(file.write_all("exact\nЯ".as_bytes())?),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&output).unwrap(), "exact\nЯ");
    }

    #[gpui_kit::test]
    fn direct_command_opens_a_cell_in_a_read_only_dialog_without_new_tabs(
        test: &mut TestAppContext,
    ) {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.csv");
        let sparse = cfg!(unix) && std::env::var_os("BIRCHPAD_TEST_SPARSE_CSV").is_some();
        let mut fixture = fs::File::create(&file).unwrap();
        fixture
            .write_all("order_id,note\n1,\"áá".as_bytes())
            .unwrap();
        if sparse {
            fixture
                .seek(SeekFrom::Start(2 * 1024 * 1024 * 1024 + 137))
                .unwrap();
        } else {
            fixture.write_all("á".repeat(3000).as_bytes()).unwrap();
        }
        fixture.write_all(b"\"\n").unwrap();
        let json_offset = fixture.stream_position().unwrap();
        let json = if sparse {
            format!(
                r#"{{"note":[1,2],"active":true,"text":"{}"}}"#,
                "x".repeat(2_400_000)
            )
        } else {
            format!(r#"{{"note":[1,2],"text":"{}"}}"#, "x".repeat(5000))
        }
        .replace('"', r#""""#);
        let mut tail = format!("2,\"{json}\"\n");
        if !sparse {
            tail.push_str("3,{broken},c,d,e,f,g,h\n");
            for id in 4..=72 {
                tail.push_str(&format!("{id},value,c,d,e,f,g,h\n"));
            }
        }
        fixture.write_all(tail.as_bytes()).unwrap();
        let size = fixture.metadata().unwrap().len();
        drop(fixture);
        let opening = test.update(|cx| {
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
        });
        let (window, workspace) = test.foreground_executor().block_test(opening).unwrap();
        let visual = VisualTestContext::from_window(window, test).into_mut();
        visual.update(|window, cx| {
            window.activate_window();
            workspace.update(cx, |workspace, cx| {
                if workspace.all_views(cx).is_empty() {
                    workspace
                        .dispatch(&Invocation::new("file.new"), window, cx)
                        .unwrap();
                }
                workspace
                    .dispatch(
                        &Invocation::with_args(
                            "file.open-large-csv",
                            serde_json::json!({ "path": file }),
                        ),
                        window,
                        cx,
                    )
                    .unwrap();
            });
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("csv-large-table").is_some());
        let opened = TEST_VIEW.with(|test| test.borrow().as_ref().unwrap().upgrade().unwrap());
        let assert_aligned = |visual: &mut VisualTestContext, last_column: usize| {
            for (col, (heading_id, cell_id)) in [
                ("csv-large-heading-0", "csv-large-column-0-0"),
                ("csv-large-heading-1", "csv-large-column-0-1"),
            ]
            .into_iter()
            .take(last_column + 1)
            .enumerate()
            {
                let heading = visual.debug_bounds(heading_id).expect("visible heading");
                let cell = visual.debug_bounds(cell_id).expect("visible data column");
                assert_eq!(heading.left(), cell.left(), "column {col}");
                assert_eq!(heading.right(), cell.right(), "column {col}");
            }
        };
        assert_aligned(visual, 1);
        if !sparse {
            let cell = visual
                .debug_bounds("csv-large-cell-1-1")
                .expect("second row and column");
            visual.simulate_click(cell.center(), gpui_kit::Modifiers::none());
            visual.run_until_parked();
            assert!(visual.debug_bounds("csv-large-detail").is_some());
            assert!(visual.debug_bounds("csv-large-save").is_some());
            assert!(visual.debug_bounds("csv-large-json-pretty").is_none());
        }
        let json_cell = visual
            .debug_bounds("csv-large-cell-2-1")
            .expect("JSON cell");
        visual.simulate_click(json_cell.center(), gpui_kit::Modifiers::none());
        visual.run_until_parked();
        let raw_toggle = visual
            .debug_bounds("csv-large-json-raw")
            .unwrap_or_else(|| {
                visual.update(|_, cx| {
                    let viewer = opened.read(cx);
                    panic!(
                        "JSON mode not available: row {:?}, notice {:?}, busy={}, cell {:?}",
                        viewer.page.as_ref().map(|p| p.table.first_row),
                        viewer.notice,
                        viewer.phase != Phase::Idle,
                        viewer.detail.as_ref().map(|d| (
                            d.at.row,
                            d.at.column,
                            d.json_checked,
                            d.json.is_some()
                        ))
                    );
                })
            });
        visual.simulate_click(raw_toggle.center(), gpui_kit::Modifiers::none());
        visual.run_until_parked();
        assert!(visual.debug_bounds("csv-large-json-pretty").is_some());
        visual.update(|_, cx| {
            let workspace = workspace.read(cx);
            assert_eq!(workspace.all_views(cx).len(), 1);
            assert!(!workspace.is_split(cx));
        });
        if !sparse {
            let update = |visual: &mut VisualTestContext,
                          action: fn(&mut Viewer, &mut Context<Viewer>)| {
                visual.update(|_, cx| opened.update(cx, action));
                visual.run_until_parked();
            };
            let shown = |visual: &mut VisualTestContext| {
                visual.update(|_, cx| {
                    let viewer = opened.read(cx);
                    let table = &viewer.page.as_ref().unwrap().table;
                    (viewer.header, table.first_row, table.first_column)
                })
            };
            let formatted_offset = |visual: &mut VisualTestContext| {
                visual.update(|_, cx| {
                    let viewer = opened.read(cx);
                    let detail = viewer.detail.as_ref().unwrap();
                    assert!(detail.json.as_ref().unwrap().shown);
                    detail.shown_fragment().unwrap().offset
                })
            };
            update(visual, |v, cx| v.show_formatted(true, cx));
            update(visual, |v, cx| v.step_fragment(true, cx));
            assert_eq!(formatted_offset(visual), FRAGMENT_BYTES as u64);
            update(visual, |v, cx| v.step_fragment(false, cx));
            assert_eq!(formatted_offset(visual), 0);
            update(visual, |v, cx| {
                v.select_cell(Coordinates { row: 3, column: 1 }, 8, cx)
            });
            visual.update(|_, cx| {
                let viewer = opened.read(cx);
                let detail = viewer.detail.as_ref().unwrap();
                assert!(detail.json_checked && detail.json.is_none());
                assert_eq!(detail.shown_fragment().unwrap().text, "{broken}");
            });

            assert_eq!(shown(visual), (false, 0, 0));
            update(visual, Viewer::toggle_header);
            assert_eq!(shown(visual), (true, 1, 0));
            assert_aligned(visual, 1);
            update(visual, Viewer::toggle_header);
            assert_eq!(shown(visual), (false, 0, 0));
            update(visual, |v, cx| v.browse(false, true, cx));
            assert_eq!(shown(visual), (false, 0, PAGE_COLUMNS as u64));
            assert_aligned(visual, 0);
            update(visual, |v, cx| v.browse(true, true, cx));
            assert_eq!(
                shown(visual),
                (false, MAX_PAGE_ROWS as u64, PAGE_COLUMNS as u64)
            );
            update(visual, |v, cx| v.browse(true, false, cx));
            update(visual, |v, cx| v.browse(false, false, cx));
            assert_eq!(shown(visual), (false, 0, 0));
            update(visual, Viewer::jump);
            assert!(visual.update(|_, cx| opened.read(cx).notice.as_ref().unwrap().1));

            update(visual, |v, cx| {
                v.select_cell(Coordinates { row: 1, column: 1 }, 6004, cx)
            });
            let offset = |visual: &mut VisualTestContext| {
                visual.update(|_, cx| {
                    opened
                        .read(cx)
                        .detail
                        .as_ref()
                        .unwrap()
                        .shown_fragment()
                        .unwrap()
                        .offset
                })
            };
            assert_eq!(offset(visual), 0);
            update(visual, |v, cx| v.step_fragment(true, cx));
            assert_eq!(offset(visual), FRAGMENT_BYTES as u64);
            update(visual, |v, cx| v.step_fragment(false, cx));
            assert_eq!(offset(visual), 0);

            let dest = dir.path().join("export.txt");
            let export = |visual: &mut VisualTestContext| {
                visual.update(|_, cx| {
                    opened.update(cx, |v, cx| {
                        v.export_cell(Coordinates { row: 1, column: 1 }, dest.clone(), cx)
                    })
                });
                visual.run_until_parked();
            };
            export(visual);
            assert_eq!(fs::read_to_string(&dest).unwrap(), "á".repeat(3002));
            assert!(!visual.update(|_, cx| opened.read(cx).notice.as_ref().unwrap().1));
            export(visual);
            assert!(visual.update(|_, cx| opened.read(cx).notice.as_ref().unwrap().1));
            assert_eq!(fs::read_to_string(&dest).unwrap(), "á".repeat(3002));
            update(visual, Viewer::close_detail);
            assert!(visual.debug_bounds("csv-large-detail").is_none());
            visual.update(|window, cx| {
                let jump = opened.read(cx).jump.clone();
                jump.update(cx, |input, cx| input.set_value("70", window, cx));
            });
            update(visual, Viewer::jump);
            assert_eq!(shown(visual), (false, 69, 0));
        }
        let mut source = fs::File::open(&file).unwrap();
        assert_eq!(source.metadata().unwrap().len(), size);
        source.seek(SeekFrom::Start(json_offset)).unwrap();
        let mut unchanged = String::new();
        source.read_to_string(&mut unchanged).unwrap();
        assert_eq!(unchanged, tail);
        drop(source);
        if !sparse {
            fs::write(&file, "replacement").unwrap();
            visual.update(|_, cx| opened.update(cx, |viewer, cx| viewer.request_page(0, 0, cx)));
            visual.run_until_parked();
            visual.update(|_, cx| {
                let viewer = opened.read(cx);
                assert!(viewer.index.is_none());
                assert!(viewer.page.is_none());
                assert!(viewer.detail.is_none());
                assert!(viewer.notice.as_ref().unwrap().1);
            });
            visual.update(|_, cx| opened.update(cx, Viewer::scan));
            visual.run_until_parked();
            visual.update(|_, cx| {
                let viewer = opened.read(cx);
                let table = &viewer.page.as_ref().unwrap().table;
                assert_eq!(table.rows[0][0].text, "replacement");
                assert!(viewer.notice.is_none());
            });
        }
    }
}
