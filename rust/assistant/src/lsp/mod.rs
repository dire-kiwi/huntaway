//! Language servers for the board's code editors (apps/server/src/lsp; HE-137, docs/plan/16-learning.md, "Language
//! servers"): a guide's editors ask one what a name is, where it's defined and what's wrong with what was typed. The
//! board runs the host's own ([`servers`]: the project's TypeScript, rust-analyzer, gopls, Pyright, clangd), one process
//! to a socket: [`LanguageServers::open`] finds the server for a language and gives a ticket, and the socket
//! `/api/lsp/<ticket>` ([`LanguageServers::serve`]) starts it in the repository and relays the protocol's messages,
//! one to a text frame, until either end goes. The process lives as long as its socket; the client says `ping` while
//! it's there, and one that falls silent is closed.

pub mod framing;
pub mod initialize;
pub mod servers;

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use huntaway_protocol::contracts::{LSP_PING, LanguageServerTicket};
use huntaway_protocol::errors::RpcError;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

use framing::{Unframed, frame};
use initialize::{Roots, rooted};
use servers::{Candidate, ServerSpec, major_of, server_for};

/// How long a ticket opens a language server's socket.
pub const TICKET: Duration = Duration::from_secs(60);
/// How often a socket is looked at, and how long a client may say nothing before its server is stopped.
pub const WATCH_EVERY: Duration = Duration::from_secs(30);
pub const SILENT_AFTER: Duration = Duration::from_secs(120);

/// The folders a language server works in: the repository it reads, and a folder it may write.
#[derive(Debug, Clone, PartialEq)]
pub struct LspDirs {
    pub repo: String,
    pub work: String,
}

/// What a ticket opens: the server's program, where it runs, and what it's told of where it works.
#[derive(Debug, Clone)]
pub struct Ticket {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub name: String,
    expires: Instant,
    pub roots: Roots,
}

/// A frame from the socket's client.
#[derive(Debug, Clone, PartialEq)]
pub enum FromClient {
    Text(String),
    Binary(Vec<u8>),
}

/// A frame to the client.
#[derive(Debug, Clone, PartialEq)]
pub enum ToClient {
    Text(String),
    /// The socket closed with this code and reason.
    Close(u16, String),
}

/// How a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Exited,
    Closed,
    Silent,
}

fn none(reason: String) -> RpcError {
    RpcError::Unavailable {
        what: "language server".into(),
        reason,
    }
}

/// A folder's `file://` address, as Node's `pathToFileURL` gives it.
pub fn file_uri(dir: &str) -> String {
    url::Url::from_file_path(dir)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file://{dir}"))
}

/// The language servers' tickets, and the environment their processes get.
pub struct LanguageServers {
    tickets: Mutex<HashMap<String, Ticket>>,
    /// Over the server's own: the variables to remove (None) or set (`ServerConfig::agent_env`).
    env: Vec<(String, Option<String>)>,
}

fn with_env(cmd: &mut tokio::process::Command, env: &[(String, Option<String>)]) {
    for (k, v) in env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
}

impl LanguageServers {
    pub fn new(env: Vec<(String, Option<String>)>) -> LanguageServers {
        LanguageServers {
            tickets: Mutex::new(HashMap::new()),
            env,
        }
    }

    /// Where a candidate's program is: the repository's own, else on the host's PATH; None when it's nowhere.
    async fn locate(&self, c: &Candidate, repo: &str) -> Option<String> {
        let bin = Path::new(repo)
            .join("node_modules")
            .join(".bin")
            .join(c.command);
        if c.typescript7 {
            let pkg = tokio::fs::read_to_string(
                Path::new(repo).join("node_modules/typescript/package.json"),
            )
            .await
            .unwrap_or_default();
            let found = major_of(&pkg).unwrap_or(0) >= 7
                && tokio::fs::try_exists(&bin).await.unwrap_or(false);
            return found.then(|| bin.display().to_string());
        }
        if c.local && tokio::fs::try_exists(&bin).await.unwrap_or(false) {
            return Some(bin.display().to_string());
        }
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "command -v -- \"$1\"", "sh", c.command])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        with_env(&mut cmd, &self.env);
        let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
            .await
            .ok()?
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let at = text.trim().split('\n').next().unwrap_or("");
        (out.status.success() && at.starts_with('/')).then(|| at.to_owned())
    }

    async fn find(&self, spec: &ServerSpec, repo: &str) -> Option<(String, Vec<String>)> {
        for c in spec.candidates {
            if let Some(at) = self.locate(c, repo).await {
                return Some((at, c.args.iter().map(|a| a.to_string()).collect()));
            }
        }
        None
    }

    /// A ticket for the socket of the language server for `language` in `dirs` (single use, for a minute).
    /// `Unavailable` (`what: "language server"`) when the board knows none for the language or the host has none.
    pub async fn open(
        &self,
        language: &str,
        dirs: &LspDirs,
    ) -> Result<LanguageServerTicket, RpcError> {
        let Some(spec) = server_for(language) else {
            return Err(none(format!(
                "The board knows no language server for {language}"
            )));
        };
        let Some((command, args)) = self.find(&spec, &dirs.repo).await else {
            return Err(none(format!(
                "This host has no language server for {}: install {}",
                spec.name(),
                spec.install
            )));
        };
        let mut bytes = [0u8; 24];
        getrandom::fill(&mut bytes).map_err(|e| none(format!("no randomness: {e}")))?;
        let ticket: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let repo_uri = file_uri(&dirs.repo);
        let work_uri = file_uri(&dirs.work);
        let now = Instant::now();
        let entry = Ticket {
            command,
            args,
            cwd: dirs.repo.clone(),
            name: spec.name().to_owned(),
            expires: now + TICKET,
            roots: Roots {
                repo: dirs.repo.clone(),
                repo_uri: repo_uri.clone(),
                work_uri: work_uri.clone(),
                options: spec.options(&dirs.repo, &dirs.work),
            },
        };
        {
            let mut all = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|_, t| t.expires > now);
            all.insert(ticket.clone(), entry);
        }
        Ok(LanguageServerTicket {
            ticket,
            id: spec.id().to_owned(),
            name: spec.name().to_owned(),
            languages: spec.spec.languages.iter().map(|l| l.to_string()).collect(),
            repo_uri,
            work_uri,
        })
    }

    /// The ticket's server, once: it's gone after. None for one never given, used already, or expired.
    pub fn redeem(&self, ticket: &str) -> Option<Ticket> {
        let found = self
            .tickets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(ticket)?;
        (found.expires > Instant::now()).then_some(found)
    }

    /// The socket's session: the server started, and its messages relayed until either ends. A server that can't
    /// start or that stops closes the socket with 1011 and the reason; a client silent for two minutes with 1001.
    pub async fn serve<S, K>(&self, t: Ticket, mut incoming: S, mut outgoing: K)
    where
        S: Stream<Item = FromClient> + Unpin,
        K: Sink<ToClient> + Unpin,
    {
        let close = |code: u16, why: String| ToClient::Close(code, why.chars().take(120).collect());
        let mut cmd = tokio::process::Command::new(&t.command);
        cmd.args(&t.args)
            .current_dir(&t.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        with_env(&mut cmd, &self.env);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(module = "lsp", "language server {}: {e}", t.name);
                let _ = outgoing
                    .send(close(1011, format!("{} couldn't start: {e}", t.name)))
                    .await;
                return;
            }
        };
        let (Some(mut stdin), Some(mut stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = outgoing
                .send(close(1011, "the language server failed".into()))
                .await;
            return;
        };
        // What it says of itself goes nowhere but the reason it stopped.
        let said = Arc::new(Mutex::new(String::new()));
        let keep = said.clone();
        let stderr_task = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut all = keep.lock().unwrap_or_else(|e| e.into_inner());
                all.push_str(&String::from_utf8_lossy(&buf[..n]));
                let chars = all.chars().count();
                if chars > 2000 {
                    *all = all.chars().skip(chars - 2000).collect();
                }
            }
        });
        let mut unframed = Unframed::default();
        let mut heard = Instant::now();
        let mut watch = tokio::time::interval_at(Instant::now() + WATCH_EVERY, WATCH_EVERY);
        let mut buf = vec![0u8; 64 * 1024];
        let end = loop {
            tokio::select! {
                read = stdout.read(&mut buf) => match read {
                    Ok(0) | Err(_) => break End::Exited,
                    Ok(n) => {
                        let mut gone = false;
                        for message in unframed.push(&buf[..n]) {
                            if outgoing.send(ToClient::Text(message)).await.is_err() {
                                gone = true;
                                break;
                            }
                        }
                        if gone {
                            break End::Closed;
                        }
                    }
                },
                frame_in = incoming.next() => {
                    let text = match frame_in {
                        None => break End::Closed,
                        Some(FromClient::Text(t)) => t,
                        Some(FromClient::Binary(b)) => String::from_utf8_lossy(&b).into_owned(),
                    };
                    heard = Instant::now();
                    if text != LSP_PING
                        && stdin.write_all(&frame(&rooted(&text, &t.roots))).await.is_err()
                    {
                        break End::Exited;
                    }
                },
                _ = watch.tick() => {
                    if heard.elapsed() > SILENT_AFTER {
                        break End::Silent;
                    }
                },
            }
        };
        drop(stdin);
        match end {
            End::Silent => {
                let _ = outgoing
                    .send(close(1001, "The board stopped answering".into()))
                    .await;
            }
            End::Exited => {
                // Its last words, once it has said them.
                let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
                let _ = tokio::time::timeout(Duration::from_millis(500), stderr_task).await;
                let all = said.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let last = all.trim().split('\n').next_back().unwrap_or("").to_owned();
                let why = if last.is_empty() {
                    format!("{} stopped", t.name)
                } else {
                    format!("{} stopped: {last}", t.name)
                };
                let _ = outgoing.send(close(1011, why)).await;
            }
            End::Closed => {}
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_ticket_is_used_once() {
        let servers = LanguageServers::new(vec![]);
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("typescript-language-server"), "#!/bin/sh\n").unwrap();
        let repo = dir.path().display().to_string();
        let dirs = LspDirs {
            repo: repo.clone(),
            work: "/w".into(),
        };
        let t = servers.open("typescript", &dirs).await.unwrap();
        assert_eq!(
            (t.id.as_str(), t.name.as_str()),
            ("typescript", "TypeScript")
        );
        assert_eq!(t.repo_uri, format!("file://{repo}"));
        assert_eq!(t.ticket.len(), 48);
        let got = servers.redeem(&t.ticket).unwrap();
        assert!(
            got.command
                .ends_with("node_modules/.bin/typescript-language-server")
        );
        assert_eq!(got.args, ["--stdio"]);
        assert!(servers.redeem(&t.ticket).is_none());
        let refused = servers.open("markdown", &dirs).await.unwrap_err();
        assert_eq!(
            refused,
            RpcError::Unavailable {
                what: "language server".into(),
                reason: "The board knows no language server for markdown".into()
            }
        );
    }
}
