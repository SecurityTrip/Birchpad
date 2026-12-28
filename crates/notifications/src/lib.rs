//! Signed, anonymous delivery of project notices. No UI, updater, or telemetry dependencies.

mod inbox;
mod metrics;

#[cfg(any(feature = "http", test))]
pub use metrics::submit;
pub use metrics::{Event, EventKind, Metrics};

pub use inbox::{Inbox, InboxEntry};

use std::collections::{BTreeMap, BTreeSet};
#[cfg(any(feature = "http", test))]
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

pub const URL: &str = "https://api.birchpad.ru/v1/announcements";
pub const EVENTS_URL: &str = "https://api.birchpad.ru/v1/announcements/events";
pub const MAX_FEED_BYTES: u64 = 128 * 1024;
const DOMAIN: &[u8] = b"birchpad-announcements-v2\0";
pub const POLL_SECONDS: u64 = 15 * 60;

// Public Ed25519 key of the notification publisher. It is not trusted by the updater.
// Base64 of the raw 32-byte public key: 5/kHb7LoOxrsNzg8S6wovk5CsKDZoPweuMFM+ncxIZ8=
const PUBLISHER_PUBLIC_KEY: [u8; 32] = [
    0xe7, 0xf9, 0x07, 0x6f, 0xb2, 0xe8, 0x3b, 0x1a, 0xec, 0x37, 0x38, 0x3c, 0x4b, 0xac, 0x28, 0xbe,
    0x4e, 0x42, 0xb0, 0xa0, 0xd9, 0xa0, 0xfc, 0x1e, 0xb8, 0xc1, 0x4c, 0xfa, 0x77, 0x31, 0x21, 0x9f,
];

/// Verify the public feed using only the key shipped for notification publishing.
pub fn verify_published(bytes: &[u8], now: u64) -> Result<Feed, String> {
    let key = VerifyingKey::from_bytes(&PUBLISHER_PUBLIC_KEY).map_err(|error| error.to_string())?;
    verify(bytes, &[key], now)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Feed {
    pub schema: u32,
    pub revision: u64,
    pub expires: u64,
    pub announcements: Vec<Announcement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Announcement {
    pub id: String,
    pub starts: u64,
    pub expires: u64,
    pub text: BTreeMap<String, Copy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<Audience>,
    #[serde(default)]
    pub level: Level,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Copy {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    #[default]
    Info,
    Important,
}

/// Fixed destinations. A notice cannot supply arbitrary URLs, paths or executable commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Releases,
    Discussions,
    Homepage,
}

impl Action {
    pub fn url(self) -> &'static str {
        match self {
            Self::Releases => "https://github.com/SecurityTrip/Birchpad/releases",
            Self::Discussions => "https://github.com/SecurityTrip/Birchpad/discussions",
            Self::Homepage => "https://github.com/SecurityTrip/Birchpad",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Audience {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<VersionReq>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<Platform>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<Channel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl Platform {
    pub fn current() -> Option<Self> {
        match std::env::consts::OS {
            "windows" => Some(Self::Windows),
            "macos" => Some(Self::Macos),
            "linux" => Some(Self::Linux),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Channel {
    Stable,
    Beta,
    Nightly,
    Development,
}

impl Channel {
    pub fn from_build(channel: &str) -> Option<Self> {
        match channel {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            "nightly" => Some(Self::Nightly),
            "development" => Some(Self::Development),
            _ => None,
        }
    }
}

pub struct Client {
    pub version: Option<Version>,
    pub platform: Option<Platform>,
    pub channel: Option<Channel>,
}

impl Audience {
    /// AND across dimensions, OR within a dimension. Version rules compare the release
    /// base (e.g. 0.9.3 for 0.9.3-nightly); channels select nightly or beta separately.
    pub fn allows(&self, client: &Client) -> bool {
        self.version.as_ref().is_none_or(|required| {
            client.version.as_ref().is_some_and(|version| {
                required.matches(&Version::new(version.major, version.minor, version.patch))
            })
        }) && (self.platforms.is_empty()
            || client
                .platform
                .is_some_and(|platform| self.platforms.contains(&platform)))
            && (self.channels.is_empty()
                || client
                    .channel
                    .is_some_and(|channel| self.channels.contains(&channel)))
    }
}

impl Announcement {
    pub fn localized(&self, locale: &str) -> Option<&Copy> {
        self.text.get(locale).or_else(|| self.text.get("en"))
    }

    pub fn is_active(&self, at: u64) -> bool {
        self.starts <= at && at < self.expires
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signatures: Vec<String>,
}

fn message(payload: &str) -> Vec<u8> {
    [DOMAIN, payload.as_bytes()].concat()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

// Check the shape of a language tag independently of the languages built into the UI.
fn valid_language_tag(tag: &str) -> bool {
    tag.split('-').enumerate().all(|(index, part)| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || (index > 0 && b.is_ascii_digit()))
    })
}

fn valid_text(value: &str, max: usize, multiline: bool) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max
        && value.chars().all(|c| {
            !(c.is_control() && !(multiline && c == '\n'))
                && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn validate(feed: &Feed) -> Result<(), String> {
    if feed.schema != 2
        || feed.revision == 0
        || feed.revision > i64::MAX as u64
        || feed.expires == 0
        || feed.expires > i64::MAX as u64
        || feed.announcements.len() > 32
        || feed.withdrawn.len() > 128
    {
        return Err("unsupported notification feed".into());
    }
    let mut ids = BTreeSet::new();
    if feed
        .withdrawn
        .iter()
        .any(|id| !valid_id(id) || !ids.insert(id.as_str()))
    {
        return Err("invalid or duplicate withdrawn notification".into());
    }
    for item in &feed.announcements {
        if !valid_id(&item.id)
            || !ids.insert(item.id.as_str())
            || item.starts >= item.expires
            || item.expires > feed.expires
            || !item.text.contains_key("en")
            || item.text.iter().any(|(lang, copy)| {
                !valid_language_tag(lang)
                    || !valid_text(&copy.title, 96, false)
                    || !valid_text(&copy.body, 1200, true)
            })
            || item.audience.as_ref().is_some_and(|audience| {
                audience.platforms.len() > 3
                    || audience.channels.len() > 4
                    || audience.version.as_ref().is_some_and(|v| {
                        v.comparators.len() > 8 || v.comparators.iter().any(|c| !c.pre.is_empty())
                    })
            })
        {
            return Err("invalid or duplicate notification".into());
        }
    }
    Ok(())
}

pub fn sign(feed: &Feed, keys: &[SigningKey]) -> Result<Vec<u8>, String> {
    validate(feed)?;
    if keys.is_empty() || keys.len() > 8 {
        return Err("one to eight signing keys required".into());
    }
    let payload = serde_json::to_string(feed).map_err(|error| error.to_string())?;
    let message = message(&payload);
    let signatures = keys
        .iter()
        .map(|key| BASE64.encode(key.sign(&message).to_bytes()))
        .collect();
    let result = serde_json::to_vec(&Envelope {
        payload,
        signatures,
    })
    .map_err(|error| error.to_string())?;
    bounded(result)
}

fn bounded(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if bytes.len() as u64 > MAX_FEED_BYTES {
        return Err("notification response too large".into());
    }
    Ok(bytes)
}

pub fn verify(bytes: &[u8], keys: &[VerifyingKey], now: u64) -> Result<Feed, String> {
    if bytes.len() as u64 > MAX_FEED_BYTES {
        return Err("notification response too large".into());
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if envelope.signatures.is_empty() || envelope.signatures.len() > 8 {
        return Err("invalid notification signatures".into());
    }
    let message = message(&envelope.payload);
    let trusted = envelope.signatures.iter().any(|value| {
        BASE64
            .decode(value)
            .ok()
            .and_then(|bytes| Signature::from_slice(&bytes).ok())
            .is_some_and(|signature| {
                keys.iter()
                    .any(|key| key.verify_strict(&message, &signature).is_ok())
            })
    });
    if !trusted {
        return Err("untrusted notification signature".into());
    }
    decode_payload(envelope.payload.as_bytes(), now)
}

#[cfg(debug_assertions)]
/// Decode a local developer fixture only. Production input must go through [`verify`].
pub fn debug_feed(bytes: &[u8], now: u64) -> Result<Feed, String> {
    if bytes.len() as u64 > MAX_FEED_BYTES {
        return Err("notification feed too large".into());
    }
    decode_payload(bytes, now)
}

fn decode_payload(bytes: &[u8], now: u64) -> Result<Feed, String> {
    let feed = serde_json::from_slice::<Feed>(bytes).map_err(|error| error.to_string())?;
    validate(&feed)?;
    if now >= feed.expires {
        return Err("notification feed expired".into());
    }
    Ok(feed)
}

pub fn due(now: u64, last_attempt: Option<u64>) -> bool {
    last_attempt.is_none_or(|last| now < last || now - last >= POLL_SECONDS)
}

#[cfg(any(feature = "http", test))]
#[derive(Debug)]
pub enum Response {
    Unchanged,
    Fresh {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
}

/// A conditional GET with no request body, credentials, installation ID or redirects.
/// The caller provides a TLS/proxy-configured agent without cookies and a generic user agent.
#[cfg(any(feature = "http", test))]
pub fn fetch(agent: &ureq::Agent, url: &str, etag: Option<&str>) -> Result<Response, String> {
    let request = agent
        .get(url)
        .config()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .header("Accept", "application/json");
    let request = if let Some(tag) = etag {
        request.header("If-None-Match", tag)
    } else {
        request
    };
    let mut response = request.call().map_err(|error| error.to_string())?;
    match response.status().as_u16() {
        304 if etag.is_some() => Ok(Response::Unchanged),
        200 => {
            let etag = response
                .headers()
                .get("etag")
                .and_then(|tag| tag.to_str().ok())
                .filter(|tag| tag.len() <= 128)
                .map(str::to_owned);
            let bytes = response
                .body_mut()
                .with_config()
                .limit(MAX_FEED_BYTES)
                .read_to_vec()
                .map_err(|error| match error {
                    ureq::Error::BodyExceedsLimit(_) => "notification response too large".into(),
                    other => other.to_string(),
                })?;
            Ok(Response::Fresh { bytes, etag })
        }
        status => Err(format!("notification server returned {status}")),
    }
}

#[cfg(test)]
mod tests;
