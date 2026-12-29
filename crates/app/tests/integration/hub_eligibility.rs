use std::{fs, path::Path, sync::Barrier};

use crate::workspace::open_workspace;
use birchpad::app_state::AppState;
use birchpad::hub::eligibility::{self, Action, available, claim, simulate};
use gpui_kit::TestAppContext;

// Public key of the offline Registry test data. It is never configured for a release.
const TEST_KEY: &str = "Bs/cpEdIiA/hScEVWhCnoaq19UxC8H+J+aWuWUQYkZI=";

#[test]
fn only_the_first_stable_version_can_offer_hub() {
    assert!(eligibility::automatic_build("1.0.0", "stable"));
    for input in ["", "0.9.7", "1.0.0-beta.1", "1.0.0+build", "1.0.1"] {
        assert!(!eligibility::automatic_build(input, "stable"));
    }
    for channel in ["development", "beta", "nightly", ""] {
        assert!(!eligibility::automatic_build("1.0.0", channel));
    }
}

#[test]
fn distribution_requires_an_explicit_mode_matching_the_target() {
    use eligibility::configured;
    assert_eq!(
        configured("setup", "windows", "x86_64", true, TEST_KEY),
        Some(Action::Setup)
    );
    for keys in ["", "# intentionally disabled", "invalid", "AA=="] {
        assert_eq!(configured("setup", "windows", "x86_64", true, keys), None);
    }
    assert_eq!(
        configured("setup", "windows", "x86_64", false, TEST_KEY),
        None
    );
    assert_eq!(
        configured("setup", "windows", "aarch64", true, TEST_KEY),
        None
    );
    assert_eq!(
        configured("page", "windows", "x86_64", false, TEST_KEY),
        None
    );
    assert_eq!(configured("page", "linux", "aarch64", false, ""), None);
    for (os, arch) in [
        ("macos", "x86_64"),
        ("macos", "aarch64"),
        ("linux", "x86_64"),
    ] {
        assert_eq!(configured("page", os, arch, false, ""), Some(Action::Page));
        for mode in ["", "disabled", "setup"] {
            assert_eq!(configured(mode, os, arch, true, TEST_KEY), None);
        }
    }
    assert_eq!(eligibility::page(true), "https://birchpad.ru/hub/");
    assert_eq!(eligibility::page(false), "https://birchpad.ru/en/hub/");
}

#[gpui_kit::test]
fn hidden_blocked_and_installed_states_do_not_consume_the_first_show(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, cx) = open_workspace(cx);
    cx.update(|_, cx| {
        simulate(cx, Some(Action::Setup));
        assert_eq!(claim(cx, false, true), None);
        cx.global_mut::<AppState>().paths.user_data = Some(dir.path().to_path_buf());
        let mode = AppState::global(cx).settings.updates.mode;
        assert_eq!(claim(cx, false, false), None);
        assert_eq!(claim(cx, true, true), None);
        cx.global_mut::<AppState>().paths.portable = true;
        assert_eq!(claim(cx, false, true), None);
        cx.global_mut::<AppState>().paths.portable = false;
        cx.global_mut::<AppState>().settings.network.online_features = false;
        assert_eq!(claim(cx, false, true), None);
        assert_eq!(available(cx, false), None);
        simulate(cx, Some(Action::Launch));
        assert_eq!(claim(cx, false, true), None);
        assert_eq!(available(cx, false), Some(Action::Launch));
        assert_eq!(available(cx, true), None);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);

        simulate(cx, Some(Action::Page));
        assert_eq!(claim(cx, false, true), None);
        cx.global_mut::<AppState>().settings.network.online_features = true;
        assert_eq!(claim(cx, false, true), Some(Action::Page));
        assert_eq!(claim(cx, false, true), None);
        assert_eq!(available(cx, false), Some(Action::Page));
        assert_eq!(AppState::global(cx).settings.updates.mode, mode);
    });
}

#[test]
fn marker_is_per_profile_atomic_and_independent_of_old_state() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Профиль 1");
    fs::create_dir(&folder).unwrap();
    let old = folder.join("state.toml");
    fs::write(&old, "zoom = 3\r\n").unwrap();
    let barrier = Barrier::new(8);
    let winners = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    eligibility::claim_profile(&folder)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|v| *v)
            .count()
    });
    assert_eq!(winners, 1);
    assert_eq!(fs::read_to_string(&old).unwrap(), "zoom = 3\r\n");
    assert!(!eligibility::claim_profile(&folder));
    assert!(eligibility::claim_profile(&dir.path().join("new")));
    assert!(!eligibility::claim_profile(&old));
    assert!(!eligibility::claim_profile(Path::new("")));
    assert!(!eligibility::claim_profile(Path::new("relative")));
}

#[test]
fn windows_uses_the_local_hub_manifest_and_a_fixed_executable_name() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let current = root.join("current");
    fs::create_dir(&current).unwrap();
    let exe = current.join("birch-hub.exe");
    fs::write(&exe, b"test").unwrap();
    let metadata = current.join("sq.version");
    let xml = "<package><metadata><id>BirchHub</id><mainExe>birch-hub.exe</mainExe><version>0.1.0</version></metadata></package>";
    fs::write(&metadata, xml).unwrap();
    assert_eq!(eligibility::windows_hub(&root), None);
    fs::write(root.join("Update.exe"), b"test").unwrap();
    assert_eq!(eligibility::windows_hub(&root), Some(exe));
    for invalid in [
        String::new(),
        xml.replace("BirchHub", "Birchpad"),
        xml.replace("birch-hub.exe", "../other.exe"),
        xml.replace("0.1.0", "0"),
        xml.replace("</id>", "</id><id>Other</id>"),
        format!("{xml}{}", " ".repeat(256 * 1024)),
    ] {
        fs::write(&metadata, invalid).unwrap();
        assert_eq!(eligibility::windows_hub(&root), None);
    }
}

#[test]
fn mac_bundle_requires_the_hub_identity_and_executable() {
    let temp = tempfile::tempdir().unwrap();
    let apps = temp.path().canonicalize().unwrap();
    let contents = apps.join("Birch Hub.app/Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    let exe = contents.join("MacOS/birch-hub");
    let plist = contents.join("Info.plist");
    let xml = r#"<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
    <plist><dict><key>CFBundleIdentifier</key><string>io.github.securitytrip.birchhub</string>
    <key>CFBundleExecutable</key><string>birch-hub</string></dict></plist>"#;
    fs::write(&plist, xml).unwrap();
    assert_eq!(eligibility::mac_hub(&apps), None);
    fs::write(&exe, b"test").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(eligibility::mac_hub(&apps), Some(exe));
    for invalid in [
        String::new(),
        xml.replace("birchhub", "birchpad"),
        xml.replace("birch-hub", "wrong"),
    ] {
        fs::write(&plist, invalid).unwrap();
        assert_eq!(eligibility::mac_hub(&apps), None);
    }
}
