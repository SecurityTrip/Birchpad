//! Signed local fixtures only. No real downloads or setup processes.

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use birchpad_update::hub::{
    CATALOG_URL, MAX_SETUP_BYTES, Prepared, Response, prepare, prepare_with,
};
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const FILE: &str = "birch-hub-0.1.0-windows-x64-setup.exe";
const REPO: &str = "https://github.com/SecurityTrip/birch-hub/releases";
const FALLBACK: &str =
    "https://github.com/SecurityTrip/birch-registry/releases/download/catalog/catalog.json";
const CDN: &str = "https://release-assets.githubusercontent.com/fixture";

fn public_key() -> String {
    STANDARD.encode(SigningKey::from_bytes(&[83; 32]).verifying_key().as_bytes())
}

fn signed(doc: &Value) -> Vec<u8> {
    let text = doc.to_string();
    let key = SigningKey::from_bytes(&[83; 32]);
    let signature = STANDARD.encode(key.sign(text.as_bytes()).to_bytes());
    serde_json::to_vec(&json!({
        "manifest": text,
        "signatures": [{"key":public_key(), "signature":signature}]
    }))
    .unwrap()
}

fn catalog(bytes: &[u8]) -> Value {
    json!({
        "schema":1, "product":"birch-registry","timestamp":100,"expires":200,
        "products":[{"id":"birch-hub","name":"Birch Hub","releases":[{
            "version":"0.1.0","channel":"stable","page":format!("{REPO}/tag/v0.1.0"),
            "installers":[{
                "kind":"setup","platform":"windows-x64","file":FILE,
                "url":format!("{REPO}/download/v0.1.0/{FILE}"),
                "size":bytes.len(),"sha256":birchpad_update::hex(&Sha256::digest(bytes))
            }]
        }]}]
    })
}

fn body(bytes: &[u8]) -> Response {
    Response::Body(Box::new(Cursor::new(bytes.to_vec())))
}

fn stage(dir: &Path, doc: &Value, bytes: &[u8]) -> Result<Prepared, String> {
    prepare_with(
        dir,
        &public_key(),
        &AtomicBool::new(false),
        |_, _| {},
        |url| {
            if url == CATALOG_URL {
                return Ok(body(&signed(doc)));
            }
            assert_eq!(url, format!("{REPO}/download/v0.1.0/{FILE}"));
            Ok(body(bytes))
        },
        || 150,
        None,
    )
}

#[test]
fn native_setup_refuses_unsupported_platforms_or_cancellation_before_side_effects() {
    let dir = tempfile::tempdir().unwrap();
    // Exercise the native entry points offline. On Windows x64 cancel before any I/O.
    let supported = cfg!(all(windows, target_arch = "x86_64"));
    let stop = AtomicBool::new(supported);
    let expected = if supported {
        "cancelled"
    } else {
        "unsupported Hub installer platform"
    };
    let result = prepare(dir.path(), "", "", &stop, |_, _| {
        panic!("unexpected download")
    });
    assert_eq!(result.err().as_deref(), Some(expected));
    assert!(!dir.path().join("hub-install").exists());

    let ready = stage(dir.path(), &catalog(b"x"), b"x").unwrap();
    let path = ready.path();
    assert_eq!(ready.launch(&stop).unwrap_err(), expected);
    assert!(!path.exists());

    let ready = stage(dir.path(), &catalog(b"x"), b"x").unwrap();
    let result = ready.launch_observed(
        &stop,
        || panic!("unexpected receipt"),
        || panic!("unexpected launch"),
    );
    assert_eq!(result.unwrap_err(), expected);
}

#[test]
fn verified_setup_is_staged_until_explicit_handoff_or_drop() {
    let dir = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let progress = RefCell::new(Vec::new());
    let bytes = b"test";
    let data = signed(&catalog(bytes));
    let ready = prepare_with(
        dir.path(),
        &public_key(),
        &stop,
        |done, total| progress.borrow_mut().push((done, total)),
        |url| match url {
            CATALOG_URL => Ok(body(&data)),
            CDN => Ok(body(bytes)),
            other => {
                assert_eq!(other, format!("{REPO}/download/v0.1.0/{FILE}"));
                Ok(Response::Redirect(CDN.into()))
            }
        },
        || 100,
        None,
    )
    .unwrap();
    assert_eq!(progress.into_inner(), [(0, 4), (4, 4)]);
    assert_eq!(ready.file_name(), FILE);
    let path = ready.path();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    ready
        .launch_with(
            &stop,
            || 199,
            |file| {
                assert_eq!(file, path);
                Ok(())
            },
        )
        .unwrap();
    assert!(!path.parent().unwrap().exists());
    let ready = stage(dir.path(), &catalog(bytes), bytes).unwrap();
    let staged = ready.path();
    drop(ready);
    assert!(!staged.exists());
}

#[test]
fn rejects_missing_misidentified_or_unsupported_releases_before_fetching_setup() {
    for (pointer, bad) in [
        ("/product", json!("birchpad")),
        ("/schema", json!(2)),
        ("/products", json!([])),
        ("/products/0/id", json!("birchpad")),
        ("/products/0/releases", json!([])),
        (
            "/products/0/releases/0/page",
            json!("https://example.org/page"),
        ),
        ("/products/0/releases/0/version", json!("0.0.9")),
        (
            "/products/0/releases/0/installers/0/platform",
            json!("windows-arm64"),
        ),
        ("/products/0/releases/0/installers/0/kind", json!("msi")),
        (
            "/products/0/releases/0/installers/0/url",
            json!(format!("https://example.org/{FILE}")),
        ),
        (
            "/products/0/releases/0/installers/0/file",
            json!("../other.exe"),
        ),
        (
            "/products/0/releases/0/installers/0/size",
            json!(MAX_SETUP_BYTES + 1),
        ),
        ("/products/0/releases/0/installers/0/size", json!(0)),
        ("/timestamp", json!(151)),
        ("/expires", json!(150)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut doc = catalog(b"x");
        *doc.pointer_mut(pointer).unwrap() = bad;
        let calls = Cell::new(0);
        let result = prepare_with(
            dir.path(),
            &public_key(),
            &AtomicBool::new(false),
            |_, _| {},
            |url| {
                assert_eq!(url, CATALOG_URL);
                calls.set(calls.get() + 1);
                Ok(body(&signed(&doc)))
            },
            || 150,
            None,
        );
        assert!(result.is_err(), "{pointer}");
        assert_eq!(calls.get(), 1);
    }
}

#[test]
fn refuses_ambiguous_or_missing_latest_setup_in_either_catalog_order() {
    for (version, expected) in [
        ("0.1.1", "no Windows x64 Hub Setup"),
        ("0.1.0+other", "ambiguous Hub version"),
    ] {
        let other = json!({
            "version": version, "channel": "stable",
            "page": format!("{REPO}/tag/v{version}"), "installers": []
        });
        for index in [0, 1] {
            let dir = tempfile::tempdir().unwrap();
            let mut doc = catalog(b"x");
            let releases = doc["products"][0]["releases"].as_array_mut().unwrap();
            releases.insert(index, other.clone());
            let result = stage(dir.path(), &doc, b"x");
            assert_eq!(result.err().as_deref(), Some(expected), "{version}");
        }
    }
}

#[test]
fn newest_stable_release_wins_and_withdrawal_cannot_be_replayed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let doc = catalog(b"x");
    let mut pending = doc.clone();
    pending["products"][0]["releases"].as_array_mut().unwrap().push(json!({
        "version":"1.0.0-beta.1","channel":"beta","page":"https://example.org/beta","installers":[]
    }));
    let ready = stage(dir, &pending, b"x").unwrap();
    let mut withdrawn = doc.clone();
    withdrawn["timestamp"] = json!(101);
    withdrawn["products"] = json!([]);
    assert!(stage(dir, &withdrawn, b"x").is_err());
    assert!(
        ready
            .launch_with(
                &AtomicBool::new(false),
                || 151,
                |_| panic!("withdrawn installer")
            )
            .is_err()
    );
    assert!(stage(dir, &pending, b"x").is_err());
    let mut restored = doc;
    restored["timestamp"] = json!(102);
    assert!(stage(dir, &restored, b"x").is_ok());
    fs::write(dir.join("hub-install/catalog.checkpoint"), b"{}").unwrap();
    assert!(stage(dir, &restored, b"x").is_err());
}

#[test]
fn handoff_rechecks_the_checkpoint_size_and_identity() {
    let dir = tempfile::tempdir().unwrap();
    let doc = catalog(b"x");
    let checkpoint = dir.path().join("hub-install/catalog.checkpoint");
    let stop = AtomicBool::new(false);
    let ready = stage(dir.path(), &doc, b"x").unwrap();
    let saved = fs::read(&checkpoint).unwrap();
    let mut padded = saved.clone();
    padded.resize(4096, b' ');
    fs::write(&checkpoint, &padded).unwrap();
    ready.launch_with(&stop, || 150, |_| Ok(())).unwrap();

    let refused = |ready: Prepared| {
        let path = ready.path();
        let result = ready.launch_with(&stop, || 150, |_| panic!("unexpected launch"));
        assert!(!path.exists());
        result.unwrap_err()
    };
    let ready = stage(dir.path(), &doc, b"x").unwrap();
    padded.push(b' ');
    fs::write(&checkpoint, padded).unwrap();
    assert_eq!(refused(ready), "invalid Hub checkpoint");

    fs::remove_file(&checkpoint).unwrap();
    let ready = stage(dir.path(), &doc, b"x").unwrap();
    fs::remove_file(&checkpoint).unwrap();
    assert_eq!(refused(ready), "missing Hub checkpoint");

    // A previously accepted, older checkpoint cannot authorize this handoff.
    let mut newer = doc.clone();
    newer["timestamp"] = json!(101);
    let ready = stage(dir.path(), &newer, b"x").unwrap();
    fs::write(&checkpoint, saved).unwrap();
    assert_eq!(refused(ready), "Hub catalog changed");
}

#[test]
fn bounded_streams_cancellation_and_reverification() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let doc = catalog(b"abc");
    for bad in [b"".as_slice(), b"ab", b"abd", b"abcd"] {
        assert!(stage(dir, &doc, bad).is_err());
    }
    for action in ["expiry", "modified", "cancelled", "missing", "directory"] {
        let setup = stage(dir, &doc, b"abc").unwrap();
        let path = setup.path();
        match action {
            "modified" => fs::write(&path, b"xyz").unwrap(),
            "missing" => fs::remove_file(&path).unwrap(),
            "directory" => {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }
            _ => {}
        }
        let result = setup.launch_with(
            &AtomicBool::new(action == "cancelled"),
            || if action == "expiry" { 200 } else { 150 },
            |_| panic!("unexpected Setup launch"),
        );
        assert!(result.is_err());
        assert!(!path.exists());
    }
    let stop = AtomicBool::new(true);
    let result = prepare_with(
        dir,
        &public_key(),
        &stop,
        |_, _| panic!(),
        |_| panic!("network before cancellation"),
        || 100,
        None,
    );
    assert!(result.is_err());
    stop.store(false, Ordering::Relaxed);
    let result = prepare_with(
        dir,
        &public_key(),
        &stop,
        |_, _| stop.store(true, Ordering::Relaxed),
        |url| {
            assert_eq!(url, CATALOG_URL);
            Ok(body(&signed(&doc)))
        },
        || 150,
        None,
    );
    assert!(result.is_err());
}

#[test]
fn only_allowed_redirects_and_registry_fallback_are_used() {
    for bad in [
        "http://github.com/file",
        "https://example.org/file",
        "https://github.com.invalid/file",
        "https://someone@github.com/file",
        "https://github.com:444/file",
        "https://github.com/file#fragment",
        CDN,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let calls = Cell::new(0);
        let result = prepare_with(
            dir.path(),
            &public_key(),
            &AtomicBool::new(false),
            |_, _| {},
            |url| {
                if url == CATALOG_URL {
                    return Ok(body(&signed(&catalog(b"x"))));
                }
                if calls.get() > 0 {
                    assert_eq!(url, CDN);
                }
                calls.set(calls.get() + 1);
                Ok(Response::Redirect(bad.to_owned()))
            },
            || 150,
            None,
        );
        assert!(result.is_err());
        assert_eq!(calls.get(), if bad == CDN { 6 } else { 1 });
    }
    for fallback in [
        FALLBACK,
        "https://github.com/Other/birch-registry/releases/download/catalog/catalog.json",
        "https://github.com/SecurityTrip/birch-registry/releases/download/../catalog.json",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let prepared = prepare_with(
            dir.path(),
            &public_key(),
            &AtomicBool::new(false),
            |_, _| {},
            |url| match url {
                CATALOG_URL => Ok(Response::Redirect("https://example.org/".to_owned())),
                FALLBACK => Ok(body(&signed(&catalog(b"x")))),
                other => {
                    assert_eq!(other, format!("{REPO}/download/v0.1.0/{FILE}"));
                    Ok(body(b"x"))
                }
            },
            || 150,
            Some(fallback),
        );
        assert_eq!(prepared.is_ok(), fallback == FALLBACK);
    }
}

#[test]
fn exact_catalog_limit_missing_keys_and_broken_signatures() {
    let dir = tempfile::tempdir().unwrap();
    for key in ["", "bad"] {
        assert!(
            prepare_with(
                dir.path(),
                key,
                &AtomicBool::new(false),
                |_, _| {},
                |_| panic!(),
                || 101,
                None
            )
            .is_err()
        );
    }
    for extra in [0, 1, 2] {
        let mut bytes = signed(&catalog(b"x"));
        if extra == 2 {
            let mut altered: Value = serde_json::from_slice(&bytes).unwrap();
            altered["signatures"][0]["signature"] = json!(STANDARD.encode([0_u8; 64]));
            bytes = serde_json::to_vec(&altered).unwrap();
        }
        bytes.resize(
            birch_feed::MAX_ENVELOPE_BYTES + usize::from(extra == 1),
            b' ',
        );
        let result = prepare_with(
            dir.path(),
            &public_key(),
            &AtomicBool::new(false),
            |_, _| {},
            |url| {
                if url == CATALOG_URL {
                    return Ok(body(&bytes));
                }
                assert_eq!(extra, 0);
                Ok(body(b"x"))
            },
            || 150,
            None,
        );
        assert_eq!(result.is_ok(), extra == 0);
    }
}
