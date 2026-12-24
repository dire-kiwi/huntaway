//! The language servers of this computer, for a guide's editors: a client asks for a ticket over the RPC, and speaks to
//! the server over a websocket with it.

mod framing;

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket};
use axum::extract::{Path, State as Shared};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::time::Instant;

use self::framing::{Unframed, frame};
use crate::app::{App, Inner};
use crate::contract::types::LanguageServerTicket;
use crate::error::{Res, unavailable};
use crate::learning::files::uri;
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::proc::{find_on_path, set_env};
use crate::platform::text::{clip, random_hex};

const TICKET: Duration = Duration::from_secs(60);
/// The client pings: one that has been silent this long is gone.
const SILENT: Duration = Duration::from_secs(120);
const PING: &str = "ping";
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// Where a program is looked for beside the PATH.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum In {
    Path,
    /// The project's own `node_modules` first.
    Project,
    /// TypeScript's own compiler, which speaks the protocol from version 7: the project's only.
    TypeScript7,
}
struct Server {
    id: &'static str,
    name: &'static str,
    languages: &'static [&'static str],
    programs: &'static [(&'static str, &'static [&'static str], In)],
    install: &'static str,
}
const SERVERS: [Server; 5] = [
    Server {
        id: "typescript",
        name: "TypeScript",
        languages: &["typescript", "typescriptreact", "javascript", "javascriptreact"],
        programs: &[
            ("tsc", &["--lsp", "--stdio"], In::TypeScript7),
            ("typescript-language-server", &["--stdio"], In::Project),
            ("tsgo", &["--lsp", "--stdio"], In::Project),
            ("vtsls", &["--stdio"], In::Project),
        ],
        install: "typescript 7 or later in the project (its tsc is one), or typescript-language-server (npm install -g typescript-language-server typescript)",
    },
    Server {
        id: "rust",
        name: "rust-analyzer",
        languages: &["rust"],
        programs: &[("rust-analyzer", &[], In::Path)],
        install: "rust-analyzer (rustup component add rust-analyzer)",
    },
    Server {
        id: "go",
        name: "gopls",
        languages: &["go"],
        programs: &[("gopls", &[], In::Path)],
        install: "gopls (go install golang.org/x/tools/gopls@latest)",
    },
    Server {
        id: "python",
        name: "Pyright",
        languages: &["python"],
        programs: &[("basedpyright-langserver", &["--stdio"], In::Path), ("pyright-langserver", &["--stdio"], In::Path), ("pylsp", &[], In::Path)],
        install: "pyright (npm install -g pyright) or python-lsp-server",
    },
    Server { id: "clangd", name: "clangd", languages: &["c", "cpp"], programs: &[("clangd", &[], In::Path)], install: "clangd" },
];

struct Ticket {
    program: String,
    args: &'static [&'static str],
    server: &'static Server,
    repo: String,
    work: String,
    made: Instant,
}
/// The tickets that weren't used yet.
#[derive(Default)]
pub struct State(Mutex<HashMap<String, Ticket>>);

fn is_typescript7(repo: &str) -> bool {
    let package = std::fs::read_to_string(format!("{repo}/node_modules/typescript/package.json")).unwrap_or_default();
    let version = json::from_str::<Value>(&package).ok().and_then(|p| p["version"].as_str()?.split('.').next()?.parse::<u32>().ok());
    version.is_some_and(|major| major >= 7)
}
fn program(app: &Inner, name: &str, place: In, repo: &str) -> Option<String> {
    let own = Some(format!("{repo}/node_modules/.bin/{name}")).filter(|at| std::path::Path::new(at).exists());
    match place {
        In::TypeScript7 => own.filter(|_| is_typescript7(repo)),
        In::Project => own.or_else(|| find_on_path(&app.config.path, name)),
        In::Path => find_on_path(&app.config.path, name),
    }
}

pub fn open(app: &App, language: &str, repo: &str, work: &str) -> Res<LanguageServerTicket> {
    let none = |why: String| unavailable("language server", why);
    let server = SERVERS.iter().find(|s| s.languages.contains(&language));
    let server = server.ok_or_else(|| none(format!("The board knows no language server for {language}")))?;
    let found = server.programs.iter().find_map(|(name, args, place)| Some((program(app, name, *place, repo)?, *args)));
    let Some((program, args)) = found else {
        return Err(none(format!("This host has no language server for {}: install {}", server.name, server.install)));
    };
    let ticket = random_hex(24);
    let mut all = held(&app.lsp.0);
    all.retain(|_, t| t.made.elapsed() < TICKET);
    all.insert(ticket.clone(), Ticket { program, args, server, repo: repo.into(), work: work.into(), made: Instant::now() });
    Ok(LanguageServerTicket {
        ticket,
        id: server.id.into(),
        name: server.name.into(),
        languages: server.languages.iter().map(|l| (*l).to_owned()).collect(),
        repo_uri: uri(repo),
        work_uri: uri(work),
    })
}

/// The client's first message with the folders filled in: it doesn't know where they are.
fn rooted(message: String, t: &Ticket) -> String {
    if !message.contains("\"initialize\"") {
        return message;
    }
    let Ok(mut said) = json::from_str::<Value>(&message) else { return message };
    if said["method"] != "initialize" {
        return message;
    }
    if !said["params"].is_object() {
        said["params"] = json!({});
    }
    let (repo, work) = (uri(&t.repo), uri(&t.work));
    let params = &mut said["params"];
    params["rootUri"] = json!(repo);
    params["rootPath"] = json!(t.repo);
    params["workspaceFolders"] = json!([{"uri": repo, "name": "repository"}, {"uri": work, "name": "folder"}]);
    if t.server.id == "rust" {
        // Not in the project's own target folder, which its builds use.
        params["initializationOptions"] = json!({"cargo": {"targetDir": format!("{}/.lsp/rust-target", t.work)}});
    }
    said.to_string()
}

/// `GET /api/lsp/:ticket`.
pub async fn socket(Shared(app): Shared<App>, Path(ticket): Path<String>, upgrade: crate::http::Upgrade) -> Response {
    let Some(ticket) = held(&app.lsp.0).remove(&ticket).filter(|t| t.made.elapsed() < TICKET) else {
        return crate::http::json(StatusCode::FORBIDDEN, &json!({"error": "no such language server ticket, or it expired"}));
    };
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(no) => return no.into_response(),
    };
    upgrade.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).on_upgrade(async move |socket| serve(&app, &ticket, socket).await)
}

enum End {
    Exited,
    Closed,
    Silent,
}
async fn hear(mut from: SplitStream<WebSocket>, mut to: ChildStdin, t: &Ticket) -> End {
    loop {
        let text = match tokio::time::timeout(SILENT, from.next()).await {
            Err(_) => return End::Silent,
            Ok(Some(Ok(Message::Text(text)))) => text.to_string(),
            Ok(Some(Ok(Message::Binary(bytes)))) => String::from_utf8_lossy(&bytes).into_owned(),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            Ok(_) => return End::Closed,
        };
        if text != PING && to.write_all(&frame(&rooted(text, t))).await.is_err() {
            // It ended: what it writes last says why.
            std::future::pending::<()>().await;
        }
    }
}
async fn say(mut from: ChildStdout, to: &mut SplitSink<WebSocket, Message>) -> End {
    let mut unframed = Unframed::default();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        match from.read(&mut chunk).await {
            Ok(0) | Err(_) => return End::Exited,
            Ok(n) => unframed.add(&chunk[..n]),
        }
        while let Some(message) = unframed.next() {
            if to.send(Message::Text(message.into())).await.is_err() {
                return End::Closed;
            }
        }
        if unframed.broken {
            return End::Exited;
        }
    }
}
/// The last line it writes to its errors.
async fn last_line(from: ChildStderr) -> String {
    let mut lines = BufReader::new(from).lines();
    let mut last = String::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if !line.trim().is_empty() {
            last = line.trim().to_owned();
        }
    }
    last
}

async fn serve(app: &App, t: &Ticket, socket: WebSocket) {
    let name = t.server.name;
    let (mut to, from) = socket.split();
    let reason = |why: String| -> Utf8Bytes { clip(&why, 120).into() };
    let mut command = tokio::process::Command::new(&t.program);
    command.args(t.args).current_dir(&t.repo).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    set_env(&mut command, app.config.agent_env());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            crate::warn!("lsp", "language server {name}: {e}");
            let _ = to.send(Message::Close(Some(CloseFrame { code: 1011, reason: reason(format!("{name} couldn't start: {e}")) }))).await;
            return;
        }
    };
    let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else { return };
    let said = tokio::spawn(last_line(stderr));
    let end = tokio::select! {
        end = say(stdout, &mut to) => end,
        end = hear(from, stdin, t) => end,
    };
    let _ = child.kill().await;
    let close = match end {
        End::Closed => return,
        End::Silent => CloseFrame { code: 1001, reason: reason("The board stopped answering".into()) },
        End::Exited => {
            let last = tokio::time::timeout(Duration::from_secs(1), said).await.ok().and_then(Result::ok).unwrap_or_default();
            let why = if last.is_empty() { format!("{name} stopped") } else { format!("{name} stopped: {last}") };
            CloseFrame { code: 1011, reason: reason(why) }
        }
    };
    let _ = to.send(Message::Close(Some(close))).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{board_with, script};

    #[tokio::test]
    async fn a_ticket_is_for_a_server_that_is_here() {
        let bin = format!("{}/huntaway-lsp-{}", std::env::temp_dir().display(), random_hex(6));
        let bins = format!("{bin}/repo/node_modules/.bin");
        std::fs::create_dir_all(&bins).unwrap();
        script(&format!("{bin}/rust-analyzer"), "#!/bin/sh\n");
        let b = board_with(|c| c.path = bin.clone()).await;
        let repo = format!("{bin}/repo");
        let of = |language: &str| open(&b, language, &repo, "/w o/rk");
        let rust = of("rust").unwrap();
        assert_eq!((rust.id.as_str(), rust.ticket.len(), rust.work_uri.as_str()), ("rust", 48, "file:///w%20o/rk"));
        assert!(of("cobol").unwrap_err().text().contains("knows no language server for cobol"));
        assert!(of("go").unwrap_err().text().contains("no language server for gopls: install gopls (go"));
        // The project's compiler, from version 7.
        script(&format!("{bins}/tsc"), "#!/bin/sh\n");
        std::fs::create_dir_all(format!("{repo}/node_modules/typescript")).unwrap();
        let package = format!("{repo}/node_modules/typescript/package.json");
        std::fs::write(&package, "{\"version\": \"5.9.2\"}").unwrap();
        assert!(of("typescript").is_err());
        std::fs::write(&package, "{\"version\": \"7.0.1\"}").unwrap();
        assert_eq!(of("javascript").unwrap().name, "TypeScript");

        let ticket = held(&b.lsp.0).remove(&rust.ticket).unwrap();
        let said: Value = serde_json::from_str(&rooted("{\"id\":1,\"method\":\"initialize\",\"params\":{\"a\":1}}".into(), &ticket)).unwrap();
        assert_eq!((&said["params"]["a"], &said["params"]["rootPath"]), (&json!(1), &json!(repo)));
        assert_eq!(said["params"]["initializationOptions"]["cargo"]["targetDir"], "/w o/rk/.lsp/rust-target");
        assert_eq!(rooted("{\"method\":\"initialized\"}".into(), &ticket), "{\"method\":\"initialized\"}");
        std::fs::remove_dir_all(bin).unwrap();
    }
}
