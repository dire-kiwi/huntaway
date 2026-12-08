//! The adapter, `huntaway-rs acp-run <run dir>/acp.json` (apps/server/src/agents/acp/adapter/run.ts): it runs an ACP
//! agent's turns for a run, under ia-shim, between the run's files and the agent, and is a Codex run to the rest of the
//! board. It starts the agent, initializes it, opens the session ([`super::setup`]), and with `AcpSpec.input` takes the
//! same stream-json input as `codex-run`: the prompt is the first user message; one that arrives between turns starts a
//! turn and is echoed at once; one during a turn is held (ACP has no steer) and starts the next turn, echoed then; an
//! `interrupt` is `session/cancel` (the agent is killed if the turn hasn't ended 10 seconds later); a `codex_response`
//! answers the agent's permission request it names. Without input all of stdin is the prompt, one turn. Each session
//! update is written as Codex lines ([`super::map`]); a permission request goes to the board with `requests_on_output`
//! (and input), and is otherwise refused here, or allowed in a mode that asks nothing. It is done once its input has
//! ended with no turn going.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::js::stringify;
use super::map::{
    AcpState, Answer, Decision, Line, TurnEnd, answer_permission, ask_permission, cancelled,
    end_turn, initial_state, model_line, outcome_for, rejected, resolved_line, settle, start_turn,
    thread_started, update, warning,
};
use super::protocol::{decode_permission, decode_prompt, session_update};
use super::rpc::{AcpAgent, AcpAgentOptions, AgentMessage, INVALID_PARAMS};
use super::session::{current_model, full_access};
use super::setup::{
    Failure, PendingRequests, Redactor, agent_servers, apply_settings, exited_reason, fail,
    initialize, open_session, refuse,
};
use super::spec::{AcpSpec, spec_from_json};
use crate::codex::items::{field, str_field};

/// A line to the adapter's stdout or stderr, written whole.
pub type WriteLine = Arc<dyn Fn(&str) + Send + Sync>;

/// What the adapter is given of its process.
pub struct AdapterIo {
    /// Its stdin: the prompt, then (with input) the run's `input.jsonl`, as ia-shim relays them.
    pub stdin: Box<dyn AsyncRead + Send + Unpin>,
    /// A line to its stdout (the run's `out.jsonl`), without its newline: written whole, and at once.
    pub write_line: WriteLine,
    /// A line to its stderr (the run's `err.log`).
    pub warn: WriteLine,
    /// The board's version, for `initialize`.
    pub version: String,
    /// The board's launcher, for `huntaway mcp-stdio`; None if it isn't known.
    pub exe: Option<String>,
    /// How long a cancelled turn may take to end before the agent is killed (10 seconds).
    pub cancel_grace: Duration,
    /// Added to the agent's environment beside [`AGENT_ENV`] (none in a run; a test's knobs).
    pub agent_env: Vec<(String, String)>,
}

/// How long a cancelled turn may take to end before the agent is killed.
pub const CANCEL_GRACE: Duration = Duration::from_secs(10);

/// What the agent's environment has beside the adapter's: a browser that opens nothing (the adapter never signs in).
pub const AGENT_ENV: [(&str, &str); 1] = [("BROWSER", "true")];

/// The agent's environment beside the adapter's.
pub fn agent_env(extra: &[(String, String)]) -> Vec<(String, String)> {
    AGENT_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .chain(extra.iter().cloned())
        .collect()
}

/// One line of input, as `codex-run` reads it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Input {
    User {
        id: String,
        text: String,
    },
    Interrupt,
    Response {
        id: Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<Value>,
    },
}

/// A stream-json user message's text: a string, or its text blocks.
fn user_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| str_field(b, "text"))
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// One line of input, or None for one the adapter doesn't take.
/// The read and what's cloned of it on a stack grown for a deep line.
pub fn input_of(line: &str) -> Option<Input> {
    huntaway_store::json_text::from_str_then(line, input_from)
        .ok()
        .flatten()
}

fn input_from(v: Value) -> Option<Input> {
    let o = v.as_object()?;
    match o.get("type").and_then(Value::as_str) {
        Some("user") => Some(Input::User {
            id: str_field(&v, "uuid").unwrap_or_default().to_owned(),
            text: user_text(field(field(&v, "message"), "content")),
        }),
        Some("control_request")
            if str_field(field(&v, "request"), "subtype") == Some("interrupt") =>
        {
            Some(Input::Interrupt)
        }
        Some("codex_response") if o.contains_key("id") => Some(Input::Response {
            id: o["id"].clone(),
            result: o.get("result").cloned(),
            error: o.get("error").cloned(),
        }),
        _ => None,
    }
}

/// A seed for the run's item ids, so a resumed session's runs don't share them: two random numbers below 2³¹ in base
/// 36.
pub fn make_seed() -> String {
    let mut bytes = [0u8; 8];
    let random = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !random {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        bytes = h.finish().to_le_bytes();
    }
    let a = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & 0x7fff_ffff;
    let b = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) & 0x7fff_ffff;
    format!("{}{}", base36(a), base36(b))
}

fn base36(mut n: u32) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = vec![];
    loop {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// The spec at `path`, read.
pub async fn read_spec(path: &str, what: &str, not: &str) -> Result<AcpSpec, Failure> {
    let raw = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| fail(format!("reading {what}: {e}")))?;
    let v: Value = huntaway_store::json_text::from_str(&raw).unwrap_or(Value::Null);
    spec_from_json(&v).ok_or_else(|| fail(not))
}

/// Run the adapter for the spec at `spec_path`: Ok once the run's work is done, else why not (its secrets taken out).
pub async fn run_adapter(spec_path: &str, io: AdapterIo) -> Result<(), String> {
    let spec = read_spec(spec_path, "acp.json", "acp.json isn't a run's spec")
        .await
        .map_err(|f| f.reason())?;
    // The run's secrets (its MCP servers' `Authorization` headers) taken out of what it writes.
    let redact = Arc::new(Redactor::new(&spec.mcp_servers));
    let mut run = Run {
        state: initial_state("", "", vec![]),
        redact: redact.clone(),
        write_line: io.write_line.clone(),
    };

    // The input: its lines as they come, ended by None.
    let (offer, mut inputs) = mpsc::unbounded_channel::<Input>();
    let mut stdin = io.stdin;
    let mut reader = None;
    let prompt = if spec.input {
        reader = Some(tokio::spawn(async move {
            let mut lines = BufReader::new(stdin);
            let mut buf = vec![];
            loop {
                buf.clear();
                match tokio::io::AsyncBufReadExt::read_until(&mut lines, b'\n', &mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&buf);
                        let line = text.trim_end_matches('\n').trim_end_matches('\r');
                        if let Some(input) = input_of(line)
                            && offer.send(input).is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }));
        match inputs.recv().await {
            Some(Input::User { text, .. }) => text,
            _ => {
                if let Some(r) = reader {
                    r.abort();
                }
                return Err("the run's input didn't start with the prompt".into());
            }
        }
    } else {
        drop(offer);
        let mut bytes = vec![];
        let _ = stdin.read_to_end(&mut bytes).await;
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let warn = io.warn.clone();
    let on_stderr = {
        let redact = redact.clone();
        let warn = warn.clone();
        Arc::new(move |line: &str| warn(&redact.redact(line)))
    };
    let agent = AcpAgent::start(AcpAgentOptions {
        program: spec.program.clone(),
        args: spec.args.clone(),
        cwd: spec.cwd.clone(),
        env: agent_env(&io.agent_env),
        on_stderr,
    });
    let result = match agent {
        Err(e) => Err(Failure::Acp(e)),
        Ok(mut agent) => {
            let r = run
                .go(
                    &mut agent,
                    &spec,
                    prompt,
                    &mut inputs,
                    &io.version,
                    io.exe.as_deref(),
                    io.cancel_grace,
                    &warn,
                )
                .await;
            agent.close().await;
            r
        }
    };
    if let Some(r) = reader {
        r.abort();
    }
    result.map_err(|f| redact.redact(&f.reason()))
}

struct Run {
    state: AcpState,
    redact: Arc<Redactor>,
    write_line: WriteLine,
}

/// One event of the main loop.
enum Event {
    Agent(Option<AgentMessage>),
    Line(Option<Input>),
    Grace(String),
}

impl Run {
    fn emit(&self, lines: Vec<Line>) {
        for l in lines {
            (self.write_line)(&stringify(&self.redact.strings(&l)));
        }
    }

    /// Echo a message back once it has started a turn, shaped like Claude Code's `--replay-user-messages`.
    fn replay(&self, id: &str, text: &str) {
        self.emit(vec![json!({
            "type": "user",
            "isReplay": true,
            "uuid": id,
            "message": {"role": "user", "content": text},
        })]);
    }

    #[allow(clippy::too_many_arguments)]
    async fn go(
        &mut self,
        agent: &mut AcpAgent,
        spec: &AcpSpec,
        prompt: String,
        inputs: &mut mpsc::UnboundedReceiver<Input>,
        version: &str,
        exe: Option<&str>,
        cancel_grace: Duration,
        warn: &WriteLine,
    ) -> Result<(), Failure> {
        let init = initialize(agent, version).await?;
        let http = init
            .agent_capabilities
            .as_ref()
            .and_then(|c| c.mcp_capabilities.as_ref())
            .and_then(|m| m.http)
            == Some(true);
        let (servers, server_warnings) = agent_servers(&spec.mcp_servers, http, exe);
        let opened = open_session(agent, &init, spec, &servers).await?;
        let session_id = opened.session_id.clone();
        let given = spec.mcp_servers.iter().map(|s| s.name().to_owned());
        self.state = initial_state(&make_seed(), &session_id, given.collect());
        let mut lines = vec![thread_started(&self.state)];
        lines.extend(opened.warnings.iter().cloned());
        lines.extend(server_warnings.iter().map(|w| warning(w)));
        self.emit(lines);
        let (session, mut lines) = apply_settings(agent, &opened, spec).await?;
        let model = current_model(&session)
            .or_else(|| spec.model.clone())
            .unwrap_or_default();
        lines.push(model_line(&self.state, &model));
        self.emit(lines);

        let board = spec.input && spec.requests_on_output;
        let allows = full_access(&spec.mode);
        // The prompt going (its request's id), and the board's requests it hasn't answered, by their id on the output.
        let mut prompt_id: Option<u64> = None;
        let mut cancelling = false;
        let mut pending = PendingRequests::new();

        let start = |run: &mut Run,
                     agent: &AcpAgent,
                     text: &str,
                     prompt_id: &mut Option<u64>,
                     cancelling: &mut bool| {
            let lines = start_turn(&mut run.state);
            run.emit(lines);
            *cancelling = false;
            *prompt_id = Some(agent.send(
                "session/prompt",
                json!({"sessionId": session_id, "prompt": [{"type": "text", "text": text}]}),
            ));
        };
        // The board's open requests, answered `cancelled` (the turn was) and told to the board as no longer wanted.
        let drop_pending = |run: &Run, agent: &AcpAgent, pending: &mut PendingRequests| {
            for p in std::mem::take(pending).into_values() {
                agent.respond(&p.acp_id, cancelled());
                run.emit(vec![resolved_line(&run.state, &p)]);
            }
        };

        let system = crate::json::js_trim(&spec.system_prompt);
        let first = if opened.fresh && !system.is_empty() {
            format!("{system}\n\n{prompt}")
        } else {
            prompt
        };
        start(self, agent, &first, &mut prompt_id, &mut cancelling);
        // Held during a turn: (uuid, text).
        let mut held: Vec<(String, String)> = vec![];
        let mut input_open = spec.input;
        let mut reading = spec.input;
        let mut grace: Option<(Instant, String)> = None;

        loop {
            let grace_at = grace.as_ref().map(|g| g.0);
            let event = tokio::select! {
                m = agent.next() => Event::Agent(m),
                l = inputs.recv(), if reading => Event::Line(l),
                _ = async {
                    match grace_at {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                }, if grace_at.is_some() => Event::Grace(grace.take().map(|g| g.1).unwrap_or_default()),
            };
            match event {
                Event::Grace(turn) => {
                    if self.state.turn_id.as_deref() != Some(turn.as_str()) {
                        continue;
                    }
                    // The agent didn't end its cancelled turn: it's killed (with what it started), and the turn ends
                    // interrupted.
                    agent.kill();
                    let lines = end_turn(
                        &mut self.state,
                        &TurnEnd::Stopped {
                            stop_reason: "cancelled".into(),
                            usage: None,
                        },
                    );
                    self.emit(lines);
                    self.emit(vec![warning(
                        "The agent didn't stop within 10 seconds of being cancelled, so it was stopped.",
                    )]);
                    if !held.is_empty() {
                        let n = held.len();
                        let said = if n == 1 {
                            "A message sent during the turn wasn't given to the agent, as it was stopped: send it again.".to_owned()
                        } else {
                            format!(
                                "{n} messages sent during the turn weren't given to the agent, as it was stopped: send them again."
                            )
                        };
                        self.emit(vec![warning(&said)]);
                    }
                    return self.finish();
                }
                Event::Agent(None) => {
                    let what = if self.state.turn_id.is_some() {
                        "before the turn ended"
                    } else {
                        "while the run was waiting for input"
                    };
                    let reason = exited_reason(agent, what).await;
                    // What the board was asked is no longer wanted, and the turn going failed.
                    drop_pending(self, agent, &mut pending);
                    if self.state.turn_id.is_some() {
                        let lines = end_turn(
                            &mut self.state,
                            &TurnEnd::Failed {
                                message: reason.clone(),
                            },
                        );
                        self.emit(lines);
                    }
                    return Err(fail(reason));
                }
                Event::Agent(Some(AgentMessage::Response { id, result, error })) => {
                    if prompt_id.map(|p| p as f64) != Some(id) {
                        continue;
                    }
                    prompt_id = None;
                    let end = match error {
                        // An agent may answer a cancelled prompt with an error: the turn was still interrupted.
                        Some(_) if cancelling => TurnEnd::Stopped {
                            stop_reason: "cancelled".into(),
                            usage: None,
                        },
                        Some((_, message)) => TurnEnd::Failed { message },
                        None => match decode_prompt(&result) {
                            None => TurnEnd::Stopped {
                                stop_reason: "end_turn".into(),
                                usage: None,
                            },
                            Some(r) => TurnEnd::Stopped {
                                stop_reason: r.stop_reason.unwrap_or_else(|| "end_turn".into()),
                                usage: r.usage,
                            },
                        },
                    };
                    drop_pending(self, agent, &mut pending);
                    let lines = end_turn(&mut self.state, &end);
                    self.emit(lines);
                    if !held.is_empty() {
                        // Held while it ran: they start the next turn, as Claude Code does with messages still queued.
                        let taken = std::mem::take(&mut held);
                        let text = taken
                            .iter()
                            .map(|(_, t)| t.as_str())
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        start(self, agent, &text, &mut prompt_id, &mut cancelling);
                        for (id, text) in &taken {
                            self.replay(id, text);
                        }
                    } else if !input_open {
                        return self.finish();
                    }
                }
                Event::Agent(Some(AgentMessage::Notification { method, params })) => {
                    if method != "session/update" {
                        continue;
                    }
                    if str_field(&params, "sessionId").is_some_and(|of| of != session_id) {
                        continue;
                    }
                    // Mapped, written and dropped on a stack grown for a deep update (a tool's input as the model
                    // wrote it, up to 1024 levels).
                    let depth = huntaway_store::json_text::depth_of(&params);
                    huntaway_store::json_text::on_stack_for(depth, || {
                        match session_update(field(&params, "update")) {
                            None => warn(&self.redact.redact(&format!(
                                "skipping a session/update the adapter couldn't read: {}",
                                stringify(&params)
                            ))),
                            Some(u) => {
                                let lines = update(&mut self.state, &u);
                                self.emit(lines);
                            }
                        }
                        drop(params);
                    });
                }
                Event::Agent(Some(AgentMessage::Request { id, method, params })) => {
                    if method != "session/request_permission" {
                        refuse(agent, &id, &method);
                        continue;
                    }
                    // The agent's permission request: to the board, or answered here.
                    let Some(req) = decode_permission(&params) else {
                        agent.respond_error(
                            &id,
                            INVALID_PARAMS,
                            "session/request_permission's params aren't ACP's",
                        );
                        continue;
                    };
                    if cancelling {
                        agent.respond(&id, cancelled());
                        continue;
                    }
                    let (lines, p) = ask_permission(&mut self.state, id.clone(), &req);
                    if board && input_open {
                        pending.insert(p.id, p);
                        self.emit(lines);
                        continue;
                    }
                    // No board to ask: its item is shown, and it's refused (allowed in a mode that asks nothing; a
                    // question goes unanswered).
                    let outcome = if p.question {
                        cancelled()
                    } else {
                        outcome_for(
                            &p,
                            if allows {
                                Decision::Allow
                            } else {
                                Decision::Reject
                            },
                        )
                    };
                    if !p.question && !allows {
                        rejected(&mut self.state, &p.tool_call_id);
                    }
                    self.emit(
                        lines
                            .into_iter()
                            .filter(|l| l.get("id").is_none())
                            .collect(),
                    );
                    agent.respond(&id, outcome);
                }
                Event::Line(None) => {
                    reading = false;
                    input_open = false;
                    // The board can't answer any more: what it hasn't answered is refused.
                    for p in std::mem::take(&mut pending).into_values() {
                        if !p.question {
                            rejected(&mut self.state, &p.tool_call_id);
                        }
                        let outcome = if p.question {
                            cancelled()
                        } else {
                            outcome_for(&p, Decision::Reject)
                        };
                        agent.respond(&p.acp_id, outcome);
                    }
                    if self.state.turn_id.is_none() {
                        return self.finish();
                    }
                }
                Event::Line(Some(Input::Response { id, result, error })) => {
                    let key = id.as_f64().filter(|n| n.fract() == 0.0 && *n >= 0.0);
                    let Some(p) = key.and_then(|k| pending.remove(&(k as u64))) else {
                        continue;
                    };
                    let outcome = answer_permission(&mut self.state, &p, &Answer { result, error });
                    agent.respond(&p.acp_id, outcome);
                }
                Event::Line(Some(Input::User { id, text })) => {
                    if self.state.turn_id.is_some() {
                        held.push((id, text));
                    } else {
                        start(self, agent, &text, &mut prompt_id, &mut cancelling);
                        self.replay(&id, &text);
                    }
                }
                Event::Line(Some(Input::Interrupt)) => {
                    if let Some(turn) = self.state.turn_id.clone()
                        && !cancelling
                    {
                        cancelling = true;
                        agent.notify("session/cancel", json!({"sessionId": session_id}));
                        drop_pending(self, agent, &mut pending);
                        grace = Some((Instant::now() + cancel_grace, turn));
                    }
                }
            }
        }
    }

    /// The adapter is done: text the agent sent after its last turn ended is completed.
    fn finish(&mut self) -> Result<(), Failure> {
        let lines = settle(&mut self.state);
        self.emit(lines);
        Ok(())
    }
}
