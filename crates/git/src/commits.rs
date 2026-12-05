//! User-requested local commits and explicit index operations. None of these commands pushes.

use std::path::{Component, Path};

use crate::status::{FileStatus, LOCAL_ONLY, StatusEntry};
use crate::{Git, GitError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    pub id: String,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexChange {
    Stage,
    Unstage,
}

fn failure(key: &str) -> GitError {
    GitError::Failed(birchpad_i18n::get(key))
}

fn pathspec(path: &Path) -> Result<&[u8], GitError> {
    let path_bytes = path.as_os_str().as_encoded_bytes();
    if path_bytes.is_empty()
        || path_bytes.contains(&0)
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(failure("git.commit-invalid-path"));
    }
    Ok(path_bytes)
}

impl StatusEntry {
    /// Index changes that can be included in a commit.
    pub fn is_staged(&self) -> bool {
        !matches!(self.index, b' ' | b'?' | b'!') && self.status() != FileStatus::Conflict
    }

    /// Worktree changes, including untracked files and conflict resolutions to stage.
    pub fn is_unstaged(&self) -> bool {
        !matches!(self.worktree, b' ' | b'!') || self.status() == FileStatus::Conflict
    }
}

impl Git {
    /// Returns at most twelve local commits at HEAD, newest first. An unborn branch is empty.
    pub fn recent_commits(&self, root: &Path) -> Result<Vec<CommitSummary>, GitError> {
        match self.run_with_env(
            root,
            &[
                "-c",
                "core.fsmonitor=false",
                "--no-optional-locks",
                "rev-parse",
                "--verify",
                "-q",
                "HEAD",
            ],
            None,
            LOCAL_ONLY,
        ) {
            Ok(_) => {}
            Err(GitError::Failed(_)) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        }
        let output = self.run_with_env(
            root,
            &[
                "-c",
                "core.fsmonitor=false",
                "--no-optional-locks",
                "log",
                "-12",
                "--no-show-signature",
                "--no-notes",
                "--no-decorate",
                "--format=%h%x00%s",
                "-z",
                "HEAD",
                "--",
            ],
            None,
            LOCAL_ONLY,
        )?;
        let records = output.strip_suffix(&[0]).unwrap_or(&output);
        let parts: Vec<_> = records.split(|byte| *byte == 0).collect();
        let (rows, remainder) = parts.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(failure("git.commit-invalid-history"));
        }
        Ok(rows
            .iter()
            .map(|[id, subject]| CommitSummary {
                id: String::from_utf8_lossy(id).into_owned(),
                subject: String::from_utf8_lossy(subject).into_owned(),
            })
            .collect())
    }

    /// Stages or unstages exactly the displayed path, including both names for renames.
    /// Fails if the displayed state has since changed.
    pub fn change_index(
        &self,
        root: &Path,
        expected: &StatusEntry,
        change: IndexChange,
    ) -> Result<(), GitError> {
        let mut input = pathspec(&expected.path)?.to_vec();
        input.push(0);
        if (expected.index == b'R' || expected.worktree == b'R')
            && let Some(original) = &expected.original
        {
            input.extend_from_slice(pathspec(original)?);
            input.push(0);
        }
        let status = self
            .workspace_status(root)?
            .filter(|status| status.root == root)
            .ok_or_else(|| failure("git.commit-status-changed"))?;
        if !status.entries.contains(expected)
            || match change {
                IndexChange::Stage => !expected.is_unstaged(),
                IndexChange::Unstage => !expected.is_staged(),
            }
        {
            return Err(failure("git.commit-status-changed"));
        }
        let args: &[&str] = match change {
            IndexChange::Stage => &["add", "-A"],
            IndexChange::Unstage => &["reset", "-q"],
        };
        let mut command = vec!["-c", "core.fsmonitor=false", "--literal-pathspecs"];
        command.extend_from_slice(args);
        command.extend_from_slice(&["--pathspec-from-file=-", "--pathspec-file-nul"]);
        self.run(root, &command, Some(&input))?;
        Ok(())
    }

    /// Commits the current index, provided it still contains the staged paths shown to the user.
    /// The worktree remains untouched and Git's normal commit checks still run.
    pub fn commit_staged(
        &self,
        root: &Path,
        expected: &[StatusEntry],
        message: &str,
    ) -> Result<(), GitError> {
        if message.trim().is_empty() || expected.is_empty() || message.contains('\0') {
            return Err(failure("git.commit-message-and-staged-required"));
        }
        let status = self
            .workspace_status(root)?
            .filter(|status| status.root == root)
            .ok_or_else(|| failure("git.commit-status-changed"))?;
        if status
            .entries
            .iter()
            .any(|entry| entry.status() == FileStatus::Conflict)
        {
            return Err(failure("git.commit-conflicts"));
        }
        let staged: Vec<_> = status
            .entries
            .into_iter()
            .filter(StatusEntry::is_staged)
            .collect();
        // Compare both path names and the index column, not unrelated worktree edits.
        if staged.len() != expected.len()
            || !staged.iter().all(|actual| {
                expected.iter().any(|seen| {
                    actual.path == seen.path
                        && actual.original == seen.original
                        && actual.index == seen.index
                })
            })
        {
            return Err(failure("git.commit-status-changed"));
        }
        self.run(
            root,
            &["-c", "core.fsmonitor=false", "commit", "-F", "-"],
            Some(message.as_bytes()),
        )?;
        Ok(())
    }
}
