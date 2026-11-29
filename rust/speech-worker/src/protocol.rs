//! What the server and its speech worker say to each other (apps/server/src/speech/workerProtocol.ts), a JSON value a
//! line. Each request has an `id` its answer echoes, so the server takes only the answer to what it asked (never one
//! left by a request it gave up on, nor a line native code wrote to stdout). The same lines as the TS worker's, so
//! either worker serves either server.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A request: what to do, and the id its answer echoes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRequest {
    #[serde(flatten)]
    pub ask: Ask,
    pub id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Ask {
    /// Transcribe `audio` (base64 of 16 kHz mono 16-bit PCM) with the model in the file `model`.
    Transcribe { model: String, audio: String },
    /// The SHA-256 of the file `path`, read as a stream: a model's download is checked here, so the server never holds
    /// the whole of a model in memory at once.
    Sha256 { path: String },
}

/// What it heard (or the file's hash, in hex), or why it couldn't: `{"id":1,"ok":true,"text":"…"}` or
/// `{"id":1,"ok":false,"error":"…"}`; `id` -1 for a line that wasn't a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerAnswer {
    pub id: i64,
    pub result: Result<String, String>,
}

/// The id of the answer to a line that wasn't a request.
pub const NOT_A_REQUEST: i64 = -1;

#[derive(Serialize, Deserialize)]
struct Wire {
    id: i64,
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Serialize for WorkerAnswer {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let (ok, text, error) = match &self.result {
            Ok(text) => (true, Some(text.clone()), None),
            Err(error) => (false, None, Some(error.clone())),
        };
        Wire {
            id: self.id,
            ok,
            text,
            error,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for WorkerAnswer {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = Wire::deserialize(d)?;
        let result = match (w.ok, w.text, w.error) {
            (true, Some(text), _) => Ok(text),
            (false, _, Some(error)) => Err(error),
            (true, None, _) => return Err(D::Error::missing_field("text")),
            (false, _, None) => return Err(D::Error::missing_field("error")),
        };
        Ok(WorkerAnswer { id: w.id, result })
    }
}

impl WorkerAnswer {
    /// The answer's line, without its newline.
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("an answer always encodes")
    }

    /// A line of the worker's stdout as an answer; None for one that isn't (stray output).
    pub fn from_line(line: &str) -> Option<WorkerAnswer> {
        serde_json::from_str(line).ok()
    }
}

impl WorkerRequest {
    /// The request's line, without its newline.
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("a request always encodes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_as_the_ts_workers() {
        // As the TS server writes them (`{...request, id}`) and its worker answers.
        let r: WorkerRequest =
            serde_json::from_str(r#"{"kind":"sha256","path":"/m.gguf","id":3}"#).unwrap();
        assert_eq!(
            r,
            WorkerRequest {
                id: 3,
                ask: Ask::Sha256 {
                    path: "/m.gguf".into()
                }
            }
        );
        assert_eq!(r.to_line(), r#"{"kind":"sha256","path":"/m.gguf","id":3}"#);
        let t = WorkerRequest {
            id: 0,
            ask: Ask::Transcribe {
                model: "/m".into(),
                audio: "AAAA".into(),
            },
        };
        assert_eq!(
            t.to_line(),
            r#"{"kind":"transcribe","model":"/m","audio":"AAAA","id":0}"#
        );
        let ok = WorkerAnswer {
            id: 0,
            result: Ok("hi".into()),
        };
        assert_eq!(ok.to_line(), r#"{"id":0,"ok":true,"text":"hi"}"#);
        let no = WorkerAnswer {
            id: -1,
            result: Err("the request isn't one".into()),
        };
        assert_eq!(
            no.to_line(),
            r#"{"id":-1,"ok":false,"error":"the request isn't one"}"#
        );
        assert_eq!(WorkerAnswer::from_line(&ok.to_line()), Some(ok));
        assert_eq!(WorkerAnswer::from_line("ggml: hello"), None);
        assert_eq!(WorkerAnswer::from_line(r#"{"id":1,"ok":true}"#), None);
        assert!(serde_json::from_str::<WorkerRequest>(r#"{"id":1,"kind":"nope"}"#).is_err());
    }
}
