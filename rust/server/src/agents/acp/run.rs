//! `huntaway acp-run`: a run's program that has an ACP agent do its turns. It takes the board's lines on its input, and
//! says what the agent does as Codex's app-server would.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncRead;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep_until};

use super::map::{Decision, End, Pending, State, cancelled, warning};
use super::rpc::{Agent, INVALID_PARAMS, Message};
use super::session::{current_model, full_access, listing};
use super::setup::{Failed, Opened, Redactor, agent_servers, apply_settings, initialize, new_session, open_session, refuse};
use super::subagents::{INVOKE, Input as Launched, MANAGE, SEND, first};
use super::watcher::{Link, Watcher};
use crate::agents::adapter::{Input, Out, read_input, replayed};
use crate::agents::codex::items::{list, text_of};
use crate::platform::json;
use crate::platform::text::random_hex;

/// Where it runs.
pub struct Place {
    /// This program, which speaks with MCP servers for agents that can't.
    pub exe: String,
    pub version: &'static str,
    /// The folders that Antigravity may keep its conversations in.
    pub homes: Vec<String>,
}

fn read_spec(path: &str) -> Result<Value, Failed> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("reading {path}: {e}"))?;
    let spec: Value = json::from_str(&raw).unwrap_or_default();
    let is_spec = ["cwd", "program", "mode", "system_prompt"].iter().all(|k| spec[*k].is_string()) && spec["args"].is_array();
    if is_spec { Ok(spec) } else { Err(format!("{path} isn't an ACP run's spec").into()) }
}
fn start(spec: &Value, out: &Out) -> Result<Agent, String> {
    let args: Vec<String> = list(&spec["args"]).iter().filter_map(Value::as_str).map(str::to_owned).collect();
    Agent::start(text_of(spec, "program"), &args, text_of(spec, "cwd"), out)
}

/// Says which models an agent offers.
pub async fn list_models(path: &str, version: &str, out: Out) -> Result<(), Failed> {
    let spec = read_spec(path)?;
    let mut agent = start(&spec, &out)?;
    let asked = async {
        initialize(&mut agent, version).await?;
        new_session(&mut agent, text_of(&spec, "program"), text_of(&spec, "cwd"), &[]).await
    };
    let session = asked.await;
    agent.end().await;
    out.emit(&listing(&session?));
    Ok(())
}

pub async fn run(path: &str, place: &Place, input: impl AsyncRead + Unpin + Send + 'static, out: Out) -> Result<(), String> {
    let spec = read_spec(path).map_err(Failed::text)?;
    let redact = Redactor::new(list(&spec["mcp_servers"]));
    let said = {
        let (lines, warnings, r1, r2) = (out.clone(), out, redact.clone(), redact.clone());
        Out { line: Arc::new(move |v: &Value| lines.emit(&r1.value(v))), warn: Arc::new(move |w: &str| warnings.warn(&r2.text(w))) }
    };
    let (prompt, inputs) = read_input(input, spec["input"] == true).await?;
    let mut agent = start(&spec, &said)?;
    let done = match open(&mut agent, &spec, place, &said).await {
        Ok((opened, state)) => {
            let mut run = Run::new(&mut agent, &spec, state, &opened, place, said);
            let first = [text_of(&spec, "system_prompt").trim(), &prompt].join("\n\n");
            run.start(if opened.fresh { first.trim_start_matches('\n') } else { &prompt });
            run.all(inputs).await
        }
        Err(e) => Err(e.text()),
    };
    agent.end().await;
    done.map_err(|why| redact.text(&why))
}

async fn open(agent: &mut Agent, spec: &Value, place: &Place, out: &Out) -> Result<(Opened, State), Failed> {
    let given = list(&spec["mcp_servers"]);
    let init = initialize(agent, place.version).await?;
    let servers = agent_servers(given, init["agentCapabilities"]["mcpCapabilities"]["http"] == true, &place.exe);
    let mut opened = open_session(agent, &init, spec, &servers).await?;
    let names = given.iter().map(|s| text_of(s, "name").to_owned()).collect();
    let state = State::new(&random_hex(8), &opened.id, names);
    out.emit(&state.thread_started());
    opened.warnings.iter().for_each(|w| out.emit(w));
    let warnings = apply_settings(agent, &mut opened, spec).await?;
    warnings.iter().for_each(|w| out.emit(w));
    out.emit(&state.model_line(current_model(&opened.session).or(spec["model"].as_str()).unwrap_or_default()));
    Ok((opened, state))
}

struct Run<'a> {
    agent: &'a mut Agent,
    out: Out,
    state: State,
    watcher: Watcher,
    session: String,
    /// The id of the turn's request.
    prompt: Option<i64>,
    cancelling: bool,
    /// When a cancelled turn has gone on too long.
    grace: Option<Instant>,
    /// When the subagents' files are looked at next.
    look: Option<Instant>,
    pending: Vec<Pending>,
    /// Messages that came during a turn, which begin the next.
    held: Vec<(String, String)>,
    /// Whether there is a board that answers.
    board: bool,
    input_open: bool,
    allows: bool,
}
const GRACE: Duration = Duration::from_secs(10);

/// Waits until then, or for ever.
async fn at(when: Option<Instant>) {
    match when {
        Some(when) => sleep_until(when).await,
        None => std::future::pending().await,
    }
}

impl<'a> Run<'a> {
    fn new(agent: &'a mut Agent, spec: &Value, state: State, opened: &Opened, place: &Place, out: Out) -> Self {
        let mut watcher = Watcher::new(state.seed(), &opened.id, place.homes.clone());
        if !opened.fresh {
            watcher.skip_existing();
        }
        let input_open = spec["input"] == true;
        Self {
            agent,
            out,
            state,
            watcher,
            session: opened.id.clone(),
            prompt: None,
            cancelling: false,
            grace: None,
            look: None,
            pending: vec![],
            held: vec![],
            board: input_open && spec["requests_on_output"] == true,
            input_open,
            allows: full_access(text_of(spec, "mode")),
        }
    }

    fn emit(&self, lines: &[Value]) {
        lines.iter().for_each(|l| self.out.emit(l));
    }
    /// Says what the state has for the board.
    fn say(&mut self) {
        let lines = self.state.take();
        self.emit(&lines);
    }
    fn start(&mut self, text: &str) {
        self.state.start_turn();
        self.say();
        (self.cancelling, self.grace) = (false, None);
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        self.prompt = Some(self.agent.send("session/prompt", &params));
    }
    fn end_turn(&mut self, end: &End) {
        self.state.end_turn(end);
        self.grace = None;
        self.say();
    }

    async fn all(mut self, mut inputs: UnboundedReceiver<Input>) -> Result<(), String> {
        loop {
            let done = tokio::select! {
                message = self.agent.next() => match message {
                    None => return Err(self.gone().await),
                    Some(message) => self.told(message),
                },
                input = inputs.recv(), if self.input_open => match input {
                    None => self.closed(),
                    Some(input) => {
                        self.given(input);
                        false
                    }
                },
                () = at(self.grace) => {
                    self.too_long();
                    true
                }
                () = at(self.look) => {
                    self.look = None;
                    self.follow();
                    false
                }
            };
            if done {
                self.drain(false);
                self.state.settle();
                self.say();
                return Ok(());
            }
        }
    }

    // The agent.

    /// Takes in a message of the agent's; whether the run is over.
    fn told(&mut self, message: Message) -> bool {
        match message {
            Message::Response { id, result } if self.prompt == Some(id) => {
                self.prompt = None;
                let stopped = |reason: &str, usage: Value| End::Stopped { reason: reason.into(), usage };
                let end = match result {
                    Err(_) if self.cancelling => stopped("cancelled", Value::Null),
                    Err((_, why)) => End::Failed(why),
                    Ok(r) => stopped(r["stopReason"].as_str().unwrap_or("end_turn"), r["usage"].clone()),
                };
                self.drop_pending();
                self.follow();
                self.end_turn(&end);
                let held = std::mem::take(&mut self.held);
                if held.is_empty() {
                    return !self.input_open;
                }
                self.start(&held.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n\n"));
                held.iter().for_each(|(id, text)| self.out.emit(&replayed(id, text)));
            }
            Message::Note { method, params } if method == "session/update" => {
                if params["sessionId"].as_str().is_none_or(|of| of == self.session) {
                    self.updated(&params);
                }
            }
            Message::Request { id, method, params } if method == "session/request_permission" => self.asked(&id, &params),
            Message::Request { id, method, .. } => refuse(self.agent, &id, &method),
            _ => {}
        }
        false
    }

    fn asked(&mut self, id: &Value, params: &Value) {
        if !params["toolCall"]["toolCallId"].is_string() || !params["options"].is_array() {
            return self.agent.respond_error(id, INVALID_PARAMS, "session/request_permission's params aren't ACP's");
        }
        if self.cancelling {
            return self.agent.respond(id, &cancelled());
        }
        let pending = self.state.ask(id, params);
        if self.board && self.input_open {
            self.pending.push(pending);
            return self.say();
        }
        let lines: Vec<Value> = self.state.take().into_iter().filter(|l| l.get("id").is_none()).collect();
        self.emit(&lines);
        let outcome = if self.allows && !pending.question { pending.outcome(Decision::Allow) } else { self.refused(&pending) };
        self.agent.respond(id, &outcome);
    }
    fn refused(&mut self, pending: &Pending) -> Value {
        if pending.question {
            return cancelled();
        }
        self.state.reject(&pending.tool);
        pending.outcome(Decision::Reject)
    }
    fn drop_pending(&mut self) {
        for p in std::mem::take(&mut self.pending) {
            self.agent.respond(&p.acp, &cancelled());
            self.out.emit(&self.state.resolved_line(&p));
        }
    }

    fn updated(&mut self, params: &Value) {
        let update = &params["update"];
        let of = text_of(update, "toolCallId");
        let old = self.state.tool(of).filter(|_| text_of(update, "sessionUpdate").starts_with("tool_call"));
        let known = |key: &str| if update[key].is_null() { old.map_or(&Value::Null, |t| &t.fields[key]) } else { &update[key] }.clone();
        let done = !text_of(update, "sessionUpdate").starts_with("tool_call") || known("status") != "completed" || old.is_some_and(|t| t.done);
        let (name, raw) = (known("name"), known("rawInput"));
        let name = if done { "" } else { name.as_str().unwrap_or_default().trim() };

        let mut update = update.clone();
        let mut started = None;
        if name == INVOKE {
            let (found, others) = self.watcher.started(of, &self.state.fallback_thread(of), Launched::read(&raw));
            self.link(others);
            if let Some(id) = &found
                && update["rawOutput"].is_null()
            {
                update["rawOutput"] = json!({"conversationId": id});
            }
            started = found.map(|id| (of.to_owned(), id));
        }
        if !self.state.update(&update) {
            self.out.warn(&format!("skipping a session/update the adapter couldn't read: {params}"));
        }
        self.say();
        match (name, first(&raw, &["Action", "action"])) {
            (INVOKE, _) => {
                self.link(started.into_iter().collect());
                self.follow();
            }
            (SEND, _) => {
                if let Some(to) = first(&raw, &["Recipient", "recipient"]) {
                    self.watcher.wake(to);
                    self.look_soon();
                }
            }
            (MANAGE, Some("kill_all")) => {
                self.follow();
                let closed = self.watcher.killed(None);
                self.emit(&closed);
            }
            (MANAGE, Some("kill")) => {
                let ids: Vec<&str> = list(&raw["ConversationIds"]).iter().filter_map(Value::as_str).collect();
                self.follow();
                let closed = self.watcher.killed(Some(&ids));
                self.emit(&closed);
            }
            _ => {}
        }
    }

    // Its subagents.

    fn link(&mut self, links: Vec<Link>) {
        for (call, conversation) in links {
            self.state.watched(&call, &conversation);
        }
    }
    /// Says what the subagents did, and looks again later.
    fn follow(&mut self) {
        let (lines, links) = self.watcher.poll();
        self.link(links);
        self.emit(&lines);
        self.look_soon();
    }
    fn look_soon(&mut self) {
        let next = self.watcher.interval().map(|i| Instant::now() + i);
        self.look = self.look.into_iter().chain(next).min();
    }
    fn drain(&mut self, failed: bool) {
        let (lines, links) = self.watcher.finish(failed);
        self.link(links);
        self.emit(&lines);
    }

    // How it ends.

    async fn gone(&mut self) -> String {
        let turn = self.state.turn.is_some();
        let why = self.agent.gone(if turn { "before the turn ended" } else { "while the run was waiting for input" }).await;
        self.drop_pending();
        self.drain(true);
        if turn {
            self.end_turn(&End::Failed(why.clone()));
        } else {
            self.state.settle();
            self.say();
        }
        why
    }
    fn too_long(&mut self) {
        self.agent.kill();
        self.follow();
        self.end_turn(&End::Stopped { reason: "cancelled".into(), usage: Value::Null });
        self.out.emit(&warning("The agent didn't stop within 10 seconds of being cancelled, so it was stopped."));
        let (what, it) = match self.held.len() {
            0 => return,
            1 => ("A message sent during the turn wasn't".to_owned(), "it"),
            n => (format!("{n} messages sent during the turn weren't"), "them"),
        };
        self.out.emit(&warning(&format!("{what} given to the agent, as it was stopped: send {it} again.")));
    }

    // The board.

    fn given(&mut self, input: Input) {
        match input {
            Input::User { id, text } if self.state.turn.is_some() => self.held.push((id, text)),
            Input::User { id, text } => {
                self.start(&text);
                self.out.emit(&replayed(&id, &text));
            }
            Input::Response { id, result, error } => {
                let Some(at) = self.pending.iter().position(|p| id.as_u64() == Some(p.id)) else { return };
                let pending = self.pending.remove(at);
                let outcome = self.state.answer(&pending, &result, &error);
                self.agent.respond(&pending.acp, &outcome);
            }
            Input::Interrupt if self.state.turn.is_some() && !self.cancelling => {
                self.cancelling = true;
                self.agent.notify("session/cancel", &json!({"sessionId": self.session}));
                self.drop_pending();
                self.grace = Some(Instant::now() + GRACE);
            }
            Input::Interrupt => {}
        }
    }
    /// The board says no more: nothing it was asked is answered. Whether the run is over.
    fn closed(&mut self) -> bool {
        self.input_open = false;
        for p in std::mem::take(&mut self.pending) {
            let outcome = self.refused(&p);
            self.agent.respond(&p.acp, &outcome);
        }
        self.state.turn.is_none()
    }
}
