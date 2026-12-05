use std::fs;
use std::path::Path;

use birchpad_git::Git;
use birchpad_git::commits::IndexChange;
use birchpad_git::status::StatusEntry;

fn init(path: &Path) -> Git {
    let git = Git::default();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Commit panel test"],
        &["config", "user.email", "test@example.invalid"],
        &["config", "commit.gpgsign", "false"],
        &["config", "core.hooksPath", ".git/no-hooks"],
    ] {
        git.run(path, args, None).unwrap();
    }
    git
}

fn status(git: &Git, root: &Path, path: &str) -> StatusEntry {
    git.workspace_status(root)
        .unwrap()
        .unwrap()
        .entries
        .into_iter()
        .find(|entry| entry.path == Path::new(path))
        .unwrap()
}

fn root(git: &Git, path: &Path) -> std::path::PathBuf {
    git.workspace_status(path).unwrap().unwrap().root
}

#[test]
fn selects_paths_literally_and_commits_only_the_staged_versions() {
    let dir = tempfile::tempdir().unwrap();
    let git = init(dir.path());
    let root = root(&git, dir.path());
    assert!(git.recent_commits(&root).unwrap().is_empty());
    let file = "-notes [v1].txt";
    fs::write(root.join(file), "staged contents").unwrap();
    fs::write(root.join("other.txt"), "not staged").unwrap();
    let unstaged = status(&git, &root, file);
    assert!(unstaged.is_unstaged() && !unstaged.is_staged());
    git.change_index(&root, &unstaged, IndexChange::Stage)
        .unwrap();
    fs::write(root.join(file), "different unstaged contents").unwrap();
    let staged = status(&git, &root, file);
    assert!(staged.is_staged() && staged.is_unstaged());

    git.commit_staged(&root, &[staged], "Feature: local only\n\nLong description.")
        .unwrap();
    assert_eq!(
        git.head_text(&root.join(file)).unwrap().unwrap(),
        b"staged contents"
    );
    assert!(git.head_text(&root.join("other.txt")).unwrap().is_none());
    assert_eq!(
        fs::read_to_string(root.join(file)).unwrap(),
        "different unstaged contents"
    );
    let history = git.recent_commits(&root).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].subject, "Feature: local only");
    assert!(!history[0].id.is_empty());
}

#[test]
fn unstage_in_an_unborn_repo_and_refuse_changed_commit_selection() {
    let dir = tempfile::tempdir().unwrap();
    let git = init(dir.path());
    let root = root(&git, dir.path());
    for name in ["seen", "unseen"] {
        fs::write(root.join(name), name).unwrap();
    }
    let seen = status(&git, &root, "seen");
    git.change_index(&root, &seen, IndexChange::Stage).unwrap();
    assert!(git.change_index(&root, &seen, IndexChange::Stage).is_err());
    let staged = status(&git, &root, "seen");
    git.change_index(&root, &staged, IndexChange::Unstage)
        .unwrap();
    assert!(!status(&git, &root, "seen").is_staged());
    git.change_index(&root, &seen, IndexChange::Stage).unwrap();
    git.change_index(&root, &status(&git, &root, "unseen"), IndexChange::Stage)
        .unwrap();

    assert!(
        git.commit_staged(&root, &[staged], "Stale selection")
            .is_err()
    );
    assert!(git.commit_staged(&root, &[], "Empty").is_err());
    assert!(git.recent_commits(&root).unwrap().is_empty());
    let malicious = StatusEntry {
        path: root.join("seen"),
        original: None,
        index: b'?',
        worktree: b'?',
    };
    assert!(
        git.change_index(&root, &malicious, IndexChange::Stage)
            .is_err()
    );
}

#[test]
fn unstaging_a_rename_restores_both_index_paths() {
    let dir = tempfile::tempdir().unwrap();
    let git = init(dir.path());
    let root = root(&git, dir.path());
    fs::write(root.join("old.txt"), "rename test").unwrap();
    git.run(&root, &["add", "--", "old.txt"], None).unwrap();
    git.run(&root, &["commit", "-qm", "Start"], None).unwrap();
    git.run(&root, &["mv", "old.txt", "new.txt"], None).unwrap();
    let change = status(&git, &root, "new.txt");
    assert_eq!(change.original.as_deref(), Some(Path::new("old.txt")));
    git.change_index(&root, &change, IndexChange::Unstage)
        .unwrap();
    assert_eq!(status(&git, &root, "old.txt").worktree, b'D');
    assert_eq!(status(&git, &root, "new.txt").worktree, b'?');
    assert!(
        !git.workspace_status(&root)
            .unwrap()
            .unwrap()
            .entries
            .iter()
            .any(StatusEntry::is_staged)
    );
}
