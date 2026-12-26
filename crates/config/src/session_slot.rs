//! One lock and one session per running instance. The first instance adopts
//! sessions left by closed instances, including after a crash.
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use crate::{Session, backup_name, create_private_dir, write_private};

#[derive(Debug)]
pub struct SessionSlot {
    directory: PathBuf,
    _lock: File,
}

impl SessionSlot {
    fn claim(directory: &Path) -> io::Result<Option<Self>> {
        create_private_dir(directory)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("session.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self {
                directory: directory.to_owned(),
                _lock: lock,
            })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }

    pub fn acquire(data: &Path) -> io::Result<Self> {
        let instances = data.join("sessions");
        if let Some(primary) = Self::claim(data)? {
            match fs::read_dir(&instances) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry?;
                        if entry.file_type()?.is_dir()
                            && entry
                                .file_name()
                                .to_str()
                                .is_some_and(|name| name.parse::<u32>().is_ok())
                            && let Some(slot) = Self::claim(&entry.path())?
                        {
                            primary.adopt(&slot)?;
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            return Ok(primary);
        }
        for n in 1..=u32::MAX {
            if let Some(slot) = Self::claim(&instances.join(n.to_string()))? {
                return Ok(slot);
            }
        }
        Err(io::Error::other("no free session slot"))
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn adopt(&self, other: &Self) -> io::Result<()> {
        let source = other.directory.join("session.toml");
        let Some(mut extra) = Session::load(&source) else {
            return Ok(());
        };
        let target = self.directory.join("session.toml");
        let mut session = match Session::load(&target) {
            Some(s) => s,
            None if target.exists() => {
                return Err(io::Error::other("cannot merge into an unreadable session"));
            }
            None => Session::new(),
        };
        let base = session.documents.len();
        let mut originals = Vec::new();
        for doc in &mut extra.documents {
            if let Some(name) = doc.backup.as_mut() {
                if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name.as_str())) {
                    return Err(io::Error::other("invalid backup file name"));
                }
                let old = other.directory.join("backup").join(&*name);
                let new = backup_name("recovered");
                let copy = self.directory.join("backup").join(&new);
                // Preserve the original until the new session manifest is durable.
                write_private(&copy, &fs::read(&old)?)?;
                originals.push(old);
                *name = new;
            }
            // Two independent edits of the same path must not collapse into one tab.
            if let Some(path) = &doc.path
                && doc.backup.is_some()
                && session
                    .documents
                    .iter()
                    .any(|existing| existing.path.as_ref() == Some(path))
            {
                doc.title = Some(path.display().to_string());
                doc.path = None;
                doc.modified = true;
            }
        }
        let count = extra.documents.len();
        session.documents.extend(extra.documents);
        for (dest, from) in session
            .views_mut()
            .into_iter()
            .zip([extra.main_view, extra.second_view])
        {
            for mut tab in from.tabs {
                if tab.document < count {
                    tab.document += base;
                    dest.tabs.push(tab);
                }
            }
        }
        session.save_managed(&target, &self.directory.join("backup"))?;
        for file in [source.with_extension("toml.bak"), source] {
            if let Err(e) = fs::remove_file(file)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        for old in originals {
            let _ = fs::remove_file(old);
        }
        Ok(())
    }
}
