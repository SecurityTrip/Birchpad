//! A docked, read-only table that follows the active editor's document.

use std::rc::Rc;

use birchpad_core::RevisionId;
use birchpad_tools::csv::{self, Delimiter, StringRecord, TableError};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EntityId, FocusHandle, Focusable, Pixels,
    SharedString, Subscription, Window, div, prelude::*, px, relative,
};

use crate::{FollowView, Host};

const WIDTH_SAMPLE_ROWS: usize = 96;
const DISPLAY_CHARS: usize = 256;

struct Parsed {
    document: (EntityId, RevisionId),
    choice: Option<Delimiter>,
    delimiter: Delimiter,
    table: Result<Rc<Vec<StringRecord>>, TableError>,
}

#[derive(Default)]
struct Grid {
    rows: Rc<Vec<StringRecord>>,
    widths: Vec<Pixels>,
    header: bool,
}

impl Grid {
    fn new(rows: Rc<Vec<StringRecord>>, header: bool, widths: Option<Vec<Pixels>>) -> Self {
        let widths = widths.unwrap_or_else(|| {
            let count = rows.first().map_or(0, StringRecord::len);
            let mut widths = vec![0; count];
            for record in rows.iter().take(WIDTH_SAMPLE_ROWS) {
                for (column, field) in record.iter().enumerate() {
                    let extent = field.chars().take(36).count();
                    widths[column] = widths[column].max(extent);
                }
            }
            widths
                .into_iter()
                .map(|n| px((30. + n as f32 * 8.).clamp(84., 320.)))
                .collect()
        });
        Self {
            rows,
            widths,
            header,
        }
    }

    fn header_name(&self, column: usize) -> String {
        if self.header
            && let Some(field) = self.rows.first().and_then(|row| row.get(column))
            && !field.trim().is_empty()
        {
            return display_cell(field);
        }
        (column + 1).to_string()
    }

    fn value(&self, row: usize, column: usize) -> Option<&str> {
        self.rows.get(row + usize::from(self.header))?.get(column)
    }
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.widths.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len().saturating_sub(usize::from(self.header))
    }

    fn column(&self, col: usize, _: &App) -> Column {
        Column::new(col.to_string(), self.header_name(col))
            .width(self.widths[col])
            .min_width(px(60.))
            .max_width(px(900.))
            .movable(false)
    }

    fn render_th(
        &mut self,
        column: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .id(("csv-heading", column))
            .debug_selector(move || format!("csv-heading-{column}"))
            .w_full()
            .truncate()
            .child(self.header_name(column))
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .id(("csv-cell", row * csv::MAX_COLUMNS + column))
            .debug_selector(move || format!("csv-cell-{row}-{column}"))
            .w_full()
            .truncate()
            .child(display_cell(self.value(row, column).unwrap_or_default()))
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        self.value(row, column)
            .map(|field| display_cell(field).into())
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().p_3().child(t!("panels.csv-viewer.no-data-rows"))
    }
}

pub struct CsvViewer {
    host: Rc<dyn Host>,
    follow: FollowView,
    parsed: Option<Parsed>,
    focus: FocusHandle,
    // None means sniffing is enabled. Keep the chosen option visible in the toolbar.
    choice: Option<Delimiter>,
    header: bool,
    grid: Option<Entity<TableState<Grid>>>,
    grid_events: Option<Subscription>,
    custom_widths: Option<Vec<Pixels>>,
}

impl CsvViewer {
    pub fn new(host: Rc<dyn Host>, cx: &mut Context<Self>) -> Self {
        Self {
            host,
            follow: FollowView::default(),
            parsed: None,
            focus: cx.focus_handle(),
            choice: None,
            header: false,
            grid: None,
            grid_events: None,
            custom_widths: None,
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let view = self.host.active_view(cx);
        self.follow.follow(view.as_ref(), cx);
        let Some(view) = view else {
            self.parsed = None;
            self.choice = None;
            self.header = false;
            self.clear_grid();
            return;
        };
        let buffer = &view.read(cx).buffer;
        let doc = buffer.read(cx).doc();
        let key = (buffer.entity_id(), doc.revision());
        if self
            .parsed
            .as_ref()
            .is_some_and(|parsed| parsed.document == key && parsed.choice == self.choice)
        {
            return;
        }

        let changed_document = self
            .parsed
            .as_ref()
            .is_some_and(|parsed| parsed.document.0 != key.0);
        // Delimiter and header overrides belong to the current document, not
        // every file subsequently opened in the preview.
        if changed_document {
            self.choice = None;
            self.header = false;
        }
        let (delimiter, table) = if doc.text().len() > csv::MAX_BYTES {
            (
                self.choice.unwrap_or_default(),
                Err(TableError::TooManyBytes),
            )
        } else {
            let text = doc.text().to_string();
            let delimiter = self.choice.unwrap_or_else(|| csv::detect_delimiter(&text));
            (
                delimiter,
                csv::parse_with_delimiter(&text, delimiter).map(Rc::new),
            )
        };
        if changed_document
            || self.parsed.as_ref().is_some_and(|old| {
                old.delimiter != delimiter
                    || column_count(&old.table)
                        .zip(column_count(&table))
                        .is_some_and(|(before, after)| before != after)
                    || self
                        .custom_widths
                        .as_ref()
                        .zip(column_count(&table))
                        .is_some_and(|(widths, after)| widths.len() != after)
            })
        {
            self.clear_grid();
        }
        self.parsed = Some(Parsed {
            document: key,
            choice: self.choice,
            delimiter,
            table,
        });
    }

    fn clear_grid(&mut self) {
        self.grid = None;
        self.grid_events = None;
        self.custom_widths = None;
    }

    fn update_grid(
        &mut self,
        rows: Rc<Vec<StringRecord>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TableState<Grid>> {
        if let Some(grid) = &self.grid {
            let previous = grid.read(cx).delegate();
            if !Rc::ptr_eq(&previous.rows, &rows) || previous.header != self.header {
                let change_header = previous.header != self.header;
                let data = Grid::new(rows, self.header, self.custom_widths.clone());
                grid.update(cx, |grid, cx| {
                    let selection = grid.selected_cell();
                    *grid.delegate_mut() = data;
                    if change_header
                        || selection
                            .is_some_and(|(row, col)| grid.delegate().value(row, col).is_none())
                    {
                        grid.clear_selection(cx);
                    }
                    grid.refresh(cx);
                    cx.notify();
                });
            }
            return grid.clone();
        }
        let data = Grid::new(rows, self.header, self.custom_widths.clone());
        let grid = cx.new(|cx| {
            TableState::new(data, window, cx)
                .cell_selectable(true)
                .row_selectable(false)
                .col_selectable(false)
                .col_movable(false)
                .row_header(false)
                .loop_selection(false)
        });
        self.grid_events = Some(cx.subscribe(&grid, |this, _, event, cx| match event {
            TableEvent::ColumnWidthsChanged(widths) => this.custom_widths = Some(widths.clone()),
            TableEvent::SelectCell(..) | TableEvent::ClearSelection => cx.notify(),
            _ => {}
        }));
        self.grid = Some(grid.clone());
        grid
    }

    fn separator(&self, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let choice = self.choice;
        let label = if let Some(kind) = choice {
            delimiter_name(kind)
        } else if let Some(parsed) = &self.parsed {
            t!(
                "panels.csv-viewer.auto-detected",
                name = delimiter_name(parsed.delimiter)
            )
        } else {
            t!("panels.csv-viewer.auto")
        };
        Button::new("csv-delimiter")
            .debug_selector(|| "csv-delimiter".into())
            .max_w_full()
            .outline()
            .small()
            .label(label)
            .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomLeft, move |mut menu, _, _| {
                for kind in [
                    None,
                    Some(Delimiter::Comma),
                    Some(Delimiter::Semicolon),
                    Some(Delimiter::Tab),
                ] {
                    let this = this.clone();
                    let name = kind.map_or_else(|| t!("panels.csv-viewer.auto"), delimiter_name);
                    menu = menu.item(PopupMenuItem::new(name).checked(kind == choice).on_click(
                        move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.choice = kind;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            })
    }

    fn toolbar(
        &self,
        grid: Option<&Entity<TableState<Grid>>>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let has_cell = grid.is_some_and(|grid| grid.read(cx).selected_cell().is_some());
        let saved = self
            .host
            .active_view(cx)
            .is_some_and(|view| view.read(cx).buffer.read(cx).path().is_some());
        let host = self.host.clone();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .p_2()
            .child(self.separator(cx))
            .when(saved, |toolbar| {
                toolbar.child(
                    Button::new("csv-view-saved")
                        .debug_selector(|| "csv-view-saved".into())
                        .small()
                        .max_w_full()
                        .outline()
                        .label(t!("command.file.view-saved-csv"))
                        .on_click(move |_, window, cx| host.view_saved_csv(window, cx)),
                )
            })
            .child(
                Checkbox::new("csv-first-row-header")
                    .debug_selector(|| "csv-first-row-header".into())
                    .max_w_full()
                    .small()
                    .checked(self.header)
                    .label(t!("panels.csv-viewer.first-row-header"))
                    .on_click(move |checked, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.header = *checked;
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("csv-copy-cell")
                    .debug_selector(|| "csv-copy-cell".into())
                    .max_w_full()
                    .small()
                    .ghost()
                    .disabled(!has_cell)
                    .label(t!("panels.csv-viewer.copy-cell"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(grid) = &this.grid
                            && let Some((row, col)) = grid.read(cx).selected_cell()
                            && let Some(value) = grid.read(cx).delegate().value(row, col)
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(value.to_owned()));
                        }
                    })),
            )
    }

    #[cfg(feature = "test-support")]
    pub fn rows(&self) -> Option<Result<&[StringRecord], &TableError>> {
        self.parsed
            .as_ref()
            .map(|parsed| parsed.table.as_ref().map(|rows| rows.as_slice()))
    }

    #[cfg(feature = "test-support")]
    pub fn displayed_table(&self, cx: &App) -> Option<(Vec<String>, usize)> {
        let grid = self.grid.as_ref()?.read(cx);
        Some((grid.headers(cx), grid.delegate().rows_count(cx)))
    }
}

impl Focusable for CsvViewer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grid
            .as_ref()
            .map_or_else(|| self.focus.clone(), |grid| grid.read(cx).focus_handle(cx))
    }
}

fn column_count(table: &Result<Rc<Vec<StringRecord>>, TableError>) -> Option<usize> {
    Some(table.as_ref().ok()?.first()?.len())
}

fn display_cell(text: &str) -> String {
    let mut chars = text.chars().take(DISPLAY_CHARS).peekable();
    let mut display = String::new();
    while let Some(c) = chars.next() {
        display.push(match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                '↵'
            }
            '\n' => '↵',
            '\t' => '⇥',
            c if c.is_control() => ' ',
            c => c,
        });
    }
    display
}

fn delimiter_name(delimiter: Delimiter) -> String {
    match delimiter {
        Delimiter::Comma => t!("panels.csv-viewer.comma"),
        Delimiter::Semicolon => t!("panels.csv-viewer.semicolon"),
        Delimiter::Tab => t!("panels.csv-viewer.tab"),
    }
}

fn error_label(error: &TableError) -> String {
    match error {
        TableError::TooManyBytes => t!("panels.csv-viewer.too-large"),
        TableError::TooManyColumns => t!(
            "panels.csv-viewer.too-many-columns",
            count = csv::MAX_COLUMNS
        ),
        TableError::TooManyRows => t!("panels.csv-viewer.too-many-rows", count = csv::MAX_ROWS),
        TableError::Invalid(error) => t!("panels.csv-viewer.invalid", error = error),
    }
}

impl Render for CsvViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let message = |text: String| div().p_2().child(text).into_any_element();
        let mut grid = None;
        let body = match self.parsed.as_ref().map(|parsed| &parsed.table) {
            None => message(t!("panels.csv-viewer.no-document")),
            Some(Err(error)) => message(error_label(error)),
            Some(Ok(rows)) if rows.is_empty() => message(t!("panels.csv-viewer.empty")),
            Some(Ok(rows)) => {
                let state = self.update_grid(rows.clone(), window, cx);
                let table = DataTable::new(&state)
                    .accessibility_label(t!("panel.csv-viewer"))
                    .small()
                    .bordered(false)
                    .stripe(true)
                    .scrollbar_visible(true, true)
                    .scrollbar_mode(ScrollbarMode::Always)
                    .into_any_element();
                grid = Some(state);
                table
            }
        };
        div()
            .id("csv-viewer")
            .debug_selector(|| "csv-viewer".into())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            // In a short dock, scroll the controls separately so the table keeps
            // room for both its column headings and data.
            .child(
                div()
                    .id("csv-toolbar")
                    .debug_selector(|| "csv-toolbar".into())
                    .flex_none()
                    .max_h(relative(0.4))
                    .overflow_y_scroll()
                    .border_b_1()
                    .border_color(birchpad_widgets::theme::paint(
                        birchpad_widgets::theme::ui().muted,
                    ))
                    .child(self.toolbar(grid.as_ref(), cx)),
            )
            .child(
                div()
                    .debug_selector(|| "csv-grid".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(body),
            )
    }
}
