//! The Tools menu: hashes of the selection or of files (Notepad++'s MD5, SHA-1, SHA-256 and
//! SHA-512), and conversions of the selected text (Base64, URL encoding, ASCII and hexadecimal,
//! as Notepad++'s MIME Tools and Converter plugins do). The hashes of files show in a window,
//! as Notepad++'s, with Copy, and open in a new document from there.

use anyhow::{Result, anyhow, bail};
use birchpad_core::hash::{HashKind, hash_hex};
use birchpad_core::ops::{Conversion, encode_selections};
use birchpad_core::{Document, Format, LineEnding, Rope, Selection, Transaction, UndoGrouping};
use birchpad_tools::convert_formats::{self, ConversionError, Direction};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, WeakEntity, Window, div, prelude::*, px,
};
use serde::Deserialize;

use crate::buffer::Buffer;
use crate::commands::{CommandRegistry, Register as _};
use crate::editor::EditorView;
use crate::theme::{paint, ui};
use crate::workspace::{Workspace, report_error};

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum HashName {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl From<HashName> for HashKind {
    fn from(name: HashName) -> Self {
        match name {
            HashName::Md5 => Self::Md5,
            HashName::Sha1 => Self::Sha1,
            HashName::Sha256 => Self::Sha256,
            HashName::Sha512 => Self::Sha512,
        }
    }
}

#[derive(Deserialize)]
struct HashArgs {
    hash: HashName,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum ConversionName {
    Base64Encode,
    Base64Decode,
    UrlEncode,
    UrlDecode,
    AsciiToHex,
    HexToAscii,
}

#[derive(Deserialize)]
struct ConvertArgs {
    to: ConversionName,
}

impl From<ConversionName> for Conversion {
    fn from(name: ConversionName) -> Self {
        match name {
            ConversionName::Base64Encode => Self::Base64Encode,
            ConversionName::Base64Decode => Self::Base64Decode,
            ConversionName::UrlEncode => Self::UrlEncode,
            ConversionName::UrlDecode => Self::UrlDecode,
            ConversionName::AsciiToHex => Self::AsciiToHex,
            ConversionName::HexToAscii => Self::HexToAscii,
        }
    }
}

/// The lines of a hash listing, as `sha256sum` writes them: `<hash>  <path>`.
pub fn hash_listing(
    kind: HashKind,
    files: &[(std::path::PathBuf, std::io::Result<Vec<u8>>)],
) -> String {
    let mut out = String::new();
    for (path, bytes) in files {
        match bytes {
            Ok(bytes) => out.push_str(&format!("{}  {}\n", hash_hex(kind, bytes), path.display())),
            Err(error) => out.push_str(&format!("# {}: {error}\n", path.display())),
        }
    }
    out
}

pub fn register_commands(registry: &mut CommandRegistry) {
    registry.editor("tools.hash-selection", |this, args: HashArgs, _, cx| {
        let Some(selected) = this.selected_text(cx) else {
            bail!("{}", t!("tools.select-the-text-to-hash"));
        };
        let hash = hash_hex(args.hash.into(), selected.as_bytes());
        cx.write_to_clipboard(ClipboardItem::new_string(hash));
        Ok(())
    });
    registry.editor("edit.convert", |this, args: ConvertArgs, _, cx| {
        convert(this, args.to.into(), cx)
    });

    for (id, direction, language) in [
        ("tools.json-to-yaml", Direction::JsonToYaml, "yaml"),
        ("tools.yaml-to-json", Direction::YamlToJson, "json"),
    ] {
        registry.workspace(id, move |this, (), window, cx| {
            this.convert_document(direction, language, window, cx)
        });
    }
    registry.workspace("tools.hash-text", |_, args: HashArgs, window, cx| {
        open_hash_text(args.hash.into(), window, cx);
        Ok(())
    });
    registry.workspace("tools.hash-files", |this, args: HashArgs, window, cx| {
        this.hash_files(args.hash.into(), window, cx);
        Ok(())
    });
}

fn convert(
    view: &mut EditorView,
    conversion: Conversion,
    cx: &mut Context<EditorView>,
) -> Result<()> {
    view.try_op_public(cx, |text, selection| {
        encode_selections(text, selection, conversion).map_err(|error| anyhow!(error))
    })
}

#[cfg(feature = "test-support")]
thread_local! {
    /// The window of hashes opened last, for tests to drive.
    pub static OPENED: std::cell::RefCell<Option<WeakEntity<HashesDialog>>> =
        std::cell::RefCell::default();
}

/// Tools > MD5 (SHA-1, ...) > Generate from Files...: the hashes of the files chosen, as
/// `sha256sum` writes them, to copy or to open in a new document.
pub struct HashesDialog {
    workspace: WeakEntity<Workspace>,
    pub kind: HashKind,
    pub listing: String,
    /// Copy was clicked: the button says so.
    pub copied: bool,
}

/// Shows `listing`, the `kind` hashes of files.
pub fn open_hashes(
    workspace: WeakEntity<Workspace>,
    kind: HashKind,
    listing: String,
    window: &mut Window,
    cx: &mut App,
) {
    let dialog = cx.new(|_| HashesDialog {
        workspace,
        kind,
        listing,
        copied: false,
    });
    #[cfg(feature = "test-support")]
    OPENED.with(|opened| *opened.borrow_mut() = Some(dialog.downgrade()));
    let title = t!("tools.hashes-of-files", hash = kind.name());
    birchpad_ui::open_dialog(window, cx, move |modal, _, _| {
        modal
            .title(title.clone())
            .w(px(720.))
            .child(dialog.clone())
            .footer(DialogFooter::new().child(crate::workspace::dialog_close("common.close")))
    });
}

impl HashesDialog {
    /// Copy: the listing goes to the clipboard.
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.listing.clone()));
        self.copied = true;
        cx.notify();
    }

    /// Open in New Document: the listing in a new untitled document, and the window closes.
    pub fn open_in_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listing = self.listing.clone();
        let opened = self.workspace.update(cx, |workspace, cx| {
            workspace.open_text_in_new_document(&listing, window, cx)
        });
        match opened {
            Ok(Ok(())) => window.close_dialog(cx),
            Ok(Err(error)) => report_error(&error, window, cx),
            Err(_) => window.close_dialog(cx),
        }
    }
}

impl Render for HashesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lines: Vec<String> = self.listing.lines().map(str::to_owned).collect();
        let empty = lines.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("hashes-listing")
                    .h(px(240.))
                    .overflow_scroll()
                    .p_2()
                    .border_1()
                    .border_color(paint(ui().border))
                    .when(crate::workbench::enabled(cx), |panel| {
                        panel.rounded(px(7.)).bg(paint(ui().surface))
                    })
                    .font_family(crate::MONOSPACE)
                    .text_sm()
                    .children(lines.into_iter().map(|line| {
                        let error = line.starts_with("# ");
                        div()
                            .whitespace_nowrap()
                            .when(error, |line| line.text_color(paint(ui().error)))
                            .child(line)
                    }))
                    .when(empty, |listing| listing.child(t!("tools.no-files"))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        Button::new("hashes-copy")
                            .primary()
                            .label(if self.copied {
                                t!("tools.copied")
                            } else {
                                t!("tools.copy")
                            })
                            .disabled(empty)
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    )
                    .child(
                        Button::new("hashes-document")
                            .label(t!("tools.open-in-new-document"))
                            .disabled(empty)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.open_in_document(window, cx)
                                }),
                            ),
                    ),
            )
    }
}

impl Workspace {
    /// Converts the current document's snapshot, never writes it back, and opens an editable
    /// untitled UTF-8 result. Parse and generate off the UI thread.
    fn convert_document(
        &mut self,
        direction: Direction,
        language: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let view = self
            .active_view(cx)
            .ok_or_else(|| anyhow!("{}", t!("convert-formats.no-document")))?;
        let text = view.read(cx).buffer.read(cx).doc().text();
        if text.len() > convert_formats::MAX_INPUT_BYTES {
            return Err(ConversionError::InputLimit.into());
        }
        let text = text.clone();
        let conversion =
            cx.background_spawn(
                async move { convert_formats::convert(&text.to_string(), direction) },
            );
        cx.spawn_in(window, async move |this, cx| {
            let result = conversion.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(text) => {
                    let mut doc = Document::with_format(
                        Rope::new(),
                        Format::new().with_line_ending(LineEnding::Lf),
                    );
                    let selection = Selection::point(0);
                    let edit = Transaction::replace_selections(doc.text(), &selection, &text)
                        .expect("an insertion into an empty document");
                    // Treat the generated text as an unsaved edit, including on clean exit.
                    doc.apply(&edit, &selection, UndoGrouping::NewStep);
                    let number = this.next_untitled_number(cx);
                    let buffer = cx.new(|cx| {
                        let mut buffer = Buffer::untitled_with(number, doc);
                        buffer.set_language(birchpad_syntax::by_id(language), cx);
                        buffer
                    });
                    this.add_buffer(buffer, window, cx);
                }
                Err(error) => report_error(&error.into(), window, cx),
            })
            .ok();
        })
        .detach();
        Ok(())
    }

    /// Asks for files, and shows their hashes.
    fn hash_files(&mut self, kind: HashKind, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.default_directory(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = crate::path_dialog::ask_open(start, cx).await else {
                return;
            };
            let files: Vec<_> = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|path| {
                            let bytes = std::fs::read(&path);
                            (path, bytes)
                        })
                        .collect()
                })
                .await;
            let listing = hash_listing(kind, &files);
            this.update_in(cx, |_, window, cx| {
                open_hashes(cx.entity().downgrade(), kind, listing, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// A new untitled document holding `text`.
    pub fn open_text_in_new_document(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.new_file(window, cx);
        let invocation = birchpad_commands::Invocation::with_args(
            "edit.insert-text",
            serde_json::json!({ "text": text }),
        );
        self.dispatch(&invocation, window, cx)?;
        let start = birchpad_commands::Invocation::new("cursor.document-start");
        self.dispatch(&start, window, cx)
    }
}

/// The hashes Tools > MD5 (SHA-1, ...) > Generate... shows for `text`: of the whole text, or of
/// each line on its own (`per_line`), one a line, empty lines too.
pub fn text_hashes(kind: HashKind, text: &str, per_line: bool) -> String {
    if !per_line {
        return hash_hex(kind, text.as_bytes());
    }
    text.lines()
        .map(|line| hash_hex(kind, line.as_bytes()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Tools > MD5 (SHA-1, ...) > Generate...: a text typed, and its hash as it is typed.
pub struct HashTextDialog {
    pub kind: HashKind,
    pub input: gpui_kit::Entity<gpui_kit::component::input::TextareaState>,
    /// Treat each line as a separate string.
    pub per_line: bool,
}

#[cfg(feature = "test-support")]
thread_local! {
    /// The dialog last opened, for tests to drive.
    pub static HASH_TEXT: std::cell::RefCell<Option<WeakEntity<HashTextDialog>>> =
        std::cell::RefCell::default();
}

fn open_hash_text(kind: HashKind, window: &mut Window, cx: &mut App) {
    let dialog = cx.new(|cx| {
        let input = cx.new(|cx| gpui_kit::component::input::TextareaState::new(window, cx).rows(6));
        cx.subscribe(
            &input,
            |_, _, _: &gpui_kit::component::input::InputEvent, cx| cx.notify(),
        )
        .detach();
        HashTextDialog {
            kind,
            input,
            per_line: false,
        }
    });
    #[cfg(feature = "test-support")]
    HASH_TEXT.with(|opened| *opened.borrow_mut() = Some(dialog.downgrade()));
    let input = dialog.read(cx).input.clone();
    let title = t!("tools.generate-hash", hash = kind.name());
    birchpad_ui::open_dialog(window, cx, move |modal, _, _| {
        modal
            .title(title.clone())
            .w(px(640.))
            .child(dialog.clone())
            .footer(DialogFooter::new().child(crate::workspace::dialog_close("common.close")))
    });
    input.update(cx, |input, cx| input.focus(window, cx));
}

impl HashTextDialog {
    /// The hash, or hashes, of what is typed.
    pub fn hashes(&self, cx: &App) -> String {
        let text = self.input.read(cx).value().to_string();
        text_hashes(self.kind, &text, self.per_line)
    }

    /// Copy to Clipboard.
    pub fn copy(&self, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.hashes(cx)));
    }
}

impl Render for HashTextDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hashes = self.hashes(cx);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(gpui_kit::component::input::Textarea::new(&self.input))
            .child(
                gpui_kit::component::checkbox::Checkbox::new("hash-per-line")
                    .label(t!("tools.treat-each-line-as-a-separate-string"))
                    .checked(self.per_line)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.per_line = *checked;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("hash-text-result")
                    .h(px(120.))
                    .overflow_scroll()
                    .p_2()
                    .border_1()
                    .border_color(paint(ui().border))
                    .when(crate::workbench::enabled(cx), |panel| {
                        panel.rounded(px(7.)).bg(paint(ui().surface))
                    })
                    .font_family(crate::MONOSPACE)
                    .children(hashes.lines().map(|line| div().child(line.to_owned()))),
            )
            .child(
                div().child(
                    Button::new("hash-text-copy")
                        .label(t!("tools.copy-to-clipboard"))
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                ),
            )
    }
}
