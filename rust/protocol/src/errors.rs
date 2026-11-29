//! The errors that cross the wire (packages/contracts/src/errors.ts; docs/plan/03-domain.md, Errors that cross the
//! wire): a small closed set of tagged errors, encoded as Effect's `Schema.TaggedError` encodes them, `_tag` first and
//! then the fields in the schema's order: `{"_tag":"NotFound","what":"task","id":"HE-9"}`.

use serde::{Deserialize, Serialize};

/// Every error a method can fail with, the session's (`Unauthorized`, `Forbidden`) included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum RpcError {
    /// A thing that does not exist. Was 404.
    NotFound { what: String, id: String },
    /// A request that is wrong, shown beside its field. Was 400 and the 422 texts.
    Invalid { field: String, reason: String },
    /// Conflicts with the board's state; `reason` is one of contracts' `ConflictReason`s. Was 409.
    Conflict { reason: String, detail: String },
    /// The session lacks the scope the method needs. Was 403.
    Forbidden { scope: String },
    /// No session, or a wrong token. Was 401.
    Unauthorized {},
    /// A linked host that is not connected. Was 503 from the proxy.
    HostOffline { host_id: String, host_name: String },
    /// A linked host that refused the hub. Was 502 from the proxy.
    HostRefused { host_id: String, reason: String },
    /// Something this host cannot do now. Was 503.
    Unavailable { what: String, reason: String },
    /// A service outside the board failed. Was 502.
    External { service: String, reason: String },
}

impl RpcError {
    pub fn not_found(what: &str, id: impl Into<String>) -> Self {
        RpcError::NotFound {
            what: what.to_owned(),
            id: id.into(),
        }
    }

    pub fn invalid(field: &str, reason: impl Into<String>) -> Self {
        RpcError::Invalid {
            field: field.to_owned(),
            reason: reason.into(),
        }
    }

    pub fn forbidden(scope: &str) -> Self {
        RpcError::Forbidden {
            scope: scope.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_as_effect_does() {
        // From the TS server: `huntaway rpc tasks.get '{"id":"nope"}'`.
        let e = RpcError::not_found("task", "nope");
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"_tag":"NotFound","what":"task","id":"nope"}"#
        );
        assert_eq!(
            serde_json::to_string(&RpcError::Unauthorized {}).unwrap(),
            r#"{"_tag":"Unauthorized"}"#
        );
        assert_eq!(
            serde_json::to_string(&RpcError::forbidden("admin")).unwrap(),
            r#"{"_tag":"Forbidden","scope":"admin"}"#
        );
        let back: RpcError =
            serde_json::from_str(r#"{"_tag":"Invalid","field":"url","reason":"bad"}"#).unwrap();
        assert_eq!(back, RpcError::invalid("url", "bad"));
    }
}
