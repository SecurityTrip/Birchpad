//! A working tree's index and filesystem status, as reported by Git's NUL-delimited porcelain.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::{Git, GitError};

/// What to show for a file. The order also gives the priority of a folder's status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileStatus {
    Untracked,
    Added,
    Modified,
    Renamed,
    Deleted,
    Conflict,
}

/// One non-clean path. Both status columns are kept for tools that distinguish the index
/// from the working tree. Paths are relative to the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub path: PathBuf,
    pub original: Option<PathBuf>,
    pub index: u8,
    pub worktree: u8,
}

impl StatusEntry {
    /// Summarizes the two columns for a single file name in the tree.
    pub fn status(&self) -> FileStatus {
        use FileStatus::*;
        match (self.index, self.worktree) {
            (b'?', b'?') => Untracked,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => Conflict,
            (b'D', _) | (_, b'D') => Deleted,
            (b'R' | b'C', _) | (_, b'R' | b'C') => Renamed,
            (b'A', _) | (_, b'A') => Added,
            _ => Modified,
        }
    }
}

/// A snapshot of one working tree, including changes outside a subfolder opened in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryStatus {
    pub root: PathBuf,
    pub entries: Vec<StatusEntry>,
}

fn native_path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(bytes).as_ref())
}

fn relative_path(bytes: &[u8]) -> Option<PathBuf> {
    let path = native_path(bytes);
    (!path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_))))
    .then_some(path)
}

/// Parses `git status --porcelain=v1 -z`, whose rename records put the destination first.
pub fn parse_porcelain(bytes: &[u8]) -> Option<Vec<StatusEntry>> {
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let bytes = bytes.strip_suffix(b"\0")?;
    let mut records = bytes.split(|byte| *byte == 0);
    let mut entries = Vec::new();
    while let Some(record) = records.next() {
        let [index, worktree, b' ', rest @ ..] = record else {
            return None;
        };
        let path = relative_path(rest)?;
        let valid = |code| matches!(code, b' ' | b'M' | b'T' | b'A' | b'D' | b'R' | b'C' | b'U');
        if (*index, *worktree) == (b'!', b'!') {
            continue;
        }
        if (*index, *worktree) != (b'?', b'?') && (!valid(*index) || !valid(*worktree)) {
            return None;
        }
        let original = if matches!(index, b'R' | b'C') || matches!(worktree, b'R' | b'C') {
            Some(relative_path(records.next()?)?)
        } else {
            None
        };
        entries.push(StatusEntry {
            path,
            original,
            index: *index,
            worktree: *worktree,
        });
    }
    Some(entries)
}

// A partial clone may lack an object Git wants to inspect for rename detection. A passive
// refresh must not fetch it (including on Git versions without GIT_NO_LAZY_FETCH).
pub(crate) const LOCAL_ONLY: &[(&str, Option<&str>)] = &[
    ("GIT_NO_LAZY_FETCH", Some("1")),
    ("GIT_ALLOW_PROTOCOL", Some("")),
    // git-config (but not git-status) honors GIT_CONFIG; list the same config status will read.
    ("GIT_CONFIG", None),
];

impl Git {
    /// Disable local checkout/clean helpers without writing Git configuration.
    pub(crate) fn disabled_filters(&self, root: &Path) -> Result<Vec<String>, GitError> {
        let keys = self.run_with_env(
            root,
            &["config", "--includes", "--null", "--name-only", "--list"],
            None,
            LOCAL_ONLY,
        )?;
        let keys = std::str::from_utf8(&keys)
            .map_err(|_| GitError::Failed(t!("git.status-unreadable")))?;
        // Git can run a clean filter even for status (when it rechecks the contents of a file
        // whose on-disk metadata changed). Override configured filter drivers for this read,
        // including names supplied through includes, without editing the repository's config.
        let filters: BTreeSet<&str> = keys
            .split('\0')
            .filter_map(|key| key.strip_prefix("filter.")?.rsplit_once('.'))
            .filter_map(|(name, kind)| {
                matches!(kind, "clean" | "smudge" | "process" | "required").then_some(name)
            })
            .collect();
        let overrides = filters
            .into_iter()
            .flat_map(|name| {
                [
                    format!("filter.{name}.clean="),
                    format!("filter.{name}.smudge="),
                    format!("filter.{name}.process="),
                    format!("filter.{name}.required=false"),
                ]
            })
            .collect();
        Ok(overrides)
    }

    /// Reads the entire working tree's status. `None` if the folder isn't in a working tree.
    /// No lock is needed to read the index; filesystem-monitor hooks and recursive submodule
    /// status are disabled so opening a folder doesn't invoke a configured hook.
    pub fn workspace_status(&self, folder: &Path) -> Result<Option<RepositoryStatus>, GitError> {
        let root = match self.run_with_env(
            folder,
            &[
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "rev-parse",
                "--show-toplevel",
            ],
            None,
            LOCAL_ONLY,
        ) {
            Ok(bytes) => bytes,
            Err(GitError::Failed(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let raw = root.strip_suffix(b"\n").unwrap_or(&root);
        #[cfg(windows)]
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        let root = native_path(raw);
        if !root.is_absolute() {
            return Err(GitError::Failed(t!("git.status-unreadable")));
        }
        let overrides = self.disabled_filters(&root)?;
        let mut args = vec!["--no-optional-locks", "-c", "core.fsmonitor=false"];
        for setting in &overrides {
            args.extend(["-c", setting]);
        }
        args.extend([
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ]);
        let output = self.run_with_env(&root, &args, None, LOCAL_ONLY)?;
        let entries = parse_porcelain(&output)
            .ok_or_else(|| GitError::Failed(t!("git.status-unreadable")))?;
        Ok(Some(RepositoryStatus { root, entries }))
    }
}
