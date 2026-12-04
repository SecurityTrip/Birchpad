//! Remote tabs have their own identity and never act as ordinary local paths.

use std::{path::Path, rc::Rc};

use anyhow::{anyhow, ensure};
use birchpad_core::Document;
use birchpad_io::sftp::{Entry, Location, Version};
use gpui_kit::{App, AppContext as _, Context, Entity, Task, WeakEntity, Window};

use crate::app_state::AppState;
use crate::buffer::Buffer;
use crate::commands::{CommandRegistry, Register as _};
use crate::quick_pick::{self, PickItem};
use crate::workspace::{Workspace, report_error};

#[derive(Clone)]
pub(crate) struct RemoteOrigin {
    pub location: Location,
    version: Version,
}

pub(crate) fn register_commands(registry: &mut CommandRegistry) {
    // An optional address also permits command palette invocations and scripted UI tests.
    registry.workspace(
        "file.open-sftp",
        |this, address: Option<String>, window, cx| {
            if let Some(address) = address {
                this.open_remote(Location::parse(&address)?, window, cx);
            } else {
                let workspace = cx.entity().downgrade();
                crate::file_commands::ask_name(
                    t!("sftp.address"),
                    t!("sftp.open"),
                    "sftp://".into(),
                    move |address, window, cx| {
                        let location = Location::parse(address.trim())?;
                        workspace.update(cx, |workspace, cx| {
                            workspace.open_remote(location, window, cx)
                        })?;
                        Ok(())
                    },
                    window,
                    cx,
                );
            }
            Ok(())
        },
    );
    registry.enabled_when("file.open-sftp", |cx| {
        AppState::global(cx).settings.network.online_features
    });
}

enum Opened {
    File(
        Box<Document>,
        Version,
        Option<&'static birchpad_syntax::Language>,
        bool,
    ),
    Directory(Vec<birchpad_io::sftp::DirectoryEntry>),
}

impl Workspace {
    pub(crate) fn remote_origin(&self, buffer: &Entity<Buffer>, cx: &App) -> Option<&RemoteOrigin> {
        (buffer.read(cx).path().is_none())
            .then(|| self.remote.get(&buffer.entity_id()))
            .flatten()
    }

    fn show_existing_remote(
        &mut self,
        location: &Location,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let view = self.all_views(cx).into_iter().find(|view| {
            self.remote_origin(&view.read(cx).buffer, cx)
                .is_some_and(|origin| &origin.location == location)
        });
        if let Some(view) = view {
            self.activate_view(&view, window, cx);
            true
        } else {
            false
        }
    }

    fn open_remote(&mut self, location: Location, window: &mut Window, cx: &mut Context<Self>) {
        if !AppState::global(cx).settings.network.online_features {
            report_error(&anyhow!("{}", t!("sftp.online-disabled")), window, cx);
            return;
        }
        if self.show_existing_remote(&location, window, cx) {
            return;
        }
        let options = AppState::global(cx).load_options(None);
        let remote = location.clone();
        let task = cx.background_spawn(async move {
            match remote.open()? {
                Entry::Directory(children) => Ok(Opened::Directory(children)),
                Entry::File(file) => {
                    let len = file.bytes.len() as u64;
                    let decoded = birchpad_io::decode_file(
                        file.bytes,
                        birchpad_io::FileInfo {
                            len,
                            read_only: false,
                            modified: None,
                        },
                        options,
                    );
                    ensure!(decoded.problem.is_none(), "{}", t!("sftp.inexact-decoding"));
                    let doc = Document::with_format(decoded.text, decoded.format);
                    let first_line = doc
                        .text()
                        .lines(birchpad_core::LINE_TYPE)
                        .next()
                        .map(|line| {
                            line.slice(..line.floor_char_boundary(line.len().min(512)))
                                .to_string()
                        })
                        .unwrap_or_default();
                    let language =
                        birchpad_syntax::detect(Some(Path::new(remote.path())), &first_line);
                    Ok(Opened::File(
                        Box::new(doc),
                        file.version,
                        language,
                        file.writable,
                    ))
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = task.await;
            this.update_in(cx, |workspace, window, cx| match opened {
                Ok(Opened::File(doc, version, language, writable)) => {
                    if workspace.show_existing_remote(&location, window, cx) {
                        return;
                    }
                    let number = workspace.next_untitled_number(cx);
                    let readonly = !writable || AppState::global(cx).full_read_only;
                    let buffer = cx.new(|cx| {
                        let mut buffer = Buffer::untitled_with(number, *doc);
                        buffer.set_title(Some(location.label()), cx);
                        buffer.set_requested_read_only(readonly, cx);
                        buffer.set_language(language, cx);
                        buffer
                    });
                    workspace
                        .remote
                        .insert(buffer.entity_id(), RemoteOrigin { location, version });
                    workspace.add_buffer(buffer, window, cx);
                }
                Ok(Opened::Directory(children)) => {
                    show_directory(this.clone(), location, children, window, cx)
                }
                Err(error) => report_error(&error, window, cx),
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn save_remote(
        &mut self,
        buffer: Entity<Buffer>,
        origin: RemoteOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if !AppState::global(cx).settings.network.online_features {
            report_error(&anyhow!("{}", t!("sftp.online-disabled")), window, cx);
            return Task::ready(false);
        }
        let (text, format, revision) = {
            let document = buffer.read(cx).doc();
            (
                document.text().clone(),
                document.format(),
                document.revision(),
            )
        };
        let encoded = text.clone();
        buffer.update(cx, |buffer, _| buffer.begin_save());
        let target = origin.location.clone();
        let written = cx.background_spawn(async move {
            let bytes = birchpad_io::encode_document(&encoded, format)?;
            Ok::<_, anyhow::Error>(target.save(&bytes, origin.version)?)
        });
        cx.spawn_in(window, async move |this, cx| {
            let written = written.await;
            let good = written.is_ok();
            this.update_in(cx, |workspace, window, cx| match written {
                Ok(version) => {
                    if let Some(origin) = workspace.remote.get_mut(&buffer.entity_id()) {
                        origin.version = version;
                    }
                    buffer.update(cx, |buffer, cx| buffer.did_save_remote(revision, text, cx));
                    workspace.refresh_menus(cx);
                }
                Err(error) => {
                    buffer.update(cx, |buffer, _| buffer.end_save());
                    report_error(&error, window, cx);
                }
            })
            .is_ok()
                && good
        })
    }
}

fn show_directory(
    workspace: WeakEntity<Workspace>,
    location: Location,
    children: Vec<birchpad_io::sftp::DirectoryEntry>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut paths = Vec::new();
    let mut items = Vec::new();
    let parent = location.parent();
    if parent != location {
        paths.push(parent);
        items.push(PickItem::new("..", t!("sftp.folder")));
    }
    for child in children {
        if let Ok(path) = location.child(&child.name) {
            items.push(PickItem::new(
                child.name,
                if child.directory {
                    t!("sftp.folder")
                } else {
                    String::new()
                },
            ));
            paths.push(path);
        }
    }
    quick_pick::open(
        location.label(),
        t!("sftp.filter"),
        t!("sftp.empty"),
        items,
        0,
        Rc::new(move |index, window, cx| {
            if let Some(location) = paths.get(index).cloned() {
                workspace
                    .update(cx, |workspace, cx| {
                        workspace.open_remote(location, window, cx)
                    })
                    .ok();
            }
        }),
        window,
        cx,
    );
}
