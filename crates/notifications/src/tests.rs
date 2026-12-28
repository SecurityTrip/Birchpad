use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::thread;

use super::*;

fn feed() -> Feed {
    serde_json::from_str(
        r#"{
        "schema": 2, "revision": 1, "expires": 200,
        "announcements": [{
            "id": "thanks-100", "starts": 100, "expires": 150,
            "text": {
                "en": {"title": "Milestone", "body": "Thank you!"},
                "ru": {"title": "Достижение", "body": "Спасибо!"}
            }
        }]
    }"#,
    )
    .unwrap()
}

fn client(version: &str, platform: Platform, channel: Channel) -> Client {
    Client {
        version: Version::parse(version).ok(),
        platform: Some(platform),
        channel: Some(channel),
    }
}

#[test]
fn signed_notice_is_scheduled_once_and_remains_in_offline_history() {
    let signer = SigningKey::from_bytes(&[5; 32]);
    let keys = [signer.verifying_key()];
    let bytes = sign(&feed(), &[signer]).unwrap();
    let parsed = verify(&bytes, &keys, 100).unwrap();
    let mut inbox = Inbox::default();
    let client = client("0.9.3", Platform::Windows, Channel::Stable);
    assert_eq!(inbox.apply(&parsed, &client, 99), 0);
    assert_eq!(inbox.apply(&parsed, &client, 100), 1);
    let entry = inbox.entries()[0];
    assert_eq!(entry.notice.localized("ru").unwrap().body, "Спасибо!");
    assert_eq!(entry.notice.localized("es").unwrap().body, "Thank you!");
    assert_eq!(inbox.unread(), 1);
    inbox.mark_read("thanks-100");
    assert_eq!(inbox.unread(), 0);
    assert_eq!(inbox.apply(&parsed, &client, 109), 0);
    inbox.clear_history(120);
    assert_eq!(
        inbox.entries().len(),
        1,
        "clearing history must not reset active notice IDs"
    );
    assert_eq!(inbox.apply(&parsed, &client, 150), 0);
    assert_eq!(inbox.entries().len(), 1);
    inbox.clear_history(150);
    assert!(inbox.entries().is_empty());
    assert_eq!(inbox.apply(&parsed, &client, 150), 0);
}

#[test]
fn targeting_combines_version_platform_and_channel_without_request_metadata() {
    let mut feed = feed();
    feed.announcements[0].audience = Some(Audience {
        version: Some(VersionReq::parse(">=0.9.3, <0.9.4").unwrap()),
        platforms: vec![Platform::Windows, Platform::Macos],
        channels: vec![Channel::Stable, Channel::Nightly],
    });
    let cases = [
        ("0.9.2", Platform::Windows, Channel::Stable, 0),
        ("0.9.3", Platform::Windows, Channel::Stable, 1),
        ("0.9.4", Platform::Windows, Channel::Stable, 0),
        ("0.9.3", Platform::Linux, Channel::Stable, 0),
        ("0.9.3", Platform::Macos, Channel::Beta, 0),
        ("0.9.3-nightly.42", Platform::Macos, Channel::Nightly, 1),
        ("invalid", Platform::Windows, Channel::Stable, 0),
    ];
    for (version, platform, channel, count) in cases {
        let mut inbox = Inbox::default();
        assert_eq!(
            inbox.apply(&feed, &client(version, platform, channel), 110),
            count
        );
    }
}

#[test]
fn edits_keep_read_state_and_withdrawals_survive_stale_feed() {
    let client = client("0.9.3", Platform::Windows, Channel::Stable);
    let mut inbox = Inbox::default();
    let old = feed();
    assert_eq!(inbox.apply(&old, &client, 100), 1);
    inbox.mark_all_read();
    let mut new = feed();
    new.revision = 2;
    new.announcements[0].text.get_mut("en").unwrap().body = "Corrected".into();
    assert_eq!(inbox.apply(&new, &client, 110), 0);
    assert_eq!(inbox.unread(), 0);
    assert_eq!(
        inbox.entries()[0].notice.localized("en").unwrap().body,
        "Corrected"
    );
    new.revision = 3;
    new.announcements.clear();
    assert_eq!(inbox.apply(&new, &client, 120), 0);
    assert_eq!(
        inbox.entries().len(),
        1,
        "omission does not erase local history"
    );
    new.revision = 4;
    new.withdrawn.push("thanks-100".into());
    assert_eq!(inbox.apply(&new, &client, 121), 0);
    assert!(inbox.entries().is_empty());
    let mut inbox: Inbox = serde_json::from_value(serde_json::to_value(inbox).unwrap()).unwrap();
    assert_eq!(inbox.apply(&old, &client, 122), 0);
    assert!(inbox.entries().is_empty());
}

#[test]
fn history_is_bounded_even_when_old_cards_are_unread() {
    let mut inbox = Inbox::default();
    let client = client("0.9.3", Platform::Windows, Channel::Stable);
    for i in 1..160 {
        let mut next = feed();
        next.revision = i;
        next.expires = 1001;
        next.announcements[0].id = format!("news-{i}");
        next.announcements[0].expires = 101 + i;
        assert_eq!(inbox.apply(&next, &client, 100 + i), 1);
    }
    assert_eq!(inbox.unread(), 128);
    assert_eq!(inbox.entries()[0].notice.id, "news-159");
}

#[test]
fn rejects_expired_untrusted_tampered_and_oversize_envelopes() {
    let signer = SigningKey::from_bytes(&[5; 32]);
    let keys = [signer.verifying_key()];
    let bytes = sign(&feed(), &[signer]).unwrap();
    assert!(verify(&bytes, &keys, 200).is_err());
    assert!(verify(&bytes, &[], 100).is_err());
    let tampered = String::from_utf8(bytes)
        .unwrap()
        .replace("Thank you!", "Buy now!");
    assert!(verify(tampered.as_bytes(), &keys, 100).is_err());
    assert!(verify(&vec![0; MAX_FEED_BYTES as usize + 1], &keys, 0).is_err());
}

#[test]
fn rejects_duplicates_wrong_schema_unsupported_actions_and_invisible_controls() {
    let key = [SigningKey::from_bytes(&[5; 32])];
    let mut invalid = feed();
    invalid.announcements.push(invalid.announcements[0].clone());
    assert!(sign(&invalid, &key).is_err());
    invalid = feed();
    invalid.withdrawn.push("thanks-100".into());
    assert!(sign(&invalid, &key).is_err());
    invalid = feed();
    invalid.announcements[0].text.get_mut("en").unwrap().body = "click \u{202e}".into();
    assert!(sign(&invalid, &key).is_err());
    invalid = feed();
    invalid.schema = 1;
    assert!(sign(&invalid, &key).is_err());
    let mut value = serde_json::to_value(feed()).unwrap();
    value["announcements"][0]["action"] = "https://untrusted.invalid".into();
    assert!(serde_json::from_value::<Feed>(value).is_err());
}

#[test]
fn persisted_attempt_throttles_restarts_and_handles_clock_changes() {
    assert!(due(0, None));
    assert!(!due(100 + POLL_SECONDS - 1, Some(100)));
    assert!(due(100 + POLL_SECONDS, Some(100)));
    assert!(due(99, Some(100)));
}

#[test]
fn feed_limit_accepts_exact_size_and_rejects_one_more_byte() {
    let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build());
    for size in [MAX_FEED_BYTES, MAX_FEED_BYTES + 1] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/feed", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for line in BufReader::new(&stream).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n"
            )
            .unwrap();
            stream.write_all(&vec![b'x'; size as usize]).unwrap();
        });
        let result = fetch(&agent, &url, None);
        server.join().unwrap();
        match result {
            Ok(Response::Fresh { bytes, .. }) => {
                assert_eq!(size, MAX_FEED_BYTES);
                assert_eq!(bytes.len() as u64, size);
            }
            Err(error) => {
                assert_eq!(size, MAX_FEED_BYTES + 1);
                assert_eq!(error, "notification response too large");
            }
            _ => panic!("expected a fresh response or a size error"),
        }
    }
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
            for secret in [
                "installid",
                "cookie:",
                "authorization:",
                "accept-language:",
                "locale=",
                "version=",
                "platform=",
            ] {
                assert!(!request.contains(secret));
            }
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
    let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build());
    let Response::Fresh { bytes, etag } = fetch(&agent, &url, None).unwrap() else {
        panic!("fresh response expected");
    };
    assert_eq!(bytes, b"{}");
    assert_eq!(etag.as_deref(), Some("\"test\""));
    assert!(matches!(
        fetch(&agent, &url, etag.as_deref()).unwrap(),
        Response::Unchanged
    ));
    server.join().unwrap();
}

#[test]
fn network_always_rejects_an_unsigned_payload() {
    let key = SigningKey::from_bytes(&[5; 32]).verifying_key();
    let bytes = serde_json::to_vec(&feed()).unwrap();
    assert!(verify(&bytes, &[key], 100).is_err());
}

#[cfg(debug_assertions)]
#[test]
fn local_debug_payload_is_unsigned_but_still_bounded_validated_and_expiring() {
    let bytes = serde_json::to_vec(&feed()).unwrap();
    assert_eq!(debug_feed(&bytes, 100).unwrap().revision, 1);
    assert!(debug_feed(&bytes, 200).is_err());
    assert!(debug_feed(b"no", 100).is_err());
    assert!(debug_feed(&vec![b' '; MAX_FEED_BYTES as usize + 1], 100).is_err());
}

#[test]
fn public_feed_pins_the_publishers_key_and_rejects_an_unrelated_signer() {
    assert_eq!(
        BASE64.encode(PUBLISHER_PUBLIC_KEY),
        "5/kHb7LoOxrsNzg8S6wovk5CsKDZoPweuMFM+ncxIZ8="
    );
    let key = VerifyingKey::from_bytes(&PUBLISHER_PUBLIC_KEY).unwrap();
    assert!(!key.is_weak());
    let other = SigningKey::from_bytes(&[5; 32]);
    let bytes = sign(&feed(), &[other]).unwrap();
    assert!(verify_published(&bytes, 100).is_err());
}
