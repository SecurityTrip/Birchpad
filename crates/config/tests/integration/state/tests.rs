use birchpad_config::*;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

#[test]
fn recent_files_are_most_recent_first_and_limited() {
    let mut state = UserState::default();
    for name in ["a", "b", "c", "b"] {
        state.add_recent(Path::new(name), 3);
    }
    assert_eq!(
        state.recent_files,
        [Path::new("b"), Path::new("c"), Path::new("a")]
    );
    state.add_recent(Path::new("d"), 2);
    assert_eq!(state.recent_files, [Path::new("d"), Path::new("b")]);
    state.remove_recent(Path::new("d"));
    assert_eq!(state.recent_files, [Path::new("b")]);
    state.add_recent(Path::new("e"), 0);
    assert!(state.recent_files.is_empty());
}

#[test]
fn recent_commands_are_most_recent_first_and_limited() {
    let mut state = UserState::default();
    for key in ["a", "b", "c", "b"] {
        state.add_recent_command(key, 3);
    }
    assert_eq!(state.recent_commands, ["b", "c", "a"]);
    state.add_recent_command("d", 2);
    assert_eq!(state.recent_commands, ["d", "b"]);
    state.add_recent_command("e", 0);
    assert!(state.recent_commands.is_empty());
    for index in 0..=MAX_RECENT_COMMANDS {
        state.add_recent_command(&index.to_string(), usize::MAX);
    }
    assert_eq!(state.recent_commands.len(), MAX_RECENT_COMMANDS);
    assert_eq!(state.recent_commands[0], MAX_RECENT_COMMANDS.to_string());
}

#[test]
fn round_trips_and_survives_damage() {
    let dir = std::env::temp_dir().join(format!("birchpad-state-{}", std::process::id()));
    let path = dir.join("state.toml");
    let mut state = UserState {
        zoom: 2,
        updates: UpdateState {
            last_check: 1_790_000_000,
            manifest_timestamp: 1_789_000_000,
            announced: Some("0.2.0".into()),
            install_id: Some("0b3c6f1e-6a1f-4c4e-9a59-3c1f7f0d2a11".into()),
        },
        ..UserState::default()
    };
    state.add_recent(Path::new("/tmp/x y.txt"), 10);
    state.add_recent_command(r#"{"command":"file.save"}"#, 8);
    state.save(&path).unwrap();
    assert_eq!(UserState::load(&path), state);

    fs::write(&path, "recent-files = 7").unwrap();
    assert_eq!(UserState::load(&path), UserState::default());
    assert_eq!(
        UserState::load(&dir.join("missing.toml")),
        UserState::default()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn find_in_files_options_round_trip_and_default_when_missing() {
    let defaults: UserState = toml::from_str("zoom = 1").unwrap();
    assert_eq!(defaults.find_in_files, FindInFilesState::default());
    assert!(defaults.find_in_files.subfolders, "Notepad++'s default");
    // Some keys given: the others keep their defaults.
    let partial: UserState = toml::from_str("[find-in-files]\nhidden = true").unwrap();
    assert!(partial.find_in_files.hidden && partial.find_in_files.subfolders);
    let state = UserState {
        find_in_files: FindInFilesState {
            filters: r"*.rs !+\target".into(),
            directory: Some(PathBuf::from("/projects/birchpad")),
            subfolders: false,
            hidden: true,
            follow_current_document: true,
        },
        ..UserState::default()
    };
    let text = toml::to_string(&state).unwrap();
    assert_eq!(toml::from_str::<UserState>(&text).unwrap(), state);
    // A wrong type is damage: the whole state is the default, as for any other key.
    assert!(toml::from_str::<UserState>("[find-in-files]\nsubfolders = 3").is_err());
}

#[test]
fn the_install_id_is_written_only_when_there_is_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    let mut state = UserState::default();
    state.updates.last_check = 1;
    state.save(&path).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("install-id"), "{text}");
    assert_eq!(UserState::load(&path).updates.install_id, None);

    state.updates.install_id = Some("0b3c6f1e-6a1f-4c4e-9a59-3c1f7f0d2a11".into());
    state.save(&path).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains(r#"install-id = "0b3c6f1e-6a1f-4c4e-9a59-3c1f7f0d2a11""#),
        "{text}"
    );
    // Deleted, it is gone from the file too.
    state.updates.install_id = None;
    state.save(&path).unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("install-id"));
    // An empty one in the file is read as it is: checks replace it (it is no UUID).
    fs::write(&path, "[updates]\ninstall-id = \"\"\n").unwrap();
    assert_eq!(
        UserState::load(&path).updates.install_id.as_deref(),
        Some("")
    );
}

#[test]
fn old_state_still_loads_and_main_window_placement_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    fs::write(&path, "zoom = 2").unwrap();
    let mut state = UserState::load(&path);
    assert_eq!(state.zoom, 2);
    assert_eq!(state.main_window, None);
    state.main_window = Some(WindowPlacement {
        x: -660,
        y: 30,
        width: 900,
        height: 640,
        maximized: true,
    });
    state.save(&path).unwrap();
    assert_eq!(UserState::load(&path), state);
}

#[test]
fn folder_expansion_state_round_trips_and_old_state_stays_readable() {
    let old = UserState::parse("[panels]\nfolders = ['/work dir']\n").unwrap();
    assert_eq!(old.panels.folders, [Path::new("/work dir")]);
    assert!(old.panels.expanded_folders.is_empty());

    let mut state = old;
    let root = PathBuf::from(r"C:\work dir\Проект");
    state.panels.folders.push(root.clone());
    state
        .panels
        .expanded_folders
        .insert(root.clone(), vec![root.clone(), root.join("src")]);

    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("state.toml");
    state.save(&path).unwrap();
    assert_eq!(UserState::load(&path), state);
}

#[test]
fn announcement_state_survives_restart_and_old_state_still_loads() {
    let mut state: UserState = toml::from_str("zoom = 1").unwrap();
    assert_eq!(state.announcements.last_attempt, None);
    assert!(state.announcements.entries().is_empty());
    state.announcements.last_attempt = Some(42);
    let feed = serde_json::from_str(
        r#"{
        "schema":2,"revision":3,"expires":200,"announcements":[{
            "id":"thanks-100","starts":100,"expires":150,
            "text":{"en":{"title":"Hi","body":"Thank you!"}}
        }]
    }"#,
    )
    .unwrap();
    let client = birchpad_notifications::Client {
        version: None,
        platform: None,
        channel: None,
    };
    assert_eq!(state.announcements.apply(&feed, &client, 100), 1);
    state.announcements.mark_all_read();
    let saved = toml::to_string(&state).unwrap();
    assert_eq!(toml::from_str::<UserState>(&saved).unwrap(), state);
}

#[test]
fn unsent_notification_receipts_keep_their_ids_across_restart() {
    use birchpad_notifications::EventKind;

    let mut state = UserState::default();
    state
        .notification_metrics
        .record("test", EventKind::Shown, 150, 100);
    let pending = state.notification_metrics.pending(100);
    let saved = toml::to_string(&state).unwrap();
    let restored: UserState = toml::from_str(&saved).unwrap();
    assert_eq!(restored.notification_metrics.pending(101), pending);
}
