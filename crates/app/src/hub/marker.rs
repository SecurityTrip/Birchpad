//! Short-lived hand-off to the Windows Hub. Neither process replaces a different
//! offer while the other is checking its identity under the shared lock.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;
use tempfile::NamedTempFile;

use super::eligibility::plain;

const TTL: u64 = 7 * 24 * 60 * 60;
const LIMIT: u64 = 4096;

fn checked_file(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) if plain(path, false) => Ok(()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn open(root: &Path, create: bool) -> io::Result<(File, PathBuf)> {
    let mut dir = root.to_owned();
    if !plain(&dir, true) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for name in ["Birch", "HubOffer"] {
        dir.push(name);
        if create
            && let Err(error) = fs::create_dir(&dir)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        if !plain(&dir, true) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let path = dir.join("v1.json");
    if !create && !plain(&path, false) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let lock = dir.join("v1.lock");
    checked_file(&lock)?;
    let guard = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock)?;
    if !plain(&lock, false) || guard.metadata()?.len() != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if create {
        // A busy marker must never prevent the installer from running.
        for attempt in 0..=5 {
            match guard.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if attempt < 5 => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(error) => return Err(error.into()),
            }
        }
    } else {
        // Cleanup runs off the UI thread. Wait for the writer so a short lock
        // conflict cannot silently preserve a withdrawn offer.
        guard.lock()?;
    }
    checked_file(&path)?;
    Ok((guard, path))
}

pub(super) fn write(root: &Path, body: &Value) -> io::Result<()> {
    let (_guard, path) = open(root, true)?;
    let mut temp = NamedTempFile::new_in(path.parent().expect("fixed marker path"))?;
    temp.write_all(body.to_string().as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

fn remove_if(root: &Path, predicate: impl FnOnce(&Value) -> bool) {
    let Ok((_guard, path)) = open(root, false) else {
        return;
    };
    let Ok(file) = File::open(&path) else { return };
    let mut bytes = Vec::new();
    if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() {
        return;
    }
    let data = if bytes.len() as u64 <= LIMIT {
        serde_json::from_slice(&bytes).unwrap_or_default()
    } else {
        Value::Null
    };
    if predicate(&data) {
        let _ = fs::remove_file(path);
    }
}

pub(super) fn clear_owner(root: &Path, id: &str) {
    remove_if(root, |data| data["offerId"] == id);
}

pub(super) fn clean(root: &Path, off: bool, now: u64) {
    remove_if(root, |data| {
        off || data["createdAt"]
            .as_u64()
            .is_none_or(|created| created > now || now - created >= TTL)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cleanup_is_scoped_to_the_confirmed_offer_and_exactly_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let marker = root.join("Birch/HubOffer/v1.json");
        clean(&root, true, 50);
        assert!(!root.join("Birch").exists());
        let body = json!({"offerId":"second","createdAt":100});
        write(&root, &json!({"offerId":"first","createdAt":90})).unwrap();
        write(&root, &body).unwrap();
        clear_owner(&root, "first");
        clean(&root, false, 100 + TTL - 1);
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&marker).unwrap()).unwrap(),
            body
        );
        clean(&root, false, 100 + TTL);
        assert!(!marker.exists());
        write(&root, &body).unwrap();
        clean(&root, false, 99);
        assert!(!marker.exists());
        write(&root, &body).unwrap();
        clean(&root, true, 101);
        assert!(!marker.exists());
    }

    #[test]
    fn opt_out_waits_for_a_concurrent_marker_writer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, &json!({"offerId": "active", "createdAt": 100})).unwrap();
        let (guard, path) = open(&root, false).unwrap();
        std::thread::scope(|scope| {
            let cleanup = scope.spawn(|| clean(&root, true, 101));
            std::thread::sleep(std::time::Duration::from_millis(180));
            drop(guard);
            cleanup.join().unwrap();
        });
        assert!(!path.exists());
    }

    #[test]
    fn invalid_or_foreign_paths_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let offer = root.join("Birch/HubOffer");
        let marker = offer.join("v1.json");
        fs::create_dir_all(&marker).unwrap();
        assert!(write(&root, &Value::Null).is_err());
        clean(&root, true, 0);
        assert!(marker.is_dir());
        fs::remove_dir(&marker).unwrap();
        fs::write(offer.join("v1.lock"), b"not a lock").unwrap();
        assert!(write(&root, &Value::Null).is_err());
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_a_symlink_to_a_different_profile() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), root.join("Birch")).unwrap();
        assert!(write(&root, &Value::Null).is_err());
        assert!(!other.path().join("HubOffer").exists());
    }
}
