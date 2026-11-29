//! Effect RPC's messages as a client sends them (effect 4.1.4, `RpcMessage.ts`'s `FromClientEncoded`), and how a call
//! ends when it doesn't succeed. What the server sends is huntaway-protocol's `FromServer`.
//!
//! To move: `ClientMessage` belongs in `huntaway_protocol::envelope` beside `FromClient` (which decodes the same
//! messages on the server's side); it is here until the protocol crate's contract work (R1.2, R1.3) has settled.

use huntaway_protocol::envelope::{Cause, Exit};
use serde::Serialize;
use serde_json::Value;

/// What a client sends, encoded as Effect's client does: `_tag` first, then the fields in its order.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "_tag")]
pub enum ClientMessage {
    /// `{"_tag":"Request","id":3,"tag":"board.watch","payload":{},"headers":[["authorization","Bearer …"]]}`. The
    /// tracing fields Effect's client adds (`traceId`, `spanId`, `sampled`) are optional and not sent.
    Request {
        id: i64,
        tag: String,
        payload: Value,
        headers: Vec<(String, String)>,
    },
    /// The client took a stream's chunk: the server sends the next.
    Ack {
        #[serde(rename = "requestId")]
        request_id: i64,
    },
    /// Stop a request (a stream nothing reads any more).
    Interrupt {
        #[serde(rename = "requestId")]
        request_id: i64,
    },
    Ping,
    Eof,
}

impl ClientMessage {
    /// The message as one NDJSON line, newline included.
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("a client message always encodes");
        line.push('\n');
        line
    }
}

/// Why a call gave no value.
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    /// One of the method's errors, or the session's (`Unauthorized`, `Forbidden`): the encoded tagged error, such as
    /// `{"_tag":"NotFound","what":"task","id":"x"}`.
    Failed(Value),
    /// A defect: a bug, a payload the server couldn't decode, a method it doesn't have (`Unknown request tag: …`).
    Died(Value),
    /// Stopped by the server (it is shutting down) or by this end.
    Interrupted,
    /// The connection went, or there is none: the host can't be reached now.
    Disconnected(String),
    /// What came isn't what the method answers.
    Decode(String),
}

impl CallError {
    /// The tag of a method's error (`NotFound`, `Unauthorized`…), if that is what it is.
    pub fn tag(&self) -> Option<&str> {
        match self {
            CallError::Failed(e) => e.get("_tag").and_then(Value::as_str),
            _ => None,
        }
    }

    pub fn is_tagged(&self, tag: &str) -> bool {
        self.tag() == Some(tag)
    }

    /// From a failed exit's cause, as Effect's client squashes it: the first error, else the first defect, else an
    /// interruption.
    pub fn from_cause(cause: &[Cause]) -> CallError {
        if let Some(error) = cause.iter().find_map(|c| match c {
            Cause::Fail { error } => Some(error.clone()),
            _ => None,
        }) {
            return CallError::Failed(error);
        }
        if let Some(defect) = cause.iter().find_map(|c| match c {
            Cause::Die { defect } => Some(defect.clone()),
            _ => None,
        }) {
            return CallError::Died(defect);
        }
        CallError::Interrupted
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // As the React page says a host's tagged error (apps/web/src/state/mutation.ts, `errorText`): they have no
            // message of their own, what they say is in their fields.
            CallError::Failed(e) => match e.get("_tag").and_then(Value::as_str) {
                Some(tag) => {
                    let text = |k: &str| e.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
                    let (what, id, field, reason, detail) = (
                        text("what"),
                        text("id"),
                        text("field"),
                        text("reason"),
                        text("detail"),
                    );
                    match tag {
                        "NotFound" => write!(
                            f,
                            "No {}{} here.",
                            what.unwrap_or("such thing"),
                            id.map(|i| format!(" {i}")).unwrap_or_default()
                        ),
                        "Invalid" => match field {
                            Some(field) => write!(f, "{field}: {}", reason.unwrap_or("not valid")),
                            None => f.write_str(reason.unwrap_or("Not valid.")),
                        },
                        "Conflict" => f.write_str(
                            detail
                                .or(reason)
                                .unwrap_or("It conflicts with the board as it is now."),
                        ),
                        "Unavailable" => {
                            if let Some(w) = what {
                                let mut c = w.chars();
                                let first = c
                                    .next()
                                    .map(|c| c.to_uppercase().to_string())
                                    .unwrap_or_default();
                                write!(f, "{first}{}: ", c.as_str())?;
                            }
                            f.write_str(reason.unwrap_or("not available"))
                        }
                        _ => f.write_str(text("message").or(reason).or(detail).unwrap_or(tag)),
                    }
                }
                None => write!(f, "{e}"),
            },
            CallError::Died(d) => match d.as_str() {
                Some(s) => f.write_str(s),
                None => write!(f, "{d}"),
            },
            CallError::Interrupted => f.write_str("interrupted"),
            CallError::Disconnected(why) => write!(f, "disconnected: {why}"),
            CallError::Decode(why) => write!(f, "unexpected answer: {why}"),
        }
    }
}

impl std::error::Error for CallError {}

/// A call's exit as its value or why it gave none. A method that answers nothing (`void`) gives `null`.
pub fn exit_result(exit: Exit) -> Result<Value, CallError> {
    match exit {
        Exit::Success { value } => Ok(value.unwrap_or(Value::Null)),
        Exit::Failure { cause } => Err(CallError::from_cause(&cause)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_as_effects_client_does() {
        // As the React UI's socket sends them (rust/server/tests/fixtures/ts-board-capture.jsonl), less the tracing.
        let request = ClientMessage::Request {
            id: 3,
            tag: "board.watch".into(),
            payload: json!({}),
            headers: vec![("authorization".into(), "Bearer abc".into())],
        };
        assert_eq!(
            request.to_line(),
            "{\"_tag\":\"Request\",\"id\":3,\"tag\":\"board.watch\",\"payload\":{},\"headers\":[[\"authorization\",\"Bearer abc\"]]}\n"
        );
        assert_eq!(
            ClientMessage::Ack { request_id: 2 }.to_line(),
            "{\"_tag\":\"Ack\",\"requestId\":2}\n"
        );
        assert_eq!(
            ClientMessage::Interrupt { request_id: 10 }.to_line(),
            "{\"_tag\":\"Interrupt\",\"requestId\":10}\n"
        );
        assert_eq!(ClientMessage::Ping.to_line(), "{\"_tag\":\"Ping\"}\n");
        assert_eq!(ClientMessage::Eof.to_line(), "{\"_tag\":\"Eof\"}\n");
    }

    #[test]
    fn what_the_server_sends_back_round_trips_through_the_protocol_crate() {
        // The server's side decodes what this end encodes.
        let line = ClientMessage::Request {
            id: 7,
            tag: "host.info".into(),
            payload: Value::Null,
            headers: vec![],
        }
        .to_line();
        let decoded = huntaway_protocol::envelope::FromClient::from_value(
            serde_json::from_str(&line).unwrap(),
        )
        .unwrap();
        let huntaway_protocol::envelope::FromClient::Request(r) = decoded else {
            panic!("not a request")
        };
        assert_eq!(r.tag, "host.info");
        assert_eq!(r.id, huntaway_protocol::envelope::RequestId::Number(7));
    }

    #[test]
    fn a_failed_exit_is_its_error_then_its_defect() {
        let cause = vec![
            Cause::Die {
                defect: json!("boom"),
            },
            Cause::Fail {
                error: json!({"_tag": "NotFound", "what": "task", "id": "x"}),
            },
        ];
        let e = CallError::from_cause(&cause);
        assert!(e.is_tagged("NotFound"));
        assert_eq!(
            CallError::from_cause(&cause[..1]),
            CallError::Died(json!("boom"))
        );
        assert_eq!(
            CallError::from_cause(&[Cause::Interrupt { fiber_id: Some(1) }]),
            CallError::Interrupted
        );
        assert_eq!(exit_result(Exit::Success { value: None }), Ok(Value::Null));
    }
}
