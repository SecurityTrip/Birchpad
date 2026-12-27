//! End-to-end tests of the built application: a portable copy in a folder of its own starts in a
//! real window, follows a script (src/e2e.rs) and quits; the test checks what its reports say
//! and what is on disk, then starts it again. Only with the `e2e` feature:
//!
//! ```text
//! cargo test -p birchpad --features e2e --test e2e
//! ```
//!
//! On Linux they need a display (`xvfb-run`).
#![cfg(feature = "e2e")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long a run may take: start, the script, quit.
const TIMEOUT: Duration = Duration::from_secs(90);

/// A portable copy of the application in a temporary folder: its settings, sessions and
/// backups stay there.
struct Install {
    dir: tempfile::TempDir,
    exe: PathBuf,
}

impl Install {
    fn new() -> Self {
        Self::with_settings("")
    }

    /// With more settings (TOML) after the ones every run has.
    fn with_settings(extra: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let built = Path::new(env!("CARGO_BIN_EXE_birchpad"));
        let exe = dir.path().join(built.file_name().unwrap());
        fs::copy(built, &exe).unwrap();
        fs::write(dir.path().join(birchpad_config::PORTABLE_MARKER), "").unwrap();
        let data = dir.path().join(birchpad_config::PORTABLE_DATA_DIR);
        fs::create_dir_all(&data).unwrap();
        // No update checks from tests, and no offer to open text files, whose question would
        // take the focus from the scripts' typing; messages in English, whatever the system's
        // language; the find panel docked, so that what a script types after Ctrl+F stays in
        // the main window.
        fs::write(
            data.join("settings.toml"),
            format!(
                "[updates]\nmode = \"off\"\n\n[files]\noffer-default-app = false\n\n\
                 [appearance]\nlanguage = \"en\"\n\n\
                 [searching]\nfind-panel-floats = false\n\n{extra}"
            ),
        )
        .unwrap();
        Self { dir, exe }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Runs the application with `args` and `script` (TOML steps), until it quits; returns its
    /// reports by name.
    fn run(&self, args: &[&str], script: &str) -> Reports {
        self.spawn(args, script).wait()
    }

    /// Starts the application with `args` and `script`, without waiting for it.
    fn spawn(&self, args: &[&str], script: &str) -> Running {
        let script_path = self.path("script.toml");
        fs::write(&script_path, script).unwrap();
        for entry in fs::read_dir(self.dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                fs::remove_file(path).unwrap();
            }
        }
        let log = self.path("stderr.txt");
        let child = Command::new(&self.exe)
            .args(args)
            .current_dir(self.dir.path())
            .env("BIRCHPAD_E2E_SCRIPT", &script_path)
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        Running {
            child,
            log,
            dir: self.dir.path().to_owned(),
            started: Instant::now(),
        }
    }

    /// The path of `name` in the folder, as a literal TOML string.
    fn literal(&self, name: &str) -> String {
        format!("'{}'", self.path(name).display())
    }
}

/// A run that has started.
struct Running {
    child: Child,
    log: PathBuf,
    dir: PathBuf,
    started: Instant,
}

impl Running {
    /// Waits until it quits; its reports by name.
    fn wait(mut self) -> Reports {
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if self.started.elapsed() > TIMEOUT {
                self.kill();
                panic!(
                    "still running after {TIMEOUT:?}; stderr:\n{}",
                    self.stderr()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let stderr = self.stderr();
        assert!(status.success(), "exited with {status}; stderr:\n{stderr}");
        self.reports()
    }

    /// Waits until the report `name` is written.
    fn wait_for(&mut self, name: &str) -> Reports {
        let path = self.dir.join(name);
        while !path.exists() {
            if let Some(status) = self.child.try_wait().unwrap() {
                panic!(
                    "quit with {status} before {name}; stderr:\n{}",
                    self.stderr()
                );
            }
            if self.started.elapsed() > TIMEOUT {
                self.kill();
                panic!("no {name} after {TIMEOUT:?}; stderr:\n{}", self.stderr());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Written whole before it is read.
        std::thread::sleep(Duration::from_millis(200));
        self.reports()
    }

    /// Ends it as a crash would: nothing is saved.
    fn kill(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }

    fn stderr(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn reports(&self) -> Reports {
        Reports {
            dir: self.dir.clone(),
            stderr: self.stderr(),
        }
    }
}

struct Reports {
    dir: PathBuf,
    stderr: String,
}

impl Reports {
    /// The report written as `name`, which must list no failed step.
    fn get(&self, name: &str) -> Value {
        let path = self.dir.join(name);
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("no report {name} ({error}); stderr:\n{}", self.stderr));
        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["errors"], Value::Array(Vec::new()), "{name}");
        report
    }

    /// The report written as `name`, with the steps that failed before it.
    fn with_errors(&self, name: &str) -> (Value, Vec<String>) {
        let text = fs::read_to_string(self.dir.join(name)).unwrap();
        let report: Value = serde_json::from_str(&text).unwrap();
        let errors = report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|error| error.as_str().unwrap().to_owned())
            .collect();
        (report, errors)
    }
}

/// The tabs of a report as (name, text, modified).
fn tabs(report: &Value) -> Vec<(String, String, bool)> {
    report["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tab| {
            (
                tab["name"].as_str().unwrap().to_owned(),
                tab["text"].as_str().unwrap().to_owned(),
                tab["modified"].as_bool().unwrap(),
            )
        })
        .collect()
}

/// What `text = "not saved\n\tindented"` types into a new document, whose line breaks are the
/// platform's (CRLF on Windows, as in Notepad++).
fn untitled_text() -> String {
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    format!("not saved{newline}\tindented")
}

fn tab(name: &str, text: &str, modified: bool) -> (String, String, bool) {
    (name.to_owned(), text.to_owned(), modified)
}

#[cfg(unix)]
#[test]
#[ignore = "requires a localhost OpenSSH fixture and a display"]
fn remote_document_saves_over_sftp_and_recovers_as_untitled() {
    let dir = std::env::var("BIRCHPAD_SFTP_FIXTURE_PATH").expect("absolute fixture folder");
    let dir = format!("{dir}/gui");
    fs::create_dir(&dir).unwrap();
    let file = std::path::Path::new(&dir).join("recovery.txt");
    fs::write(&file, "first line\n").unwrap();
    let folder = format!("sftp://birchpad-fixture{dir}");
    let address = format!("{folder}/recovery.txt");
    let install = Install::new();
    let reports = install.run(
        &[],
        &format!(
            r#"
        [[step]]
        command = "file.open-sftp"
        args = {folder:?}
        [[step]]
        wait = 1500
        [[step]]
        text = "recovery"
        [[step]]
        keys = "enter"
        [[step]]
        wait = 1500
        [[step]]
        command = "file.open-sftp"
        args = {address:?}
        [[step]]
        command = "cursor.document-end"
        [[step]]
        text = "saved remotely"
        [[step]]
        command = "file.save"
        [[step]]
        report = "saved.json"
        [[step]]
        text = " and unsaved"
        [[step]]
        command = "file.exit"
    "#
        ),
    );
    let before = reports.get("saved.json");
    assert_eq!(before["errors"], serde_json::json!([]));
    let remote: Vec<_> = before["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tab| tab["name"] == address)
        .collect();
    assert_eq!(remote.len(), 1, "{before:#}");
    let remote = remote[0];
    assert!(remote["path"].is_null());
    assert_eq!(remote["modified"], false);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "first line\nsaved remotely"
    );
    let restored = install
        .run(
            &[],
            r#"
        [[step]]
        report = "recovered.json"
        [[step]]
        command = "file.exit"
    "#,
        )
        .get("recovered.json");
    let remote = restored["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["name"] == address)
        .unwrap();
    assert!(remote["path"].is_null());
    assert_eq!(remote["modified"], true);
    assert_eq!(remote["text"], "first line\nsaved remotely and unsaved");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "first line\nsaved remotely"
    );
}

#[test]
fn local_format_conversion_round_trips_into_new_tabs() {
    let install = Install::new();
    fs::create_dir(install.path("fixtures")).unwrap();
    let input = r#"{"enabled":true,"id":"00123"}"#;
    let source = install.path("fixtures/input.json");
    fs::write(&source, input).unwrap();
    let reports = install.run(
        &[source.to_str().unwrap()],
        r#"
        [[step]]
        command = "tools.json-to-yaml"
        [[step]]
        wait = 500
        [[step]]
        report = "yaml.json"
        [[step]]
        command = "tools.yaml-to-json"
        [[step]]
        wait = 500
        [[step]]
        report = "round-trip.json"
        [[step]]
        command = "file.exit"
        "#,
    );

    let yaml = reports.get("yaml.json");
    assert_eq!(yaml["active"], 1);
    assert_eq!(yaml["tabs"][0]["text"], input);
    assert_eq!(yaml["tabs"][0]["modified"], false);
    assert_eq!(
        yaml["tabs"][1]["text"],
        "\"enabled\": true\n\"id\": \"00123\"\n"
    );
    assert!(yaml["tabs"][1]["path"].is_null());

    let json = reports.get("round-trip.json");
    assert_eq!(json["active"], 2);
    assert!(json["tabs"][2]["path"].is_null());
    let output: Value = serde_json::from_str(json["tabs"][2]["text"].as_str().unwrap()).unwrap();
    assert_eq!(output, serde_json::from_str::<Value>(input).unwrap());
    assert_eq!(fs::read_to_string(source).unwrap(), input);
}

#[test]
fn edits_are_saved_and_the_session_comes_back() {
    let install = Install::new();
    fs::write(install.path("notes.txt"), "first line\n").unwrap();

    let first = install.run(
        &["notes.txt"],
        r#"
        [[step]]
        report = "opened.json"
        [[step]]
        command = "cursor.document-end"
        [[step]]
        text = "second line"
        [[step]]
        report = "typed.json"
        [[step]]
        command = "file.save"
        [[step]]
        report = "saved.json"
        [[step]]
        command = "file.new"
        [[step]]
        text = "not saved\n\tindented"
        [[step]]
        report = "untitled.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    // The file replaces the empty "new 1" the window starts with.
    let opened = first.get("opened.json");
    assert_eq!(tabs(&opened), [tab("notes.txt", "first line\n", false)]);
    assert_eq!(opened["tabs"][0]["caret"], 0);
    let typed = first.get("typed.json");
    assert_eq!(
        tabs(&typed),
        [tab("notes.txt", "first line\nsecond line", true)]
    );
    assert_eq!(typed["tabs"][0]["caret"], 22);
    let saved = first.get("saved.json");
    assert_eq!(
        tabs(&saved),
        [tab("notes.txt", "first line\nsecond line", false)]
    );
    assert_eq!(
        fs::read_to_string(install.path("notes.txt")).unwrap(),
        "first line\nsecond line"
    );
    let untitled = first.get("untitled.json");
    assert_eq!(tabs(&untitled)[1], tab("new 1", &untitled_text(), true));
    assert_eq!(untitled["active"], 1);

    // Quitting did not ask about "new 1": the session keeps it, unsaved, with the caret and the
    // active tab.
    let second = install.run(
        &[],
        r#"
        [[step]]
        report = "restored.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let restored = second.get("restored.json");
    assert_eq!(
        tabs(&restored),
        [
            tab("notes.txt", "first line\nsecond line", false),
            tab("new 1", &untitled_text(), true),
        ]
    );
    assert_eq!(restored["active"], 1);
    assert_eq!(restored["tabs"][0]["caret"], 22);
    assert_eq!(restored["tabs"][1]["caret"], untitled_text().len());
}

#[test]
fn nosession_starts_empty_and_leaves_the_session_alone() {
    let install = Install::new();
    fs::write(install.path("a.txt"), "alpha").unwrap();
    let exit = r#"
        [[step]]
        report = "report.json"
        [[step]]
        command = "file.exit"
        "#;
    let first = install.run(&["a.txt"], exit);
    assert_eq!(
        tabs(&first.get("report.json")),
        [tab("a.txt", "alpha", false)]
    );

    let without = install.run(&["-nosession"], exit);
    assert_eq!(tabs(&without.get("report.json")), [tab("new 1", "", false)]);

    // -nosession neither restored nor replaced the session.
    let after = install.run(&[], exit);
    assert_eq!(
        tabs(&after.get("report.json")),
        [tab("a.txt", "alpha", false)]
    );
}

#[test]
fn a_read_only_file_and_a_failed_step_change_nothing() {
    let install = Install::new();
    fs::write(install.path("locked.txt"), "keep\n").unwrap();
    let run = install.run(
        &["-ro", "locked.txt"],
        r#"
        [[step]]
        keys = "down end"
        [[step]]
        text = "x"
        [[step]]
        command = "file.save"
        [[step]]
        command = "no.such-command"
        [[step]]
        report = "report.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let (report, errors) = run.with_errors("report.json");
    assert_eq!(tabs(&report), [tab("locked.txt", "keep\n", false)]);
    assert!(report["tabs"][0]["read_only"].is_string());
    // Typing and saving are no failures: the document ignores them.
    assert_eq!(errors, ["step 4: unknown command no.such-command"]);
    assert_eq!(fs::read(install.path("locked.txt")).unwrap(), b"keep\n");
}

#[test]
fn indexed_log_navigation_handles_small_and_multigigabyte_sources() {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let install = Install::new();
    fs::write(install.path("empty.log"), "").unwrap();
    fs::write(install.path("one.log"), "one 💡").unwrap();
    fs::write(install.path("mixed.log"), "\u{feff}첫째\r\n\n💡last").unwrap();
    let mut huge = fs::File::create(install.path("huge.log")).unwrap();
    huge.write_all(b"first\n").unwrap();
    huge.seek(SeekFrom::Start((2_u64 << 30) + 50)).unwrap();
    huge.write_all(b"\r\ndistant line\nlast").unwrap();
    drop(huge);
    let reports = install.run(
        &["huge.log"],
        r#"
        [[step]]
        wait_for_log_index = true
        log_line = 3
        [[step]]
        report = "distant.json"
        [[step]]
        command = "cursor.document-end"
        [[step]]
        report = "end.json"
        [[step]]
        command = "file.open-large"
        args = { path = "empty.log" }
        [[step]]
        report = "empty.json"
        [[step]]
        command = "file.open-large"
        args = { path = "one.log" }
        [[step]]
        report = "one.json"
        [[step]]
        command = "file.open-large"
        args = { path = "mixed.log" }
        [[step]]
        log_line = 3
        [[step]]
        report = "mixed.json"
        [[step]]
        command = "file.exit"
    "#,
    );
    for (name, line, total, text) in [
        ("distant", 3, 4, "distant line\nlast"),
        ("end", 4, 4, "last"),
        ("empty", 1, 1, ""),
        ("one", 1, 1, "one 💡"),
        ("mixed", 3, 3, "💡last"),
    ] {
        let report = reports.get(&format!("{name}.json"));
        assert_eq!(report["log_line"], line, "{name}");
        assert_eq!(report["log_lines"], total, "{name}");
        let i = report["active"].as_u64().unwrap() as usize;
        assert_eq!(report["tabs"][i]["text"], text);
        if name == "end" {
            assert_eq!(report["tabs"][i]["caret"], text.len());
        }
    }
}

#[test]
fn changed_log_can_be_refreshed_after_a_failed_retry() {
    let install = Install::new();
    let path = install.path("sample.log");
    fs::write(&path, "\u{feff}original").unwrap();
    let mut run = install.spawn(
        &[],
        r#"
        [[step]]
        command = "file.open-large"
        args = { path = "sample.log" }
        [[step]]
        report = "opened.json"
        [[step]]
        wait_for_file = "changed"
        [[step]]
        log_offset = 1
        [[step]]
        report = "stale.json"
        [[step]]
        wait_for_file = "deleted"
        [[step]]
        command = "file.reload"
        [[step]]
        report = "failed.json"
        [[step]]
        wait_for_file = "restored"
        [[step]]
        command = "file.reload"
        [[step]]
        report = "fresh.json"
        [[step]]
        command = "file.exit"
    "#,
    );
    run.wait_for("opened.json");
    fs::write(&path, "changed contents").unwrap();
    fs::write(install.path("changed"), "").unwrap();
    run.wait_for("stale.json");
    fs::remove_file(&path).unwrap();
    fs::write(install.path("deleted"), "").unwrap();
    run.wait_for("failed.json");
    fs::write(&path, b"fresh\xFF").unwrap();
    fs::write(install.path("restored"), "").unwrap();
    let reports = run.wait();
    for (name, expected) in [
        ("opened", "original"),
        ("stale", ""),
        ("failed", ""),
        ("fresh", "fresh�"),
    ] {
        let report = reports.get(&format!("{name}.json"));
        let initial = reports.get("opened.json");
        assert_eq!(report["active"], initial["active"]);
        assert_eq!(
            report["tabs"].as_array().unwrap().len(),
            initial["tabs"].as_array().unwrap().len()
        );
        let index = report["active"].as_u64().unwrap() as usize;
        assert_eq!(report["tabs"][index]["text"], expected);
        assert_eq!(report["log_notice"].is_string(), expected.is_empty());
    }
}

// Each portable installation still uses the same system clipboard.
static CLIPBOARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn log_find_copies_the_wrapped_selection_in_both_directions() {
    let _clipboard = CLIPBOARD.lock().unwrap_or_else(|err| err.into_inner());
    let install = Install::new();
    fs::write(
        install.path("search.log"),
        format!("한💡 first\r\n{}\n한💡 last", "x".repeat(200000)),
    )
    .unwrap();
    let run = install.run(
        &[],
        r#"
        [[step]]
        command = "file.open-large"
        args = { path = "search.log" }
        [[step]]
        command = "search.find-text"
        args = { text = "한💡", match-case = true, backward = true, wrap = true }
        [[step]]
        command = "edit.copy"
        [[step]]
        expect_clipboard = "한💡"
        [[step]]
        report = "last.json"
        [[step]]
        command = "search.find-next"
        [[step]]
        command = "edit.copy"
        [[step]]
        expect_clipboard = "한💡"
        [[step]]
        report = "first.json"
        [[step]]
        command = "search.find-text"
        args = { text = "한💡", match-case = true, backward = true, wrap = false }
        [[step]]
        report = "absent.json"
        [[step]]
        command = "file.exit"
    "#,
    );
    assert_eq!(run.get("last.json")["log_line"], 3);
    assert_eq!(run.get("first.json")["log_line"], 1);
    assert_eq!(
        run.get("absent.json")["log_notice"],
        birchpad_i18n::t!("large-file.no-match")
    );
}

#[test]
fn log_find_all_navigates_beyond_two_gibibytes() {
    let _clipboard = CLIPBOARD.lock().unwrap_or_else(|err| err.into_inner());
    use std::io::{Seek, SeekFrom, Write};
    let install = Install::new();
    let mut file = fs::File::create(install.path("results.log")).unwrap();
    file.write_all(b"foo foo\r\n").unwrap();
    file.seek(SeekFrom::Start((2 << 30) + 17)).unwrap();
    file.write_all(b"foo end").unwrap();
    drop(file);
    let run = install.run(
        &["results.log"],
        r#"
        [[step]]
        find_all = "foo"
        [[step]]
        command = "search.next-result"
        [[step]]
        command = "search.next-result"
        [[step]]
        command = "edit.copy"
        [[step]]
        expect_clipboard = "foo"
        [[step]]
        report = "far.json"
        [[step]]
        command = "search.previous-result"
        [[step]]
        report = "back.json"
        [[step]]
        command = "file.exit"
    "#,
    );
    let far = run.get("far.json");
    let index = far["active"].as_u64().unwrap() as usize;
    assert_eq!(far["tabs"][index]["name"], "results.log");
    assert_eq!(far["log_line"], 2);
    assert_eq!(far["tabs"][index]["text"], "foo end");
    assert!(far["results"][0].as_str().unwrap().contains("3 hits"));
    assert_eq!(far["results"].as_array().unwrap().len(), 4);
    assert_eq!(run.get("back.json")["log_line"], 1);
}

#[test]
fn quick_print_rejects_a_log_and_exits_without_a_quit_command() {
    let install = Install::new();
    fs::File::create(install.path("large.log"))
        .unwrap()
        .set_len(birchpad_io::MAX_FILE_SIZE + 1)
        .unwrap();
    install.run(&["-multiInst", "-quickPrint", "large.log"], "step = []");
    let stderr = fs::read_to_string(install.path("stderr.txt")).unwrap();
    assert!(stderr.contains("Whole-file printing"), "{stderr}");
}

#[test]
fn protected_log_opens_beside_unsaved_work() {
    let _clipboard = CLIPBOARD.lock().unwrap_or_else(|err| err.into_inner());
    let install = Install::new();
    fs::write(install.path("neighbor.txt"), "original").unwrap();
    fs::write(install.path("sample.log"), "sample needle").unwrap();
    let run = install.run(
        &["neighbor.txt"],
        r#"
        [[step]]
        command = "edit.select-all"
        [[step]]
        text = "edited"
        [[step]]
        command = "file.open-large"
        args = { path = "sample.log" }
        [[step]]
        report = "opened.json"
        [[step]]
        command = "edit.select-all"
        [[step]]
        command = "edit.copy"
        [[step]]
        expect_clipboard = "sample needle"
        [[step]]
        command = "edit.cut"
        [[step]]
        command = "edit.paste"
        [[step]]
        text = "z"
        [[step]]
        command = "file.save"
        [[step]]
        report = "protected.json"
        [[step]]
        command = "file.save-all"
        [[step]]
        command = "file.exit"
        "#,
    );
    let opened = run.get("opened.json");
    assert_eq!(opened["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(opened["active"], 1);
    let protected = run.get("protected.json");
    assert_eq!(protected["tabs"][1]["text"], "sample needle");
    assert_eq!(protected["tabs"][1]["modified"], false);
    assert_eq!(opened["tabs"][0]["text"], "edited");
    assert_eq!(opened["tabs"][0]["modified"], true);
    assert_eq!(opened["tabs"][1]["name"], "sample.log");
    assert!(opened["tabs"][1]["read_only"].is_string());
    assert_eq!(
        fs::read(install.path("sample.log")).unwrap(),
        b"sample needle"
    );
    assert_eq!(fs::read(install.path("neighbor.txt")).unwrap(), b"edited");
}

#[test]
fn a_utf16_file_with_crlf_saves_in_its_own_encoding() {
    let install = Install::new();
    let utf16 = |text: &str| {
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    };
    fs::write(install.path("wide.txt"), utf16("é\r\nb")).unwrap();
    let run = install.run(
        &["wide.txt"],
        r#"
        [[step]]
        keys = "down end"
        [[step]]
        text = "c\nd"
        [[step]]
        command = "file.save"
        [[step]]
        report = "report.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    assert_eq!(
        tabs(&run.get("report.json")),
        [tab("wide.txt", "é\r\nbc\r\nd", false)]
    );
    assert_eq!(
        fs::read(install.path("wide.txt")).unwrap(),
        utf16("é\r\nbc\r\nd")
    );
}

/// The rows of a report's search results.
fn results(report: &Value) -> Vec<String> {
    report["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn remove_one_search_and_escape_from_results() {
    let install = Install::new();
    fs::write(install.path("hits.txt"), "alpha\nbeta").unwrap();
    // Each search occupies three 20 px rows. Click Remove on the older
    // heading, then focus the surviving match before pressing Escape.
    let run = install.run(
        &["hits.txt"],
        r#"
        [[step]]
        find_all = "alpha"
        [[step]]
        find_all = "beta"
        [[step]]
        command = "search.close"
        [[step]]
        report = "both.json"
        [[step]]
        click_result = [30, 70]
        [[step]]
        report = "removed.json"
        [[step]]
        click_result = [80, 50]
        [[step]]
        keys = "escape"
        [[step]]
        report = "hidden.json"
        [[step]]
        click_result = [30, 10]
        [[step]]
        report = "hidden-click.json"
        [[step]]
        keys = "f7"
        [[step]]
        click_result = [-1, 10]
        [[step]]
        report = "reopened.json"
        [[step]]
        keys = "f4"
        [[step]]
        report = "opened.json"
        [[step]]
        command = "hex.editor"
        [[step]]
        click_result = [80, 50]
        [[step]]
        keys = "escape"
        [[step]]
        keys = "left"
        [[step]]
        report = "hex.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let both = results(&run.get("both.json"));
    assert_eq!(both.len(), 6);
    assert_eq!(both[2], "    Line 2: beta");
    assert_eq!(both[5], "    Line 1: alpha");
    let removed = run.get("removed.json");
    assert_eq!(removed["results_visible"], true);
    let hidden = run.get("hidden.json");
    assert_eq!(hidden["results_visible"], false);
    for report in [removed, hidden] {
        assert_eq!(results(&report), &both[..3]);
    }
    for (name, visible) in [("hidden-click.json", false), ("reopened.json", true)] {
        let (report, errors) = run.with_errors(name);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("click outside the results list"));
        assert_eq!(report["results_visible"], visible);
        assert_eq!(results(&report), &both[..3]);
        assert_eq!(report["tabs"][0]["text"], "alpha\nbeta");
    }
    assert_eq!(run.get("opened.json")["tabs"][0]["caret"], 10);
    let hex = run.get("hex.json");
    assert_eq!(hex["results_visible"], false);
    assert_eq!(hex["tabs"][0]["caret"], 9, "Left moves the hex caret");
}

#[test]
fn f4_reaches_each_match_beyond_the_first_preview() {
    let install = Install::with_settings("one-entry-per-line = false");
    fs::write(
        install.path("hits.txt"),
        format!("xx{}x", "a".repeat(19998)),
    )
    .unwrap();
    let run = install.run(
        &["hits.txt"],
        r#"
        [[step]]
        find_all = "x"
        [[step]]
        keys = "f4"
        [[step]]
        report = "first.json"
        [[step]]
        keys = "f4"
        [[step]]
        report = "second.json"
        [[step]]
        keys = "f4"
        [[step]]
        report = "last.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    for (report, caret) in [("first.json", 1), ("second.json", 2), ("last.json", 20001)] {
        let opened = run.get(report);
        assert_eq!(opened["tabs"][0]["caret"], caret, "{report}");
        assert_eq!(results(&opened).len(), 5);
    }
}

#[test]
fn wide_result_is_scrollable_and_opens_at_its_source_offset() {
    let install = Install::new();
    fs::write(install.path("log.txt"), format!("{}hit", "x".repeat(2000))).unwrap();
    let run = install.run(
        &["log.txt"],
        r#"
        [[step]]
        find_all = "hit"
        [[step]]
        keys = "f4"
        [[step]]
        report = "opened.json"
        [[step]]
        command = "file.exit"
    "#,
    );
    let opened = run.get("opened.json");
    assert_eq!(opened["tabs"][0]["caret"], 2003);
    assert!(opened["result_width"].as_f64().unwrap() > 0.);
}

#[test]
fn current_document_search_returns_to_the_window_before_completion() {
    let install = Install::new();
    fs::write(install.path("log.txt"), "xx hit\r\nhit hit").unwrap();
    let run = install.run(
        &["log.txt"],
        r#"
        [[step]]
        find_all = "hit"
        report = "submitted.json"
        [[step]]
        keys = "f4"
        [[step]]
        report = "opened.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let submitted = run.get("submitted.json");
    assert_eq!(submitted["status"], "Find All: …");
    assert!(
        !results(&submitted)
            .iter()
            .any(|row| row.contains("Line 1:"))
    );
    let opened = run.get("opened.json");
    assert_eq!(opened["status"], "Find All: 3 hits");
    assert_eq!(
        &results(&opened)[2..],
        ["    Line 1: xx hit", "    Line 2: hit hit"]
    );
    assert_eq!(opened["tabs"][0]["caret"], 6);
}

#[test]
fn find_and_replace_in_files() {
    let install = Install::new();
    let src = install.path("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "red apple\nred\n").unwrap();
    fs::write(src.join("b.md"), "red").unwrap();
    fs::write(src.join("c.txt"), "blue").unwrap();
    let run = install.run(
        &[],
        r#"
        [[step]]
        files = { pattern = "red", folder = "src", filters = "*.txt" }
        [[step]]
        report = "found.json"
        [[step]]
        files = { pattern = "red", folder = "src", filters = "*.txt", replace = "green" }
        [[step]]
        report = "replaced.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let found = results(&run.get("found.json"));
    assert!(
        found
            .iter()
            .any(|row| row.contains("a.txt") && row.contains("(2)")),
        "{found:?}"
    );
    assert!(
        !found.iter().any(|row| row.contains("b.md")),
        "filtered out"
    );
    assert!(!found.iter().any(|row| row.contains("c.txt")), "no hit");
    run.get("replaced.json");
    assert_eq!(
        fs::read_to_string(src.join("a.txt")).unwrap(),
        "green apple\ngreen\n"
    );
    assert_eq!(fs::read_to_string(src.join("b.md")).unwrap(), "red");
    assert_eq!(fs::read_to_string(src.join("c.txt")).unwrap(), "blue");
}

#[test]
fn a_recorded_macro_plays_back() {
    let install = Install::new();
    let run = install.run(
        &[],
        r#"
        [[step]]
        command = "macro.start-recording"
        [[step]]
        text = "ab"
        [[step]]
        command = "macro.stop-recording"
        [[step]]
        command = "macro.playback"
        [[step]]
        command = "macro.playback"
        [[step]]
        report = "played.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let played = run.get("played.json");
    assert_eq!(tabs(&played), [tab("new 1", "ababab", true)]);
    assert_eq!(played["tabs"][0]["caret"], 6);
}

#[test]
fn a_second_launch_hands_its_files_to_the_first() {
    let install = Install::new();
    fs::write(install.path("a.txt"), "alpha").unwrap();
    fs::write(install.path("b.txt"), "beta").unwrap();
    let mut first = install.spawn(
        &["a.txt"],
        r#"
        [[step]]
        report = "ready.json"
        [[step]]
        wait = 4000
        [[step]]
        report = "handed.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    first.wait_for("ready.json");
    // The second launch hands b.txt over and quits, without a window of its own.
    let second = Command::new(&install.exe)
        .arg("b.txt")
        .current_dir(install.dir.path())
        .status()
        .unwrap();
    assert!(second.success());
    let reports = first.wait();
    assert_eq!(
        tabs(&reports.get("handed.json")),
        [tab("a.txt", "alpha", false), tab("b.txt", "beta", false)]
    );
}

// The real LaunchServices document-open event, not an argv or synthetic callback test.
// The bundle has its own unique identifier and portable data; no file associations change.
#[cfg(target_os = "macos")]
#[test]
fn macos_open_with_opens_files_on_cold_and_warm_launches() {
    for remember in [true, false] {
        let install = Install::with_settings(&format!("[session]\nremember = {remember}\n"));
        let bundle = install.path("BirchpadFinderTest.app");
        let contents = bundle.join("Contents");
        let macos = contents.join("MacOS");
        fs::create_dir_all(&macos).unwrap();
        let executable = macos.join("birchpad");
        fs::copy(&install.exe, &executable).unwrap();
        // Keep the signed bundle immutable; the portable settings seeded by the CLI are
        // also the settings directory for the LaunchServices launch.
        let settings = format!(
            "-settingsDir={}",
            install.path(birchpad_config::PORTABLE_DATA_DIR).display()
        );
        let identifier = format!(
            "io.github.securitytrip.birchpad.finder-test.{}",
            install
                .dir
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .trim_start_matches('.')
        );
        let plist = include_str!("../../../packaging/macos/Info.plist")
            .replace("io.github.securitytrip.birchpad", &identifier)
            .replace("@VERSION@", env!("CARGO_PKG_VERSION"));
        fs::write(contents.join("Info.plist"), plist).unwrap();
        assert!(
            Command::new("codesign")
                .args(["--force", "--sign", "-"])
                .arg(&bundle)
                .status()
                .unwrap()
                .success()
        );

        let cold = install.path("лог с пробелом #%.txt");
        let second = install.path("second.txt");
        let warm = install.path("warm.txt");
        let forced = install.path("forced #%.txt");
        let forced_second = install.path("forced-second.txt");
        fs::write(&forced, "forced").unwrap();
        fs::write(&forced_second, "forced second").unwrap();
        fs::write(install.path("restored.txt"), "restored").unwrap();
        fs::write(&cold, "cold").unwrap();
        fs::write(&second, "second").unwrap();
        fs::write(&warm, "warm").unwrap();
        // Seed the previous session via the ordinary CLI path.
        install.run(
            &["restored.txt"],
            r#"
            [[step]]
            command = "file.exit"
        "#,
        );
        let script_path = install.path("finder.toml");
        fs::write(
            &script_path,
            r#"
            [[step]]
            wait = 1500
            [[step]]
            report = "cold.json"
            [[step]]
            wait_for_file = "warm-sent"
            [[step]]
            wait = 1500
            [[step]]
            report = "warm.json"
            [[step]]
            wait_for_file = "repeat-sent"
            [[step]]
            wait = 1500
            [[step]]
            report = "repeat.json"
            [[step]]
            wait_for_file = "forced-sent"
            [[step]]
            wait = 1500
            [[step]]
            report = "forced.json"
            [[step]]
            command = "file.exit"
        "#,
        )
        .unwrap();
        let log = install.path("finder-stderr.txt");
        let child = Command::new("open")
            .args(["-W", "-n", "-a"])
            .arg(&bundle)
            .arg("--env")
            .arg(format!("BIRCHPAD_E2E_SCRIPT={}", script_path.display()))
            .args(["--stdout", "/dev/null", "--stderr"])
            .arg(&log)
            .arg(&cold)
            .arg(&second)
            .arg("--args")
            .arg(&settings)
            .spawn()
            .unwrap();
        let mut run = Running {
            child,
            log,
            dir: install.dir.path().to_owned(),
            started: Instant::now(),
        };
        run.wait_for("cold.json");
        let sent = Command::new("open")
            .arg("-a")
            .arg(&bundle)
            .arg(&warm)
            .status()
            .unwrap();
        fs::write(install.path("warm-sent"), "").unwrap();
        run.wait_for("warm.json");
        let repeated = Command::new("open")
            .arg("-a")
            .arg(&bundle)
            .arg(&cold)
            .status()
            .unwrap();
        fs::write(install.path("repeat-sent"), "").unwrap();
        run.wait_for("repeat.json");

        // -n forces a second process; unlike the warm event above, it must pass through IPC.
        // If the second process opens a workspace of its own, this script leaves a report.
        let unexpected = install.path("secondary.toml");
        fs::write(
            &unexpected,
            r#"
            [[step]]
            report = "unexpected-secondary.json"
            [[step]]
            command = "file.exit"
            "#,
        )
        .unwrap();
        let secondary_log = install.path("secondary-stderr.txt");
        let secondary = Command::new("open")
            .args(["-W", "-n", "-a"])
            .arg(&bundle)
            .arg("--env")
            .arg(format!("BIRCHPAD_E2E_SCRIPT={}", unexpected.display()))
            .args(["--stdout", "/dev/null", "--stderr"])
            .arg(&secondary_log)
            .arg(&forced)
            .arg(&forced_second)
            .arg("--args")
            .arg(&settings)
            .spawn()
            .unwrap();
        Running {
            child: secondary,
            log: secondary_log,
            dir: install.dir.path().to_owned(),
            started: Instant::now(),
        }
        .wait();
        assert!(!install.path("unexpected-secondary.json").exists());
        fs::write(install.path("forced-sent"), "").unwrap();
        let reports = run.wait();
        assert!(sent.success() && repeated.success());
        let cold_report = reports.get("cold.json");
        let cold_tabs = tabs(&cold_report);
        if remember {
            assert!(cold_tabs.contains(&tab("restored.txt", "restored", false)));
        } else {
            assert!(!cold_tabs.iter().any(|(name, _, _)| name == "restored.txt"));
        }
        assert!(cold_tabs.contains(&tab("лог с пробелом #%.txt", "cold", false)));
        assert!(cold_tabs.contains(&tab("second.txt", "second", false)));
        let warm_report = reports.get("warm.json");
        let warm_tabs = tabs(&warm_report);
        assert!(warm_tabs.contains(&tab("warm.txt", "warm", false)));
        let repeat_report = reports.get("repeat.json");
        let repeat_tabs = tabs(&repeat_report);
        assert_eq!(warm_tabs, repeat_tabs);
        assert_eq!(
            repeat_tabs
                .iter()
                .filter(|(name, _, _)| name == "лог с пробелом #%.txt")
                .count(),
            1
        );
        assert!(cold_tabs.iter().all(|tab| warm_tabs.contains(tab)));
        assert_eq!(
            repeat_report["active"]
                .as_u64()
                .map(|i| repeat_tabs[i as usize].0.as_str()),
            Some("лог с пробелом #%.txt")
        );
        let forced_tabs = tabs(&reports.get("forced.json"));
        assert_eq!(forced_tabs.len(), repeat_tabs.len() + 2);
        assert!(repeat_tabs.iter().all(|tab| forced_tabs.contains(tab)));
        assert_eq!(
            forced_tabs
                .iter()
                .filter(|row| **row == tab("forced #%.txt", "forced", false))
                .count(),
            1
        );
        assert_eq!(
            forced_tabs
                .iter()
                .filter(|row| **row == tab("forced-second.txt", "forced second", false))
                .count(),
            1
        );

        if remember {
            // Capture the actual IPC requests as well: tab deduplication must not hide
            // duplicate handoffs. The stub owns a distinct settings directory/socket.
            let capture = install.path("ipc-capture");
            fs::create_dir_all(&capture).unwrap();
            fs::copy(
                install
                    .path(birchpad_config::PORTABLE_DATA_DIR)
                    .join("settings.toml"),
                capture.join("settings.toml"),
            )
            .unwrap();
            let address = birchpad_cli::Address::for_installation(&capture);
            let birchpad_cli::Instance::Primary(server) =
                birchpad_cli::start(&address, &birchpad_cli::CommandLine::default())
            else {
                panic!("could not listen on the isolated IPC capture socket");
            };
            let (send, receive) = std::sync::mpsc::channel();
            server.serve(move |request| {
                let _ = send.send(request);
            });
            let capture_log = install.path("capture-stderr.txt");
            let child = Command::new("open")
                .args(["-W", "-n", "-a"])
                .arg(&bundle)
                .arg("--env")
                .arg(format!("BIRCHPAD_E2E_SCRIPT={}", unexpected.display()))
                .args(["--stdout", "/dev/null", "--stderr"])
                .arg(&capture_log)
                .arg(&forced)
                .arg(&forced_second)
                .arg("--args")
                .arg(format!("-settingsDir={}", capture.display()))
                .spawn()
                .unwrap();
            Running {
                child,
                log: capture_log,
                dir: install.dir.path().to_owned(),
                started: Instant::now(),
            }
            .wait();
            assert!(!install.path("unexpected-secondary.json").exists());
            let mut delivered = Vec::new();
            while let Ok(request) = receive.recv_timeout(Duration::from_millis(500)) {
                delivered.extend(
                    request
                        .files
                        .into_iter()
                        .map(|file| file.canonicalize().unwrap()),
                );
            }
            assert_eq!(
                delivered,
                [
                    forced.canonicalize().unwrap(),
                    forced_second.canonicalize().unwrap()
                ]
            );
        }
    }
}

#[test]
fn unsaved_text_comes_back_after_the_process_is_killed() {
    let install = Install::with_settings("[session]\nbackup-interval-seconds = 1\n");
    let mut first = install.spawn(
        &[],
        r#"
        [[step]]
        text = "draft before the crash"
        [[step]]
        wait = 3000
        [[step]]
        report = "typed.json"
        [[step]]
        wait = 60000
        "#,
    );
    let typed = first.wait_for("typed.json");
    assert_eq!(
        tabs(&typed.get("typed.json")),
        [tab("new 1", "draft before the crash", true)]
    );
    first.kill();
    let second = install.run(
        &[],
        r#"
        [[step]]
        report = "restored.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    assert_eq!(
        tabs(&second.get("restored.json")),
        [tab("new 1", "draft before the crash", true)]
    );
}

#[test]
fn a_plugin_is_installed_and_run() {
    let install = Install::new();
    let folder = install.path("downloads").join("probe");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("plugin.toml"),
        "id = \"probe\"\nname = \"Probe\"\nversion = \"1.0\"\napi = \"0.2\"\n",
    )
    .unwrap();
    let wasm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin/tests/fixtures/probe.wasm");
    fs::copy(wasm, folder.join("plugin.wasm")).unwrap();
    let manifest = install.literal("downloads/probe/plugin.toml");
    let run = install.run(
        &[],
        &format!(
            r#"
            [[step]]
            command = "plugin.install"
            args = {{ path = {manifest} }}
            [[step]]
            wait = 3000
            [[step]]
            text = "one two"
            [[step]]
            command = "edit.select-all"
            [[step]]
            command = "plugin.run"
            args = {{ plugin = "probe", command = "upper" }}
            [[step]]
            report = "ran.json"
            [[step]]
            command = "file.exit"
            "#
        ),
    );
    assert_eq!(tabs(&run.get("ran.json")), [tab("new 1", "ONE TWO", true)]);
}

#[test]
fn a_document_is_exported_to_html() {
    let install = Install::new();
    fs::write(install.path("main.rs"), "fn main() {}\n").unwrap();
    let out = install.literal("main.html");
    let run = install.run(
        &["main.rs"],
        &format!(
            r#"
            [[step]]
            command = "file.export-html"
            args = {{ path = {out} }}
            [[step]]
            report = "exported.json"
            [[step]]
            command = "file.exit"
            "#
        ),
    );
    run.get("exported.json");
    let html = fs::read_to_string(install.path("main.html")).unwrap();
    assert!(html.contains("<html"), "{html}");
    assert!(html.contains("main"), "{html}");
}

#[test]
fn the_main_window_reopens_at_the_last_size() {
    let install =
        Install::with_settings("[misc]\nminimize-to-tray = false\nclose-to-tray = \"close\"\n");
    let first = install.run(
        &[],
        r#"
        [[step]]
        window_size = [720, 520]
        [[step]]
        report = "before.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let before = first.get("before.json");
    let stored = window_placement(&install);
    assert!(!stored.maximized);
    assert!(stored.width.abs_diff(720) <= 2, "{stored:?}");
    assert!(stored.height.abs_diff(520) <= 2, "{stored:?}");

    let after = install.run(&[], WINDOW_REPORT).get("reopened.json");
    assert_window_size_matches(&after, &before);

    // An unplugged monitor can leave those coordinates far outside every display. Keep the
    // custom dimensions while bringing the window back onto a connected screen.
    let path = install
        .path(birchpad_config::PORTABLE_DATA_DIR)
        .join("state.toml");
    let mut state = birchpad_config::UserState::load(&path);
    state.main_window = Some(birchpad_config::WindowPlacement {
        x: -100_000,
        y: -100_000,
        ..stored
    });
    state.save(&path).unwrap();
    let moved = install.run(&[], WINDOW_REPORT).get("reopened.json");
    assert_window_size_matches(&moved, &before);
    assert!(window_placement(&install).x > -100_000);
    assert!(window_placement(&install).y > -100_000);
}

#[cfg(windows)]
#[test]
fn the_main_window_reopens_maximized_on_windows() {
    let install =
        Install::with_settings("[misc]\nminimize-to-tray = false\nclose-to-tray = \"close\"\n");
    let first = install.run(
        &[],
        r#"
        [[step]]
        window_size = [720, 520]
        [[step]]
        maximize = true
        [[step]]
        report = "before.json"
        [[step]]
        command = "file.exit"
        "#,
    );
    let before = first.get("before.json");
    assert_eq!(before["maximized"], true);
    let stored = window_placement(&install);
    assert!(stored.maximized);

    // An explicit one-time position opens a normal window, without replacing the last
    // maximized state or the dimensions the OS uses on Restore.
    let positioned = install
        .run(&["-x40", "-y40"], WINDOW_REPORT)
        .get("reopened.json");
    assert_eq!(positioned["maximized"], false);
    assert_eq!(window_placement(&install), stored);

    let after = install.run(&[], WINDOW_REPORT).get("reopened.json");
    assert_eq!(after["maximized"], true);
    assert_window_size_matches(&after, &before);
}

const WINDOW_REPORT: &str = r#"
    [[step]]
    report = "reopened.json"
    [[step]]
    command = "file.exit"
"#;

fn window_placement(install: &Install) -> birchpad_config::WindowPlacement {
    let path = install
        .path(birchpad_config::PORTABLE_DATA_DIR)
        .join("state.toml");
    birchpad_config::UserState::load(&path)
        .main_window
        .expect("quit should save the main window")
}

fn assert_window_size_matches(actual: &Value, before: &Value) {
    for index in 0..2 {
        let got = actual["window_size"][index].as_f64().unwrap();
        let wanted = before["window_size"][index].as_f64().unwrap();
        assert!((got - wanted).abs() <= 2., "expected {wanted}, got {got}");
    }
}

#[test]
fn log_regex_rejects_unsafe_queries_then_recovers_and_wraps() {
    let _clipboard = CLIPBOARD.lock().unwrap_or_else(|err| err.into_inner());
    let install = Install::new();
    fs::write(
        install.path("regex.log"),
        format!("row1\r\n{}row9", "other\r\n".repeat(20000)),
    )
    .unwrap();
    let mut script = String::from("[[step]]\ncommand='file.open-large'\nargs={path='regex.log'}\n");
    let patterns = [
        r"(?=row)row",
        r"(row)\1",
        "^row",
        "r*",
        r"(?s).",
        r"(?i)row",
        r"[\r\n]",
        "a*",
    ];
    for (i, p) in patterns.iter().enumerate() {
        script.push_str(&format!(
            "[[step]]\nfind_all='{p}'\nlog_regex=true\n[[step]]\nreport='{i}.json'\n"
        ));
    }
    script.push_str(
        r#"
        [[step]]
        find_all = 'other'
        log_regex = true
        stop_results = true
        [[step]]
        report = "stop.json"
        [[step]]
        command = "search.find-text"
        args = { text = "(", mode = "regex", match-case = true }
        [[step]]
        report = "invalid.json"
        [[step]]
        command = "search.find-text"
        args = { text = "absent+", mode = "regex", match-case = true }
        [[step]]
        report = "none.json"
        [[step]]
        command = "search.find-text"
        args = { text = 'row\d', mode = "regex", match-case = true, backward = true, wrap = true }
        [[step]]
        command = "edit.copy"
        [[step]]
        expect_clipboard = "row9"
        [[step]]
        command = "search.find-next"
        [[step]]
        command = "edit.copy"
        [[step]]
        expect_clipboard = "row1"
        [[step]]
        find_all = 'row\d'
        log_regex = true
        [[step]]
        command = "search.next-result"
        [[step]]
        report = "good.json"
        [[step]]
        command = "file.exit"
    "#,
    );
    let run = install.run(&[], &script);
    for i in 0..patterns.len() {
        assert_eq!(
            run.get(&format!("{i}.json"))["log_notice"],
            birchpad_i18n::t!("large-file.regex-unsupported")
        );
    }
    assert!(
        run.get("stop.json")["results"][0]
            .as_str()
            .unwrap()
            .contains("stopped")
    );
    assert!(
        run.get("invalid.json")["log_notice"]
            .as_str()
            .unwrap()
            .contains("invalid regular expression")
    );
    assert_eq!(
        run.get("none.json")["log_notice"],
        birchpad_i18n::t!("large-file.no-match")
    );
    assert!(
        run.get("good.json")["results"][0]
            .as_str()
            .unwrap()
            .contains("2 hits")
    );
}
