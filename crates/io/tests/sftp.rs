use std::io::ErrorKind;

use birchpad_io::sftp::Location;
#[cfg(unix)]
use birchpad_io::sftp::{Entry, RemoteFile};

#[test]
fn location_is_unambiguous_and_rejects_option_and_control_injection() {
    let path = Location::parse("sftp://dev_1@lab-host/dir/a b;é.txt").unwrap();
    assert_eq!(path.parent().path(), "/dir");
    assert_eq!(path.label(), "sftp://dev_1@lab-host/dir/a b;é.txt");
    assert_eq!(path.parent().child("a b;é.txt").unwrap(), path);
    let root = Location::parse("lab-host/").unwrap();
    assert_eq!(root.parent(), root);
    for value in [
        "-F/path",
        "user@-host/path",
        "user@/path",
        "host",
        "host/a\nb",
        "host;touch/path",
        "user@x@y/path",
    ] {
        assert_eq!(
            Location::parse(value).unwrap_err().kind(),
            ErrorKind::InvalidInput,
            "{value:?}"
        );
    }
    for value in ["", "..", ".", "a/b", "a\0"] {
        assert!(root.child(value).is_err());
    }
}

#[cfg(unix)]
fn file(path: &Location) -> RemoteFile {
    match path.open().unwrap() {
        Entry::File(file) => file,
        Entry::Directory(_) => panic!("a regular file was expected"),
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires a localhost OpenSSH fixture; run the fixture script"]
fn openssh_round_trip_strict_trust_conflicts_and_modes() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt as _, symlink},
    };
    let dir = std::env::var("BIRCHPAD_SFTP_FIXTURE_PATH").expect("absolute fixture folder");
    let dir = format!("{dir}/io");
    fs::create_dir(&dir).unwrap();
    let remote = Location::parse(&format!("birchpad-fixture{dir}")).unwrap();
    let name = "with spaces ; $ and é.txt";
    let local = std::path::Path::new(&dir).join(name);
    fs::write(&local, b"before!").unwrap();
    fs::set_permissions(&local, fs::Permissions::from_mode(0o640)).unwrap();
    fs::create_dir_all(std::path::Path::new(&dir).join("nested")).unwrap();
    symlink(&local, std::path::Path::new(&dir).join("link")).unwrap();
    let sparse = fs::File::create(std::path::Path::new(&dir).join("too-big")).unwrap();
    sparse.set_len(33 * 1024 * 1024).unwrap();

    let Entry::Directory(entries) = remote.open().unwrap() else {
        panic!("expected folder")
    };
    assert!(
        entries
            .iter()
            .any(|entry| entry.name == name && !entry.directory)
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.name == "nested" && entry.directory)
    );
    assert!(!entries.iter().any(|entry| entry.name == "link"));
    assert!(remote.child("link").unwrap().open().is_err());
    assert!(remote.child("too-big").unwrap().open().is_err());
    assert_eq!(
        remote.child("missing").unwrap().open().unwrap_err().kind(),
        ErrorKind::NotFound
    );
    let path = remote.child(name).unwrap();

    let opened = file(&path);
    assert_eq!(opened.bytes, b"before!");
    let saved = path.save(b"after!", opened.version).unwrap();
    assert_eq!(file(&path).version, saved);
    assert_eq!(fs::read(&local).unwrap(), b"after!");
    assert_eq!(
        fs::metadata(&local).unwrap().permissions().mode() & 0o777,
        0o640
    );

    let before = file(&path);
    // Keep length and both timestamps identical: only the byte fingerprint reveals this edit.
    let metadata = fs::metadata(&local).unwrap();
    let mut stamp = fs::FileTimes::new().set_modified(metadata.modified().unwrap());
    stamp = stamp.set_accessed(metadata.accessed().unwrap());
    fs::write(&local, b"other!").unwrap();
    fs::File::open(&local).unwrap().set_times(stamp).unwrap();
    assert!(
        path.save(b"my edit", before.version)
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    assert_eq!(fs::read(&local).unwrap(), b"other!");
    assert!(!fs::read_dir(&dir).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".birchpad-save-")
    }));
    fs::set_permissions(&local, fs::Permissions::from_mode(0o440)).unwrap();
    assert!(
        path.save(b"stale edit", before.version)
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    let readonly = file(&path);
    assert_eq!(
        path.save(b"not allowed", readonly.version)
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(fs::read(&local).unwrap(), b"other!");
    assert!(!readonly.writable);

    fs::set_permissions(&local, fs::Permissions::from_mode(0o1640)).unwrap();
    let sticky = file(&path);
    assert!(sticky.writable);
    assert!(
        path.save(b"not allowed", sticky.version)
            .unwrap_err()
            .to_string()
            .contains("special mode bits")
    );
    assert!(
        path.save(&vec![0; 32 * 1024 * 1024 + 1], sticky.version)
            .unwrap_err()
            .to_string()
            .contains("32 MiB")
    );
    assert_eq!(fs::read(&local).unwrap(), b"other!");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
    let multi = remote.child("multi-packet").unwrap();
    let multi_local = std::path::Path::new(&dir).join("multi-packet");
    fs::write(&multi_local, b"").unwrap();
    let empty = file(&multi);
    assert!(empty.bytes.is_empty());
    let payload: Vec<u8> = (0_u8..=250).cycle().take(100_000).collect();
    let version = multi.save(&payload, empty.version).unwrap();
    let reopened = file(&multi);
    assert_eq!(reopened.version, version);
    assert_eq!(reopened.bytes, payload);
    assert_eq!(fs::read(multi_local).unwrap(), payload);

    let untrusted = Location::parse(&format!("birchpad-untrusted{dir}/{name}")).unwrap();
    let untrusted_error = untrusted.open().unwrap_err().to_string();
    assert!(untrusted_error.contains("known_hosts"), "{untrusted_error}");
}
