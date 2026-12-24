//! What a call can fail with: the contract's errors (`packages/contracts/src/errors.ts`), each with its fields, and a
//! defect, which is this server's own fault and is only ever logged and told as text.

use serde_json::{Value, json};

use crate::contract::types::ConflictReason;

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    NotFound {
        what: String,
        id: String,
    },
    Invalid {
        field: String,
        reason: String,
    },
    Conflict {
        reason: ConflictReason,
        detail: String,
    },
    Unavailable {
        what: String,
        reason: String,
    },
    External {
        service: String,
        reason: String,
    },
    Forbidden {
        scope: String,
    },
    Unauthorized,
    HostOffline {
        host_id: String,
        host_name: String,
    },
    HostRefused {
        host_id: String,
        reason: String,
    },
    /// One of an area's own, as it goes on the wire (`{"_tag": …}`).
    Tagged(Value),
    /// The request was given up before it finished.
    Interrupted,
    /// A bug or a broken disk: nothing a client can act on.
    Defect(String),
}

pub type Res<T> = Result<T, Error>;

impl Error {
    /// As it goes on the wire; none for a defect or an interrupted call, which aren't in the contract.
    pub fn wire(&self) -> Option<Value> {
        Some(match self {
            Self::NotFound { what, id } => json!({"_tag": "NotFound", "what": what, "id": id}),
            Self::Invalid { field, reason } => json!({"_tag": "Invalid", "field": field, "reason": reason}),
            Self::Conflict { reason, detail } => json!({"_tag": "Conflict", "reason": reason, "detail": detail}),
            Self::Unavailable { what, reason } => json!({"_tag": "Unavailable", "what": what, "reason": reason}),
            Self::External { service, reason } => json!({"_tag": "External", "service": service, "reason": reason}),
            Self::Forbidden { scope } => json!({"_tag": "Forbidden", "scope": scope}),
            Self::Unauthorized => json!({"_tag": "Unauthorized"}),
            Self::HostOffline { host_id, host_name } => json!({"_tag": "HostOffline", "host_id": host_id, "host_name": host_name}),
            Self::HostRefused { host_id, reason } => json!({"_tag": "HostRefused", "host_id": host_id, "reason": reason}),
            Self::Tagged(value) => value.clone(),
            Self::Interrupted | Self::Defect(_) => return None,
        })
    }

    /// The error a peer answered with.
    pub fn from_wire(value: &Value) -> Self {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        match value["_tag"].as_str().unwrap_or_default() {
            "NotFound" => Self::NotFound { what: text("what"), id: text("id") },
            "Invalid" => Self::Invalid { field: text("field"), reason: text("reason") },
            "Conflict" => match ConflictReason::read(&text("reason")) {
                Some(reason) => Self::Conflict { reason, detail: text("detail") },
                None => Self::Tagged(value.clone()),
            },
            "Unavailable" => Self::Unavailable { what: text("what"), reason: text("reason") },
            "External" => Self::External { service: text("service"), reason: text("reason") },
            "Forbidden" => Self::Forbidden { scope: text("scope") },
            "Unauthorized" => Self::Unauthorized,
            "HostOffline" => Self::HostOffline { host_id: text("host_id"), host_name: text("host_name") },
            "HostRefused" => Self::HostRefused { host_id: text("host_id"), reason: text("reason") },
            _ => Self::Tagged(value.clone()),
        }
    }

    /// In a sentence, for a log line, an agent or a note in a thread.
    pub fn text(&self) -> String {
        match self {
            Self::NotFound { what, id } => format!("{what} {id} not found"),
            Self::Invalid { reason, .. } | Self::Unavailable { reason, .. } | Self::External { reason, .. } | Self::HostRefused { reason, .. } => {
                reason.clone()
            }
            Self::Conflict { detail, .. } => detail.clone(),
            Self::Forbidden { scope } => format!("this needs the {scope} scope"),
            Self::Unauthorized => "unauthorized".into(),
            Self::HostOffline { host_name, .. } => format!("{host_name} is offline"),
            Self::Tagged(value) => ["reason", "message", "detail"].iter().find_map(|k| value[k].as_str()).map_or_else(|| value.to_string(), str::to_owned),
            Self::Interrupted => "interrupted".into(),
            Self::Defect(why) => why.clone(),
        }
    }
}

/// Why a request failed: what is under it, as `reqwest` itself says little more than that it did; and not its URL, which
/// may hold a secret.
pub fn request(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "timed out".into();
    }
    let mut cause: &dyn std::error::Error = e;
    while let Some(under) = cause.source() {
        cause = under;
    }
    match e.status() {
        Some(status) => format!("HTTP {}", status.as_u16()),
        None if std::ptr::addr_eq(cause, e) => "the request failed".into(),
        None => cause.to_string(),
    }
}

pub fn not_found(what: &str, id: &str) -> Error {
    Error::NotFound { what: what.into(), id: id.into() }
}
pub fn invalid(field: &str, reason: impl Into<String>) -> Error {
    Error::Invalid { field: field.into(), reason: reason.into() }
}
pub fn conflict(reason: ConflictReason, detail: impl Into<String>) -> Error {
    Error::Conflict { reason, detail: detail.into() }
}
pub fn unavailable(what: &str, reason: impl Into<String>) -> Error {
    Error::Unavailable { what: what.into(), reason: reason.into() }
}
pub fn external(service: &str, reason: impl Into<String>) -> Error {
    Error::External { service: service.into(), reason: reason.into() }
}
pub fn defect(why: impl std::fmt::Display) -> Error {
    Error::Defect(why.to_string())
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

macro_rules! defects {
    ($($from:ty),+) => { $(impl From<$from> for Error {
        fn from(e: $from) -> Self {
            Self::Defect(e.to_string())
        }
    })+ };
}
defects!(rusqlite::Error, serde_json::Error, std::io::Error);
