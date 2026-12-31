//! Rendering and user interaction for the bounded CSV page and cell detail.

use birchpad_ui::ui_size;
use gpui_kit::{
    ClipboardItem,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::Input,
    },
    div, px, uniform_list,
};

use super::*;
use crate::theme::{paint, ui};

fn delimiter_label(delimiter: Delimiter) -> String {
    match delimiter {
        Delimiter::Comma => t!("panels.csv-viewer.comma"),
        Delimiter::Semicolon => t!("panels.csv-viewer.semicolon"),
        Delimiter::Tab => t!("panels.csv-viewer.tab"),
    }
}

fn one_line(value: &str) -> String {
    value
        .replace("\r\n", " ↵ ")
        .replace(['\r', '\n'], " ↵ ")
        .replace('\t', " ⇥ ")
}

fn preview(cell: &Cell) -> String {
    // Keep virtual rows cheap even with long UTF-8/JSON fields and show only a sample.
    // A clipped preview must not enlarge the hit area or shape hundreds of glyphs.
    let display = one_line(&cell.text);
    let mut chars = display.chars();
    let mut text = chars
        .by_ref()
        .take(96)
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect::<String>();
    if cell.truncated || chars.next().is_some() {
        text.push('…');
    }
    text
}

impl Viewer {
    fn separator(&self, cx: &Context<Self>) -> impl IntoElement {
        use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

        let choice = self.delimiter;
        let label = if let Some(chosen) = choice {
            delimiter_label(chosen)
        } else if let Some(index) = &self.index {
            t!(
                "panels.csv-viewer.auto-detected",
                name = delimiter_label(index.delimiter())
            )
        } else {
            t!("panels.csv-viewer.auto")
        };
        let viewer = cx.entity().downgrade();
        Button::new("csv-large-delimiter")
            .small()
            .outline()
            .label(label)
            .dropdown_menu_with_anchor(gpui_kit::Anchor::BottomLeft, move |mut menu, _, _| {
                for delimiter in [
                    None,
                    Some(Delimiter::Comma),
                    Some(Delimiter::Semicolon),
                    Some(Delimiter::Tab),
                ] {
                    let viewer = viewer.clone();
                    let name =
                        delimiter.map_or_else(|| t!("panels.csv-viewer.auto"), delimiter_label);
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(choice == delimiter)
                            .on_click(move |_, _, cx| {
                                viewer
                                    .update(cx, |viewer, cx| {
                                        if viewer.delimiter != delimiter {
                                            viewer.delimiter = delimiter;
                                            viewer.scan(cx);
                                        }
                                    })
                                    .ok();
                            }),
                    );
                }
                menu
            })
    }

    fn detail_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let detail = self.detail.as_ref()?;
        let piece = detail.shown_fragment();
        let pretty = detail.json.as_ref().is_some_and(|json| json.shown);
        let prefix_notice = detail
            .json
            .as_ref()
            .filter(|json| json.shown)
            .and_then(|json| {
                if !json.preview.validated {
                    Some(t!("csv-large.json-unvalidated-prefix"))
                } else if !json.preview.complete {
                    Some(t!("csv-large.json-prefix"))
                } else {
                    None
                }
            });
        let colors = ui();
        let available = self.phase == Phase::Idle;
        let can_previous = available && !detail.shown_history().is_empty();
        let can_next = available && piece.is_some_and(|piece| piece.more);
        let text = piece.map_or_else(|| t!("csv-large.reading-cell"), |piece| piece.text.clone());
        let offset = piece.map_or(0, |piece| piece.offset);
        let end = piece.map_or(0, |piece| piece.next_offset);
        let start = if end > offset { offset + 1 } else { 0 };

        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(paint(colors.border))
                .bg(paint(colors.surface))
                .debug_selector(|| "csv-large-detail".into())
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(t!(
                                    "csv-large.cell",
                                    row = detail.at.row + 1,
                                    column = detail.at.column + 1
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(paint(colors.muted))
                                .child(t!("csv-large.bytes", count = detail.bytes)),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("csv-large-close-detail")
                                .small()
                                .ghost()
                                .label("×")
                                .accessibility_label(t!("common.close"))
                                .disabled(self.phase == Phase::Export)
                                .on_click(cx.listener(|this, _, _, cx| this.close_detail(cx))),
                        ),
                )
                .when(detail.json.is_some(), |panel| {
                    panel.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new("csv-large-json-raw")
                                    .debug_selector(|| "csv-large-json-raw".into())
                                    .small()
                                    .outline()
                                    .when(!pretty, |button| button.primary())
                                    .label(t!("csv-large.json-raw"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.show_formatted(false, cx)
                                        }),
                                    ),
                            )
                            .child(
                                Button::new("csv-large-json-pretty")
                                    .debug_selector(|| "csv-large-json-pretty".into())
                                    .small()
                                    .outline()
                                    .when(pretty, |button| button.primary())
                                    .label(t!("csv-large.json-pretty"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.show_formatted(true, cx)),
                                    ),
                            )
                            .when_some(prefix_notice, |row, hint| {
                                row.child(
                                    div().text_xs().text_color(paint(colors.muted)).child(hint),
                                )
                            }),
                    )
                })
                .child(
                    div()
                        .id("csv-large-snippet")
                        .max_h(px(95.))
                        .min_h(px(38.))
                        .overflow_y_scroll()
                        .p_1()
                        .font_family("monospace")
                        .text_sm()
                        .child(text),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .items_center()
                        .child(
                            Button::new("csv-large-fragment-prev")
                                .small()
                                .outline()
                                .label("↑")
                                .tooltip(t!("csv-large.fragment-prev"))
                                .accessibility_label(t!("csv-large.fragment-prev"))
                                .disabled(!can_previous)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.step_fragment(false, cx)),
                                ),
                        )
                        .child(
                            Button::new("csv-large-fragment-next")
                                .small()
                                .outline()
                                .label("↓")
                                .tooltip(t!("csv-large.fragment-next"))
                                .accessibility_label(t!("csv-large.fragment-next"))
                                .disabled(!can_next)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.step_fragment(true, cx)),
                                ),
                        )
                        .child(div().text_xs().text_color(paint(colors.muted)).child(t!(
                            "csv-large.fragment-range",
                            start = start,
                            end = end
                        )))
                        .child(div().flex_1())
                        .child(
                            Button::new("csv-large-copy")
                                .small()
                                .outline()
                                .label(if pretty {
                                    t!("csv-large.copy-raw-fragment")
                                } else {
                                    t!("csv-large.copy-fragment")
                                })
                                .disabled(!available || detail.piece.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(piece) =
                                        this.detail.as_ref().and_then(|d| d.piece.as_ref())
                                    {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            piece.text.clone(),
                                        ));
                                    }
                                })),
                        )
                        .child(
                            Button::new("csv-large-save")
                                .debug_selector(|| "csv-large-save".into())
                                .small()
                                .primary()
                                .label(t!("csv-large.save-cell"))
                                .disabled(!available)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.save_cell(window, cx)),
                                ),
                        ),
                ),
        )
    }

    fn table(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let index = self.index.as_ref()?;
        let page = self.page.as_ref()?.clone();
        let colors = ui();
        let width = index
            .columns()
            .saturating_sub(page.table.first_column)
            .min(PAGE_COLUMNS as u64) as usize;
        let selected = self.detail.as_ref().map(|d| d.at);
        let viewer = cx.entity().downgrade();
        let headings = (0..width)
            .map(|col| {
                let title = page
                    .header
                    .get(col)
                    .filter(|cell| !cell.text.is_empty())
                    .map_or_else(
                        || {
                            t!(
                                "csv-large.column",
                                number = page.table.first_column + col as u64 + 1
                            )
                        },
                        preview,
                    );
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .truncate()
                    .border_l_1()
                    .border_color(paint(colors.border))
                    .debug_selector(move || format!("csv-large-heading-{col}"))
                    .child(title)
            })
            .collect::<Vec<_>>();
        let count = page.table.rows.len();
        let rows = uniform_list("csv-large-rows", count, move |range, _, _| {
            range
                .map(|index| {
                    let row = page.table.first_row + index as u64;
                    let visible = &page.table.rows[index];
                    let viewer = viewer.clone();
                    div()
                        .flex()
                        // UniformList measures a sample row before sizing the viewport.
                        // Occupy that viewport width just like the non-virtualized header.
                        .w_full()
                        .items_stretch()
                        .h(ui_size(26.))
                        .border_b_1()
                        .border_color(paint(colors.border.with_alpha(0x55)))
                        .when(index % 2 == 1, |row| row.bg(paint(colors.surface)))
                        .child(
                            div()
                                .flex_none()
                                .w(ui_size(100.))
                                .px_2()
                                .flex()
                                .items_center()
                                .text_xs()
                                .text_color(paint(colors.muted))
                                .truncate()
                                .child((row + 1).to_string()),
                        )
                        .children((0..width).map(|col| {
                            let at = Coordinates {
                                row,
                                column: page.table.first_column + col as u64,
                            };
                            let value = visible.get(col);
                            let viewer = viewer.clone();
                            let cell = div()
                                .flex_1()
                                .min_w_0()
                                .border_l_1()
                                .border_color(paint(colors.border.with_alpha(0x55)))
                                .debug_selector(move || format!("csv-large-column-{index}-{col}"));
                            if let Some(value) = value {
                                let bytes = value.bytes;
                                cell.child(
                                    Button::new(("csv-large-cell", index * PAGE_COLUMNS + col))
                                        .debug_selector(move || {
                                            format!("csv-large-cell-{index}-{col}")
                                        })
                                        .small()
                                        .ghost()
                                        .min_w_0()
                                        .w_full()
                                        .h_full()
                                        .when(selected == Some(at), |button| button.primary())
                                        .child(div().w_full().truncate().child(preview(value)))
                                        .on_click(move |_, _, cx| {
                                            viewer
                                                .update(cx, |viewer, cx| {
                                                    viewer.select_cell(at, bytes, cx)
                                                })
                                                .ok();
                                        }),
                                )
                            } else {
                                cell
                            }
                        }))
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .size_full();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .border_1()
                .border_color(paint(colors.border))
                .debug_selector(|| "csv-large-table".into())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(ui_size(29.))
                        .flex_none()
                        .bg(paint(colors.surface))
                        .border_b_1()
                        .border_color(paint(colors.border))
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(
                            div()
                                .flex_none()
                                .w(ui_size(100.))
                                .px_2()
                                .child(t!("csv-large.row")),
                        )
                        .children(headings),
                )
                .child(if count == 0 {
                    div()
                        .flex_1()
                        .p_2()
                        .child(t!("csv-large.empty"))
                        .into_any_element()
                } else {
                    div().flex_1().min_h(px(0.)).child(rows).into_any_element()
                }),
        )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = ui();
        let available = self.phase == Phase::Idle;
        let mut flags = [false; 4];
        let mut label = String::new();
        if let (Some(index), Some(page)) = (&self.index, &self.page) {
            let row = page.table.first_row;
            let col = page.table.first_column;
            let end_row = row.saturating_add(page.table.rows.len() as u64);
            let end_col = col.saturating_add(PAGE_COLUMNS as u64).min(index.columns());
            flags = [
                available && row > first_data_row(self.header, index.rows()),
                available && end_row < index.rows(),
                available && col > 0,
                available && end_col < index.columns(),
            ];
            label = t!(
                "csv-large.range",
                row_from = if end_row > row { row + 1 } else { 0 },
                row_to = end_row,
                col_from = if end_col > col { col + 1 } else { 0 },
                col_to = end_col,
            );
        }
        let buttons = [
            (
                "csv-large-prev-rows",
                "csv-large.prev-rows",
                "↑",
                true,
                false,
            ),
            (
                "csv-large-next-rows",
                "csv-large.next-rows",
                "↓",
                true,
                true,
            ),
            (
                "csv-large-prev-cols",
                "csv-large.prev-columns",
                "←",
                false,
                false,
            ),
            (
                "csv-large-next-cols",
                "csv-large.next-columns",
                "→",
                false,
                true,
            ),
        ]
        .into_iter()
        .zip(flags)
        .map(|((id, key, icon, rows, forward), enabled)| {
            Button::new(id)
                .debug_selector(move || id.into())
                .small()
                .outline()
                .label(icon)
                .tooltip(t!(key))
                .accessibility_label(t!(key))
                .disabled(!enabled)
                .on_click(cx.listener(move |this, _, _, cx| this.browse(rows, forward, cx)))
        })
        .collect::<Vec<_>>();
        div()
            .flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .flex_none()
            .child(
                div()
                    .text_xs()
                    .text_color(paint(colors.muted))
                    .child(t!("csv-large.read-only")),
            )
            .child(div().flex_1())
            .child(div().text_xs().text_color(paint(colors.muted)).child(label))
            .children(buttons)
    }

    fn status(&self) -> Option<String> {
        if let Some((notice, _)) = &self.notice {
            return Some(notice.clone());
        }
        match self.phase {
            Phase::Scan => {
                let shown = self
                    .progress
                    .as_ref()
                    .and_then(|progress| progress.try_lock().ok());
                let (bytes, total, rows) = shown.map_or((0, 0, 0), |p| (p.bytes, p.total, p.rows));
                if total == 0 {
                    Some(t!("csv-large.starts-scan"))
                } else {
                    Some(t!(
                        "csv-large.scan-progress",
                        bytes = bytes,
                        total = total,
                        rows = rows
                    ))
                }
            }
            Phase::Page => Some(t!("csv-large.reading-page")),
            Phase::Json => Some(t!("csv-large.formatting-json")),
            Phase::Export => Some(t!("csv-large.saving")),
            Phase::Idle | Phase::Fragment => None,
        }
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = ui();
        let available = self.phase == Phase::Idle;
        let title = self.path.display().to_string();
        let summary = self.index.as_ref().map(|index| {
            t!(
                "csv-large.summary",
                rows = index.rows(),
                columns = index.columns(),
                bytes = index.total_bytes()
            )
        });
        let table = self.table(cx);
        let status = self.status();
        let progress = self
            .progress
            .as_ref()
            .and_then(|progress| progress.try_lock().ok())
            .filter(|progress| progress.total > 0)
            .map(|progress| (progress.bytes as f32 / progress.total as f32).clamp(0., 1.));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .h((window.viewport_size().height * 0.72).min(px(850.)))
            .min_h(px(250.))
            .debug_selector(|| "csv-large-viewer".into())
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when_some(summary, |bar, summary| {
                        bar.child(
                            div()
                                .text_xs()
                                .text_color(paint(colors.muted))
                                .child(summary),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .child(self.separator(cx))
                    .child(
                        Button::new("csv-large-header")
                            .small()
                            .outline()
                            .when(self.header, |button| button.primary())
                            .label(t!("panels.csv-viewer.first-row-header"))
                            .disabled(!available || self.index.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_header(cx))),
                    )
                    .child(
                        Button::new("csv-large-rescan")
                            .small()
                            .ghost()
                            .label(t!("csv-large.rescan"))
                            .disabled(self.phase == Phase::Scan)
                            .on_click(cx.listener(|this, _, _, cx| this.scan(cx))),
                    )
                    .child(div().flex_1())
                    .child(div().w(ui_size(135.)).child(Input::new(&self.jump).small()))
                    .child(
                        Button::new("csv-large-jump")
                            .small()
                            .outline()
                            .label(t!("csv-large.go"))
                            .disabled(!available || self.index.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.jump(cx))),
                    ),
            )
            .when_some(status, |body, status| {
                body.child(
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(paint(
                            if self.notice.as_ref().is_some_and(|(_, error)| *error) {
                                colors.error
                            } else {
                                colors.muted
                            },
                        ))
                        .child(status),
                )
            })
            .when_some(progress, |body, fraction| {
                body.child(
                    div()
                        .flex_none()
                        .h(px(3.))
                        .w_full()
                        .rounded_sm()
                        .bg(paint(colors.border))
                        .child(
                            div()
                                .h_full()
                                .rounded_sm()
                                .w(gpui_kit::relative(fraction))
                                .bg(paint(colors.accent)),
                        ),
                )
            })
            .when_some(table, |body, table| body.child(table))
            .when(self.page.is_none(), |body| body.child(div().flex_1()))
            .when_some(self.detail_panel(cx), |body, detail| body.child(detail))
            .child(self.footer(cx))
    }
}
