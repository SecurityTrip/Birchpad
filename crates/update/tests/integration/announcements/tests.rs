use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::thread;

use birchpad_update::{
    HttpTransport, SigningKey,
    announcements::{self, Feed, Response},
};

fn feed() -> Feed {
    serde_json::from_str(
        r#"{"schema":1,"expires":200,"announcements":[{
        "id":"thanks-100","starts":100,"expires":150,
        "text":{"en":"Thank you!","ru":"Спасибо!"}
    }]}"#,
    )
    .unwrap()
}

#[test]
fn signed_notice_respects_time_language_and_seen_state() {
    let signer = SigningKey::from_bytes(&[5; 32]);
    let keys = [signer.verifying_key()];
    let bytes = announcements::sign(&feed(), &[signer]).unwrap();
    let parsed = announcements::verify(&bytes, &keys, 100).unwrap();
    let mut seen = Default::default();
    assert!(parsed.next(99, &seen).is_none());
    let notice = parsed.next(100, &seen).unwrap();
    assert_eq!(notice.localized("ru"), "Спасибо!");
    assert_eq!(notice.localized("es"), "Thank you!");
    assert!(parsed.next(150, &seen).is_none());
    seen.insert(notice.id.clone(), notice.expires);
    assert!(parsed.next(100, &seen).is_none());
    assert!(announcements::verify(&bytes, &keys, 200).is_err());
    assert!(announcements::verify(&bytes, &[], 100).is_err());
    let tampered = String::from_utf8(bytes)
        .unwrap()
        .replace("Thank you!", "Buy now!");
    assert!(announcements::verify(tampered.as_bytes(), &keys, 100).is_err());
}

#[test]
fn rejects_duplicate_ids_empty_text_oversize_and_wrong_schema() {
    let key = [SigningKey::from_bytes(&[5; 32])];
    let mut value = serde_json::to_value(feed()).unwrap();
    let duplicate = value["announcements"][0].clone();
    value["announcements"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(announcements::sign(&serde_json::from_value(value).unwrap(), &key).is_err());
    let mut invalid = feed();
    invalid.announcements[0]
        .text
        .insert("en".to_owned(), " ".to_owned());
    assert!(announcements::sign(&invalid, &key).is_err());
    invalid = feed();
    invalid.schema = 2;
    assert!(announcements::sign(&invalid, &key).is_err());
    assert!(announcements::verify(&vec![0; 65537], &[key[0].verifying_key()], 0).is_err());
}

#[test]
fn persisted_attempt_throttles_restarts_and_handles_clock_changes() {
    assert!(announcements::due(0, None));
    assert!(!announcements::due(
        100 + announcements::POLL_SECONDS - 1,
        Some(100)
    ));
    assert!(announcements::due(
        100 + announcements::POLL_SECONDS,
        Some(100)
    ));
    assert!(announcements::due(99, Some(100)));
}

#[test]
fn conditional_get_sends_no_install_data_and_accepts_304() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/announcements", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (request_no, mut stream) in listener.incoming().take(2).map(Result::unwrap).enumerate()
        {
            let request = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_lowercase();
            assert!(request.starts_with("get /v1/announcements http/"));
            assert!(!request.contains("installid"));
            assert!(!request.contains("cookie:"));
            if request_no == 0 {
                assert!(!request.contains("if-none-match:"));
                stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nETag: \"test\"\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            } else {
                assert!(request.contains("if-none-match: \"test\""));
                stream
                    .write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n")
                    .unwrap();
            }
        }
    });
    let transport = HttpTransport::build("Birchpad", None, std::time::Duration::from_secs(2));
    let Response::Fresh { bytes, etag } = transport.fetch_announcements(&url, None).unwrap() else {
        panic!("fresh response expected");
    };
    assert_eq!(bytes, b"{}");
    assert_eq!(etag.as_deref(), Some("\"test\""));
    assert!(matches!(
        transport
            .fetch_announcements(&url, etag.as_deref())
            .unwrap(),
        Response::Unchanged
    ));
    server.join().unwrap();
}
