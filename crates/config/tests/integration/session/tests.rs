use birchpad_config::*;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

fn sample() -> Session {
    let mut session = Session::new();
    session.active_view = 1;
    session.documents = vec![
        SessionDocument {
            path: Some(PathBuf::from("/home/me/notes.txt")),
            backup: Some("notes.txt@1".into()),
            modified: true,
            encoding: Some("windows-1251".into()),
            line_ending: Some("crlf".into()),
            bookmarks: vec![2, 7],
            ..SessionDocument::default()
        },
        SessionDocument {
            untitled: Some(3),
            backup: Some("new 3@2".into()),
            modified: true,
            language: Some("rust".into()),
            ..SessionDocument::default()
        },
    ];
    session.main_view.tabs = vec![SessionTab {
        document: 0,
        selections: vec![[3, 9], [12, 12]],
        primary: 1,
        first_row: 4.5,
        scroll_x: 16.,
        folds: vec![1],
        pinned: true,
        color: Some(3),
        rtl: true,
    }];
    session.second_view = SessionView {
        active: 1,
        tabs: vec![
            SessionTab {
                document: 1,
                ..SessionTab::default()
            },
            SessionTab {
                document: 0,
                ..SessionTab::default()
            },
        ],
    };
    session
}

/// Does `io` to `path`, again while a virus scanner or indexer still holds the file for a
/// moment after it was written (Windows refuses with a sharing violation meanwhile).
fn retry(path: &Path, mut io: impl FnMut(&Path) -> std::io::Result<()>) {
    for _ in 0..100 {
        match io(path) {
            Err(error) if error.raw_os_error() == Some(32) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.unwrap(),
        }
    }
    panic!("{} stays in use", path.display());
}

fn remove(path: &Path) {
    retry(path, |path| fs::remove_file(path));
}

fn write(path: &Path, contents: &str) {
    retry(path, |path| fs::write(path, contents));
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("birchpad-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn round_trips() {
    let session = sample();
    assert_eq!(Session::parse(&session.to_toml()).unwrap(), session);
    assert_eq!(
        session.backup_names().collect::<Vec<_>>(),
        ["notes.txt@1", "new 3@2"]
    );
}

#[test]
fn either_format_reads_with_or_without_a_byte_order_mark() {
    let toml = sample().to_toml();
    let xml = r#"<NotepadPlus><Session activeView="0"><mainView activeIndex="0">
            <File filename="C:\a.txt" /></mainView></Session></NotepadPlus>"#;
    for text in [toml.clone(), format!("\u{feff}{toml}")] {
        assert_eq!(Session::from_text(&text).unwrap(), sample());
    }
    for text in [xml.to_owned(), format!("\u{feff}  {xml}")] {
        let session = Session::from_text(&text).unwrap();
        assert_eq!(session.documents.len(), 1);
    }
    // One mark only: a second is text, which neither format starts with.
    assert!(Session::from_text(&format!("\u{feff}\u{feff}{xml}")).is_err());
    assert!(Session::from_text("").is_err());
    assert!(Session::from_text("\u{feff}").is_err());
}

#[test]
fn rejects_other_files_and_newer_formats() {
    assert!(Session::parse("recent-files = []").is_err());
    assert!(matches!(
        Session::parse("version = 99"),
        Err(SessionError::TooNew(99))
    ));
}

/// Where the session saved before the last one is kept.
fn previous(path: &Path) -> PathBuf {
    path.with_extension("toml.bak")
}

#[test]
fn a_damaged_session_falls_back_to_the_previous_one() {
    let dir = temp_dir("session");
    let path = dir.join("session.toml");
    let mut first = sample();
    first.active_view = 0;
    first.save(&path).unwrap();
    let second = sample();
    second.save(&path).unwrap();
    assert_eq!(Session::load(&path), Some(second));
    assert_eq!(Session::read(&previous(&path)).unwrap(), first);

    // Cut short (a crash in the middle of copying it, a full disk): the previous one loads.
    let text = fs::read_to_string(&path).unwrap();
    let cut = text.find("notes.txt@1").unwrap() + 4;
    write(&path, &text[..cut]);
    assert_eq!(Session::load(&path), Some(first.clone()));

    // Missing, as after a crash between the two renames of a save.
    remove(&path);
    assert_eq!(Session::load(&path), Some(first));
    // A temporary file left by an interrupted write is never read.
    write(
        &path.with_extension("toml.tmp"),
        "version = 1\nactive-view = 1",
    );
    remove(&previous(&path));
    assert_eq!(Session::load(&path), None);
    // Cleaning up may meet a scanner too; the temporary folder can stay.
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn private_files_replace_atomically() {
    let dir = temp_dir("private");
    let path = dir.join("backup").join("new 1@5");
    write_private(&path, b"one").unwrap();
    write_private(&path, b"two").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"two");
    assert!(!dir.join("backup").join("new 1@5.tmp").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir.join("backup")), 0o700);
    }
    fs::remove_dir_all(&dir).unwrap();
}

fn save_draft(slot: &SessionSlot, path: Option<&Path>, text: &str) {
    let mut state = Session::new();
    state.documents.push(SessionDocument {
        backup: Some("draft".into()),
        modified: true,
        untitled: path.is_none().then_some(1),
        path: path.map(Path::to_owned),
        ..Default::default()
    });
    state.main_view.tabs.push(SessionTab::default());
    write_private(&slot.directory().join("backup/draft"), text.as_bytes()).unwrap();
    state.save(&slot.directory().join("session.toml")).unwrap();
}

#[test]
fn concurrent_instances_preserve_both_drafts_and_only_adopt_closed_slots() {
    let data = tempfile::tempdir().unwrap();
    let a = SessionSlot::acquire(data.path()).unwrap();
    let b = SessionSlot::acquire(data.path()).unwrap();
    assert_ne!(a.directory(), b.directory());
    save_draft(&a, None, "one");
    save_draft(&b, None, "two");
    drop(a);
    let a = SessionSlot::acquire(data.path()).unwrap();
    assert_eq!(
        Session::load(&a.directory().join("session.toml"))
            .unwrap()
            .documents
            .len(),
        1
    );
    drop(b);
    drop(a);
    for _ in 0..2 {
        let owner = SessionSlot::acquire(data.path()).unwrap();
        let restored = Session::load(&owner.directory().join("session.toml")).unwrap();
        let texts: Vec<_> = restored
            .backup_names()
            .map(|name| fs::read_to_string(owner.directory().join("backup").join(name)).unwrap())
            .collect();
        assert_eq!(texts, ["one", "two"]);
        assert_eq!(restored.main_view.tabs[1].document, 1);
    }
}

#[test]
fn independent_edits_of_the_same_file_recover_as_two_distinct_documents() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("shared.txt");
    fs::write(&file, "original").unwrap();
    let primary = SessionSlot::acquire(data.path()).unwrap();
    let secondary = SessionSlot::acquire(data.path()).unwrap();
    save_draft(&primary, Some(&file), "first edit");
    save_draft(&secondary, Some(&file), "second edit");
    drop((primary, secondary));

    let owner = SessionSlot::acquire(data.path()).unwrap();
    let restored = Session::read(&owner.directory().join("session.toml")).unwrap();
    assert_eq!(restored.documents.len(), 2);
    let first = &restored.documents[0];
    let second = &restored.documents[1];
    assert_eq!(first.path.as_ref(), Some(&file));
    assert_eq!(second.path, None);
    assert_eq!(second.title, Some(file.display().to_string()));
    assert!(first.modified && second.modified);
    assert_ne!(first.backup, second.backup);
    for (doc, expected) in [(first, "first edit"), (second, "second edit")] {
        let backup = owner
            .directory()
            .join("backup")
            .join(doc.backup.as_ref().unwrap());
        assert_eq!(fs::read_to_string(backup).unwrap(), expected);
    }
    assert_eq!(fs::read_to_string(file).unwrap(), "original");
}

#[test]
fn failed_adoption_preserves_the_secondary_until_the_primary_can_recover() {
    let data = tempfile::tempdir().unwrap();
    let primary = SessionSlot::acquire(data.path()).unwrap();
    let secondary = SessionSlot::acquire(data.path()).unwrap();
    save_draft(&secondary, None, "only copy");
    let source = secondary.directory().to_owned();
    let target = primary.directory().join("session.toml");
    drop((primary, secondary));

    fs::write(&target, "unreadable = [").unwrap();
    assert!(SessionSlot::acquire(data.path()).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "unreadable = [");
    assert!(source.join("session.toml").is_file());
    assert_eq!(
        fs::read_to_string(source.join("backup/draft")).unwrap(),
        "only copy"
    );

    fs::remove_file(&target).unwrap();
    let primary = SessionSlot::acquire(data.path()).unwrap();
    let restored = Session::read(&target).unwrap();
    let copy = primary
        .directory()
        .join("backup")
        .join(restored.backup_names().next().unwrap());
    assert_eq!(fs::read_to_string(copy).unwrap(), "only copy");
    assert!(!source.join("session.toml").exists());
}

#[test]
fn long_draft_names_leave_space_for_temporary_suffixes() {
    let dir = tempfile::tempdir().unwrap();
    for display in ["n".repeat(250), "界".repeat(90), "📝".repeat(100)] {
        let name = backup_name(&display);
        assert!(name.len() + 4 <= 255);
        write_private(&dir.path().join(&name), b"ok").unwrap();
        assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"ok");
    }
}

#[test]
fn managed_session_only_retires_its_own_superseded_backups() {
    let temp = tempfile::tempdir().unwrap();
    let manifest = temp.path().join("session.toml");
    let backups = temp.path().join("backup");
    let mut one = Session::new();
    one.documents.push(SessionDocument {
        backup: Some("old".into()),
        ..Default::default()
    });
    write_private(&backups.join("old"), b"older").unwrap();
    write_private(&backups.join("unrelated"), b"other").unwrap();
    one.save_managed(&manifest, &backups).unwrap();
    Session::new().save_managed(&manifest, &backups).unwrap();
    assert!(backups.join("old").exists());
    Session::new().save_managed(&manifest, &backups).unwrap();
    assert!(!backups.join("old").exists());
    assert_eq!(fs::read(backups.join("unrelated")).unwrap(), b"other");
}
