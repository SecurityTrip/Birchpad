use std::path::PathBuf;

use birchpad_cli::explorer::*;
use std::path::Path;

#[test]
fn the_command_quotes_the_program_and_the_file() {
    let exe = PathBuf::from(r"C:\Program Files\Birchpad\birchpad.exe");
    assert_eq!(
        command_line(&exe),
        r#""C:\Program Files\Birchpad\birchpad.exe" "%1""#
    );
    assert_eq!(command_line(Path::new("")), r#""" "%1""#);
}

/// In a key of the tests' own, not the Explorer's.
#[cfg(windows)]
#[test]
fn added_changed_and_taken_away() {
    use windows_registry::CURRENT_USER;
    let root = format!(r"Software\Birchpad-tests\explorer-{}", std::process::id());
    let path = format!(r"{root}\Classes\*\shell\Birchpad");
    assert!(!is_added_at(&path));
    remove_at(&path).unwrap();

    let first = PathBuf::from(r"C:\Birchpad\birchpad.exe");
    add_at(&path, &first).unwrap();
    assert!(is_added_at(&path));
    let key = CURRENT_USER.open(&path).unwrap();
    assert_eq!(key.get_string("").unwrap(), LABEL);
    assert_eq!(
        key.get_string("Icon").unwrap(),
        r#""C:\Birchpad\birchpad.exe",0"#
    );
    // Added again from another copy: it runs that one.
    let second = PathBuf::from(r"D:\portable birchpad\birchpad.exe");
    add_at(&path, &second).unwrap();
    let command = CURRENT_USER.open(format!(r"{path}\command")).unwrap();
    assert_eq!(command.get_string("").unwrap(), command_line(&second));

    remove_at(&path).unwrap();
    assert!(!is_added_at(&path));
    remove_at(&path).unwrap();
    CURRENT_USER.remove_tree(&root).unwrap();
}

/// Taken away by the user: updates leave it away, until the user adds it again; uninstalling
/// forgets it.
#[cfg(windows)]
#[test]
fn a_verb_taken_away_stays_away_through_updates() {
    use windows_registry::CURRENT_USER;
    let state = format!(
        r"Software\Birchpad-tests\explorer-state-{}",
        std::process::id()
    );
    assert!(!was_removed(&state), "nothing remembered yet");
    remember_removed(&state, false).unwrap();
    assert!(!was_removed(&state), "forgetting nothing is no error");
    remember_removed(&state, true).unwrap();
    assert!(was_removed(&state));
    remember_removed(&state, true).unwrap();
    assert!(was_removed(&state), "twice is once");
    remember_removed(&state, false).unwrap();
    assert!(!was_removed(&state));
    // Another value there is not the user's choice.
    CURRENT_USER
        .create(&state)
        .unwrap()
        .set_string(REMOVED, "kept")
        .unwrap();
    assert!(!was_removed(&state));
    CURRENT_USER.remove_tree(&state).unwrap();
}

#[cfg(not(windows))]
#[test]
fn elsewhere_there_is_no_such_menu() {
    assert!(add(Path::new("/usr/bin/birchpad")).is_err());
    remove().unwrap();
    assert!(!is_added());
    // Nor anywhere to add it, or to remember it was taken away.
    assert!(add_at("Software/Test", Path::new("/usr/bin/birchpad")).is_err());
    remove_at("Software/Test").unwrap();
    assert!(!is_added_at("Software/Test"));
    remember_removed("Software/Test", true).unwrap();
    assert!(!was_removed("Software/Test"));
    remember_removed("Software/Test", false).unwrap();
    assert!(!was_removed(""));
}

#[cfg(not(windows))]
#[test]
fn the_explorer_verb_is_unavailable_outside_windows() {
    // These are stubs on this platform; no shell or file association is changed.
    let exe = Path::new("birchpad");
    assert_eq!(
        add(exe).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    assert_eq!(
        add_unless_removed(exe).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    remove().unwrap();
    remove_for_uninstall().unwrap();
    assert!(!is_removed_by_user());
    assert!(!is_added());
}
