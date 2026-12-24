//! Terminals in the tasks' folders (docs/plan/11-host.md): a shell of the user's for each, and the tools they set up. A
//! client asks for a ticket over the RPC, and has the terminal over a websocket with it.

mod pty;
mod tmux;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message};
use axum::extract::{Path, Query, State as Shared};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::json;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use self::pty::Pty;
use crate::app::{App, Inner};
use crate::contract::types::{Status, Task, TerminalClientFrame, TerminalStatus, TerminalTool};
use crate::error::{Res, not_found, unavailable};
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::proc::set_env;
use crate::platform::text::{clip, random_hex, secs};
use crate::runs::launch::work_env;
use crate::settings::host;
use crate::tasks::{repo, tmp};
use crate::{error, info, warn};

const TICKET: Duration = secs(60);
/// How long a tool goes on that no client has open.
const LEASE: Duration = secs(90);
const REAP: Duration = secs(30);
const PING: Duration = secs(15);
const PONG_WITHIN: Duration = secs(60);
/// What may be on its way to a client that hasn't said that it has it.
const MAX_UNACKED: i64 = 384 * 1024;

struct Ticket {
    task: String,
    tool: Option<TerminalTool>,
    made: Instant,
}
#[derive(Default)]
pub struct State {
    tickets: Mutex<HashMap<String, Ticket>>,
    /// When a client last had each tool's session open.
    leases: Mutex<HashMap<String, Instant>>,
}

fn touch(app: &Inner, name: &str) {
    held(&app.terminals.leases).insert(name.to_owned(), Instant::now());
}
fn find(app: &Inner, id: &str, tool: Option<&str>) -> Res<(Task, Option<TerminalTool>)> {
    app.read(|t| {
        let task = repo::need(t, id)?;
        let Some(tool) = tool.filter(|t| !t.is_empty()) else { return Ok((task, None)) };
        let found = host::get(t)?.terminal_tools.into_iter().find(|t| t.id == tool);
        Ok((task, Some(found.ok_or_else(|| not_found("terminal tool", tool))?)))
    })
}
pub async fn status(app: &Inner, id: &str, tool: Option<&str>) -> Res<TerminalStatus> {
    let (task, tool) = find(app, id, tool)?;
    if let Some(reason) = tmux::problem(app) {
        return Ok(TerminalStatus { reason: Some(reason), tool, ..TerminalStatus::default() });
    }
    let running = tmux::exists(app, &tmux::name(id, tool.as_ref().map(|t| t.id.as_str()))).await;
    Ok(TerminalStatus { available: true, running, cwd: Some(work_env(app, &task)?.0), reason: None, tool })
}
/// A ticket for a terminal's websocket.
pub fn open(app: &Inner, id: &str, tool: Option<&str>) -> Res<String> {
    let (task, tool) = find(app, id, tool)?;
    if let Some(reason) = tmux::problem(app) {
        return Err(unavailable("terminal", reason));
    }
    let ticket = random_hex(24);
    let mut all = held(&app.terminals.tickets);
    all.retain(|_, t| t.made.elapsed() < TICKET);
    all.insert(ticket.clone(), Ticket { task: task.id, tool, made: Instant::now() });
    Ok(ticket)
}
pub async fn kill(app: &Inner, id: &str, tool: Option<&str>) -> Res<()> {
    app.read(|t| repo::need(t, id))?;
    let name = tmux::name(id, tool.filter(|t| !t.is_empty()));
    if tmux::problem(app).is_none() {
        tmux::kill(app, &name).await;
    }
    held(&app.terminals.leases).remove(&name);
    Ok(())
}
/// Ends a task's shell and tools.
pub async fn kill_all(app: &Inner, id: &str) {
    if tmux::problem(app).is_some() || !std::path::Path::new(&tmux::socket(app)).exists() {
        return;
    }
    for (name, _) in tmux::sessions(app).await {
        if tmux::of(&name).is_some_and(|(task, _)| task == id) {
            tmux::kill(app, &name).await;
            held(&app.terminals.leases).remove(&name);
        }
    }
}
pub fn keepalive(app: &Inner, id: &str, tool: &str) -> Res<()> {
    app.read(|t| repo::need(t, id))?;
    touch(app, &tmux::name(id, Some(tool)));
    Ok(())
}

/// Ends the sessions of tasks that are gone, and the tools nobody has had open for a while.
async fn reap(app: &Inner) -> Res<()> {
    if tmux::problem(app).is_some() || !std::path::Path::new(&tmux::socket(app)).exists() {
        return Ok(());
    }
    let live = tmux::sessions(app).await;
    held(&app.terminals.leases).retain(|name, _| live.iter().any(|(n, _)| n == name));
    for (name, attached) in live {
        let Some((task, tool)) = tmux::of(&name) else { continue };
        let is_idle = || {
            let mut leases = held(&app.terminals.leases);
            match leases.get(&name) {
                Some(at) if attached == 0 => at.elapsed() > LEASE,
                _ => {
                    leases.insert(name.clone(), Instant::now());
                    false
                }
            }
        };
        let why = match tool {
            _ if app.read(|t| repo::get(t, task))?.is_none() => "its task is gone",
            Some(_) if is_idle() => "no board has it open",
            _ => continue,
        };
        info!("terminal", "ending {name}: {why}");
        tmux::kill(app, &name).await;
        held(&app.terminals.leases).remove(&name);
    }
    Ok(())
}
pub async fn reaping(app: App) -> Res<()> {
    let mut every = tokio::time::interval(REAP);
    loop {
        every.tick().await;
        if let Err(e) = reap(&app).await {
            warn!("terminal", "ending tool terminals no board has open: {e}");
        }
    }
}

// A client's terminal.

#[derive(Clone, Copy)]
struct Size {
    cols: u16,
    rows: u16,
}
fn size_of(given: Option<&String>, otherwise: u16) -> u16 {
    given.and_then(|n| n.parse().ok()).filter(|n| (2..=1000).contains(n)).unwrap_or(otherwise)
}
fn resized(cols: i64, rows: i64) -> Option<(u16, u16)> {
    let side = |n: i64| u16::try_from(n).ok().filter(|n| *n > 1).map(|n| n.min(1000));
    Some((side(cols)?, side(rows)?))
}

/// Makes the session unless it is there.
async fn ensure(app: &App, task: &Task, tool: Option<&TerminalTool>, size: Size) -> Result<(), String> {
    let name = tmux::name(&task.id, tool.map(|t| t.id.as_str()));
    if tmux::exists(app, &name).await {
        return Ok(());
    }
    let (cwd, env) = work_env(app, task).map_err(|e| e.text())?;
    let _ = std::fs::create_dir_all(&cwd);
    let mut args: Vec<String> =
        ["new-session", "-d", "-s", &name, "-c", &cwd, "-x", &size.cols.to_string(), "-y", &size.rows.to_string()].map(str::to_owned).into();
    let tmp = Some(task).filter(|t| t.status != Status::Done).and_then(|t| tmp::ensure(app, t)).map(|dir| format!("TMPDIR={dir}"));
    let vars = env.into_iter().filter_map(|(k, v)| Some(format!("{k}={}", v?))).chain(tmp);
    let own = tool.into_iter().flat_map(|t| [format!("IA_TOOL_NAME={}", t.name), format!("IA_TOOL_COMMAND={}", t.command)]);
    args.extend(vars.chain(own).flat_map(|v| ["-e".into(), v]));
    if tool.is_some() {
        args.extend(["--", "/bin/sh", "-c", tmux::TOOL].map(str::to_owned));
        touch(app, &name);
    }
    let made = tmux::run(app, args).await?;
    if !made.ok() && !tmux::exists(app, &name).await {
        return Err(format!("tmux new-session failed: {}", made.stderr.trim()));
    }
    let to = format!("={name}:");
    let _ = tmux::run(app, ["set-option", "-t", &to, "status", "off", ";", "set-option", "-t", &to, "mouse", "on"].map(str::to_owned)).await;
    Ok(())
}
fn attach(app: &Inner, name: &str, size: Size) -> std::io::Result<Pty> {
    let mut command = tokio::process::Command::new("tmux");
    command.args(["-S", &tmux::socket(app), "set-option", "-q", "-s", "set-clipboard", "external", ";"]);
    command.args(["set-option", "-t", &format!("={name}:"), "detach-on-destroy", "on", ";", "attach-session", "-t", &format!("={name}")]);
    set_env(&mut command, tmux::env(app));
    Pty::start(command, size.cols, size.rows)
}

#[derive(Debug, PartialEq)]
enum End {
    Ended,
    Closed,
    Silent,
}
/// Goes between a terminal and its client, which says what it has read, for no more to be sent than it can take.
async fn relay(pty: &Pty, to: &mut (impl Sink<Message> + Unpin), mut from: impl Stream<Item = Message> + Unpin, on_ping: impl Fn()) -> End {
    let (unacked, acked) = (Mutex::new(0_i64), Notify::new());
    let ponged: Mutex<Option<Instant>> = Mutex::new(None);
    let (send, mut due) = mpsc::channel::<Message>(1);
    let output = async {
        let mut chunk = vec![0; 32 * 1024];
        loop {
            while *held(&unacked) >= MAX_UNACKED {
                acked.notified().await;
            }
            let n = pty.read(&mut chunk).await;
            if n == 0 {
                return End::Ended;
            }
            *held(&unacked) += i64::try_from(n).unwrap_or_default();
            if send.send(Message::Binary(Bytes::copy_from_slice(&chunk[..n]))).await.is_err() {
                return End::Closed;
            }
        }
    };
    let input = async {
        while let Some(message) = from.next().await {
            let frame = match message {
                Message::Binary(bytes) => {
                    let _ = pty.write(&bytes).await;
                    continue;
                }
                Message::Text(text) => json::from_str::<TerminalClientFrame>(&text),
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => continue,
            };
            match frame {
                Ok(TerminalClientFrame::Resize { cols, rows }) => {
                    if let Some((cols, rows)) = resized(cols, rows) {
                        pty.resize(cols, rows);
                    }
                }
                Ok(TerminalClientFrame::Pong) => *held(&ponged) = Some(Instant::now()),
                Ok(TerminalClientFrame::Ack { bytes }) if bytes >= 0 => {
                    let mut left = held(&unacked);
                    *left = (*left - bytes).max(0);
                    acked.notify_one();
                }
                _ => {}
            }
        }
        End::Closed
    };
    let ping = async {
        loop {
            tokio::time::sleep(PING).await;
            if held(&ponged).is_some_and(|at| at.elapsed() > PONG_WITHIN) {
                return End::Silent;
            }
            on_ping();
            let _ = send.send(Message::text(r#"{"type":"ping"}"#)).await;
        }
    };
    let writing = async {
        while let Some(message) = due.recv().await {
            if to.send(message).await.is_err() {
                break;
            }
        }
        End::Closed
    };
    let end = tokio::select! { end = output => end, end = input => end, end = ping => end, end = writing => end };
    drop(send);
    // What it said last was still on its way.
    while let (End::Ended, Some(message)) = (&end, due.recv().await) {
        if to.send(message).await.is_err() {
            break;
        }
    }
    end
}
async fn serve(app: &App, task: &Task, tool: Option<&TerminalTool>, size: Size, mut to: impl Sink<Message> + Unpin, from: impl Stream<Item = Message> + Unpin) {
    let name = tmux::name(&task.id, tool.map(|t| t.id.as_str()));
    let close = |code: u16, why: &str| Message::Close(Some(CloseFrame { code, reason: clip(why, 120).into() }));
    let started = match ensure(app, task, tool, size).await {
        Ok(()) => attach(app, &name, size).map_err(|e| format!("starting terminal process: {e}")),
        Err(why) => Err(why),
    };
    let mut pty = match started {
        Ok(pty) => pty,
        Err(why) => {
            error!("terminal", "task {}: {why}", task.id);
            let _ = to.send(close(1011, &why)).await;
            return;
        }
    };
    if to.send(Message::text(r#"{"type":"ready"}"#)).await.is_err() {
        return;
    }
    let on_ping = || {
        if tool.is_some() {
            touch(app, &name);
        }
    };
    let last = match relay(&pty, &mut to, from, on_ping).await {
        End::Closed => return,
        End::Silent => close(1001, "The board stopped answering"),
        End::Ended => {
            pty.ended().await;
            close(1000, "Session ended")
        }
    };
    let _ = to.send(last).await;
}

/// `GET /api/terminal/:ticket?cols&rows`.
pub async fn socket(
    Shared(app): Shared<App>,
    Path(ticket): Path<String>,
    Query(asked): Query<HashMap<String, String>>,
    upgrade: crate::http::Upgrade,
) -> Response {
    let no = |status: StatusCode, why: String| crate::http::json(status, &json!({"error": why}));
    let ticket = held(&app.terminals.tickets).remove(&ticket).filter(|t| t.made.elapsed() < TICKET);
    let Some(ticket) = ticket else { return no(StatusCode::FORBIDDEN, "no such terminal ticket, or it expired".into()) };
    let Ok(Some(task)) = app.read(|t| repo::get(t, &ticket.task)) else {
        return no(StatusCode::NOT_FOUND, format!("task {} not found", ticket.task));
    };
    if let Some(why) = tmux::problem(&app) {
        return no(StatusCode::SERVICE_UNAVAILABLE, why);
    }
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(no) => return no.into_response(),
    };
    let size = Size { cols: size_of(asked.get("cols"), 80), rows: size_of(asked.get("rows"), 24) };
    upgrade.on_upgrade(async move |socket| {
        let (to, from) = socket.split();
        let from = from.filter_map(|m| std::future::ready(m.ok()));
        serve(&app, &task, ticket.tool.as_ref(), size, to, from).await;
    })
}

#[cfg(test)]
mod tests;
