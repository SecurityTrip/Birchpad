use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use birchpad_notifications::{Client, Copy, Feed, Inbox, MAX_FEED_BYTES, sign, verify};
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::json;

fn example() -> Feed {
    serde_json::from_str(include_str!(
        "../../../packaging/announcements/thanks-100.example.json"
    ))
    .unwrap()
}

#[test]
fn signed_example_covers_every_ui_language_and_falls_back_to_english() {
    let signer = SigningKey::from_bytes(&[5; 32]);
    let keys = [signer.verifying_key()];
    let mut bytes = sign(&example(), &[signer]).unwrap();
    let feed = verify(&bytes, &keys, 0).unwrap();
    let notice = &feed.announcements[0];
    for code in ["en", "ru", "de", "es", "fr", "ko"] {
        assert_eq!(notice.localized(code), Some(&notice.text[code]));
    }
    assert_eq!(notice.localized("ko").unwrap().title, "설치 100회 돌파");
    assert_eq!(notice.localized("ja"), notice.localized("en"));

    let tampered = std::str::from_utf8(&bytes).unwrap().replace("설치", "삭제");
    assert!(verify(tampered.as_bytes(), &keys, 0).is_err());
    bytes.resize(MAX_FEED_BYTES as usize, b' ');
    assert!(verify(&bytes, &keys, 0).is_ok());
    bytes.push(b' ');
    assert!(verify(&bytes, &keys, 0).is_err());
}

#[test]
fn extra_languages_and_regional_tags_survive_alongside_an_english_only_notice() {
    let mut feed = example();
    let mut second = feed.announcements[0].clone();
    second.id = "update".into();
    second.text.retain(|code, _| code == "en");
    feed.announcements.push(second);
    let extra = ["ja", "it", "pt-BR", "zh-Hans", "es-419"];
    for tag in extra {
        feed.announcements[0].text.insert(
            tag.into(),
            Copy {
                title: tag.into(),
                body: format!("Message in {tag}"),
            },
        );
    }

    let signer = SigningKey::from_bytes(&[5; 32]);
    let keys = [signer.verifying_key()];
    let bytes = sign(&feed, &[signer]).unwrap();
    let at = feed.announcements[0].starts;
    let verified = verify(&bytes, &keys, at).unwrap();
    let client = Client {
        version: None,
        platform: None,
        channel: None,
    };
    let mut inbox = Inbox::default();
    assert_eq!(inbox.apply(&verified, &client, at), 2);
    let entries = inbox.entries();
    let first = &entries[0].notice;
    for tag in extra {
        assert_eq!(first.localized(tag).unwrap().title, tag);
    }
    assert_eq!(first.localized("pt"), first.localized("en"));
    assert_eq!(
        entries[1].notice.localized("ko"),
        Some(&feed.announcements[1].text["en"])
    );
}

#[test]
fn every_translation_requires_a_valid_title_and_body_even_for_future_languages() {
    let keys = [SigningKey::from_bytes(&[5; 32])];
    let mut feed = example();
    let valid = Copy {
        title: "한".repeat(96),
        body: format!("{}\n글", "한".repeat(1198)),
    };
    let long_title = format!("{}글", valid.title);
    let long_body = format!("{}글", valid.body);
    for tag in ["ko", "ja"] {
        feed.announcements[0].text.insert(tag.into(), valid.clone());
        assert!(sign(&feed, &keys).is_ok());
        for (title, body) in [
            ("", "ok"),
            ("ok", "   "),
            ("two\nlines", "ok"),
            ("ok", "a\tb"),
            ("ok", "a\u{202e}b"),
            ("a\u{2066}b", "ok"),
            (&long_title, "ok"),
            ("ok", &long_body),
        ] {
            feed.announcements[0].text.insert(
                tag.into(),
                Copy {
                    title: title.into(),
                    body: body.into(),
                },
            );
            assert!(sign(&feed, &keys).is_err(), "{tag}: {title:?}, {body:?}");
        }
        feed.announcements[0].text.insert(tag.into(), valid.clone());
    }
    feed.announcements[0].text.remove("en");
    assert!(sign(&feed, &keys).is_err());
}

#[test]
fn malformed_language_tags_are_rejected() {
    let keys = [SigningKey::from_bytes(&[5; 32])];
    for tag in ["", " ", "-ko", "ko-", "pt--BR", "zh\nHans", "123"] {
        let mut feed = example();
        let copy = feed.announcements[0].text["en"].clone();
        feed.announcements[0].text.insert(tag.into(), copy);
        assert!(sign(&feed, &keys).is_err(), "{tag:?}");
    }
}

// Sign the publisher's exact JSON, including whitespace, without running the local signer's
// validation first. Even a trusted signature must not bypass the client's translation checks.
fn verify_payload(value: &serde_json::Value) -> Result<Feed, String> {
    let signer = SigningKey::from_bytes(&[5; 32]);
    let payload = serde_json::to_string_pretty(value).unwrap();
    let message = [
        b"birchpad-announcements-v2\0".as_slice(),
        payload.as_bytes(),
    ]
    .concat();
    let envelope = json!({
        "payload": payload,
        "signatures": [BASE64.encode(signer.sign(&message).to_bytes())],
    });
    verify(
        &serde_json::to_vec(&envelope).unwrap(),
        &[signer.verifying_key()],
        0,
    )
}

#[test]
fn signed_payload_requires_english_and_validates_unknown_translations() {
    let mut payload = serde_json::to_value(example()).unwrap();
    payload["announcements"][0]["text"] = json!({
        "en": {"title": "Hello", "body": "Thank you!"},
        "ja": {"title": "こんにちは", "body": "ありがとうございます！"}
    });
    let verified = verify_payload(&payload).unwrap();
    let notice = &verified.announcements[0];
    assert_eq!(notice.localized("ko").unwrap().body, "Thank you!");
    assert_eq!(notice.localized("ja").unwrap().title, "こんにちは");

    for invalid in [
        json!({"title": "Missing body"}),
        json!({"title": "Bad\nline", "body": "Text"}),
        json!({"title": "News", "body": "字".repeat(1201)}),
        json!({"title": 1, "body": "Wrong type"}),
        json!({"title": "News", "body": "Text", "extra": true}),
    ] {
        payload["announcements"][0]["text"]["ja"] = invalid;
        assert!(verify_payload(&payload).is_err());
    }

    payload["announcements"][0]["text"] = json!({
        "ko": {"title": "소식", "body": "감사합니다!"},
        "en-US": {"title": "Hello", "body": "Thank you!"}
    });
    assert!(verify_payload(&payload).is_err());
}
