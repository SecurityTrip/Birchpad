//! The read-only, signed Birchpad announcements feed. It is not an update manifest.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::{Signature, Signer as _};
use serde::{Deserialize, Serialize};

use crate::{HttpTransport, SigningKey, VerifyingKey};

pub const URL: &str = "https://api.birchpad.ru/v1/announcements";
const LIMIT: u64 = 64 * 1024;
const DOMAIN: &[u8] = b"birchpad-announcements-v1\0";
pub const POLL_SECONDS: u64 = 15 * 60;
pub const MAX_SEEN: usize = 1024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Feed {
    pub schema: u32,
    pub expires: u64,
    pub announcements: Vec<Announcement>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Announcement {
    pub id: String,
    pub starts: u64,
    pub expires: u64,
    pub text: BTreeMap<String, String>,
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

fn validate(feed: &Feed) -> Result<(), String> {
    if feed.schema != 1 || feed.announcements.len() > 32 {
        return Err("unsupported announcement feed".into());
    }
    let mut ids = BTreeSet::new();
    for item in &feed.announcements {
        if item.id.is_empty()
            || item.id.len() > 64
            || !item
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !ids.insert(&item.id)
            || item.starts >= item.expires
            || item.expires > feed.expires
            || !item.text.contains_key("en")
            || item.text.len() > 5
            || item.text.iter().any(|(lang, text)| {
                !matches!(lang.as_str(), "en" | "ru" | "de" | "es" | "fr")
                    || text.trim().is_empty()
                    || text.chars().count() > 300
                    || text.chars().any(|c| {
                        c.is_control()
                            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    })
            })
        {
            return Err("invalid or duplicate announcement".into());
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
    if bytes.len() as u64 > LIMIT {
        return Err("announcement response too large".into());
    }
    Ok(bytes)
}

pub fn verify(bytes: &[u8], keys: &[VerifyingKey], now: u64) -> Result<Feed, String> {
    if bytes.len() as u64 > LIMIT {
        return Err("announcement response too large".into());
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if envelope.signatures.is_empty() || envelope.signatures.len() > 8 {
        return Err("invalid announcement signatures".into());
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
        return Err("untrusted announcement signature".into());
    }
    let feed =
        serde_json::from_str::<Feed>(&envelope.payload).map_err(|error| error.to_string())?;
    validate(&feed)?;
    if now >= feed.expires {
        return Err("announcement feed expired".into());
    }
    Ok(feed)
}

impl Feed {
    /// Select just one notice per poll, in the publisher's order. Delivery never renders markup.
    pub fn next(&self, now: u64, seen: &BTreeMap<String, u64>) -> Option<&Announcement> {
        (now < self.expires && seen.values().filter(|expiry| **expiry > now).count() < MAX_SEEN)
            .then(|| {
                self.announcements.iter().find(|notice| {
                    notice.starts <= now && now < notice.expires && !seen.contains_key(&notice.id)
                })
            })
            .flatten()
    }
}

impl Announcement {
    pub fn localized(&self, locale: &str) -> &str {
        self.text
            .get(locale)
            .or_else(|| self.text.get("en"))
            .map_or("", String::as_str)
    }
}

/// A future timestamp (clock moved back) may not prevent checks indefinitely.
pub fn due(now: u64, last_attempt: Option<u64>) -> bool {
    last_attempt.is_none_or(|last| now < last || now - last >= POLL_SECONDS)
}

#[derive(Debug)]
pub enum Response {
    Unchanged,
    Fresh {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
}

impl HttpTransport {
    /// One conditional GET, with no request body, credentials or redirects.
    pub fn fetch_announcements(&self, url: &str, etag: Option<&str>) -> Result<Response, String> {
        let request = self
            .agent
            .get(url)
            .config()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(12)))
            .build()
            .header("Accept", "application/json");
        let request = if let Some(etag) = etag {
            request.header("If-None-Match", etag)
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
                    .limit(LIMIT + 1)
                    .read_to_vec()
                    .map_err(|error| error.to_string())?;
                Ok(Response::Fresh {
                    bytes: bounded(bytes)?,
                    etag,
                })
            }
            status => Err(format!("announcement server returned {status}")),
        }
    }
}
