//! Restore one regular worktree file from a verified stage-zero index object, without changing
//! the index or running repository hooks/custom checkout filters.

use std::fs::{self, Metadata};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::status::LOCAL_ONLY;
use crate::{Git, GitError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexVersion {
    pub(crate) oid: String,
    executable: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct DiskFile {
    oid: String,
    stamps: FileStamps,
}

#[derive(Debug, PartialEq, Eq)]
struct FileStamps {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    readonly: bool,
    #[cfg(unix)]
    unix: (u64, u64, u32),
}

impl From<&Metadata> for FileStamps {
    fn from(file: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Self {
            len: file.len(),
            modified: file.modified().ok(),
            created: file.created().ok(),
            readonly: file.permissions().readonly(),
            #[cfg(unix)]
            unix: (file.dev(), file.ino(), file.mode()),
        }
    }
}

/// The exact disk and index versions shown when asking for permission to restore this path.
#[derive(Debug)]
pub struct FileRollback {
    path: PathBuf,
    root: PathBuf,
    relative: String,
    index: IndexVersion,
    disk: Option<DiskFile>,
}

impl FileRollback {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn unavailable() -> GitError {
    GitError::Failed(t!("git.rollback-file-unavailable"))
}

fn changed() -> GitError {
    GitError::Failed(t!("git.rollback-file-changed"))
}

fn io_failure(error: io::Error) -> GitError {
    GitError::Failed(error.to_string())
}

fn oid(bytes: &[u8]) -> Option<String> {
    (matches!(bytes.len(), 40 | 64) && bytes.iter().all(u8::is_ascii_hexdigit))
        .then(|| String::from_utf8_lossy(bytes).into_owned())
}

fn canonical_leaf(path: &Path) -> Result<PathBuf, GitError> {
    let (parent, name) = path
        .parent()
        .zip(path.file_name())
        .ok_or_else(unavailable)?;
    let parent = parent.canonicalize().map_err(io_failure)?;
    Ok(parent.join(name))
}

// Windows canonicalization normally yields a Win32 verbatim path. Keep that identity for
// filesystem checks, but pass a conventional drive/share path to Git's -C parser.
fn git_directory(path: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(windows)]
    {
        use std::{
            ffi::OsString,
            path::{Component, Prefix},
        };
        let mut parts = path.components();
        if let Some(Component::Prefix(prefix)) = parts.next() {
            let plain = match prefix.kind() {
                Prefix::VerbatimDisk(letter) => {
                    Some(OsString::from(format!("{}:\\", char::from(letter))))
                }
                Prefix::VerbatimUNC(server, share) => {
                    let mut prefix = OsString::from(r"\\");
                    prefix.push(server);
                    prefix.push(r"\");
                    prefix.push(share);
                    prefix.push(r"\");
                    Some(prefix)
                }
                _ => None,
            };
            if let Some(plain) = plain {
                let mut plain = PathBuf::from(plain);
                plain.extend(parts.filter_map(|part| match part {
                    Component::RootDir => None,
                    _ => Some(part.as_os_str()),
                }));
                return std::borrow::Cow::Owned(plain);
            }
        }
    }
    std::borrow::Cow::Borrowed(path)
}

fn regular_metadata(path: &Path) -> Result<Option<Metadata>, GitError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.permissions().readonly() => Ok(Some(meta)),
        Ok(_) => Err(unavailable()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_failure(error)),
    }
}

impl crate::status::StatusEntry {
    /// This row has a file's unstaged content or deletion to restore from the index.
    pub fn can_rollback_file(&self) -> bool {
        matches!(self.worktree, b'M' | b'D') && self.status() != crate::status::FileStatus::Conflict
    }
}

impl Git {
    pub(crate) fn file_index_version(&self, path: &Path) -> Result<Option<IndexVersion>, GitError> {
        let Some((folder, name)) = path.parent().zip(path.file_name().and_then(|n| n.to_str()))
        else {
            return Ok(None);
        };
        let output = match self.run_with_env(
            &git_directory(folder),
            &[
                "--literal-pathspecs",
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--stage",
                "-z",
                "--",
                name,
            ],
            None,
            LOCAL_ONLY,
        ) {
            Ok(output) => output,
            Err(GitError::Failed(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(record) = output
            .strip_suffix(b"\0")
            .filter(|record| !record.contains(&0))
        else {
            return Ok(None);
        };
        let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
            return Ok(None);
        };
        let fields: Vec<&[u8]> = record[..tab].split(|byte| *byte == b' ').collect();
        let [mode @ (b"100644" | b"100755"), blob, b"0"] = fields.as_slice() else {
            return Ok(None);
        };
        Ok((record[tab + 1..] == *name.as_bytes())
            .then(|| {
                oid(blob).map(|oid| IndexVersion {
                    oid,
                    executable: *mode == b"100755",
                })
            })
            .flatten())
    }

    pub(crate) fn rollback_attributes(
        &self,
        path: &Path,
        names: &[&str],
    ) -> Result<Vec<String>, GitError> {
        let (folder, name) = path
            .parent()
            .zip(path.file_name().and_then(|name| name.to_str()))
            .ok_or_else(unavailable)?;
        let mut args = vec![
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "check-attr",
            "-z",
        ];
        args.extend_from_slice(names);
        args.extend(["--", name]);
        let output = self.run_with_env(&git_directory(folder), &args, None, LOCAL_ONLY)?;
        let records = output.strip_suffix(b"\0").ok_or_else(unavailable)?;
        let fields: Vec<&[u8]> = records.split(|byte| *byte == 0).collect();
        let (records, rest) = fields.as_chunks::<3>();
        if !rest.is_empty() || records.len() != names.len() {
            return Err(unavailable());
        }
        records
            .iter()
            .zip(names)
            .map(|([file, attr, value], requested)| {
                if *file != name.as_bytes() || *attr != requested.as_bytes() {
                    return Err(unavailable());
                }
                String::from_utf8(value.to_vec()).map_err(|_| unavailable())
            })
            .collect()
    }

    fn require_builtin_checkout(&self, path: &Path) -> Result<(), GitError> {
        match self.rollback_attributes(path, &["filter"])?.as_slice() {
            [value] if matches!(value.as_str(), "unspecified" | "unset") => Ok(()),
            _ => Err(unavailable()),
        }
    }

    fn disk_file(&self, path: &Path) -> Result<Option<DiskFile>, GitError> {
        let Some(before) = regular_metadata(path)? else {
            return Ok(None);
        };
        let (folder, name) = path
            .parent()
            .zip(path.file_name().and_then(|name| name.to_str()))
            .ok_or_else(unavailable)?;
        let output = self.run_with_env(
            &git_directory(folder),
            &["hash-object", "--no-filters", "--", name],
            None,
            LOCAL_ONLY,
        )?;
        let hash = oid(output.trim_ascii_end()).ok_or_else(unavailable)?;
        let stamps = FileStamps::from(&before);
        if regular_metadata(path)?
            .as_ref()
            .map(FileStamps::from)
            .as_ref()
            != Some(&stamps)
        {
            return Err(changed());
        }
        Ok(Some(DiskFile { oid: hash, stamps }))
    }

    /// Take a confirmation snapshot only for a tracked regular path with unstaged changes.
    pub fn prepare_file_rollback(&self, path: &Path) -> Result<FileRollback, GitError> {
        let path = canonical_leaf(path)?;
        let parent = path.parent().ok_or_else(unavailable)?;
        regular_metadata(&path)?;
        let snapshot = self
            .workspace_status(&git_directory(parent))?
            .ok_or_else(unavailable)?;
        let root = snapshot.root.canonicalize().map_err(io_failure)?;
        let relative = path.strip_prefix(&root).map_err(|_| unavailable())?;
        let entry = snapshot
            .entries
            .iter()
            .find(|entry| entry.path == relative)
            .filter(|entry| entry.can_rollback_file())
            .ok_or_else(unavailable)?;
        let relative = entry.path.to_str().ok_or_else(unavailable)?.to_owned();
        self.require_builtin_checkout(&path)?;
        let index = self.file_index_version(&path)?.ok_or_else(unavailable)?;
        let disk = self.disk_file(&path)?;
        Ok(FileRollback {
            path,
            root,
            relative,
            index,
            disk,
        })
    }

    /// Apply a confirmed rollback. Fail if the exact original path, contents or index object
    /// changed. A missing file uses no-clobber creation, not replacement.
    pub fn apply_file_rollback(&self, plan: &FileRollback) -> Result<(), GitError> {
        self.require_builtin_checkout(&plan.path)?;
        let size = self.run_with_env(
            &git_directory(&plan.root),
            &["cat-file", "-s", &plan.index.oid],
            None,
            LOCAL_ONLY,
        )?;
        // Git emits checkout bytes in a single buffer. Keep very large blobs out of that path.
        if std::str::from_utf8(&size)
            .ok()
            .and_then(|size| size.trim().parse::<u64>().ok())
            .is_none_or(|size| size > 32 * 1024 * 1024)
        {
            return Err(unavailable());
        }
        let overrides = self.disabled_filters(&git_directory(&plan.root))?;
        let mut args = vec!["--no-optional-locks", "-c", "core.fsmonitor=false"];
        for setting in &overrides {
            args.extend(["-c", setting]);
        }
        let relative = format!("--path={}", plan.relative);
        args.extend(["cat-file", "--filters", &relative, &plan.index.oid]);
        let content = self.run_with_env(&git_directory(&plan.root), &args, None, LOCAL_ONLY)?;
        let parent = plan.path.parent().ok_or_else(unavailable)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(io_failure)?;
        temp.write_all(&content).map_err(io_failure)?;
        let previous = regular_metadata(&plan.path)?;
        if previous.is_some() {
            // Atomic replacement needs parent-directory access, which may be broader than
            // the access granted on the file by its owner or Windows ACL. Refuse in that case.
            fs::OpenOptions::new()
                .write(true)
                .open(&plan.path)
                .map_err(io_failure)?;
        }
        // A fresh temporary file already has the platform's default writable permissions.
        // On Unix, preserve the previous mode while applying the executable bit from the index.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut permissions = match previous {
                Some(meta) => meta.permissions(),
                None => temp.as_file().metadata().map_err(io_failure)?.permissions(),
            };
            let mode = if plan.index.executable {
                (permissions.mode() & 0o777) | 0o100
            } else {
                permissions.mode() & 0o666
            };
            permissions.set_mode(mode);
            temp.as_file()
                .set_permissions(permissions)
                .map_err(io_failure)?;
        }
        temp.as_file().sync_all().map_err(io_failure)?;
        if canonical_leaf(&plan.path)? != plan.path
            || self.file_index_version(&plan.path)?.as_ref() != Some(&plan.index)
            || self.disk_file(&plan.path)? != plan.disk
        {
            return Err(changed());
        }
        let committed = if plan.disk.is_some() {
            temp.persist(&plan.path)
        } else {
            temp.persist_noclobber(&plan.path)
        };
        committed.map_err(|error| io_failure(error.error))?;
        Ok(())
    }
}
