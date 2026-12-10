//! Shared explicit file rollback from the folder tree and the Commit tool.

use std::path::{Path, PathBuf};

use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _,
    PromptLevel, WeakEntity, Window, div,
};

use crate::app_state::AppState;
use crate::buffer::{Buffer, ReadOnly};
use crate::panels::PanelKind;
use crate::panels::folder_workspace::FolderWorkspace;
use crate::workspace::{Workspace, report_error, report_success};

pub(crate) fn enabled(cx: &App) -> bool {
    let state = AppState::global(cx);
    state.settings.git.enabled && !state.saving_forbidden && !state.full_read_only
}

fn workspaces(
    first: &WeakEntity<Workspace>,
    current: AnyWindowHandle,
    cx: &App,
) -> Vec<Entity<Workspace>> {
    let mut workspaces = Vec::new();
    if let Some(workspace) = first.upgrade() {
        workspaces.push(workspace);
    }
    for window in cx.windows() {
        // The current window is already on GPUI's update stack; its Workspace was supplied
        // directly, and trying to read its Root again panics.
        if window == current {
            continue;
        }
        let workspace = window.read::<gpui_kit::base::Root, _, _>(cx, |root, cx| {
            root.read(cx).view().clone().downcast::<Workspace>().ok()
        });
        if let Ok(Some(workspace)) = workspace
            && !workspaces.contains(&workspace)
        {
            workspaces.push(workspace);
        }
    }
    workspaces
}

fn same_path(open: &Path, file: &Path) -> bool {
    open == file
        || open.canonicalize().is_ok_and(|path| path == file)
        || (open.file_name() == file.file_name()
            && open
                .parent()
                .and_then(|path| path.canonicalize().ok())
                .as_deref()
                == file.parent())
}

fn buffers(workspaces: &[Entity<Workspace>], path: &Path, cx: &App) -> Vec<Entity<Buffer>> {
    let mut found = Vec::new();
    for workspace in workspaces {
        for view in workspace.read(cx).all_views(cx) {
            let buffer = &view.read(cx).buffer;
            if !found.contains(buffer)
                && buffer
                    .read(cx)
                    .path()
                    .is_some_and(|open| same_path(open, path))
            {
                found.push(buffer.clone());
            }
        }
    }
    found
}

fn threatened(buffer: &Buffer) -> bool {
    buffer.is_modified() || buffer.is_saving() || buffer.read_only() == Some(ReadOnly::Loading)
}

fn check(
    workspace: &WeakEntity<Workspace>,
    path: &Path,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let error = if !enabled(cx) {
        Some(t!("git.rollback-file-unavailable"))
    } else if buffers(&workspaces(workspace, window.window_handle(), cx), path, cx)
        .iter()
        .any(|buffer| threatened(buffer.read(cx)))
    {
        Some(t!("git.rollback-file-unsaved", path = path.display()))
    } else {
        None
    };
    if let Some(error) = error {
        report_error(&anyhow::anyhow!(error), window, cx);
        return false;
    }
    true
}

pub(crate) fn menu_item(workspace: WeakEntity<Workspace>, path: PathBuf) -> PopupMenuItem {
    PopupMenuItem::element(|_, _| {
        div()
            .debug_selector(|| "rollback-file-menu-item".into())
            .child(t!("git.rollback-file"))
    })
    .on_click(move |_, window, cx| ask(workspace.clone(), path.clone(), window, cx))
}

fn ask(workspace: WeakEntity<Workspace>, path: PathBuf, window: &mut Window, cx: &mut App) {
    if !enabled(cx) {
        return;
    }
    let git = crate::git::git(cx);
    window
        .spawn(cx, async move |cx| {
            let prepared = cx
                .background_spawn({
                    let git = git.clone();
                    async move { git.prepare_file_rollback(&path) }
                })
                .await;
            let plan = match prepared {
                Ok(plan) => plan,
                Err(error) => {
                    cx.update(|window, cx| report_error(&error.into(), window, cx))
                        .ok();
                    return;
                }
            };
            let path = plan.path().to_owned();
            let Ok(Some(answer)) = cx.update(|window, cx| {
                if !check(&workspace, &path, window, cx) {
                    return None;
                }
                let cancel = t!("common.cancel");
                let restore = t!("git.rollback-file");
                Some(window.prompt(
                    PromptLevel::Warning,
                    &t!("git.rollback-file-confirm"),
                    Some(&t!("git.rollback-file-detail", path = path.display())),
                    &[cancel.as_ref(), restore.as_ref()],
                    cx,
                ))
            }) else {
                return;
            };
            if answer.await.ok() != Some(1)
                || cx
                    .update(|window, cx| {
                        crate::git::git(cx) == git && check(&workspace, &path, window, cx)
                    })
                    .ok()
                    != Some(true)
            {
                return;
            }
            let result = cx
                .background_spawn(async move { git.apply_file_rollback(&plan) })
                .await;
            cx.update(|window, cx| match result {
                Err(error) => report_error(&error.into(), window, cx),
                Ok(()) => {
                    let windows = workspaces(&workspace, window.window_handle(), cx);
                    let follow_end = AppState::global(cx).settings.files.reload_scrolls_to_end;
                    for buffer in buffers(&windows, &path, cx) {
                        // A user could have started typing while the file command was running.
                        if !threatened(buffer.read(cx)) {
                            buffer.update(cx, |buffer, cx| buffer.reload(follow_end, cx));
                        }
                    }
                    for workspace in windows {
                        workspace.update(cx, |workspace, cx| {
                            if let Some(panel) = workspace
                                .docks
                                .view(PanelKind::FolderWorkspace)
                                .and_then(|view| view.clone().downcast::<FolderWorkspace>().ok())
                            {
                                panel.update(cx, |panel, cx| panel.refresh(cx));
                            }
                            workspace.refresh_commits(cx);
                            crate::git::refresh_heads(cx.entity_id(), cx);
                        });
                    }
                    report_success(
                        t!("git.rollback-file-done", path = path.display()),
                        window,
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
}
