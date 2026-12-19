use std::fs;

use birchpad_core::{ChangeSet, LineEnding, Rope};
use birchpad_git::Git;
use birchpad_git::rollback_lines::line_rollbacks;

fn restored(index: &str, members: &str, lines: &[usize], ending: LineEnding) -> String {
    let index = Rope::from(index);
    let mut contents = Rope::from(members);
    let edits = line_rollbacks(&index, &contents, ending)
        .into_iter()
        .filter(|change| lines.iter().any(|line| change.lines.contains(line)))
        .map(|change| change.edit);
    let edits = ChangeSet::from_edits(&contents, edits).unwrap();
    edits.apply(&mut contents);
    contents.to_string()
}

#[test]
fn independent_modified_and_added_lines_leave_adjacent_edits() {
    assert_eq!(
        restored("a\nb\nc\nd\n", "a\nB\nC\nd\n", &[1], LineEnding::Lf),
        "a\nb\nC\nd\n"
    );
    assert_eq!(
        restored("a\nd\n", "a\nb\nc\nd\n", &[2], LineEnding::Lf),
        "a\nb\nd\n"
    );
}

#[test]
fn deleted_rows_at_start_and_end_have_clickable_anchors() {
    assert_eq!(
        restored("a\nb\nc\n", "b\nc\n", &[0], LineEnding::Lf),
        "a\nb\nc\n"
    );
    assert_eq!(
        restored("a\nb\nc\n", "a\nb\n", &[2], LineEnding::Lf),
        "a\nb\nc\n"
    );
    assert_eq!(restored("a\nb", "a", &[0], LineEnding::Lf), "a\nb");
    assert_eq!(restored("é", "", &[0], LineEnding::Lf), "é");
}

#[test]
fn mixed_hunks_restore_the_index_with_document_line_endings() {
    assert_eq!(
        restored("a\nb\nc\nd\n", "a\r\nX\r\nd\r\n", &[1], LineEnding::CrLf),
        "a\r\nb\r\nc\r\nd\r\n"
    );
    assert!(line_rollbacks(&Rope::from("a\n"), &Rope::from("a\r\n"), LineEnding::CrLf).is_empty());
}

#[test]
fn committed_and_unstaged_text_are_not_the_index_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let git = Git::default();
    let run = |args: &[&str]| git.run(temp.path(), args, None).unwrap();
    run(&["init", "-q"]);
    run(&["config", "user.name", "Rollback tests"]);
    run(&["config", "user.email", "test@example.invalid"]);
    run(&["config", "core.hooksPath", ".git/no-hooks"]);
    run(&["config", "commit.gpgsign", "false"]);
    let name = "test [literal].txt";
    let nested = temp.path().join("sub");
    fs::create_dir(&nested).unwrap();
    let file = nested.join(name);
    let relative = format!("sub/{name}");
    fs::write(&file, "first\nline\n").unwrap();
    run(&["--literal-pathspecs", "add", "--", &relative]);
    run(&["commit", "-qm", "base"]);
    fs::write(&file, "staged\nline\n").unwrap();
    run(&["--literal-pathspecs", "add", "--", &relative]);
    fs::write(&file, "working\nline\n").unwrap();

    let (object, bytes) = git.rollback_index_text(&file).unwrap().unwrap();
    assert_eq!(bytes, b"staged\nline\n");
    assert_eq!(git.rollback_index_blob(&file).unwrap(), Some(object));
    let untracked = nested.join("test untracked.txt");
    fs::write(&untracked, "untracked contents").unwrap();
    assert!(git.rollback_index_blob(&untracked).unwrap().is_none());
    run(&["add", "-N", "--", "sub/test untracked.txt"]);
    assert!(
        git.rollback_index_blob(&untracked).unwrap().is_none(),
        "intent-to-add is not an index baseline"
    );
    fs::write(
        nested.join(".gitattributes"),
        "*.txt filter=external
",
    )
    .unwrap();
    assert!(
        git.rollback_index_blob(&file).unwrap().is_none(),
        "external filters are not run"
    );
}
