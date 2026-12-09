use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_LOCAL: usize = 512;
const MAX_BATCH: usize = 32;
const WEEK: u64 = 7 * 86400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Delivered,
    Shown,
    Clicked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub event_id: Uuid,
    pub notification_id: String,
    pub kind: EventKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    event: Event,
    sent: bool,
    retry_until: u64,
    remember_until: u64,
}

/// A bounded local outbox and deduplication ledger. No installation identifier is generated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Metrics {
    records: Vec<Record>,
}

impl Metrics {
    pub fn record(&mut self, id: &str, kind: EventKind, expiry: u64, now: u64) {
        self.records.retain(|record| record.remember_until > now);
        if self
            .records
            .iter()
            .any(|r| r.event.notification_id == id && r.event.kind == kind)
            || self.records.len() >= MAX_LOCAL
        {
            return;
        }
        let retry_until = now.saturating_add(WEEK).min(i64::MAX as u64);
        self.records.push(Record {
            event: Event {
                event_id: Uuid::new_v4(),
                notification_id: id.to_owned(),
                kind,
            },
            sent: false,
            retry_until,
            remember_until: retry_until.max(expiry),
        });
    }

    pub fn pending(&self, now: u64) -> Vec<Event> {
        self.records
            .iter()
            .filter(|r| !r.sent && r.retry_until > now)
            .take(MAX_BATCH)
            .map(|r| r.event.clone())
            .collect()
    }

    pub fn acknowledge(&mut self, events: &[Event]) {
        for record in &mut self.records {
            if events
                .iter()
                .any(|event| event.event_id == record.event.event_id)
            {
                record.sent = true;
            }
        }
    }

    pub fn discard_pending(&mut self) {
        self.records.retain(|record| record.sent);
    }

    pub fn has_pending(&self) -> bool {
        self.records.iter().any(|record| !record.sent)
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[cfg(any(feature = "http", test))]
pub fn submit(agent: &ureq::Agent, url: &str, events: &[Event]) -> Result<(), String> {
    use std::time::Duration;
    if events.is_empty() || events.len() > MAX_BATCH {
        return Err("invalid notification event batch length".into());
    }
    let body = serde_json::to_vec(&serde_json::json!({"events": events}))
        .map_err(|error| error.to_string())?;
    let response = agent
        .post(url)
        .config()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .header("Content-Type", "application/json")
        .send(body.as_slice())
        .map_err(|error| error.to_string())?;
    match response.status().as_u16() {
        204 => Ok(()),
        status => Err(format!("notification statistics server returned {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead as _, BufReader, Read as _, Write as _},
        net::TcpListener,
    };

    #[test]
    fn retries_keep_ids_but_acknowledged_and_expired_events_do_not_retry() {
        let mut metrics = Metrics::default();
        for kind in [EventKind::Delivered, EventKind::Shown, EventKind::Clicked] {
            metrics.record("thanks", kind, WEEK * 3, 100);
            metrics.record("thanks", kind, WEEK * 3, 101);
        }
        let first = metrics.pending(101);
        assert_eq!(first.len(), 3);
        assert_ne!(first[0].event_id, first[1].event_id);
        let mut restored: Metrics =
            serde_json::from_slice(&serde_json::to_vec(&metrics).unwrap()).unwrap();
        assert_eq!(restored.pending(102), first);
        restored.acknowledge(&first[..1]);
        assert_eq!(restored.pending(103), first[1..]);
        assert!(restored.pending(100 + WEEK).is_empty());
        restored.discard_pending();
        assert!(!restored.has_pending());
        assert!(!restored.is_empty());
        restored.record("thanks", EventKind::Delivered, WEEK * 3, 103);
        assert!(restored.pending(103).is_empty());
    }

    #[test]
    fn batch_bound_keeps_a_failed_queue_small() {
        let mut metrics = Metrics::default();
        for i in 0..MAX_LOCAL + 20 {
            metrics.record(&format!("notice-{i}"), EventKind::Delivered, 200, 100);
        }
        assert_eq!(metrics.records.len(), MAX_LOCAL);
        assert_eq!(metrics.pending(100).len(), MAX_BATCH);
    }

    #[test]
    fn posts_only_the_three_event_fields_and_only_204_acknowledges() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/v1/announcements/events",
            listener.local_addr().unwrap()
        );
        let mut metrics = Metrics::default();
        metrics.record("thanks-100", EventKind::Shown, 200, 100);
        let events = metrics.pending(100);
        let expected = events.clone();
        let server = std::thread::spawn(move || {
            for response in ["503 Service Unavailable", "204 No Content"] {
                let (stream, _) = listener.accept().unwrap();
                let mut stream = BufReader::new(stream);
                let mut header = String::new();
                stream.read_line(&mut header).unwrap();
                assert!(header.starts_with("POST /v1/announcements/events HTTP/"));
                let mut length = 0;
                loop {
                    header.clear();
                    stream.read_line(&mut header).unwrap();
                    if header == "\r\n" {
                        break;
                    }
                    let lower = header.to_ascii_lowercase();
                    assert!(!lower.starts_with("cookie:") && !lower.starts_with("authorization:"));
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut bytes = vec![0; length];
                stream.read_exact(&mut bytes).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(body, serde_json::json!({"events": expected}));
                assert_eq!(body["events"][0].as_object().unwrap().len(), 3);
                write!(
                    stream.get_mut(),
                    "HTTP/1.1 {response}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build());
        assert!(submit(&agent, &url, &[]).is_err());
        assert!(submit(&agent, &url, &events).is_err());
        assert!(submit(&agent, &url, &events).is_ok());
        server.join().unwrap();
    }
}
