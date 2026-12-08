//! A guide's editors' language servers (apps/web's `components/learning/guide/lsp.ts`; docs/plan/16-learning.md,
//! "Language servers"). The host runs one for a socket: `learning.languageServer` gives its ticket, `GET
//! /api/lsp/<ticket>` (through the hub's relay for another host) is the socket, a message of the protocol to a text
//! frame. huntaway-editor's [`LspClient`] speaks the protocol over it. One connection to a server for a subject
//! ([`server_of`]), kept while an editor uses it and 45 seconds after, opened again when it drops (four tries), a
//! `ping` every 20 seconds. Each editor opens its own file in it ([`LspSession::open`]) and is told when its
//! diagnostics change (by observing the session).

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, AppContext, Context, Entity, Task};
use huntaway_client::Client;
use huntaway_client::runtime::SocketEvent;
use huntaway_editor::lsp::LspClient;
use huntaway_protocol::contracts::{GuideFileRef, GuideRoot, LSP_PING, LanguageServerTicket};
use huntaway_protocol::domain::learning_guide::language_server_for;
use serde_json::{Value, json};

use crate::app::error_text;

/// How long a connection no editor uses is kept.
const IDLE: Duration = Duration::from_secs(45);
const PING_EVERY: Duration = Duration::from_secs(20);
/// How many times in a row a connection that drops is opened again.
const RETRIES: u32 = 4;

/// How a file's language server stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Connecting,
    Ready(String),
    /// The host has none for the language: what to install.
    None(String),
    Closed(String),
}

/// A connection to one language server for a subject.
pub struct LspSession {
    client: Client,
    host: String,
    subject: String,
    language: String,
    pub status: Status,
    lsp: Option<LspClient>,
    ticket: Option<LanguageServerTicket>,
    /// The documents the editors have open: their text as last sent, by address, and how many editors have each.
    docs: HashMap<String, (String, String, usize)>,
    users: usize,
    retries: u32,
    gone: bool,
    key: String,
    tasks: Vec<Task<()>>,
    idle: Option<Task<()>>,
}

thread_local! {
    static SESSIONS: RefCell<HashMap<String, Entity<LspSession>>> = RefCell::new(HashMap::new());
    static ENTERED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The guide of `subject` on `host` is the one on screen from now: the connections of the one before go.
pub fn enter(host: &str, subject: &str, cx: &mut App) {
    let key = format!("{host}\n{subject}");
    if ENTERED.with(|e| e.borrow().as_deref() == Some(key.as_str())) {
        return;
    }
    ENTERED.with(|e| *e.borrow_mut() = Some(key));
    let all: Vec<_> = SESSIONS.with(|s| s.borrow_mut().drain().map(|(_, v)| v).collect());
    for s in all {
        s.update(cx, |s, _| s.end());
    }
}

/// The session for `language` in the subject's guide, used until [`LspSession::release`]; `None` when the board knows
/// no server for the language.
pub fn server_of(
    client: &Client,
    host: &str,
    subject: &str,
    language: &str,
    cx: &mut App,
) -> Option<Entity<LspSession>> {
    let server = language_server_for(language)?;
    let key = format!("{host}\n{subject}\n{}", server.id);
    if let Some(s) = SESSIONS.with(|s| s.borrow().get(&key).cloned()) {
        s.update(cx, |s, _| s.use_it());
        return Some(s);
    }
    let s = cx.new(|cx| {
        let mut s = LspSession {
            client: client.clone(),
            host: host.to_owned(),
            subject: subject.to_owned(),
            language: language.to_owned(),
            status: Status::Connecting,
            lsp: None,
            ticket: None,
            docs: HashMap::new(),
            users: 1,
            retries: 0,
            gone: false,
            key: key.clone(),
            tasks: vec![],
            idle: None,
        };
        s.connect(cx);
        s
    });
    SESSIONS.with(|m| m.borrow_mut().insert(key, s.clone()));
    Some(s)
}

/// An address with its percent escapes undone (a server escapes what it likes: `@`, spaces).
fn plain(uri: &str) -> String {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(hex) = uri.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| uri.to_owned())
}

/// The file an address is, if it's in the server's repository or folder (lsp.ts's `refOf`).
pub fn ref_of(ticket: &LanguageServerTicket, uri: &str) -> Option<GuideFileRef> {
    let at = plain(uri);
    for (root, base) in [
        (GuideRoot::Work, &ticket.work_uri),
        (GuideRoot::Repo, &ticket.repo_uri),
    ] {
        let prefix = format!("{}/", plain(base));
        if let Some(path) = at.strip_prefix(&prefix) {
            return Some(GuideFileRef {
                root,
                path: path.to_owned(),
            });
        }
    }
    None
}

impl LspSession {
    fn use_it(&mut self) {
        self.users += 1;
        self.idle = None;
    }

    /// An editor no longer uses it: once none does, it's stopped a while later.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.users = self.users.saturating_sub(1);
        if self.users == 0 {
            self.idle = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(IDLE).await;
                let _ = this.update(cx, |s, _| {
                    if s.users == 0 {
                        s.end();
                    }
                });
            }));
        }
    }

    /// Stops it for good: its socket closed (the host stops the server).
    pub fn end(&mut self) {
        if self.gone {
            return;
        }
        self.gone = true;
        self.drop_connection();
        let key = self.key.clone();
        SESSIONS.with(|s| {
            s.borrow_mut().remove(&key);
        });
    }

    pub fn ticket(&self) -> Option<&LanguageServerTicket> {
        self.ticket.as_ref()
    }

    pub fn lsp(&self) -> Option<&LspClient> {
        self.lsp
            .as_ref()
            .filter(|_| matches!(self.status, Status::Ready(_)))
    }

    /// Whether a file is this server's: of its languages, in the subject's repository or folder.
    fn serves(&self, uri: &str, language: &str) -> bool {
        self.ticket
            .as_ref()
            .is_some_and(|t| ref_of(t, uri).is_some() && t.languages.iter().any(|l| l == language))
    }

    /// An editor has `uri` open with `text`.
    pub fn open(&mut self, uri: &str, language: &str, text: &str) {
        let entry = self
            .docs
            .entry(uri.to_owned())
            .or_insert_with(|| (language.to_owned(), String::new(), 0));
        entry.2 += 1;
        if entry.2 == 1 {
            entry.1 = text.to_owned();
            if let Some(l) = self.lsp()
                && self.serves(uri, language)
            {
                l.did_open(uri, language, text);
            }
        }
    }

    /// The text of `uri` changed.
    pub fn change(&mut self, uri: &str, text: &str) {
        if let Some(d) = self.docs.get_mut(uri) {
            if d.1 == text {
                return;
            }
            d.1 = text.to_owned();
        }
        if let Some(l) = self.lsp()
            && l.is_open(uri)
        {
            l.did_change(uri, text);
        }
    }

    pub fn close(&mut self, uri: &str) {
        let done = self.docs.get_mut(uri).is_some_and(|d| {
            d.2 = d.2.saturating_sub(1);
            d.2 == 0
        });
        if done {
            self.docs.remove(uri);
            if let Some(l) = self.lsp()
                && l.is_open(uri)
            {
                l.did_close(uri);
            }
        }
    }

    /// Tries again, after it gave up.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        if self.gone || !matches!(self.status, Status::Closed(_)) {
            return;
        }
        self.retries = 0;
        self.connect(cx);
    }

    fn say(&mut self, s: Status, cx: &mut Context<Self>) {
        self.status = s;
        cx.notify();
    }

    fn drop_connection(&mut self) {
        if let Some(l) = self.lsp.take() {
            l.closed("The language server's connection closed");
        }
        self.tasks.clear();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.say(Status::Connecting, cx);
        let (client, host, subject, language) = (
            self.client.clone(),
            self.host.clone(),
            self.subject.clone(),
            self.language.clone(),
        );
        let task = cx.spawn(async move |this, cx| {
            let ticket = client
                .call(
                    &host,
                    "learning.languageServer",
                    json!({ "id": subject, "language": language }),
                )
                .await;
            let ticket: LanguageServerTicket = match ticket {
                Ok(v) => match serde_json::from_value(v) {
                    Ok(t) => t,
                    Err(e) => {
                        let _ = this.update(cx, |s, cx| s.retry(e.to_string(), cx));
                        return;
                    }
                },
                Err(e) => {
                    let none = match &e {
                        huntaway_client::CallError::Failed(v)
                            if v["_tag"] == "Unavailable" && v["what"] == "language server" =>
                        {
                            Some(
                                v["reason"]
                                    .as_str()
                                    .unwrap_or("This host has no language server for it")
                                    .to_owned(),
                            )
                        }
                        _ => None,
                    };
                    let _ = this.update(cx, |s, cx| match none {
                        Some(r) => s.say(Status::None(r), cx),
                        None => s.retry(error_text(&e), cx),
                    });
                    return;
                }
            };
            let path = format!(
                "/api/lsp/{}",
                huntaway_client::route::encode_component(&ticket.ticket)
            );
            let url = client.host_socket_url(&host, &path, "").await;
            let socket = match url {
                Ok(u) => client.connect(&u).await,
                Err(e) => Err(e),
            };
            let socket = match socket {
                Ok(s) => s,
                Err(e) => {
                    let _ = this.update(cx, |s, cx| s.retry(e, cx));
                    return;
                }
            };
            let _ = this.update(cx, |s, cx| s.attach(ticket, socket, cx));
        });
        self.tasks = vec![task];
    }

    fn attach(
        &mut self,
        ticket: LanguageServerTicket,
        socket: huntaway_client::runtime::Socket,
        cx: &mut Context<Self>,
    ) {
        if self.gone {
            return;
        }
        let (out_tx, mut out_rx) = mpsc::unbounded::<String>();
        let lsp = LspClient::new(out_tx);
        let send = socket.send.clone();
        // Out: the client's frames to the socket.
        let pump_out = cx.spawn({
            let send = send.clone();
            async move |_, _| {
                while let Some(frame) = out_rx.next().await {
                    if send.unbounded_send(frame).is_err() {
                        return;
                    }
                }
            }
        });
        // Diagnostics published: the editors observing the session read theirs again.
        let (diag_tx, mut diag_rx) = mpsc::unbounded::<()>();
        lsp.on_diagnostics(move |_| {
            let _ = diag_tx.unbounded_send(());
        });
        let diagnostics = cx.spawn(async move |this, cx| {
            while diag_rx.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        // In: the socket's frames to the client, until it closes.
        let mut events = socket.events;
        let reader = {
            let lsp = lsp.clone();
            cx.spawn(async move |this, cx| {
                let mut why = "The language server's connection closed".to_string();
                while let Some(e) = events.next().await {
                    match e {
                        SocketEvent::Text(t) => lsp.received(&t),
                        SocketEvent::Binary(_) => {}
                        SocketEvent::Closed(w) => {
                            why = huntaway_client::runtime::close_code(&w)
                                .map(|(_, r)| r.to_owned())
                                .filter(|r| !r.is_empty())
                                .unwrap_or(w);
                            break;
                        }
                    }
                }
                let _ = this.update(cx, |s, cx| {
                    s.drop_connection();
                    s.retry(why, cx);
                });
            })
        };
        let ping = {
            let send = send.clone();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor().timer(PING_EVERY).await;
                    if send.unbounded_send(LSP_PING.to_owned()).is_err() {
                        return;
                    }
                }
            })
        };
        let init = {
            let lsp = lsp.clone();
            cx.spawn(async move |this, cx| {
                let r = lsp.initialize().await;
                let _ = this.update(cx, |s, cx| match r {
                    Ok(_) => {
                        let name = s
                            .ticket
                            .as_ref()
                            .map(|t| t.name.clone())
                            .unwrap_or_default();
                        s.retries = 0;
                        s.say(Status::Ready(name), cx);
                        // The documents the editors have open.
                        let docs: Vec<(String, String, String)> = s
                            .docs
                            .iter()
                            .map(|(u, (l, t, _))| (u.clone(), l.clone(), t.clone()))
                            .collect();
                        for (uri, language, text) in docs {
                            if s.serves(&uri, &language)
                                && let Some(l) = &s.lsp
                            {
                                l.did_open(&uri, &language, &text);
                            }
                        }
                    }
                    Err(e) => s.retry(e, cx),
                });
            })
        };
        self.ticket = Some(ticket);
        self.lsp = Some(lsp);
        self.tasks = vec![reader, ping, init, pump_out, diagnostics];
        let _ = send;
    }

    fn retry(&mut self, why: String, cx: &mut Context<Self>) {
        if self.gone {
            return;
        }
        if self.retries >= RETRIES || self.users == 0 {
            self.say(Status::Closed(why), cx);
            if self.users == 0 {
                self.end();
            }
            return;
        }
        self.retries += 1;
        self.say(Status::Connecting, cx);
        let wait = Duration::from_millis((500u64 << self.retries).min(8000));
        let t = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| s.connect(cx));
        });
        self.tasks = vec![t];
    }

    /// Reads a file a definition leads to, by its address: its text, or `None` for one outside the repository and the
    /// folder.
    pub fn read_file(
        &self,
        uri: &str,
        cx: &App,
    ) -> Option<futures::future::LocalBoxFuture<'static, Option<(GuideFileRef, String)>>> {
        let _ = cx;
        let file = ref_of(self.ticket.as_ref()?, uri)?;
        let (client, host, subject) =
            (self.client.clone(), self.host.clone(), self.subject.clone());
        Some(Box::pin(async move {
            let v: Value = client
                .call(
                    &host,
                    "learning.file",
                    json!({ "id": subject, "file": file }),
                )
                .await
                .ok()?;
            let text = v["content"].as_str()?.to_owned();
            Some((file, text))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_files_of_the_repository_or_the_folder() {
        let t = LanguageServerTicket {
            ticket: "t".into(),
            id: "clangd".into(),
            name: "clangd".into(),
            languages: vec!["c".into()],
            repo_uri: "file:///r/repo".into(),
            work_uri: "file:///d/documents/x".into(),
        };
        let f = ref_of(&t, "file:///r/repo/src/a%20b.c").unwrap();
        assert_eq!((f.root, f.path.as_str()), (GuideRoot::Repo, "src/a b.c"));
        let f = ref_of(&t, "file:///d/documents/x/exercises/first.c").unwrap();
        assert_eq!(f.root, GuideRoot::Work);
        assert!(ref_of(&t, "file:///usr/include/stdio.h").is_none());
        // A "%" that isn't an escape, before a character of more than one byte.
        let f = ref_of(&t, "file:///r/repo/50%é.c").unwrap();
        assert_eq!(f.path, "50%é.c");
    }
}
