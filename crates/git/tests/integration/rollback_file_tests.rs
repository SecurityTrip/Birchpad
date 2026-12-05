use std::fs;
use std::path::Path;

use birchpad_git::Git;

fn repo() -> Option<(Git, tempfile::TempDir)> {
    let git = Git::default();
    git.run(Path::new("."), &["--version"], None).ok()?;
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| git.run(dir.path(), args, None).unwrap();
    run(&["init", "-q"]);
    run(&["config", "user.name", "Ada Lovelace"]);
    run(&["config", "user.email", "ada@example.com"]);
    run(&["config", "commit.gpgsign", "false"]);
    run(&["config", "core.autocrlf", "false"]);
    for name in ["file [one].txt", "neighbour.txt", "deleted.txt"] {
        fs::write(dir.path().join(name), "at HEAD\n").unwrap();
    }
    run(&["add", "--all"]);
    run(&["commit", "-qm", "Initial"]);
    Some((git, dir))
}

#[test]
fn rollback_file_restores_only_the_selected_index_version() {
    let Some((git, dir)) = repo() else { return };
    let root = dir.path();
    let file = root.join("file [one].txt");
    let neighbour = root.join("neighbour.txt");
    let staged = "staged contents\n";
    fs::write(&file, staged).unwrap();
    git.run(root, &["add", "--", "file [one].txt"], None)
        .unwrap();
    fs::write(&file, "working edits\n").unwrap();
    fs::write(&neighbour, "also edited\n").unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    let plan = git.prepare_file_rollback(&file).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "working edits\n");
    git.apply_file_rollback(&plan).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), staged);
    assert_eq!(fs::read_to_string(neighbour).unwrap(), "also edited\n");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
}

#[test]
fn rollback_file_rejects_stale_contents_and_index() {
    let Some((git, dir)) = repo() else { return };
    let root = dir.path();
    let file = root.join("neighbour.txt");
    fs::write(&file, "first edit\n").unwrap();
    let plan = git.prepare_file_rollback(&file).unwrap();
    fs::write(&file, "newer edit\n").unwrap();
    assert!(git.apply_file_rollback(&plan).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "newer edit\n");
    let plan = git.prepare_file_rollback(&file).unwrap();
    git.run(root, &["add", "--", "neighbour.txt"], None)
        .unwrap();
    assert!(git.apply_file_rollback(&plan).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "newer edit\n");
    assert!(git.prepare_file_rollback(&file).is_err(), "staged-only");
    let scratch = root.join("untracked.txt");
    fs::write(&scratch, "never touched").unwrap();
    assert!(git.prepare_file_rollback(&scratch).is_err());
    assert_eq!(fs::read_to_string(scratch).unwrap(), "never touched");
}

#[test]
fn rollback_file_restores_a_deletion_but_does_not_replace_a_new_file() {
    let Some((git, dir)) = repo() else { return };
    let file = dir.path().join("deleted.txt");
    fs::remove_file(&file).unwrap();
    let plan = git.prepare_file_rollback(&file).unwrap();
    fs::write(&file, "independent recreation").unwrap();
    assert!(git.apply_file_rollback(&plan).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "independent recreation");
    fs::remove_file(&file).unwrap();
    let plan = git.prepare_file_rollback(&file).unwrap();
    git.apply_file_rollback(&plan).unwrap();
    assert_eq!(fs::read_to_string(file).unwrap(), "at HEAD\n");
}

#[test]
fn rollback_file_respects_builtin_checkout_eol_and_refuses_external_filters() {
    let Some((git, dir)) = repo() else { return };
    let root = dir.path();
    let file = root.join("neighbour.txt");
    fs::write(root.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
    fs::write(&file, "edited\r\n").unwrap();
    git.apply_file_rollback(&git.prepare_file_rollback(&file).unwrap())
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"at HEAD\r\n");
    fs::write(root.join(".gitattributes"), "*.txt filter=external\n").unwrap();
    git.run(
        root,
        &["config", "filter.external.smudge", "tee unexpected-marker"],
        None,
    )
    .unwrap();
    fs::write(&file, "second edit\n").unwrap();
    assert!(git.prepare_file_rollback(&file).is_err());
    assert!(!root.join("unexpected-marker").exists());
    assert_eq!(fs::read(&file).unwrap(), b"second edit\n");
}

#[cfg(unix)]
#[test]
fn rollback_file_refuses_symlinks_and_does_not_overwrite_hard_link_neighbours() {
    let Some((git, dir)) = repo() else { return };
    let file = dir.path().join("neighbour.txt");
    let alias = dir.path().join("alias");
    fs::write(&file, "current edit").unwrap();
    fs::hard_link(&file, &alias).unwrap();
    git.apply_file_rollback(&git.prepare_file_rollback(&file).unwrap())
        .unwrap();
    assert_eq!(fs::read(&alias).unwrap(), b"current edit");
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&alias, &file).unwrap();
    assert!(git.prepare_file_rollback(&file).is_err());
    assert_eq!(fs::read(alias).unwrap(), b"current edit");
}

#[cfg(windows)]
#[test]
#[allow(
    clippy::permissions_set_readonly_false,
    reason = "Windows-only test cleanup"
)]
fn rollback_file_refuses_a_readonly_windows_file() {
    let Some((git, dir)) = repo() else { return };
    let file = dir.path().join("neighbour.txt");
    fs::write(&file, "working edit\n").unwrap();
    let mut permissions = file.metadata().unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions.clone()).unwrap();

    let result = git
        .prepare_file_rollback(&file)
        .and_then(|plan| git.apply_file_rollback(&plan));
    let readonly = file.metadata().unwrap().permissions().readonly();
    permissions.set_readonly(false);
    fs::set_permissions(&file, permissions).unwrap();

    assert!(result.is_err());
    assert!(readonly);
    assert_eq!(fs::read_to_string(file).unwrap(), "working edit\n");
}
