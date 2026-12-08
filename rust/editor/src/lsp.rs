//! A language server client (HE-141, G4.3): JSON-RPC over text frames, one message to a frame, as the host's
//! `/api/lsp/<ticket>` socket carries them (docs/plan/16-learning.md, "Language servers"). What Monaco's client
//! (`monaco-lsp-client`) does for a guide's editors: `initialize` (the host fills in the folders), the documents opened,
//! changed (whole: every server takes that) and closed, hovers, completions, definitions, and the diagnostics a server
//! publishes. A server's own requests (`workspace/configuration`, progress) are answered with nothing.
//!
//! GPUI-free: frames go out on a channel and come in by [`LspClient::received`], so the owner carries them on any
//! socket (huntaway-ui's learning module: huntaway-client's websocket), and a test feeds them by hand. Positions are the
//! protocol's (lines, UTF-16 units); [`position_of`] and [`offset_of`] turn them into byte offsets of a text.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures::channel::{mpsc, oneshot};
use serde_json::{Value, json};

/// A place in a file, as a definition gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub uri: String,
    /// From 0.
    pub line: u32,
    pub character: u32,
}

/// A diagnostic as a server publishes it, in its positions.
#[derive(Clone, Debug, PartialEq)]
pub struct LspDiagnostic {
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub severity: u64,
    pub message: String,
    pub source: Option<String>,
}

/// An item of a completion list.
#[derive(Clone, Debug, PartialEq)]
pub struct LspCompletion {
    pub label: String,
    pub detail: Option<String>,
    /// What picking it puts in place of the word typed.
    pub insert: String,
    pub kind: Option<u64>,
    pub sort: String,
}

type Pending = HashMap<i64, (String, oneshot::Sender<Result<Value, String>>)>;
type Watcher = Rc<dyn Fn(&str)>;

struct Inner {
    send: mpsc::UnboundedSender<String>,
    next: i64,
    pending: Pending,
    /// The last diagnostics published, by document.
    diagnostics: HashMap<String, Vec<LspDiagnostic>>,
    on_diagnostics: Vec<Watcher>,
    versions: HashMap<String, i64>,
    capabilities: Value,
    closed: Option<String>,
}

/// A connection to one language server. Clones share it.
#[derive(Clone)]
pub struct LspClient(Rc<RefCell<Inner>>);

/// The client's capabilities: what Monaco's client says of what a guide's editor uses.
fn capabilities() -> Value {
    json!({
        "textDocument": {
            "synchronization": { "didSave": false, "dynamicRegistration": false },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "completion": {
                "completionItem": { "snippetSupport": false, "documentationFormat": ["markdown", "plaintext"] },
                "contextSupport": true
            },
            "definition": { "linkSupport": true },
            "publishDiagnostics": { "relatedInformation": false }
        },
        "workspace": { "workspaceFolders": true, "configuration": true },
        "general": { "positionEncodings": ["utf-16"] }
    })
}

impl LspClient {
    /// A client sending its frames on `send`.
    pub fn new(send: mpsc::UnboundedSender<String>) -> Self {
        LspClient(Rc::new(RefCell::new(Inner {
            send,
            next: 1,
            pending: HashMap::new(),
            diagnostics: HashMap::new(),
            on_diagnostics: vec![],
            versions: HashMap::new(),
            capabilities: Value::Null,
            closed: None,
        })))
    }

    fn write(&self, message: Value) {
        let _ = self.0.borrow().send.unbounded_send(message.to_string());
    }

    /// Asks `method`; its answer's `result`, or the error's message.
    pub fn request(
        &self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, String>> + 'static {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut inner = self.0.borrow_mut();
            if let Some(why) = &inner.closed {
                let _ = tx.send(Err(why.clone()));
                None
            } else {
                let id = inner.next;
                inner.next += 1;
                inner.pending.insert(id, (method.to_string(), tx));
                Some(id)
            }
        };
        if let Some(id) = id {
            self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        }
        async move {
            rx.await
                .unwrap_or_else(|_| Err("the language server went away".into()))
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        if self.0.borrow().closed.is_none() {
            self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
        }
    }

    /// A frame from the server.
    pub fn received(&self, frame: &str) {
        let Ok(message) = huntaway_protocol::json_text::from_str::<Value>(frame) else {
            return;
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            // A request of the server's: answered with nothing.
            (Some(m), Some(id)) => {
                let result = if m == "workspace/configuration" {
                    let n = message["params"]["items"].as_array().map_or(0, Vec::len);
                    Value::Array(vec![Value::Null; n])
                } else {
                    Value::Null
                };
                self.write(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            }
            (Some("textDocument/publishDiagnostics"), None) => {
                let uri = message["params"]["uri"].as_str().unwrap_or("").to_string();
                let list = message["params"]["diagnostics"]
                    .as_array()
                    .map(|a| a.iter().filter_map(diagnostic).collect())
                    .unwrap_or_default();
                let watchers = {
                    let mut inner = self.0.borrow_mut();
                    inner.diagnostics.insert(uri.clone(), list);
                    inner.on_diagnostics.clone()
                };
                for w in watchers {
                    w(&uri);
                }
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                let Some(id) = id.as_i64() else { return };
                let Some((_, tx)) = self.0.borrow_mut().pending.remove(&id) else {
                    return;
                };
                let answer = match message.get("error") {
                    Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = tx.send(answer);
            }
            (None, None) => {}
        }
    }

    /// The connection closed: what waits is answered with `why`, and nothing more is sent.
    pub fn closed(&self, why: &str) {
        let pending: Vec<_> = {
            let mut inner = self.0.borrow_mut();
            inner.closed = Some(why.to_string());
            inner.pending.drain().collect()
        };
        for (_, (_, tx)) in pending {
            let _ = tx.send(Err(why.to_string()));
        }
    }

    pub fn is_closed(&self) -> bool {
        self.0.borrow().closed.is_some()
    }

    /// Calls `f` with a document's address when its diagnostics are published.
    pub fn on_diagnostics(&self, f: impl Fn(&str) + 'static) {
        self.0.borrow_mut().on_diagnostics.push(Rc::new(f));
    }

    pub fn diagnostics(&self, uri: &str) -> Vec<LspDiagnostic> {
        self.0
            .borrow()
            .diagnostics
            .get(uri)
            .cloned()
            .unwrap_or_default()
    }

    /// `initialize` (no root: the host gives its folders), then `initialized`. The server's capabilities.
    pub async fn initialize(&self) -> Result<Value, String> {
        let r = self
            .request(
                "initialize",
                json!({
                    "processId": null,
                    "clientInfo": { "name": "huntaway" },
                    "rootUri": null,
                    "capabilities": capabilities(),
                    "workspaceFolders": null
                }),
            )
            .await?;
        self.0.borrow_mut().capabilities = r["capabilities"].clone();
        self.notify("initialized", json!({}));
        Ok(r)
    }

    /// The characters the server asks completions on.
    pub fn trigger_characters(&self) -> Vec<char> {
        self.0.borrow().capabilities["completionProvider"]["triggerCharacters"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str()?.chars().last())
                    .collect()
            })
            .unwrap_or_else(|| vec!['.'])
    }

    pub fn did_open(&self, uri: &str, language: &str, text: &str) {
        self.0.borrow_mut().versions.insert(uri.to_string(), 1);
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri, "languageId": language, "version": 1, "text": text } }),
        );
    }

    /// The document as it is now, whole.
    pub fn did_change(&self, uri: &str, text: &str) {
        let version = {
            let mut inner = self.0.borrow_mut();
            let v = inner.versions.entry(uri.to_string()).or_insert(1);
            *v += 1;
            *v
        };
        self.notify(
            "textDocument/didChange",
            json!({ "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": text }] }),
        );
    }

    pub fn did_close(&self, uri: &str) {
        self.0.borrow_mut().versions.remove(uri);
        self.notify(
            "textDocument/didClose",
            json!({ "textDocument": { "uri": uri } }),
        );
    }

    pub fn is_open(&self, uri: &str) -> bool {
        self.0.borrow().versions.contains_key(uri)
    }

    /// A hover's text, as Markdown (a server's plain text and code given as Monaco shows them).
    pub fn hover(
        &self,
        uri: &str,
        pos: (u32, u32),
    ) -> impl Future<Output = Option<String>> + 'static {
        let r = self.request(
            "textDocument/hover",
            json!({ "textDocument": { "uri": uri }, "position": { "line": pos.0, "character": pos.1 } }),
        );
        async move { hover_markdown(&r.await.ok()?) }
    }

    pub fn completion(
        &self,
        uri: &str,
        pos: (u32, u32),
        trigger: Option<char>,
    ) -> impl Future<Output = Vec<LspCompletion>> + 'static {
        let context = match trigger {
            Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string() }),
            None => json!({ "triggerKind": 1 }),
        };
        let r = self.request(
            "textDocument/completion",
            json!({ "textDocument": { "uri": uri }, "position": { "line": pos.0, "character": pos.1 }, "context": context }),
        );
        async move {
            let v = r.await.unwrap_or(Value::Null);
            let items = v
                .get("items")
                .and_then(Value::as_array)
                .or_else(|| v.as_array())
                .cloned()
                .unwrap_or_default();
            let mut out: Vec<LspCompletion> = items.iter().filter_map(completion).collect();
            out.sort_by(|a, b| a.sort.cmp(&b.sort));
            out
        }
    }

    pub fn definition(
        &self,
        uri: &str,
        pos: (u32, u32),
    ) -> impl Future<Output = Vec<Location>> + 'static {
        let r = self.request(
            "textDocument/definition",
            json!({ "textDocument": { "uri": uri }, "position": { "line": pos.0, "character": pos.1 } }),
        );
        async move {
            let v = r.await.unwrap_or(Value::Null);
            let list = match v {
                Value::Array(a) => a,
                Value::Null => vec![],
                one => vec![one],
            };
            list.iter()
                .filter_map(|l| {
                    let uri = l.get("targetUri").or_else(|| l.get("uri"))?.as_str()?;
                    let range = l.get("targetSelectionRange").or_else(|| l.get("range"))?;
                    Some(Location {
                        uri: uri.to_string(),
                        line: range["start"]["line"].as_u64()? as u32,
                        character: range["start"]["character"].as_u64().unwrap_or(0) as u32,
                    })
                })
                .collect()
        }
    }

    /// `shutdown`, then `exit`.
    pub async fn shutdown(&self) {
        let _ = self.request("shutdown", Value::Null).await;
        self.notify("exit", Value::Null);
    }
}

fn diagnostic(d: &Value) -> Option<LspDiagnostic> {
    let r = &d["range"];
    let at = |p: &Value| Some((p["line"].as_u64()? as u32, p["character"].as_u64()? as u32));
    Some(LspDiagnostic {
        start: at(&r["start"])?,
        end: at(&r["end"])?,
        severity: d["severity"].as_u64().unwrap_or(1),
        message: d["message"].as_str()?.to_string(),
        source: d["source"].as_str().map(str::to_string),
    })
}

fn completion(item: &Value) -> Option<LspCompletion> {
    let label = item["label"].as_str()?.trim().to_string();
    let insert = item["textEdit"]["newText"]
        .as_str()
        .or_else(|| item["insertText"].as_str())
        .unwrap_or(&label)
        .to_string();
    Some(LspCompletion {
        detail: item["detail"].as_str().map(|s| s.trim().to_string()),
        sort: item["sortText"].as_str().unwrap_or(&label).to_string(),
        kind: item["kind"].as_u64(),
        insert,
        label,
    })
}

/// A hover's contents as Markdown: `MarkupContent` as it is, a `MarkedString` with a language as a fence, a list joined
/// by rules (as Monaco shows each part).
pub fn hover_markdown(v: &Value) -> Option<String> {
    let contents = v.get("contents")?;
    let part = |c: &Value| -> Option<String> {
        match c {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => {
                let value = o.get("value")?.as_str()?;
                match o.get("language").and_then(Value::as_str) {
                    Some(lang) => Some(format!("```{lang}\n{value}\n```")),
                    None if o.get("kind").and_then(Value::as_str) == Some("plaintext") => {
                        Some(value.to_string())
                    }
                    None => Some(value.to_string()),
                }
            }
            _ => None,
        }
    };
    let text = match contents {
        Value::Array(a) => a
            .iter()
            .filter_map(part)
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        c => part(c)?,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// A byte offset in `text` as the protocol's position: its line and its UTF-16 units into it.
pub fn position_of(text: &str, offset: usize) -> (u32, u32) {
    let offset = offset.min(text.len());
    let before = &text[..offset];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let character = text[start..offset].encode_utf16().count();
    (line as u32, character as u32)
}

/// The byte offset in `text` of a position (clamped to its line).
pub fn offset_of(text: &str, pos: (u32, u32)) -> usize {
    let mut start = 0;
    for _ in 0..pos.0 {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let mut units = 0u32;
    for (i, c) in text[start..end].char_indices() {
        if units >= pos.1 {
            return start + i;
        }
        units += c.len_utf16() as u32;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt;

    #[test]
    fn positions_are_lines_and_utf16_units() {
        let t = "a\nxé𝄞z\n";
        assert_eq!(position_of(t, 0), (0, 0));
        assert_eq!(position_of(t, 2), (1, 0));
        // é is one unit, 𝄞 two.
        let z = t.find('z').unwrap();
        assert_eq!(position_of(t, z), (1, 4));
        assert_eq!(offset_of(t, (1, 4)), z);
        assert_eq!(offset_of(t, (1, 99)), t.len() - 1);
        assert_eq!(offset_of(t, (9, 0)), t.len());
    }

    #[test]
    fn hovers_read_as_markdown() {
        let v = json!({"contents": {"kind": "markdown", "value": "### function `add`"}});
        assert_eq!(hover_markdown(&v).as_deref(), Some("### function `add`"));
        let v = json!({"contents": [{"language": "c", "value": "int add(int, int)"}, "Adds."]});
        assert_eq!(
            hover_markdown(&v).as_deref(),
            Some("```c\nint add(int, int)\n```\n\n---\n\nAdds.")
        );
        assert_eq!(hover_markdown(&json!({"contents": ""})), None);
    }

    /// A session against a server played by hand: requests are answered by id, diagnostics kept, the server's own
    /// requests answered with nothing, and what waits answered when the connection closes.
    #[test]
    fn a_session() {
        let (tx, mut rx) = mpsc::unbounded();
        let client = LspClient::new(tx);
        let mut pool = LocalPool::new();
        let hover = Rc::new(RefCell::new(None));
        let (c, h) = (client.clone(), hover.clone());
        pool.spawner()
            .spawn_local(async move {
                c.initialize().await.unwrap();
                c.did_open("file:///a.c", "c", "int x;");
                *h.borrow_mut() = Some(c.hover("file:///a.c", (0, 4)).await);
            })
            .unwrap();
        pool.run_until_stalled();
        let init: Value = serde_json::from_str(&pool.run_until(rx.next()).unwrap()).unwrap();
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["rootUri"], Value::Null);
        client.received(
            &json!({"jsonrpc": "2.0", "id": init["id"], "result": {"capabilities": {"completionProvider": {"triggerCharacters": [".", "->"]}}}})
                .to_string(),
        );
        pool.run_until_stalled();
        assert_eq!(client.trigger_characters(), vec!['.', '>']);
        let frames: Vec<Value> = std::iter::from_fn(|| rx.try_recv().ok())
            .map(|f| serde_json::from_str(&f).unwrap())
            .collect();
        let methods: Vec<&str> = frames
            .iter()
            .map(|f| f["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            methods,
            ["initialized", "textDocument/didOpen", "textDocument/hover"]
        );
        client.received(
            &json!({"jsonrpc": "2.0", "id": 99, "method": "workspace/configuration", "params": {"items": [{}, {}]}})
                .to_string(),
        );
        let answer: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(
            answer,
            json!({"jsonrpc": "2.0", "id": 99, "result": [null, null]})
        );
        client.received(
            &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": "file:///a.c", "diagnostics": [{"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 5}}, "severity": 2, "message": "unused", "source": "clang"}]}})
                .to_string()
                // A message the server cut inside an emoji.
                .replace("unused", r"unused \ud83d"),
        );
        assert_eq!(
            client.diagnostics("file:///a.c")[0].message,
            "unused \u{fffd}"
        );
        client.received(
            &json!({"jsonrpc": "2.0", "id": frames[2]["id"], "result": {"contents": {"kind": "markdown", "value": "int x"}}})
                .to_string(),
        );
        pool.run_until_stalled();
        assert_eq!(*hover.borrow(), Some(Some("int x".to_string())));
        // Closed: what's asked after is answered with why.
        client.closed("gone");
        let r = pool.run_until(client.request("textDocument/hover", Value::Null));
        assert_eq!(r, Err("gone".into()));
    }
}
