use std::io::{BufRead, BufReader, Write as _};
use std::net::TcpListener;
use std::sync::Mutex;

use ed25519_dalek::SigningKey;
use sha2::Digest as _;

use birchpad_config::UpdateChannel;
use birchpad_config::UpdateMode;
use birchpad_config::UpdateSettings;
use birchpad_update::manifest::{PRODUCT, SCHEMA};
use birchpad_update::*;
use semver::Version;
use sha2::Sha256;
use std::time::Duration;

const NOW: u64 = 1_790_000_000;

/// Serves canned answers and records what was asked.
struct Fake {
    answer: Result<Vec<u8>, String>,
    requests: Mutex<Vec<String>>,
}

impl Fake {
    fn new(answer: Result<Vec<u8>, &str>) -> Self {
        Self {
            answer: answer.map_err(str::to_owned),
            requests: Mutex::default(),
        }
    }
}

impl Transport for Fake {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        self.requests.lock().unwrap().push(url.to_owned());
        self.answer.clone()
    }
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn package(version: &str) -> Package {
    Package {
        platform: "windows-x64".into(),
        file: format!("Birchpad-{version}-full.nupkg"),
        url: format!("https://example.com/{version}.nupkg"),
        size: 3,
        sha256: hex(&Sha256::digest(b"abc")),
        sha1: String::new(),
    }
}

fn release_manifest(versions: &[&str]) -> Manifest {
    Manifest {
        schema: SCHEMA,
        product: PRODUCT.into(),
        timestamp: NOW,
        expires: NOW + 86_400,
        releases: versions
            .iter()
            .map(|version| ManifestRelease {
                version: Version::parse(version).unwrap(),
                page: format!("https://example.com/{version}"),
                packages: vec![package(version)],
            })
            .collect(),
    }
}

fn signed(versions: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&manifest::sign(&release_manifest(versions), &[key()])).unwrap()
}

fn settings(mode: UpdateMode, channel: UpdateChannel) -> UpdateSettings {
    UpdateSettings {
        mode,
        channel,
        url: None,
        proxy: String::new(),
        statistics: true,
    }
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn run(
    settings: &UpdateSettings,
    current: &str,
    platform: Option<&str>,
    transport: &dyn Transport,
) -> Result<Checked, CheckError> {
    let keys = [key().verifying_key()];
    let request = CheckRequest {
        settings,
        current: &version(current),
        platform,
        keys: &keys,
        now: NOW,
        newest_seen: 0,
        statistics: None,
    };
    check(&request, transport)
}

#[test]
fn off_means_no_request_at_all() {
    let fake = Fake::new(Ok(signed(&["9.0.0"])));
    let off = settings(UpdateMode::Off, UpdateChannel::Nightly);
    assert_eq!(run(&off, "0.1.0", None, &fake), Err(CheckError::Disabled));
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn finds_newer_releases_on_the_channel_with_their_package() {
    let fake = Fake::new(Ok(signed(&[
        "0.3.0-nightly.20261005.7",
        "0.2.1-beta.2",
        "0.2.0",
    ])));
    let stable = settings(UpdateMode::Notify, UpdateChannel::Stable);
    let checked = run(&stable, "0.1.0", Some("windows-x64"), &fake).unwrap();
    assert_eq!(checked.timestamp, NOW);
    let Outcome::Available(release) = checked.outcome else {
        panic!("0.2.0 is newer than 0.1.0");
    };
    assert_eq!(release.version, version("0.2.0"));
    assert_eq!(release.package, Some(package("0.2.0")));
    let checked = run(&stable, "0.1.0", Some("windows-arm64"), &fake).unwrap();
    assert!(matches!(
        checked.outcome,
        Outcome::Available(Release { package: None, .. })
    ));

    assert_eq!(
        run(&stable, "0.2.0", None, &fake).unwrap().outcome,
        Outcome::UpToDate {
            newest: Some(version("0.2.0"))
        }
    );
    // A beta of the next version is newer than every stable release: no downgrade.
    assert!(matches!(
        run(&stable, "0.2.1-beta.1", None, &fake).unwrap().outcome,
        Outcome::UpToDate { .. }
    ));
    let nightly = settings(UpdateMode::Auto, UpdateChannel::Nightly);
    assert!(matches!(
        run(&nightly, "0.2.1-beta.1", None, &fake).unwrap().outcome,
        Outcome::Available(release) if release.version == version("0.3.0-nightly.20261005.7")
    ));
    assert_eq!(*fake.requests.lock().unwrap(), [DEFAULT_MANIFEST; 5]);
}

#[test]
fn the_universal_macos_package_is_selected_only_for_macos() {
    if cfg!(target_os = "macos") {
        assert_eq!(manifest::PLATFORM, Some("macos"));
    }
    let mut manifest = release_manifest(&["0.8.2"]);
    let file = "birchpad-0.8.2-macos-full.nupkg";
    let macos = Package {
        platform: "macos".into(),
        file: file.into(),
        url: format!("https://example.com/{file}"),
        ..package("0.8.2")
    };
    manifest.releases[0].packages.push(macos.clone());
    let fake = Fake::new(Ok(
        serde_json::to_vec(&manifest::sign(&manifest, &[key()])).unwrap()
    ));
    let stable = settings(UpdateMode::Auto, UpdateChannel::Stable);
    for (platform, expected) in [
        (Some("macos"), Some(macos)),
        (Some("windows-x64"), Some(package("0.8.2"))),
        (Some("macos-arm64"), None),
        (None, None),
    ] {
        let Outcome::Available(release) = run(&stable, "0.8.1", platform, &fake).unwrap().outcome
        else {
            panic!("the release should be offered");
        };
        assert_eq!(release.package, expected);
    }
    assert!(matches!(
        run(&stable, "0.8.2", Some("macos"), &fake).unwrap().outcome,
        Outcome::UpToDate { .. }
    ));
}

#[test]
fn mirrors_serve_the_same_signed_manifest() {
    let fake = Fake::new(Ok(signed(&["1.0.0"])));
    let mut mirror = settings(UpdateMode::Notify, UpdateChannel::Stable);
    mirror.url = Some(" http://mirror.local/birchpad-updates.json ".into());
    assert!(matches!(
        run(&mirror, "0.9.0", None, &fake).unwrap().outcome,
        Outcome::Available(_)
    ));
    assert_eq!(
        *fake.requests.lock().unwrap(),
        ["http://mirror.local/birchpad-updates.json"]
    );
}

#[test]
fn errors_name_the_manifest() {
    let on = settings(UpdateMode::Auto, UpdateChannel::Stable);
    let error = run(&on, "0.1.0", None, &Fake::new(Err("offline"))).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("cannot download {DEFAULT_MANIFEST}: offline")
    );
    let unsigned = br#"{"manifest": "{}", "signatures": []}"#.to_vec();
    let error = run(&on, "0.1.0", None, &Fake::new(Ok(unsigned))).unwrap_err();
    assert_eq!(
        error,
        CheckError::Manifest {
            url: DEFAULT_MANIFEST.into(),
            error: ManifestError::Untrusted
        }
    );
}

#[test]
fn packages_are_checked_against_the_manifest() {
    let dir = std::env::temp_dir().join(format!("birchpad-update-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("package.nupkg");
    std::fs::write(&path, b"abc").unwrap();
    assert_eq!(verify_package(&path, &package("1.0.0")), Ok(()));
    std::fs::write(&path, b"abd").unwrap();
    assert!(
        verify_package(&path, &package("1.0.0"))
            .unwrap_err()
            .contains("SHA-256")
    );
    std::fs::write(&path, b"abcd").unwrap();
    assert!(
        verify_package(&path, &package("1.0.0"))
            .unwrap_err()
            .contains("4 bytes")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Answers one request with `body`; returns the request's lines.
fn serve_once(body: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    serve_status(200, body)
}

/// Answers one request with `status` and `body`; returns the request's lines.
fn serve_status(status: u16, body: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        for line in BufReader::new(&stream).lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            request.push(line);
        }
        write!(
            stream,
            "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        // The client may hang up early on a body that is too large.
        stream.write_all(&body).ok();
        request
    });
    (format!("http://{address}"), server)
}

#[test]
fn https_transport_keeps_platform_trust_and_an_agent_local_provider() {
    use rustls::crypto::CryptoProvider;
    use ureq::tls::{RootCerts, TlsProvider};

    let default = CryptoProvider::get_default().cloned();
    let proxy = ureq::Proxy::new("http://proxy.example:8080").unwrap();
    let stall = Duration::from_secs(17);
    let agent = HttpTransport::build("Birchpad (test)", Some(proxy), stall).https_agent();
    let config = agent.config();
    let tls = config.tls_config();
    assert_eq!(tls.provider(), TlsProvider::Rustls);
    assert!(matches!(tls.root_certs(), RootCerts::PlatformVerifier));
    assert!(!tls.disable_verification());
    assert!(tls.use_sni());
    let crypto = tls.unversioned_rustls_crypto_provider().as_ref().unwrap();
    assert!(
        crypto
            .kx_groups
            .iter()
            .any(|group| group.name() == rustls::NamedGroup::X25519MLKEM768)
    );
    match (default.as_ref(), CryptoProvider::get_default()) {
        (None, None) => {}
        (Some(before), Some(after)) => assert!(std::sync::Arc::ptr_eq(before, after)),
        _ => panic!("creating the transport changed the process-wide provider"),
    }

    assert_eq!(config.proxy().unwrap().host(), "proxy.example");
    assert_eq!(config.timeout_per_read(), Some(stall));
    let timeouts = config.timeouts();
    assert_eq!(timeouts.connect, Some(Duration::from_secs(30)));
    assert_eq!(timeouts.recv_response, Some(Duration::from_secs(30)));
    assert_eq!(timeouts.recv_body, None);
}

#[test]
fn http_transport_reads_and_downloads() {
    let transport = HttpTransport::build("Birchpad/0.1.0 (test)", None, STALL);
    let (base, server) = serve_once(signed(&["1.0.0"]));
    let body = transport.get(&format!("{base}/manifest")).unwrap();
    assert!(manifest::verify(&body, &[key().verifying_key()], NOW, 0).is_ok());
    let request = server.join().unwrap();
    assert_eq!(request[0], "GET /manifest HTTP/1.1");
    assert!(
        request
            .iter()
            .any(|line| line.eq_ignore_ascii_case("user-agent: Birchpad/0.1.0 (test)"))
    );

    let dir = std::env::temp_dir().join(format!("birchpad-download-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("package.nupkg");
    let (base, server) = serve_once(vec![b'x'; 200_000]);
    let progress = Mutex::new(0);
    transport
        .download(&format!("{base}/p"), &path, 1_000_000, &|received| {
            *progress.lock().unwrap() = received;
        })
        .unwrap();
    server.join().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 200_000);
    assert_eq!(*progress.lock().unwrap(), 200_000);

    // Exactly as large as the limit, as a package is as large as its manifest says.
    let (base, server) = serve_once(vec![b'x'; 200_000]);
    transport
        .download(&format!("{base}/p"), &path, 200_000, &|_| {})
        .unwrap();
    server.join().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 200_000);

    for limit in [1_000, 199_999] {
        let (base, server) = serve_once(vec![b'x'; 200_000]);
        assert!(
            transport
                .download(&format!("{base}/p"), &path, limit, &|_| {})
                .is_err(),
            "over the limit of {limit}"
        );
        server.join().ok();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn manifests_up_to_the_limit_are_read_and_larger_ones_refused() {
    let transport = HttpTransport::build("Birchpad/0.1.0 (test)", None, STALL);
    let limit = MAX_MANIFEST_SIZE as usize;
    let (base, server) = serve_once(vec![b'{'; limit]);
    assert_eq!(transport.get(&format!("{base}/m")).unwrap().len(), limit);
    server.join().unwrap();
    let (base, server) = serve_once(vec![b'{'; limit + 1]);
    let error = transport.get(&format!("{base}/m")).unwrap_err();
    assert!(error.contains("larger than"), "{error}");
    server.join().ok();
    // Empty is a body too (the manifest check refuses it later).
    let (base, server) = serve_once(Vec::new());
    assert_eq!(transport.get(&format!("{base}/m")).unwrap(), b"");
    server.join().unwrap();
}

#[test]
fn http_errors_and_absent_servers_are_errors() {
    let transport = HttpTransport::new("Birchpad/0.1.0 (test)");
    let transport_without_proxy = HttpTransport::build("Birchpad/0.1.0 (test)", None, STALL);
    let (base, server) = serve_status(404, b"not here".to_vec());
    assert!(transport_without_proxy.get(&format!("{base}/m")).is_err());
    server.join().unwrap();
    // Nobody listens on a port that was just freed.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(
        transport_without_proxy
            .get(&format!("http://{address}/m"))
            .is_err()
    );
    drop(transport);
}

/// Answers one request with `size` bytes, sent in `chunks` pieces `pause` apart; after
/// `stop_after` pieces it holds the connection without sending more for `hold`.
fn serve_slowly(
    size: usize,
    chunks: usize,
    pause: Duration,
    stop_after: Option<(usize, Duration)>,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        for line in BufReader::new(&stream).lines() {
            if line.unwrap().is_empty() {
                break;
            }
        }
        write!(
            stream,
            "HTTP/1.1 200 OK
Content-Length: {size}
Connection: close

"
        )
        .unwrap();
        let piece = size / chunks;
        for sent in 0..chunks {
            if let Some((after, hold)) = stop_after
                && sent == after
            {
                std::thread::sleep(hold);
                return;
            }
            let len = if sent + 1 == chunks {
                size - piece * sent
            } else {
                piece
            };
            if stream.write_all(&vec![b'x'; len]).is_err() {
                return;
            }
            stream.flush().ok();
            std::thread::sleep(pause);
        }
    });
    (format!("http://{address}"), server)
}

#[test]
fn a_slow_but_steady_download_completes_and_a_stalled_one_fails() {
    let stall = Duration::from_secs(1);
    let transport = HttpTransport::build("Birchpad/0.1.0 (test)", None, stall);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("package.nupkg");

    // 30 pieces 100 ms apart: three seconds, three times the stall limit, each read in time.
    let (base, server) = serve_slowly(20_000, 30, Duration::from_millis(100), None);
    let reports = Mutex::new(Vec::new());
    transport
        .download(&format!("{base}/p"), &path, 20_000, &|received| {
            reports.lock().unwrap().push(received);
        })
        .unwrap();
    server.join().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 20_000);
    let reports = reports.into_inner().unwrap();
    assert!(reports.len() >= 10, "the progress moves: {reports:?}");
    assert!(reports.is_sorted());
    assert_eq!(reports.last(), Some(&20_000));

    // A piece just inside the limit still counts as arriving.
    let (base, server) = serve_slowly(4_000, 3, Duration::from_millis(800), None);
    transport
        .download(&format!("{base}/p"), &path, 4_000, &|_| {})
        .unwrap();
    server.join().unwrap();

    // Half sent, then nothing for longer than the limit: stalled, well before the server
    // gives up.
    let hold = Duration::from_secs(3);
    let (base, server) = serve_slowly(20_000, 20, Duration::ZERO, Some((10, hold)));
    let started = std::time::Instant::now();
    let error = transport
        .download(&format!("{base}/p"), &path, 20_000, &|_| {})
        .unwrap_err();
    assert!(started.elapsed() < hold, "{:?}", started.elapsed());
    assert_eq!(error, "the download stalled: nothing arrived in 1 s");
    // Not waited for: it only sleeps out its hold.
    drop(server);

    // The same for a manifest.
    let (base, server) = serve_slowly(1_000, 2, Duration::ZERO, Some((1, hold)));
    let error = transport.get(&format!("{base}/m")).unwrap_err();
    assert!(error.contains("stalled"), "{error}");
    drop(server);
}

/// A transport that answers with the same bytes, downloading the default way.
struct Fixed(Vec<u8>);

impl Transport for Fixed {
    fn get(&self, _url: &str) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

#[test]
fn the_default_download_keeps_to_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p");
    let transport = Fixed(b"12345".to_vec());
    let received = Mutex::new(0);
    transport
        .download("u", &path, 5, &|bytes| *received.lock().unwrap() = bytes)
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"12345");
    assert_eq!(*received.lock().unwrap(), 5);
    let error = transport.download("u", &path, 4, &|_| {}).unwrap_err();
    assert_eq!(error, "larger than 4 bytes");
    // A folder that does not exist cannot be written to.
    let nowhere = dir.path().join("missing").join("p");
    assert!(transport.download("u", &nowhere, 5, &|_| {}).is_err());
}

#[test]
fn proxies_as_written_or_from_the_environment() {
    for proxy in [
        "http://proxy.example.com:8080",
        "proxy.example.com:8080",
        "socks5://127.0.0.1:1080",
        "https://user:secret@proxy:443",
    ] {
        assert!(
            matches!(birchpad_update::proxy(proxy), Ok(Some(_))),
            "{proxy}"
        );
        assert!(HttpTransport::with_proxy("Birchpad/0.1.0 (test)", proxy).is_ok());
    }
    // Empty is the environment's (or nothing), never an error.
    assert!(proxy("").is_ok());
    assert!(proxy("   ").is_ok());
    for wrong in ["ftp://proxy:21", "not a proxy", "http://", "://x"] {
        let error = proxy(wrong).unwrap_err();
        assert!(error.contains(wrong.trim()), "{wrong}: {error}");
        assert!(HttpTransport::with_proxy("Birchpad/0.1.0 (test)", wrong).is_err());
    }
}

/// Answers one request after another with `(status, extra headers, body)`; returns each
/// request's lines.
fn serve_answers(
    answers: Vec<(u16, &'static str, Vec<u8>)>,
) -> (String, std::thread::JoinHandle<Vec<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, headers, body) in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            for line in BufReader::new(&stream).lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                request.push(line);
            }
            write!(
                stream,
                "HTTP/1.1 {status} Status\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).ok();
            requests.push(request);
        }
        requests
    });
    (format!("http://{address}"), server)
}

fn range_of(request: &[String]) -> Option<&str> {
    request.iter().find_map(|line| {
        line.strip_prefix("Range: ")
            .or(line.strip_prefix("range: "))
    })
}

#[test]
fn an_http_download_goes_on_where_it_stopped() {
    let transport = HttpTransport::build("Birchpad/0.1.0 (test)", None, STALL);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("package.zip.part");

    // Half there, the server sends the rest.
    std::fs::write(&path, vec![b'a'; 1000]).unwrap();
    let (base, server) = serve_answers(vec![(
        206,
        "Content-Range: bytes 1000-1999/2000\r\n",
        vec![b'b'; 1000],
    )]);
    let progress = Mutex::new(Vec::new());
    transport
        .download_resuming(&format!("{base}/p"), &path, 2000, &|received| {
            progress.lock().unwrap().push(received);
        })
        .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(range_of(&requests[0]), Some("bytes=1000-"));
    let file = std::fs::read(&path).unwrap();
    assert_eq!(file.len(), 2000);
    assert!(file[..1000].iter().all(|&byte| byte == b'a'));
    assert!(file[1000..].iter().all(|&byte| byte == b'b'));
    let progress = progress.into_inner().unwrap();
    assert!(
        progress.iter().all(|&received| received >= 1000),
        "{progress:?}"
    );
    assert_eq!(progress.last(), Some(&2000));
}

#[test]
fn resuming_never_writes_past_the_manifest_size() {
    let transport = HttpTransport::build("Birchpad/test", None, STALL);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("package.zip.part");
    std::fs::write(&path, b"ab").unwrap();
    let (base, server) = serve_answers(vec![(
        206,
        "Content-Range: bytes 2-4/5\r\n",
        b"cde".to_vec(),
    )]);
    let error = transport
        .download_resuming(&format!("{base}/p"), &path, 4, &|n| assert!(n <= 4))
        .unwrap_err();
    assert_eq!(error, "larger than 4 bytes");
    assert_eq!(std::fs::read(path).unwrap(), b"abcd");
    server.join().unwrap();
}

#[test]
fn an_http_download_starts_over_when_the_server_does_not_go_on() {
    let transport = HttpTransport::build("Birchpad/0.1.0 (test)", None, STALL);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("package.zip.part");

    // The range is not heard: the whole file, written over what was there.
    std::fs::write(&path, vec![b'a'; 1000]).unwrap();
    let (base, server) = serve_answers(vec![(200, "", vec![b'c'; 2000])]);
    transport
        .download_resuming(&format!("{base}/p"), &path, 2000, &|_| {})
        .unwrap();
    server.join().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), vec![b'c'; 2000]);

    // The range is refused: asked again for the whole file, with no range.
    std::fs::write(&path, vec![b'a'; 1000]).unwrap();
    let (base, server) = serve_answers(vec![(416, "", Vec::new()), (200, "", vec![b'd'; 2000])]);
    transport
        .download_resuming(&format!("{base}/p"), &path, 2000, &|_| {})
        .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(range_of(&requests[0]), Some("bytes=1000-"));
    assert_eq!(range_of(&requests[1]), None);
    assert_eq!(std::fs::read(&path).unwrap(), vec![b'd'; 2000]);

    // Larger than the package can be: thrown away and downloaded again.
    std::fs::write(&path, vec![b'a'; 3000]).unwrap();
    let (base, server) = serve_answers(vec![(200, "", vec![b'e'; 2000])]);
    transport
        .download_resuming(&format!("{base}/p"), &path, 2000, &|_| {})
        .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(range_of(&requests[0]), None);
    assert_eq!(std::fs::read(&path).unwrap(), vec![b'e'; 2000]);
}

#[test]
fn an_http_download_with_nothing_or_everything_there_asks_no_range() {
    let transport = HttpTransport::build("Birchpad/0.1.0 (test)", None, STALL);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("package.zip.part");

    // Nothing there yet: an ordinary download.
    let (base, server) = serve_answers(vec![(200, "", vec![b'f'; 2000])]);
    transport
        .download_resuming(&format!("{base}/p"), &path, 2000, &|_| {})
        .unwrap();
    let requests = server.join().unwrap();
    assert_eq!(range_of(&requests[0]), None);
    assert_eq!(std::fs::read(&path).unwrap(), vec![b'f'; 2000]);

    // All of it there: nobody is asked (nobody listens), and the progress is full.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let progress = Mutex::new(0);
    transport
        .download_resuming(&format!("http://{address}/p"), &path, 2000, &|received| {
            *progress.lock().unwrap() = received;
        })
        .unwrap();
    assert_eq!(*progress.lock().unwrap(), 2000);
    assert_eq!(std::fs::read(&path).unwrap(), vec![b'f'; 2000]);

    // A rest that goes past the limit is refused.
    std::fs::write(&path, vec![b'a'; 1000]).unwrap();
    let (base, server) = serve_answers(vec![(
        206,
        "Content-Range: bytes 1000-2999/3000\r\n",
        vec![b'b'; 2000],
    )]);
    assert!(
        transport
            .download_resuming(&format!("{base}/p"), &path, 2000, &|_| {})
            .is_err()
    );
    server.join().ok();
}

/// A request a server read: its lines, then its body.
type Posted = (Vec<String>, Vec<u8>);

/// Answers one request after another with `(status, extra headers, body)`, reading each
/// request's body too; returns what was asked.
fn serve_posts(
    answers: Vec<(u16, String, Vec<u8>)>,
) -> (String, std::thread::JoinHandle<Vec<Posted>>) {
    use std::io::Read as _;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for (status, headers, body) in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim_end().to_owned();
                if line.is_empty() {
                    break;
                }
                lines.push(line);
            }
            let length = lines
                .iter()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status} Status\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).ok();
            requests.push((lines, sent));
        }
        requests
    });
    (format!("http://{address}"), server)
}

fn header<'a>(lines: &'a [String], name: &str) -> Option<&'a str> {
    lines.iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

#[test]
fn http_transport_posts_json_and_reads_the_answer() {
    let transport = HttpTransport::build("Birchpad/0.8.0 (test)", None, STALL);
    let (base, server) = serve_posts(vec![(200, String::new(), signed(&["1.0.0"]))]);
    let body = br#"{"installId":"0b3c6f1e-6a1f-4c4e-9a59-3c1f7f0d2a11"}"#;
    let answer = transport
        .post_json(&format!("{base}/v1/updates/check"), body)
        .unwrap();
    assert_eq!(answer, signed(&["1.0.0"]));
    let requests = server.join().unwrap();
    let (lines, sent) = &requests[0];
    assert_eq!(lines[0], "POST /v1/updates/check HTTP/1.1");
    assert_eq!(header(lines, "content-type"), Some("application/json"));
    assert_eq!(header(lines, "accept"), Some("application/json"));
    assert_eq!(header(lines, "user-agent"), Some("Birchpad/0.8.0 (test)"));
    assert_eq!(sent, body);

    // `{}` is a body too.
    let (base, server) = serve_posts(vec![(200, String::new(), b"x".to_vec())]);
    assert_eq!(transport.post_json(&base, b"{}").unwrap(), b"x");
    assert_eq!(server.join().unwrap()[0].1, b"{}");
}

#[test]
fn http_posts_answered_other_than_200_are_errors() {
    let transport = HttpTransport::build("Birchpad/0.8.0 (test)", None, STALL);
    for status in [503, 400, 413, 404, 204, 201] {
        let (base, server) = serve_posts(vec![(status, String::new(), signed(&["1.0.0"]))]);
        let error = transport.post_json(&base, b"{}").unwrap_err();
        assert!(error.contains(&status.to_string()), "{status}: {error}");
        server.join().unwrap();
    }
    // A redirect is not followed, even to a signed manifest: the answer is the service's own.
    let (elsewhere, _never_joined) = serve_posts(vec![(200, String::new(), signed(&["1.0.0"]))]);
    for status in [301, 302, 303, 307, 308] {
        let location = format!("Location: {elsewhere}/m\r\n");
        let (base, server) = serve_posts(vec![(status, location, Vec::new())]);
        assert!(transport.post_json(&base, b"{}").is_err(), "{status}");
        server.join().unwrap();
    }
    // Nobody listens on a port that was just freed.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert!(
        transport
            .post_json(&format!("http://{address}/v1"), b"{}")
            .is_err()
    );
}

#[test]
fn posted_answers_up_to_the_limit_are_read_and_larger_ones_refused() {
    let transport = HttpTransport::build("Birchpad/0.8.0 (test)", None, STALL);
    let limit = MAX_MANIFEST_SIZE as usize;
    let (base, server) = serve_posts(vec![(200, String::new(), vec![b'{'; limit])]);
    assert_eq!(transport.post_json(&base, b"{}").unwrap().len(), limit);
    server.join().unwrap();
    let (base, server) = serve_posts(vec![(200, String::new(), vec![b'{'; limit + 1])]);
    let error = transport.post_json(&base, b"{}").unwrap_err();
    assert!(error.contains("larger than"), "{error}");
    server.join().ok();
    let (base, server) = serve_posts(vec![(200, String::new(), Vec::new())]);
    assert_eq!(transport.post_json(&base, b"{}").unwrap(), b"");
    server.join().unwrap();
}

#[test]
fn transports_that_do_not_post_fail_to() {
    let transport = Fixed(b"12345".to_vec());
    let error = transport
        .post_json("https://api.example.com/v1", b"{}")
        .unwrap_err();
    assert!(error.contains("https://api.example.com/v1"), "{error}");
    // Getting still works.
    assert_eq!(transport.get("u").unwrap(), b"12345");
}
