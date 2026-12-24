//! `huntaway mcp-stdio <url>`: an MCP server over http, on the input and output of an agent that takes no other.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::task::JoinSet;

use crate::platform::lock::held;
use crate::platform::text::head;

const RECONNECTS: usize = 120;
const RETRY: Duration = Duration::from_secs(5);
const SESSION: &str = "mcp-session-id";

fn warn(why: &str) {
    let _ = writeln!(std::io::stderr(), "huntaway mcp-stdio: {why}");
}
/// Gives the agent a message; whether that answers its request.
fn deliver(message: &Value, id: Option<&Value>) -> bool {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}").and_then(|()| out.flush());
    id.is_some_and(|id| message["id"] == *id) && message.get("method").is_none()
}
fn failed(id: &Value, why: &str) {
    deliver(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": why}}), Some(id));
}

/// Events of a stream, out of its bytes as they come.
#[derive(Debug, Default)]
struct Events {
    rest: Vec<u8>,
    data: Option<String>,
    ready: VecDeque<String>,
    last_id: Option<String>,
    retry: Option<u64>,
}
impl Events {
    fn add(&mut self, bytes: &[u8]) {
        self.rest.extend_from_slice(bytes);
        while let Some(end) = self.rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            self.line(line.trim_end_matches(['\n', '\r']));
        }
    }
    fn line(&mut self, line: &str) {
        if line.is_empty() {
            return self.ready.extend(self.data.take().filter(|d| !d.trim().is_empty()));
        }
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "data" => match &mut self.data {
                Some(data) => *data += &format!("\n{value}"),
                None => self.data = Some(value.to_owned()),
            },
            "id" => self.last_id = Some(value.to_owned()),
            "retry" => self.retry = value.parse().ok().or(self.retry),
            _ => {}
        }
    }
}

struct Board {
    client: Client,
    url: String,
    session: Mutex<Option<String>>,
}
/// How far an answer was read.
struct Read {
    answered: bool,
    last_id: Option<String>,
    retry: Duration,
}

impl Board {
    fn with_session(&self, request: RequestBuilder, accept: &'static str) -> RequestBuilder {
        let request = request.header(ACCEPT, accept);
        match &*held(&self.session) {
            Some(session) => request.header(SESSION, session),
            None => request,
        }
    }

    async fn read(&self, response: Response, id: Option<&Value>) -> Read {
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).filter(|v| !v.is_empty()).map(str::to_owned);
        if let Some(session) = header(SESSION) {
            *held(&self.session) = Some(session);
        }
        let mut read = Read { answered: false, last_id: None, retry: RETRY };
        if !header("content-type").is_some_and(|t| t.contains("text/event-stream")) {
            let body: Value = serde_json::from_str(&response.text().await.unwrap_or_default()).unwrap_or_default();
            for message in each(body).iter().filter(|m| !m.is_null()) {
                read.answered |= deliver(message, id);
            }
            return read;
        }
        let (mut stream, mut events) = (response.bytes_stream(), Events::default());
        while let Some(Ok(bytes)) = stream.next().await {
            events.add(&bytes);
            for data in events.ready.drain(..) {
                match serde_json::from_str(&data) {
                    Ok(message) => read.answered |= deliver(&message, id),
                    Err(_) => warn(&format!("skipping an event that isn't JSON: {}", head(&data, 200))),
                }
            }
        }
        read.last_id = events.last_id;
        read.retry = events.retry.map_or(RETRY, Duration::from_millis);
        read
    }

    /// Goes on with an answer whose stream broke off.
    async fn pick_up(&self, id: &Value, mut got: Read) {
        for _ in 0..RECONNECTS {
            let Some(last) = got.last_id.clone().filter(|_| !got.answered) else { break };
            tokio::time::sleep(got.retry).await;
            let request = self.client.get(&self.url).header("last-event-id", &last);
            let Ok(response) = self.with_session(request, "text/event-stream").send().await else { continue };
            if response.status().as_u16() >= 400 {
                return failed(id, &format!("the board lost this call ({}): call it again", response.status().as_u16()));
            }
            got = self.read(response, Some(id)).await;
            got.last_id = got.last_id.or(Some(last));
        }
        if !got.answered {
            failed(id, "the board's answer didn't come: call it again");
        }
    }

    async fn forward(&self, message: Value) {
        if !message.is_object() {
            return warn(&format!("skipping a line that isn't a JSON-RPC message: {}", head(&message.to_string(), 200)));
        }
        let id = Some(&message["id"]).filter(|id| !id.is_null() && message.get("method").is_some());
        let say = |why: String| id.map_or_else(|| warn(&why), |id| failed(id, &why));
        let request = self.client.post(&self.url).header(CONTENT_TYPE, "application/json").body(message.to_string());
        let response = match self.with_session(request, "application/json, text/event-stream").send().await {
            Ok(response) => response,
            Err(e) => return say(format!("couldn't reach the board: {e}")),
        };
        let status = response.status().as_u16();
        if status == 202 || status == 204 {
            return;
        }
        if status >= 400 {
            let body = response.text().await.unwrap_or_default();
            let said = serde_json::from_str::<Value>(&body).ok().filter(|v| v.get("error").is_some());
            return match (id, said) {
                (Some(id), Some(mut said)) => {
                    said["id"] = id.clone();
                    deliver(&said, Some(id));
                }
                _ => say(format!("the board answered {status}: {}", head(&body, 500))),
            };
        }
        let got = self.read(response, id).await;
        if let Some(id) = id.filter(|_| !got.answered) {
            self.pick_up(id, got).await;
        }
    }
}
fn each(value: Value) -> Vec<Value> {
    match value {
        Value::Array(all) => all,
        one => vec![one],
    }
}

pub async fn run(url: Option<&String>) -> u8 {
    let Some(url) = url else {
        warn("usage: huntaway mcp-stdio <url>");
        return 1;
    };
    let given: Value = std::env::var("HUNTAWAY_MCP_HEADERS").ok().and_then(|h| serde_json::from_str(&h).ok()).unwrap_or_default();
    let mut headers = HeaderMap::new();
    for (name, value) in given.as_object().into_iter().flatten() {
        if let (Ok(name), Some(Ok(value))) = (name.parse::<HeaderName>(), value.as_str().map(HeaderValue::from_str)) {
            headers.insert(name, value);
        }
    }
    let client = match Client::builder().default_headers(headers).build() {
        Ok(client) => client,
        Err(e) => {
            warn(&e.to_string());
            return 1;
        }
    };
    let board = &*Box::leak(Box::new(Board { client, url: url.clone(), session: Mutex::default() }));
    let (mut lines, mut calls) = (BufReader::new(tokio::io::stdin()).lines(), JoinSet::new());
    while let Ok(Some(line)) = lines.next_line().await {
        while calls.try_join_next().is_some() {}
        if !line.trim().is_empty() {
            for message in each(serde_json::from_str(&line).unwrap_or(Value::String(line))) {
                calls.spawn(board.forward(message));
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_as_they_come() {
        let mut events = Events::default();
        events.add(b": hello\r\nid: 4\nretry: 20\n\ndata: {\"a\":\ndata: 1}\n");
        assert!(events.ready.is_empty());
        events.add(b"\ndata:x");
        assert_eq!((events.ready.pop_front().as_deref(), events.last_id.as_deref(), events.retry), (Some("{\"a\":\n1}"), Some("4"), Some(20)));
        events.add(b"y\n\n");
        assert_eq!(events.ready.pop_front().as_deref(), Some("xy"));
    }
}
