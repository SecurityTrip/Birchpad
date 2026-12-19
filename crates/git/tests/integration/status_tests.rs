use std::fs;
use std::path::Path;

use birchpad_git::Git;
use birchpad_git::status::{FileStatus, parse_porcelain};

#[test]
fn porcelain_keeps_both_columns_and_rename_paths() {
    let output = b" M first name\0A  added\0?? untracked\0R  new -> name\0old name\0 D removed\0AU conflict\0DD both deleted\0!! ignored\0";
    let paths = parse_porcelain(output).unwrap();
    assert_eq!(
        paths.iter().map(|file| file.status()).collect::<Vec<_>>(),
        [
            FileStatus::Modified,
            FileStatus::Added,
            FileStatus::Untracked,
            FileStatus::Renamed,
            FileStatus::Deleted,
            FileStatus::Conflict,
            FileStatus::Conflict,
        ]
    );
    assert_eq!((paths[0].index, paths[0].worktree), (b' ', b'M'));
    assert_eq!(paths[3].path, Path::new("new -> name"));
    assert_eq!(paths[3].original.as_deref(), Some(Path::new("old name")));
    assert_eq!(parse_porcelain(b"").unwrap(), []);
    for invalid in [
        &b"R  rename-without-source\0"[..],
        &b" M missing-terminator"[..],
        &b"?? /absolute\0"[..],
        &b" M ../escaping\0"[..],
        &b"XY unknown-status\0"[..],
    ] {
        assert!(parse_porcelain(invalid).is_none());
    }
}

#[cfg(unix)]
#[test]
fn porcelain_keeps_the_native_path_without_escaping() {
    use std::os::unix::ffi::OsStrExt as _;

    let output = b"?? non-utf8-\xff\t\nname\0";
    let paths = parse_porcelain(output).unwrap();
    assert_eq!(
        paths[0].path.as_os_str().as_bytes(),
        &output[3..output.len() - 1]
    );
}

#[test]
fn status_finds_the_repository_and_reports_only_changed_paths() {
    let git = Git::default();
    if git.run(Path::new("."), &["--version"], None).is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| git.run(root, args, None).unwrap();
    assert_eq!(git.workspace_status(root).unwrap(), None);
    run(&["init", "-q"]);
    assert!(
        git.workspace_status(root)
            .unwrap()
            .unwrap()
            .entries
            .is_empty()
    );
    run(&["config", "user.name", "Ada Lovelace"]);
    run(&["config", "user.email", "ada@example.com"]);
    run(&["config", "commit.gpgsign", "false"]);
    fs::create_dir(root.join("sub")).unwrap();
    for file in ["clean", "sub/modified", "sub/deleted", "old-name"] {
        fs::write(root.join(file), "original text\n").unwrap();
    }
    fs::write(root.join(".gitignore"), "ignored\n").unwrap();
    run(&["add", "--all"]);
    run(&["commit", "-qm", "Initial"]);
    fs::write(root.join("ignored"), "hidden").unwrap();
    fs::write(root.join("sub/modified"), "changed").unwrap();
    fs::write(root.join("sub/untracked"), "new").unwrap();
    fs::remove_file(root.join("sub/deleted")).unwrap();
    fs::write(root.join("sub/stage me"), "staged").unwrap();
    run(&["add", "--", "sub/stage me"]);
    run(&["mv", "old-name", "new-name"]);
    let index = fs::read(root.join(".git/index")).unwrap();
    let status = git.workspace_status(&root.join("sub")).unwrap().unwrap();
    assert_eq!(
        status.root.canonicalize().unwrap(),
        root.canonicalize().unwrap()
    );
    assert_eq!(status.entries.len(), 5);
    for (path, expected) in [
        ("new-name", FileStatus::Renamed),
        ("sub/modified", FileStatus::Modified),
        ("sub/deleted", FileStatus::Deleted),
        ("sub/stage me", FileStatus::Added),
        ("sub/untracked", FileStatus::Untracked),
    ] {
        let file = status
            .entries
            .iter()
            .find(|file| file.path == Path::new(path))
            .unwrap();
        assert_eq!(file.status(), expected);
    }
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
}

#[test]
fn passive_status_does_not_run_repository_helpers() {
    let git = Git::default();
    if git.run(Path::new("."), &["--version"], None).is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| git.run(root, args, None).unwrap();
    run(&["init", "-q"]);
    run(&["config", "user.name", "Ada Lovelace"]);
    run(&["config", "user.email", "ada@example.com"]);
    run(&["config", "commit.gpgsign", "false"]);
    fs::write(root.join(".gitattributes"), "*.data filter=local-probe\n").unwrap();
    fs::write(root.join("tracked.data"), "initial\n").unwrap();
    run(&["add", "--all"]);
    run(&["commit", "-qm", "Initial"]);
    // These helpers would create marker files if called. Git for Windows includes sh.
    run(&["config", "core.fsmonitor", "echo unexpected >fsmonitor-ran"]);
    run(&["config", "filter.local-probe.clean", "tee clean-ran"]);
    run(&["config", "filter.local-probe.required", "true"]);
    fs::write(root.join("tracked.data"), "changed\n").unwrap();
    let status = git.workspace_status(root).unwrap().unwrap();
    assert_eq!(status.entries.len(), 1);
    assert_eq!(status.entries[0].status(), FileStatus::Modified);
    assert!(!root.join("fsmonitor-ran").exists());
    assert!(!root.join("clean-ran").exists());
}
