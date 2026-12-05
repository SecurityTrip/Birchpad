use std::{ffi::OsString, io, path::Path};

use birchpad::admin_file::{is_elevation_error, launch_parameters, needs_elevation, startup_path};

#[test]
fn only_access_denied_or_elevation_required_offer_uac() {
    assert!(is_elevation_error(&io::Error::from_raw_os_error(5)));
    assert!(is_elevation_error(&io::Error::from_raw_os_error(740)));
    for code in [2, 3, 32, 33, 1223] {
        assert!(!is_elevation_error(&io::Error::from_raw_os_error(code)));
    }
}

#[test]
fn the_elevated_launch_takes_one_literal_local_path() {
    let path = Path::new(r"C:\a folder\файл & hosts");
    let mut args = vec![OsString::from("--birchpad-admin-file"), path.into()];
    assert_eq!(startup_path(&args).as_deref(), Some(path));
    let parameters = launch_parameters(path).unwrap();
    assert_eq!(parameters.last(), Some(&0));
    assert_eq!(
        String::from_utf16(&parameters[..parameters.len() - 1]).unwrap(),
        r#"--birchpad-admin-file "C:\a folder\файл & hosts""#,
    );
    args.push(OsString::from("-openSession"));
    assert_eq!(startup_path(&args), None);
    for invalid in [r"hosts", r"C:hosts", r"\\server\share\hosts", r"C:\folder\"] {
        assert!(launch_parameters(Path::new(invalid)).is_err(), "{invalid}");
    }
    assert!(launch_parameters(Path::new(r#"C:\bad"name"#)).is_err());
}

#[test]
fn normal_read_only_missing_and_non_file_paths_do_not_ask_for_admin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hosts");
    std::fs::write(&path, "unchanged").unwrap();
    assert!(needs_elevation(&path).is_none());
    let original = path.metadata().unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    assert!(needs_elevation(&path).is_none());
    assert!(needs_elevation(dir.path()).is_none());
    assert!(needs_elevation(&dir.path().join("missing")).is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "unchanged");
    std::fs::set_permissions(&path, original).unwrap();
}

#[test]
fn administrator_restart_transfers_unsaved_text_only_after_an_intact_handshake() {
    use birchpad::admin_session::{Handoff, test_support::transfer};
    use birchpad_config::{Session, SessionDocument, SessionTab};

    let mut session = Session::new();
    session.documents.push(SessionDocument {
        title: Some("Untitled test".into()),
        modified: true,
        ..SessionDocument::default()
    });
    session.main_view.tabs.push(SessionTab::default());
    let original = Handoff {
        session,
        texts: vec![Some("unfinished\nтекст".into())],
    };
    assert_eq!(transfer(original.clone(), false, true).unwrap(), original);
    assert!(transfer(original.clone(), true, true).is_err());
    assert!(transfer(original.clone(), false, false).is_err());

    let mut external = original;
    external.session.documents[0].backup = Some(r"C:\other-document.txt".into());
    assert!(transfer(external, false, true).is_err());
}
