//! Effect RPC's envelopes (effect 4.1.4, `effect/rpc/RpcMessage.ts`), as its JSON serializations put them on the wire:
//! what a client sends (`Request`, `Ack`, `Interrupt`, `Ping`, `Eof`) and what a server answers (`Chunk`, `Exit`,
//! `Defect`, `Pong`). Every message is an object with `_tag` first, then its fields in the order Effect writes them.
//!
//! A request's `payload`, a chunk's `values` and an exit's value or error are the method's own schemas' encodings; here
//! they are JSON values, which the server decodes and encodes per method.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A request's id: the client's own numbering. Effect's clients send numbers (0, 1, 2…); a hand-written client may send
/// strings. A response names it as it came.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestId::Number(n) => write!(f, "{n}"),
            RequestId::String(s) => f.write_str(s),
        }
    }
}

/// A request as it comes: `{"_tag":"Request","id":0,"tag":"host.info","payload":null,"traceId":…,"spanId":…,
/// "sampled":true,"headers":[["authorization","Bearer …"]]}`. The tracing fields are kept only to be ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: RequestId,
    pub tag: String,
    /// Absent is `undefined`, which a method without a payload takes like `null`.
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_notification: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled: Option<bool>,
}

/// What a client sends, once its `_tag` is known (`FromClientEncoded`).
#[derive(Debug, Clone, PartialEq)]
pub enum FromClient {
    Request(Request),
    /// The client took a stream's chunk: the server may send the next (websocket only).
    Ack {
        request_id: RequestId,
    },
    /// Stop a request (a stream the client no longer reads).
    Interrupt {
        request_id: RequestId,
    },
    Ping,
    /// The client sends nothing more; its connection ends once its requests have.
    Eof,
}

/// Why a line from a client is not a message the server can act on, as the server's answer (a `Defect`) says it.
#[derive(Debug, Clone, PartialEq)]
pub enum Undecodable {
    /// Not an object with a `_tag` the server knows: `Unknown request tag: <tag>`.
    UnknownTag(String),
    /// A request whose id is neither a number nor a string: `Invalid request id: <id>`.
    InvalidRequestId(String),
    /// The fields of a known message don't decode.
    Malformed(String),
}

impl Undecodable {
    /// The defect Effect's server sends for it.
    pub fn defect(&self) -> Value {
        Value::String(match self {
            Undecodable::UnknownTag(tag) => format!("Unknown request tag: {tag}"),
            Undecodable::InvalidRequestId(id) => format!("Invalid request id: {id}"),
            Undecodable::Malformed(reason) => reason.clone(),
        })
    }
}

impl FromClient {
    /// One message, from a parsed NDJSON line.
    pub fn from_value(value: Value) -> Result<FromClient, Undecodable> {
        let tag = value.get("_tag").and_then(Value::as_str).map(str::to_owned);
        let id_of = |v: &Value, field: &str| -> Result<RequestId, Undecodable> {
            match v.get(field) {
                Some(Value::Number(n)) => n
                    .as_i64()
                    .map(RequestId::Number)
                    .ok_or_else(|| Undecodable::InvalidRequestId(n.to_string())),
                Some(Value::String(s)) => Ok(RequestId::String(s.clone())),
                Some(other) => Err(Undecodable::InvalidRequestId(other.to_string())),
                None => Err(Undecodable::InvalidRequestId("undefined".into())),
            }
        };
        match tag.as_deref() {
            Some("Request") => {
                id_of(&value, "id")?;
                serde_json::from_value::<Request>(value)
                    .map(FromClient::Request)
                    .map_err(|e| Undecodable::Malformed(e.to_string()))
            }
            Some("Ack") => Ok(FromClient::Ack {
                request_id: id_of(&value, "requestId")?,
            }),
            Some("Interrupt") => Ok(FromClient::Interrupt {
                request_id: id_of(&value, "requestId")?,
            }),
            Some("Ping") => Ok(FromClient::Ping),
            Some("Eof") => Ok(FromClient::Eof),
            Some(other) => Err(Undecodable::UnknownTag(other.to_owned())),
            None => Err(Undecodable::UnknownTag(match value.get("_tag") {
                Some(v) => v.to_string(),
                None => "undefined".into(),
            })),
        }
    }
}

/// What a server sends (`FromServerEncoded`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum FromServer {
    /// Values of a stream, a non-empty batch.
    Chunk {
        #[serde(rename = "requestId")]
        request_id: RequestId,
        values: Vec<Value>,
    },
    /// How a request ended: its value, or why it didn't give one.
    Exit {
        #[serde(rename = "requestId")]
        request_id: RequestId,
        exit: Exit,
    },
    /// Something wrong with the connection rather than a request.
    Defect {
        defect: Value,
    },
    Pong,
}

/// An `Exit` as Effect's `Schema.Exit` encodes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum Exit {
    /// `value` is absent for a method that answers nothing (`void`).
    Success {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    },
    Failure {
        cause: Vec<Cause>,
    },
}

/// One part of a failed exit's cause.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag")]
pub enum Cause {
    /// An error of the method's (or of its middleware's: `Unauthorized`, `Forbidden`).
    Fail { error: Value },
    /// A defect: a bug, a payload that didn't decode, an unknown method.
    Die { defect: Value },
    /// Stopped: by the client's `Interrupt`, or because the server is going away.
    Interrupt {
        #[serde(rename = "fiberId")]
        fiber_id: Option<i64>,
    },
}

impl FromServer {
    pub fn success(request_id: RequestId, value: Value) -> FromServer {
        FromServer::Exit {
            request_id,
            exit: Exit::Success { value: Some(value) },
        }
    }

    pub fn fail(request_id: RequestId, error: Value) -> FromServer {
        FromServer::Exit {
            request_id,
            exit: Exit::Failure {
                cause: vec![Cause::Fail { error }],
            },
        }
    }

    pub fn die(request_id: RequestId, defect: impl Into<String>) -> FromServer {
        FromServer::Exit {
            request_id,
            exit: Exit::Failure {
                cause: vec![Cause::Die {
                    defect: Value::String(defect.into()),
                }],
            },
        }
    }

    pub fn interrupted(request_id: RequestId, fiber_id: i64) -> FromServer {
        FromServer::Exit {
            request_id,
            exit: Exit::Failure {
                cause: vec![Cause::Interrupt {
                    fiber_id: Some(fiber_id),
                }],
            },
        }
    }

    /// The message as one NDJSON line, newline included.
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("a server message always encodes");
        line.push('\n');
        line
    }
}

/// A request's headers as Effect's `Headers.fromInput` makes them: names in lower case, and a name given twice has its
/// values joined with `", "` (so a relayed client can spoil its own session but never forge one). Anyone can send these,
/// any number of times: the values are joined in place, not copied for each.
pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<Cow<'a, str>> {
    let mut values = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str());
    let mut found = Cow::Borrowed(values.next()?);
    for v in values {
        let joined = found.to_mut();
        joined.push_str(", ");
        joined.push_str(v);
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As many as one request can hold. Copying what's joined for each value takes hours here, and a worker thread with
    /// it, before any token is looked at.
    #[test]
    fn a_header_repeated_a_million_times_is_joined_at_once() {
        let headers = vec![("authorization".to_owned(), "x".to_owned()); 1_000_000];
        let joined = header(&headers, "authorization").unwrap();
        assert_eq!(joined.len(), 3 * headers.len() - 2);
    }

    fn parse(line: &str) -> Result<FromClient, Undecodable> {
        FromClient::from_value(serde_json::from_str(line).unwrap())
    }

    #[test]
    fn decodes_what_the_web_client_sends() {
        // From the React UI's socket (a capture of the TS server's traffic).
        let m = parse(r#"{"_tag":"Request","id":3,"tag":"board.watch","payload":{},"traceId":"b2e0abb9347f51ac9e9e0e7e909e1eda","spanId":"b16770be8e524b83","sampled":true,"headers":[["authorization","Bearer abc"]]}"#).unwrap();
        let FromClient::Request(r) = m else {
            panic!("not a request")
        };
        assert_eq!(r.id, RequestId::Number(3));
        assert_eq!(r.tag, "board.watch");
        assert_eq!(r.payload, serde_json::json!({}));
        assert_eq!(
            header(&r.headers, "Authorization").as_deref(),
            Some("Bearer abc")
        );
        assert_eq!(
            parse(r#"{"_tag":"Ack","requestId":2}"#).unwrap(),
            FromClient::Ack {
                request_id: RequestId::Number(2)
            }
        );
        assert_eq!(parse(r#"{"_tag":"Ping"}"#).unwrap(), FromClient::Ping);
        assert_eq!(parse(r#"{"_tag":"Eof"}"#).unwrap(), FromClient::Eof);
        assert_eq!(
            parse(r#"{"_tag":"Interrupt","requestId":"a"}"#).unwrap(),
            FromClient::Interrupt {
                request_id: RequestId::String("a".into())
            }
        );
    }

    #[test]
    fn refuses_as_effect_does() {
        // The TS server's answers: `{"_tag":"Defect","defect":"Unknown request tag: Nope"}` and
        // `{"_tag":"Defect","defect":"Invalid request id: undefined"}`.
        assert_eq!(
            parse(r#"{"_tag":"Nope"}"#).unwrap_err().defect(),
            "Unknown request tag: Nope"
        );
        assert_eq!(
            parse(r#"{"_tag":"Request","tag":"public.health","payload":null,"headers":[]}"#)
                .unwrap_err()
                .defect(),
            "Invalid request id: undefined"
        );
    }

    #[test]
    fn encodes_as_effect_does() {
        assert_eq!(FromServer::Pong.to_line(), "{\"_tag\":\"Pong\"}\n");
        assert_eq!(
            FromServer::die(RequestId::Number(2), "Unknown request tag: nope.nothing").to_line(),
            "{\"_tag\":\"Exit\",\"requestId\":2,\"exit\":{\"_tag\":\"Failure\",\"cause\":[{\"_tag\":\"Die\",\"defect\":\"Unknown request tag: nope.nothing\"}]}}\n"
        );
        assert_eq!(
            FromServer::fail(
                RequestId::Number(3),
                serde_json::json!({"_tag": "Unauthorized"})
            )
            .to_line(),
            "{\"_tag\":\"Exit\",\"requestId\":3,\"exit\":{\"_tag\":\"Failure\",\"cause\":[{\"_tag\":\"Fail\",\"error\":{\"_tag\":\"Unauthorized\"}}]}}\n"
        );
        assert_eq!(
            FromServer::interrupted(RequestId::Number(10), 2857).to_line(),
            "{\"_tag\":\"Exit\",\"requestId\":10,\"exit\":{\"_tag\":\"Failure\",\"cause\":[{\"_tag\":\"Interrupt\",\"fiberId\":2857}]}}\n"
        );
        assert_eq!(
            FromServer::Chunk {
                request_id: RequestId::String("x".into()),
                values: vec![serde_json::json!(1)]
            }
            .to_line(),
            "{\"_tag\":\"Chunk\",\"requestId\":\"x\",\"values\":[1]}\n"
        );
        assert_eq!(
            FromServer::Exit {
                request_id: RequestId::Number(1),
                exit: Exit::Success { value: None }
            }
            .to_line(),
            "{\"_tag\":\"Exit\",\"requestId\":1,\"exit\":{\"_tag\":\"Success\"}}\n"
        );
    }

    #[test]
    fn joins_a_header_given_twice() {
        let h = vec![
            ("authorization".into(), "Bearer a".into()),
            ("Authorization".into(), "Bearer b".into()),
        ];
        assert_eq!(
            header(&h, "authorization").as_deref(),
            Some("Bearer a, Bearer b")
        );
    }
}
