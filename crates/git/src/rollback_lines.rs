//! Plan undoable text edits against the regular, stage-zero file in the index.

use std::ops::Range;
use std::path::Path;

use birchpad_core::motion::{line_count, line_range_with_break};
use birchpad_core::{Edit, LineEnding, Rope, diff_lines};

use crate::changes::with_lf;
use crate::status::LOCAL_ONLY;
use crate::{Git, GitError};

/// Stage zero is uniquely identified by its object ID. The object can be read separately from
/// the index, and the index can be rechecked without rereading the contents.
impl Git {
    pub fn rollback_index_blob(&self, path: &Path) -> Result<Option<String>, GitError> {
        if !std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            return Ok(None);
        }
        let Some(version) = self.file_index_version(path)? else {
            return Ok(None);
        };
        let attributes =
            self.rollback_attributes(path, &["filter", "working-tree-encoding", "ident"])?;
        if attributes
            .iter()
            .any(|value| !matches!(value.as_str(), "unspecified" | "unset"))
        {
            return Ok(None);
        }
        // A path marked intent-to-add also has a stage-zero empty blob, but no indexed bytes.
        // Consult the read-only status only for the two possible empty blob IDs.
        if matches!(
            version.oid.as_str(),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
                | "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
        ) {
            let Some(status) =
                self.workspace_status(path.parent().expect("index path has a parent"))?
            else {
                return Ok(None);
            };
            let (Ok(path), Ok(root)) = (path.canonicalize(), status.root.canonicalize()) else {
                return Ok(None);
            };
            let Ok(relative) = path.strip_prefix(root) else {
                return Ok(None);
            };
            if status.entries.iter().any(|entry| {
                entry.path == relative && entry.index == b' ' && entry.worktree == b'A'
            }) {
                return Ok(None);
            }
        }
        Ok(Some(version.oid))
    }

    /// Reads the regular blob without smudge filters, lazy fetch, hooks or index changes.
    pub fn rollback_index_text(&self, path: &Path) -> Result<Option<(String, Vec<u8>)>, GitError> {
        let Some(oid) = self.rollback_index_blob(path)? else {
            return Ok(None);
        };
        let folder = path.parent().expect("rollback_index_blob checks the path");
        let size = self.run_with_env(folder, &["cat-file", "-s", &oid], None, LOCAL_ONLY)?;
        let limit = 16 * 1024 * 1024;
        if std::str::from_utf8(&size)
            .ok()
            .and_then(|size| size.trim().parse::<usize>().ok())
            .is_none_or(|size| size > limit)
        {
            return Ok(None);
        }
        let text = self.run_with_env(folder, &["cat-file", "blob", &oid], None, LOCAL_ONLY)?;
        Ok(Some((oid, text)))
    }
}

/// One local rollback: lines to target in the current text and the corresponding byte edit.
#[derive(Debug, Clone)]
pub struct LineRollback {
    pub lines: Range<usize>,
    pub edit: Edit,
}

fn boundary(text: &Rope, line: usize) -> usize {
    if line >= line_count(text) {
        text.len()
    } else {
        line_range_with_break(text, line).start
    }
}

/// Splits pure additions and equally-sized replacements into independent lines. A mixed
/// replacement whose line counts differ is one atomic hunk: mapping only some of its rows back
/// to the index would have no unambiguous meaning. Pure deletions use the next row as anchor
/// (the final visible row for a deletion after all other rows).
pub fn line_rollbacks(index: &Rope, text: &Rope, ending: LineEnding) -> Vec<LineRollback> {
    let (a, b) = (with_lf(index), with_lf(text));
    let old_count = line_count(&a);
    let new_count = line_count(&b);
    let equal = diff_lines(&a, &b).equal;
    let (mut old_at, mut new_at) = (0, 0);
    let mut output = Vec::new();
    let mut push = |old: Range<usize>, new: Range<usize>| {
        let old_bytes = boundary(&a, old.start)..boundary(&a, old.end);
        let new_bytes = boundary(text, new.start)..boundary(text, new.end);
        let content = a
            .slice(old_bytes)
            .to_string()
            .replace('\n', ending.as_str());
        if new_bytes.is_empty() && content.is_empty() {
            return;
        }
        let lines = if new.is_empty() {
            let at = new.start.min(new_count.saturating_sub(1));
            at..at + 1
        } else {
            new
        };
        output.push(LineRollback {
            lines,
            edit: Edit::replace(new_bytes, content),
        });
    };
    for (old, new, count) in equal.into_iter().chain([(old_count, new_count, 0)]) {
        let before = old_at..old;
        let after = new_at..new;
        if before.is_empty() {
            for line in after {
                push(old_at..old_at, line..line + 1);
            }
        } else if before.len() == after.len() {
            for (a, b) in before.zip(after) {
                push(a..a + 1, b..b + 1);
            }
        } else {
            push(before, after);
        }
        old_at = old + count;
        new_at = new + count;
    }
    output
}
