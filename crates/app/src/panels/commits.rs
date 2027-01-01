//! Workbench's Commit dock. It reads opened workspace repositories asynchronously, makes the
//! chosen root explicit, and never modifies a repository until its user presses an index or
//! commit button. Commits use Git's current index, never untracked or unstaged files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use birchpad_git::commits::{CommitSummary, IndexChange};
use birchpad_git::status::{FileStatus, RepositoryStatus, StatusEntry};
use birchpad_git::{Git, GitError};
use birchpad_ui::ui_size;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{Disableable as _, IconName, Selectable as _, Sizable as _, Size};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Subscription, Task, WeakEntity,
    Window, div, prelude::*, px,
};

use super::{FolderWorkspace, PanelKind, Side};
use crate::app_state::AppState;
use crate::theme::{paint, ui};
use crate::workspace::Workspace;

#[derive(Default, PartialEq, Eq)]
struct View {
    repos: Vec<RepositoryStatus>,
    history: Vec<CommitSummary>,
    selected: Option<PathBuf>,
    warning: Option<String>,
}

fn read_view(git: &Git, folders: &[PathBuf], preferred: Option<&Path>) -> View {
    let mut view = View::default();
    for folder in folders {
        match git.workspace_status(folder) {
            Ok(Some(status)) if !view.repos.iter().any(|repo| repo.root == status.root) => {
                view.repos.push(status);
            }
            Err(error) if view.warning.is_none() => view.warning = Some(error.to_string()),
            _ => {}
        }
    }
    // If the selected workspace was removed, do not silently point its draft at another repo.
    view.selected = preferred
        .map(Path::to_owned)
        .or_else(|| view.repos.first().map(|repo| repo.root.clone()));
    let repo = view
        .repos
        .iter()
        .find(|repo| Some(&repo.root) == view.selected.as_ref());
    if let Some(repo) = repo {
        match git.recent_commits(&repo.root) {
            Ok(history) => view.history = history,
            Err(error) => view.warning = Some(error.to_string()),
        }
    }
    view
}

pub(super) struct CommitPanel {
    workspace: WeakEntity<Workspace>,
    message: Entity<TextareaState>,
    drafts: HashMap<PathBuf, String>,
    view: View,
    pending: bool,
    operation_error: Option<String>,
    outcome: Option<String>,
    _subscription: Subscription,
    _poll: Task<()>,
}

impl Workspace {
    fn git_workspace_folders(&self, cx: &App) -> Vec<PathBuf> {
        self.docks
            .view(PanelKind::FolderWorkspace)
            .and_then(|view| view.clone().downcast::<FolderWorkspace>().ok())
            .map_or_else(
                || AppState::global(cx).state.panels.folders.clone(),
                |panel| panel.read(cx).roots(),
            )
    }

    pub(crate) fn refresh_commits(&self, cx: &mut Context<Self>) {
        if let Some(panel) = self
            .docks
            .view(PanelKind::Commits)
            .and_then(|view| view.clone().downcast::<CommitPanel>().ok())
        {
            let folders = self.git_workspace_folders(cx);
            panel.update(cx, |panel, cx| panel.refresh(folders, cx));
        }
    }
}

impl CommitPanel {
    pub(super) fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(t!("git.commit-message"))
        });
        let subscription = cx.subscribe(&message, |_, _, _: &InputEvent, cx| cx.notify());
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                if this
                    .update(cx, |this, cx| this.refresh_visible(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            workspace,
            message,
            drafts: HashMap::new(),
            view: View::default(),
            pending: false,
            operation_error: None,
            outcome: None,
            _subscription: subscription,
            _poll: poll,
        }
    }

    fn repo(&self) -> Option<&RepositoryStatus> {
        let selected = self.view.selected.as_ref()?;
        self.view.repos.iter().find(|repo| &repo.root == selected)
    }

    fn folders(&self, cx: &App, visible_only: bool) -> Option<Vec<PathBuf>> {
        let workspace = self.workspace.upgrade()?;
        let workspace = workspace.read(cx);
        if visible_only && workspace.docks.shown(Side::Left) != Some(PanelKind::Commits) {
            return None;
        }
        Some(workspace.git_workspace_folders(cx))
    }

    fn refresh_visible(&mut self, cx: &mut Context<Self>) {
        if let Some(folders) = self.folders(cx, true) {
            self.refresh(folders, cx);
        }
    }

    fn refresh(&mut self, folders: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        if !AppState::global(cx).settings.git.enabled || folders.is_empty() {
            let cleared = View {
                selected: self.view.selected.clone(),
                ..View::default()
            };
            if self.view != cleared {
                self.view = cleared;
                cx.notify();
            }
            return;
        }
        let selected = self.view.selected.clone();
        let git = crate::git::git(cx);
        self.pending = true;
        cx.spawn(async move |this, cx| {
            let updated = cx
                .background_spawn(async move { read_view(&git, &folders, selected.as_deref()) })
                .await;
            this.update(cx, |this, cx| {
                this.view = updated;
                this.pending = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn select(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.view.selected.as_ref() == Some(&path) {
            return;
        }
        let previous = self.view.selected.replace(path.clone());
        if let Some(previous) = previous {
            self.drafts
                .insert(previous, self.message.read(cx).value().to_string());
        }
        let draft = self.drafts.remove(&path).unwrap_or_default();
        self.view.history.clear();
        self.outcome = None;
        self.operation_error = None;
        self.message
            .update(cx, |message, cx| message.set_value(draft, window, cx));
        if let Some(folders) = self.folders(cx, false) {
            self.refresh(folders, cx);
        }
        cx.notify();
    }

    fn operation(
        &mut self,
        op: impl FnOnce(&Git, &Path) -> Result<(), GitError> + Send + 'static,
        submitted: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.view.selected.clone() else {
            return;
        };
        let Some(folders) = self.folders(cx, false) else {
            return;
        };
        if self.pending || !AppState::global(cx).settings.git.enabled {
            return;
        }
        let git = crate::git::git(cx);
        self.pending = true;
        self.operation_error = None;
        self.outcome = None;
        cx.spawn_in(window, async move |this, cx| {
            let (result, updated) = cx
                .background_spawn(async move {
                    let result = op(&git, &root);
                    (result, read_view(&git, &folders, Some(&root)))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.view = updated;
                this.pending = false;
                match result {
                    Ok(()) => {
                        if let Some(workspace) = this.workspace.upgrade() {
                            crate::git::refresh_heads(workspace.entity_id(), cx);
                        }
                        if let Some(submitted) = submitted {
                            this.outcome = Some(t!("git.commit-created"));
                            this.message.update(cx, |message, cx| {
                                if message.value().as_str() == submitted {
                                    message.set_value("", window, cx);
                                }
                            });
                        }
                    }
                    Err(error) => this.operation_error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for CommitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = AppState::global(cx).settings.git.enabled;
        let mut pane = div()
            .id("commit-panel")
            .debug_selector(|| "commit-panel".into())
            .size_full()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .gap_1()
            .p_2();
        if !enabled {
            return pane.child(t!("git.commit-git-disabled"));
        }
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("git.commit-repository")),
            )
            .child(
                Button::new("commit-refresh")
                    .ghost()
                    .with_size(Size::Small)
                    .icon(IconName::RefreshCw)
                    .tooltip(t!("git.commit-refresh"))
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(folders) = this.folders(cx, false) {
                            this.refresh(folders, cx);
                        }
                    })),
            );
        pane = pane.child(header);
        let repos = div().flex().flex_none().flex_wrap().gap_1().children(
            self.view
                .repos
                .iter()
                .enumerate()
                .map(|(index, candidate)| {
                    let root = candidate.root.clone();
                    let full = root.display().to_string();
                    let name = root
                        .file_name()
                        .map_or_else(|| full.clone(), |name| name.to_string_lossy().into_owned());
                    Button::new(("commit-repo", index))
                        .ghost()
                        .with_size(Size::Small)
                        .label(name)
                        .tooltip(full)
                        .selected(self.view.selected.as_ref() == Some(&candidate.root))
                        .disabled(self.pending)
                        .debug_selector(move || format!("commit-repo-{index}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select(root.clone(), window, cx)
                        }))
                }),
        );
        let repo = self.repo();
        pane = pane.when(
            self.view.repos.len() > 1 || (repo.is_none() && !self.view.repos.is_empty()),
            |pane| pane.child(repos),
        );
        let Some(repo) = repo else {
            let detail = self.view.warning.clone().unwrap_or_else(|| {
                if self.pending {
                    t!("git.commit-loading")
                } else {
                    t!("git.commit-no-repository")
                }
            });
            return pane.child(div().text_sm().text_color(paint(ui().muted)).child(detail));
        };
        let staged: Vec<_> = repo
            .entries
            .iter()
            .filter(|entry| entry.is_staged())
            .cloned()
            .collect();
        let unstaged: Vec<_> = repo
            .entries
            .iter()
            .filter(|entry| entry.is_unstaged())
            .cloned()
            .collect();
        let conflicts = unstaged
            .iter()
            .any(|entry| entry.status() == FileStatus::Conflict);
        let history = self.view.history.iter().map(|commit| {
            div()
                .flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .text_color(paint(ui().muted))
                        .child(commit.id.clone()),
                )
                .child(div().truncate().child(commit.subject.clone()))
        });
        let root = repo.root.display().to_string();
        let body = div()
            .id("commit-scroll")
            .min_h(px(0.))
            .flex_1()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.change_list(&unstaged, IndexChange::Stage, cx))
            .child(self.change_list(&staged, IndexChange::Unstage, cx))
            .child(section_title(
                t!("git.commit-history"),
                self.view.history.len(),
            ))
            .children(history);
        let disabled = self.pending
            || conflicts
            || staged.is_empty()
            || self.message.read(cx).value().trim().is_empty();
        let commit = Button::new("commit-create")
            .primary()
            .with_size(Size::Small)
            .label(t!("git.commit-create"))
            .disabled(disabled)
            .debug_selector(|| "commit-create".into())
            .on_click(cx.listener(move |this, _, window, cx| {
                let message = this.message.read(cx).value().to_string();
                let send = message.clone();
                let staged = staged.clone();
                this.operation(
                    move |git, root| git.commit_staged(root, &staged, &send),
                    Some(message),
                    window,
                    cx,
                );
            }));
        pane.child(
            div()
                .flex_none()
                .text_xs()
                .text_color(paint(ui().muted))
                .truncate()
                .child(root),
        )
        .child(body)
        .child(
            div()
                .flex_none()
                .debug_selector(|| "commit-message".into())
                .child(Textarea::new(&self.message)),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(commit),
        )
        .children(
            self.operation_error
                .as_ref()
                .or(self.view.warning.as_ref())
                .map(|error| {
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(paint(ui().error))
                        .child(error.clone())
                }),
        )
        .children(
            self.outcome
                .as_ref()
                .map(|outcome| div().flex_none().text_sm().child(outcome.clone())),
        )
    }
}

fn section_title(label: String, count: usize) -> impl IntoElement {
    div()
        .pt_1()
        .font_weight(FontWeight::SEMIBOLD)
        .child(format!("{label} ({count})"))
}

impl CommitPanel {
    fn change_list(
        &self,
        entries: &[StatusEntry],
        action: IndexChange,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (heading, label, name, icon) = match action {
            IndexChange::Stage => (
                t!("git.commit-worktree"),
                t!("git.commit-stage"),
                "stage",
                IconName::Plus,
            ),
            IndexChange::Unstage => (
                t!("git.commit-staged"),
                t!("git.commit-unstage"),
                "unstage",
                IconName::Minus,
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section_title(heading, entries.len()))
            .children(entries.iter().enumerate().map(|(index, entry)| {
                let entry = entry.clone();
                let path = if let Some(original) = &entry.original {
                    format!("{} → {}", original.display(), entry.path.display())
                } else {
                    entry.path.display().to_string()
                };
                let xy = format!("{}{}", char::from(entry.index), char::from(entry.worktree));
                let rollback_path = (action == IndexChange::Stage
                    && !self.pending
                    && entry.can_rollback_file()
                    && crate::file_rollback::enabled(cx))
                .then(|| {
                    self.view
                        .selected
                        .as_ref()
                        .map(|root| root.join(&entry.path))
                })
                .flatten();
                let workspace = self.workspace.clone();
                let row = div()
                    .id(format!("commit-row-{name}-{index}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_sm()
                    .child(
                        div()
                            .w(ui_size(23.))
                            .flex_none()
                            .text_color(paint(ui().muted))
                            .child(xy),
                    )
                    .child(div().min_w(px(0.)).flex_1().truncate().child(path.clone()))
                    .child(
                        Button::new((name, index))
                            .ghost()
                            .with_size(Size::Small)
                            .icon(icon.clone())
                            .tooltip(format!("{label}: {path}"))
                            .disabled(self.pending)
                            .debug_selector(move || format!("commit-{name}-{index}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let entry = entry.clone();
                                this.operation(
                                    move |git, root| git.change_index(root, &entry, action),
                                    None,
                                    window,
                                    cx,
                                );
                            })),
                    );
                if let Some(path) = rollback_path {
                    row.context_menu(move |menu, _, _| {
                        menu.item(crate::file_rollback::menu_item(
                            workspace.clone(),
                            path.clone(),
                        ))
                    })
                    .into_any_element()
                } else {
                    row.into_any_element()
                }
            }))
            .into_any_element()
    }
}
