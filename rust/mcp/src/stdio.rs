//! `huntaway-rs mcp-stdio <url>` (apps/server/src/mcp-stdio.ts, HE-69; docs/plan/07-agents.md, ACP agents): a stdio
//! MCP server that is the board's MCP server at `url` (the streamable HTTP transport, [`crate::transport::http`]), for
//! an agent that only takes stdio MCP servers. Each JSON-RPC message on its stdin is POSTed to `url` with the headers
//! in `HUNTAWAY_MCP_HEADERS` (a JSON object: the run's bearer secret) and the `Mcp-Session-Id` the server gave, if it
//! gave one; each JSON-RPC message of the answer (a JSON body, or the `data` of a server-sent event stream; events
//! without data are skipped) is written to its stdout, one to a line. A notification's 202 writes nothing. Messages
//! are sent as they come, each on its own request (a batch's too), so a long call doesn't hold up the others. A call
//! whose event stream breaks before its answer is asked for again with a GET naming the last event's id
//! (`Last-Event-ID`), every `retry` milliseconds the stream said, up to 120 times. A request the board couldn't answer
//! is answered with a JSON-RPC error. It ends when its stdin ends.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use huntaway_platform::lines::TextLines;
use huntaway_protocol::json_text;
use serde_json::{Value, json};
use tokio::io::BufReader;

/// How many times a broken call's stream is asked for again.
pub const RECONNECTS: usize = 120;
pub const DEFAULT_RETRY_MS: u64 = 5000;
const SESSION_HEADER: &str = "mcp-session-id";

fn warn(s: &str) {
    let _ = writeln!(std::io::stderr(), "huntaway mcp-stdio: {s}");
}

/// The headers from `HUNTAWAY_MCP_HEADERS`: its string fields.
pub fn headers_from(env: Option<&str>) -> Vec<(String, String)> {
    let v: Value = json_text::from_str(env.unwrap_or("{}")).unwrap_or(Value::Null);
    v.as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, x)| x.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// A server-sent event as it is read.
#[derive(Debug, Clone, Default, PartialEq)]
struct SseEvent {
    id: Option<String>,
    data: Option<String>,
    retry: Option<u64>,
}

impl SseEvent {
    fn is_empty(&self) -> bool {
        self.id.is_none() && self.data.is_none() && self.retry.is_none()
    }

    /// One line of an event stream: the event it ended (a blank line), if any.
    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            let done = std::mem::take(self);
            return (!done.is_empty()).then_some(done);
        }
        if line.starts_with(':') {
            return None;
        }
        let (key, value) = match line.find(':') {
            Some(at) => (
                &line[..at],
                line[at + 1..].strip_prefix(' ').unwrap_or(&line[at + 1..]),
            ),
            None => (line, ""),
        };
        match key {
            "data" => {
                self.data = Some(match self.data.take() {
                    None => value.to_owned(),
                    Some(d) => format!("{d}\n{value}"),
                })
            }
            "id" => self.id = Some(value.to_owned()),
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                self.retry = value.parse().ok()
            }
            _ => {}
        }
        None
    }
}

/// What a response delivered: whether the answer came, and where its stream may be picked up again.
struct Read {
    answered: bool,
    last: Option<String>,
    retry: u64,
}

struct Bridge {
    client: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    session: Mutex<Option<String>>,
    out: Mutex<Box<dyn Write + Send>>,
}

fn same_id(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

impl Bridge {
    /// A message to the agent, a whole line at once; true if it is the answer to request `id`.
    fn deliver(&self, message: &Value, id: Option<&Value>) -> bool {
        let line = format!("{}\n", crate::js::stringify(message));
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
        match (id, message.as_object()) {
            (Some(id), Some(m)) => {
                m.get("id").is_some_and(|x| same_id(x, id)) && !m.contains_key("method")
            }
            _ => false,
        }
    }

    /// A JSON-RPC error answering request `id`.
    fn error(&self, id: &Value, message: &str) {
        self.deliver(
            &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": message } }),
            Some(id),
        );
    }

    fn request(&self, method: reqwest::Method, accept: &str) -> reqwest::RequestBuilder {
        let mut r = self.client.request(method, &self.url);
        for (k, v) in &self.headers {
            r = r.header(k.as_str(), v.as_str());
        }
        r = r.header("accept", accept);
        if let Some(s) = self
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            r = r.header(SESSION_HEADER, s);
        }
        r
    }

    /// A response's messages delivered (its session id kept).
    async fn read(&self, response: reqwest::Response, id: Option<&Value>) -> Read {
        if let Some(sid) = response
            .headers()
            .get(SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            && !sid.is_empty()
        {
            *self.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(sid.to_owned());
        }
        let sse = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|c| c.contains("text/event-stream"));
        let mut read = Read {
            answered: false,
            last: None,
            retry: DEFAULT_RETRY_MS,
        };
        if sse {
            let mut event = SseEvent::default();
            let mut buffer: Vec<u8> = Vec::new();
            let mut stream = response.bytes_stream();
            let mut on_line = |line: &str, read: &mut Read| {
                let Some(e) = event.line(line.strip_suffix('\r').unwrap_or(line)) else {
                    return;
                };
                read.last = e.id.or(read.last.take());
                read.retry = e.retry.unwrap_or(read.retry);
                let Some(data) = e.data.filter(|d| !d.trim().is_empty()) else {
                    return;
                };
                match json_text::from_str::<Value>(&data) {
                    Err(_) => warn(&format!(
                        "skipping an event that isn't JSON: {}",
                        data.chars().take(200).collect::<String>()
                    )),
                    Ok(v) => {
                        if self.deliver(&v, id) {
                            read.answered = true;
                        }
                    }
                }
            };
            while let Some(Ok(chunk)) = stream.next().await {
                buffer.extend_from_slice(&chunk);
                while let Some(at) = buffer.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buffer.drain(..=at).collect();
                    let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
                    on_line(&line, &mut read);
                }
            }
            if !buffer.is_empty() {
                let line = String::from_utf8_lossy(&buffer).into_owned();
                on_line(&line, &mut read);
            }
            return read;
        }
        let body = response.text().await.unwrap_or_default();
        let v: Option<Value> = if body.trim().is_empty() {
            None
        } else {
            json_text::from_str(&body).ok()
        };
        let messages = match v {
            Some(Value::Array(all)) => all,
            Some(v) => vec![v],
            None => Vec::new(),
        };
        for m in &messages {
            if self.deliver(m, id) {
                read.answered = true;
            }
        }
        read
    }

    /// A request's broken stream picked up again until its answer comes, or the board says it lost it.
    async fn pick_up(&self, id: &Value, broken: Read) {
        let mut got = broken;
        let mut attempt = 0;
        while !got.answered && attempt < RECONNECTS {
            let Some(last) = got.last.clone() else { break };
            attempt += 1;
            tokio::time::sleep(Duration::from_millis(got.retry)).await;
            let again = self
                .request(reqwest::Method::GET, "text/event-stream")
                .header("last-event-id", last.as_str())
                .send()
                .await;
            let Ok(again) = again else { continue };
            if again.status().as_u16() >= 400 {
                return self.error(
                    id,
                    &format!(
                        "the board lost this call ({}): call it again",
                        again.status().as_u16()
                    ),
                );
            }
            let next = self.read(again, Some(id)).await;
            got = Read {
                answered: next.answered,
                last: next.last.or(Some(last)),
                retry: next.retry,
            };
        }
        if !got.answered {
            self.error(id, "the board's answer didn't come: call it again");
        }
    }

    /// One message from the agent, sent to the board and its answer delivered.
    async fn forward(&self, message: Value) {
        let Value::Object(m) = &message else {
            let text = crate::js::stringify(&message);
            return warn(&format!(
                "skipping a line that isn't a JSON-RPC message: {}",
                text.chars().take(200).collect::<String>()
            ));
        };
        let line = crate::js::stringify(&message);
        // Only a request (an id and a method) is answered.
        let id = m
            .get("id")
            .filter(|i| m.contains_key("method") && !i.is_null())
            .cloned();
        let sent = self
            .request(reqwest::Method::POST, "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(line)
            .send()
            .await;
        let response = match sent {
            Err(e) => {
                let why = format!("couldn't reach the board: {e}");
                return match &id {
                    None => warn(&why),
                    Some(id) => self.error(id, &why),
                };
            }
            Ok(r) => r,
        };
        let status = response.status().as_u16();
        if status == 202 || status == 204 {
            return;
        }
        if status >= 400 {
            let body = response.text().await.unwrap_or_default();
            let head: String = body.chars().take(500).collect();
            let Some(id) = &id else {
                return warn(&format!("the board answered {status}: {head}"));
            };
            // A JSON-RPC error in the body is the server's answer.
            return match json_text::from_str::<Value>(&body) {
                Ok(Value::Object(mut v)) if v.contains_key("error") => {
                    v.insert("id".into(), id.clone());
                    self.deliver(&Value::Object(v), Some(id));
                }
                _ => self.error(id, &format!("the board answered {status}: {head}")),
            };
        }
        let got = self.read(response, id.as_ref()).await;
        if let Some(id) = &id
            && !got.answered
        {
            self.pick_up(id, got).await;
        }
    }
}

/// Runs the bridge on the process's stdin and stdout until its stdin ends: 0, or 1 with what was wrong.
pub async fn run(url: &str, headers: Vec<(String, String)>) -> i32 {
    run_on(
        url,
        headers,
        tokio::io::stdin(),
        Box::new(std::io::stdout()),
    )
    .await
}

/// The bridge, reading messages from `input` and writing to `out`, until `input` ends. What it is still forwarding
/// stops with it (as the process exits).
pub async fn run_on(
    url: &str,
    headers: Vec<(String, String)>,
    input: impl tokio::io::AsyncRead + Unpin,
    out: Box<dyn Write + Send>,
) -> i32 {
    if url.is_empty() {
        warn("usage: huntaway mcp-stdio <url>");
        return 1;
    }
    let bridge = Arc::new(Bridge {
        client: huntaway_platform::http::client(),
        url: url.to_owned(),
        headers,
        session: Mutex::new(None),
        out: Mutex::new(out),
    });
    let mut forwarding = tokio::task::JoinSet::new();
    let mut lines = TextLines::new(BufReader::new(input));
    while let Some(line) = lines.next().await {
        if line.trim().is_empty() {
            continue;
        }
        let messages = match json_text::from_str::<Value>(&line) {
            Ok(Value::Array(all)) => all,
            Ok(v) => vec![v],
            Err(_) => vec![Value::String(line)],
        };
        // A batch's messages are sent each on its own, as the board's server takes no batches.
        for m in messages {
            let b = bridge.clone();
            forwarding.spawn(async move { b.forward(m).await });
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_line_by_line() {
        let mut e = SseEvent::default();
        let mut got = Vec::new();
        for l in [
            "id: a",
            "retry: 5000",
            "data: ",
            "",
            ": keepalive",
            "",
            "id: a",
            "event: message",
            "data: {\"x\":1}",
            "data: 2",
            "",
        ] {
            got.extend(e.line(l));
        }
        assert_eq!(
            got,
            vec![
                SseEvent {
                    id: Some("a".into()),
                    data: Some("".into()),
                    retry: Some(5000)
                },
                SseEvent {
                    id: Some("a".into()),
                    data: Some("{\"x\":1}\n2".into()),
                    retry: None
                },
            ]
        );
    }

    #[test]
    fn its_headers() {
        assert_eq!(
            headers_from(Some(r#"{"Authorization":"Bearer s","n":1}"#)),
            vec![("Authorization".to_owned(), "Bearer s".to_owned())]
        );
        assert!(headers_from(None).is_empty() && headers_from(Some("nope")).is_empty());
    }
}
