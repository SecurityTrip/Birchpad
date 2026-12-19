//! JSON-RPC 2.0 messages: requests, responses and notifications.

use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::Value;

/// A request's id: the client's are numbers, a server's may be strings too.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

impl RequestId {
    fn from_json(value: Value) -> Option<Self> {
        match value {
            Value::Number(number) => number.as_i64().map(Self::Number),
            Value::String(text) => Some(Self::Text(text)),
            _ => None,
        }
    }
}

/// The error of a response.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize)]
#[error("{message} ({code})")]
pub struct ResponseError {
    pub code: i64,
    pub message: String,
}

impl ResponseError {
    /// The method is not one the receiver handles.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// The request was cancelled, or the document changed under it.
    pub const REQUEST_CANCELLED: i64 = -32800;
    pub const CONTENT_MODIFIED: i64 = -32801;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// A message either side sends.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request {
        id: RequestId,
        method: String,
        params: Value,
    },
    Response {
        id: RequestId,
        result: Result<Value, ResponseError>,
    },
    Notification {
        method: String,
        params: Value,
    },
}

// Write directly into the transport buffer, borrowing even a full document sync.
impl Serialize for Message {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("jsonrpc", "2.0")?;
        match self {
            Self::Request { id, method, params } => {
                map.serialize_entry("id", id)?;
                map.serialize_entry("method", method)?;
                map.serialize_entry("params", params)?;
            }
            Self::Response { id, result } => {
                map.serialize_entry("id", id)?;
                match result {
                    Ok(value) => map.serialize_entry("result", value)?,
                    Err(error) => map.serialize_entry("error", error)?,
                }
            }
            Self::Notification { method, params } => {
                map.serialize_entry("method", method)?;
                map.serialize_entry("params", params)?;
            }
        }
        map.end()
    }
}

impl Message {
    /// The message as JSON.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("JSON-RPC fields are all JSON values")
    }

    /// The message's bytes, as the base protocol carries them.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Reads a message from its JSON; `None` for JSON that is no message (a batch, a response
    /// without an id, a request without a method).
    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        Self::decode(|key| object.get(key).cloned())
    }

    // The byte reader owns the parsed fields and can move the payload out.
    fn decode(mut field: impl FnMut(&str) -> Option<Value>) -> Option<Self> {
        match (field("method"), field("id")) {
            (Some(Value::String(method)), Some(id)) => Some(Self::Request {
                id: RequestId::from_json(id)?,
                method,
                params: field("params").unwrap_or(Value::Null),
            }),
            (Some(Value::String(method)), None) => Some(Self::Notification {
                method,
                params: field("params").unwrap_or(Value::Null),
            }),
            (Some(_), _) => None,
            (None, Some(id)) => {
                let id = RequestId::from_json(id)?;
                let result = match field("error") {
                    Some(error) if !error.is_null() => Err(ResponseError {
                        code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    }),
                    // `result` may be left out for a request whose result is null.
                    _ => Ok(field("result").unwrap_or(Value::Null)),
                };
                Some(Self::Response { id, result })
            }
            (None, None) => None,
        }
    }

    /// Reads a message from its bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let Value::Object(mut object) = serde_json::from_slice(bytes).ok()? else {
            return None;
        };
        Self::decode(|key| object.remove(key))
    }
}
