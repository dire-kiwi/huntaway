//! The start of an ACP session, before its first turn (apps/server/src/agents/acp/adapter/setup.ts; the adapter's and
//! `acp-run --list-models`'): `initialize`, then `session/new` or the session it continues (`session/resume`, else
//! `session/load`, whose history is dropped), then the model, effort and mode it is to run with. Requests are answered
//! one at a time here ([`call`]): what the agent sends meanwhile is history, or nothing the adapter needs yet.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::map::{Line, TOKEN, warning};
use super::protocol::{
    AUTH_REQUIRED, InitializeResponse, SessionResponse, decode_initialize, decode_session,
};
use super::rpc::{AcpAgent, AcpError, AgentMessage, METHOD_NOT_FOUND};
use super::session::{
    Choice, asks_nothing, current_mode, effort_choice, full_access, mode_choice, model_choice,
    reports_modes, with_config_options, with_model, with_value,
};
use super::spec::{AcpMcpServer, AcpSpec};
use crate::json::js_trim;

/// Why the adapter stopped before its work was done.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// A request of the adapter's failed, or the agent didn't start.
    Acp(AcpError),
    /// The agent is signed out (`session/new` refused with -32000): `acp-run --list-models` exits 3 for it.
    SignIn(String),
    /// Anything else (`AdapterError`).
    Adapter(String),
}

impl Failure {
    /// What the adapter says of it on its stderr.
    pub fn reason(&self) -> String {
        match self {
            Failure::Acp(e) => e.text(),
            Failure::SignIn(r) | Failure::Adapter(r) => r.clone(),
        }
    }
}

impl From<AcpError> for Failure {
    fn from(e: AcpError) -> Failure {
        Failure::Acp(e)
    }
}

pub fn fail(reason: impl Into<String>) -> Failure {
    Failure::Adapter(reason.into())
}

/// Why the agent's gone: how it exited and the last of its stderr.
pub async fn exited_reason(agent: &AcpAgent, what: &str) -> String {
    let status = tokio::time::timeout(Duration::from_secs(1), agent.exited())
        .await
        .ok();
    // Its last words may still be on their way from its stderr (what it started can hold that open: not for long).
    let _ = tokio::time::timeout(Duration::from_millis(500), agent.stderr_ended()).await;
    let tail = agent.stderr_tail();
    let tail = js_trim(&tail);
    format!(
        "the agent exited{} {what}{}",
        status.map_or(String::new(), |s| format!(" ({s})")),
        if tail.is_empty() {
            String::new()
        } else {
            format!(":\n{tail}")
        }
    )
}

/// A request the adapter doesn't take (`fs/*`, `terminal/*`…), or a permission asked before a turn: refused.
pub fn refuse(agent: &AcpAgent, id: &Value, method: &str) {
    if method == "session/request_permission" {
        agent.respond(id, json!({"outcome": {"outcome": "cancelled"}}));
    } else {
        agent.respond_error(
            id,
            METHOD_NOT_FOUND,
            &format!("Method not supported by Huntaway: {method}"),
        );
    }
}

/// How long the agent has to answer a request of the session's start; a session's resume or load (its history)
/// longer.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(60);
pub const RESUME_WITHIN: Duration = Duration::from_secs(120);

/// The code of the error a request that wasn't answered in time fails with (not a JSON-RPC code).
pub const TIMED_OUT: f64 = -1.0;

/// Request `method` and wait for its answer, refusing the agent's requests and dropping its notifications meanwhile.
pub async fn call(
    agent: &mut AcpAgent,
    method: &str,
    params: Value,
    within: Duration,
) -> Result<Value, AcpError> {
    let err = |code, reason| AcpError {
        method: method.into(),
        code,
        reason,
    };
    let answer = async {
        let id = agent.send(method, params) as f64;
        loop {
            match agent.next().await {
                None => {
                    let what = format!("before answering {method}");
                    return Err(err(None, exited_reason(agent, &what).await));
                }
                Some(AgentMessage::Response {
                    id: rid,
                    result,
                    error,
                }) => {
                    if rid != id {
                        continue;
                    }
                    return match error {
                        Some((code, message)) => Err(err(code, message)),
                        None => Ok(result),
                    };
                }
                Some(AgentMessage::Request { id, method, .. }) => refuse(agent, &id, &method),
                Some(AgentMessage::Notification { .. }) => {}
            }
        }
    };
    match tokio::time::timeout(within, answer).await {
        Ok(r) => r,
        Err(_) => Err(err(
            Some(TIMED_OUT),
            format!(
                "the agent didn't answer within {} seconds",
                within.as_secs()
            ),
        )),
    }
}

/// `initialize`, as Huntaway, with no file system or terminal of its own to offer.
pub async fn initialize(
    agent: &mut AcpAgent,
    version: &str,
) -> Result<InitializeResponse, AcpError> {
    let r = call(
        agent,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
            "clientInfo": {"name": "huntaway", "title": "Huntaway", "version": version},
        }),
        ANSWER_WITHIN,
    )
    .await?;
    Ok(decode_initialize(&r).unwrap_or_default())
}

/// The sign-in an agent refused `session/new` for.
fn sign_in(program: &str) -> Failure {
    Failure::SignIn(format!(
        "the ACP agent needs a sign-in: run `{program}` once in a terminal and sign in"
    ))
}

/// `session/new`; a signed-out agent's refusal is [`Failure::SignIn`].
pub async fn new_session(
    agent: &mut AcpAgent,
    program: &str,
    cwd: &str,
    mcp_servers: &[Value],
) -> Result<SessionResponse, Failure> {
    match call(
        agent,
        "session/new",
        json!({"cwd": cwd, "mcpServers": mcp_servers}),
        ANSWER_WITHIN,
    )
    .await
    {
        Ok(r) => Ok(decode_session(&r).unwrap_or_default()),
        Err(e) if e.code == Some(AUTH_REQUIRED as f64) => Err(sign_in(program)),
        Err(e) => Err(e.into()),
    }
}

/// The board's MCP servers as the agent takes them: http ones through `huntaway mcp-stdio` unless it takes http; and
/// the warnings for those it can't have.
pub fn agent_servers(
    servers: &[AcpMcpServer],
    http: bool,
    exe: Option<&str>,
) -> (Vec<Value>, Vec<String>) {
    let mut out = vec![];
    let mut warnings = vec![];
    for s in servers {
        let AcpMcpServer::Http {
            name, url, headers, ..
        } = s
        else {
            out.push(s.to_value());
            continue;
        };
        if http {
            out.push(s.to_value());
            continue;
        }
        let Some(exe) = exe else {
            warnings.push(format!(
                "The agent doesn't take http MCP servers, and the board's launcher isn't known (HUNTAWAY_EXE), so it hasn't the {name} server."
            ));
            continue;
        };
        let mut h = Map::new();
        for x in headers {
            h.insert(x.name.clone(), x.value.clone().into());
        }
        out.push(json!({
            "name": name,
            "command": exe,
            "args": ["mcp-stdio", url],
            "env": [{"name": "HUNTAWAY_MCP_HEADERS", "value": super::js::stringify(&Value::Object(h))}],
        }));
    }
    (out, warnings)
}

fn js_length(s: &str) -> usize {
    s.encode_utf16().count()
}

/// What takes the run's secrets out of a text the adapter writes: the http MCP servers' `Authorization` headers, as
/// they are and the token after their scheme, is `[redacted]`. Other headers and a stdio server's environment are not
/// secrets of the run's and are left alone. Values shorter than 8 characters are left: they're no secret.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Redactor {
    /// The longest first, so a value's token isn't taken out of it before the value.
    secrets: Vec<String>,
}

impl Redactor {
    pub fn new(servers: &[AcpMcpServer]) -> Redactor {
        let mut secrets: Vec<String> = vec![];
        for s in servers {
            let AcpMcpServer::Http { headers, .. } = s else {
                continue;
            };
            for h in headers {
                if h.name.to_lowercase() != "authorization" {
                    continue;
                }
                let token = TOKEN.captures(js_trim(&h.value)).map(|c| c[1].to_owned());
                for x in std::iter::once(h.value.clone()).chain(token) {
                    if js_length(&x) >= 8 && !secrets.contains(&x) {
                        secrets.push(x);
                    }
                }
            }
        }
        secrets.sort_by_key(|s| std::cmp::Reverse(js_length(s)));
        Redactor { secrets }
    }

    pub fn redact(&self, text: &str) -> String {
        self.secrets
            .iter()
            .fold(text.to_owned(), |t, x| t.replace(x.as_str(), "[redacted]"))
    }

    /// `value` with each string in it redacted (keys included), so what it encodes to is still JSON.
    pub fn strings(&self, value: &Value) -> Value {
        if self.secrets.is_empty() {
            return value.clone();
        }
        match value {
            Value::String(s) => Value::String(self.redact(s)),
            Value::Array(a) => Value::Array(a.iter().map(|v| self.strings(v)).collect()),
            Value::Object(o) => {
                let mut out = Map::new();
                for (k, v) in o {
                    out.insert(self.redact(k), self.strings(v));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

/// The session the run goes on in: its id, what the agent said of it, and whether it's new.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub session_id: String,
    pub session: SessionResponse,
    pub fresh: bool,
    pub warnings: Vec<Line>,
}

/// `spec.session_id` continued (resumed, else loaded, else a new session, with a warning), or a new session.
pub async fn open_session(
    agent: &mut AcpAgent,
    init: &InitializeResponse,
    spec: &AcpSpec,
    servers: &[Value],
) -> Result<Opened, Failure> {
    let mut warnings = vec![];
    let Some(id) = spec.session_id.clone() else {
        return fresh(agent, spec, servers, warnings).await;
    };
    let caps = init.agent_capabilities.as_ref();
    let method = if caps
        .and_then(|c| c.session_capabilities.as_ref())
        .and_then(|s| s.resume.as_ref())
        .is_some()
    {
        "session/resume"
    } else if caps.and_then(|c| c.load_session) == Some(true) {
        "session/load"
    } else {
        warnings.push(warning(
            "This agent can't continue an earlier session, so the conversation starts again.",
        ));
        return fresh(agent, spec, servers, warnings).await;
    };
    let continued = call(
        agent,
        method,
        json!({"sessionId": id, "cwd": spec.cwd, "mcpServers": servers}),
        RESUME_WITHIN,
    )
    .await;
    match continued {
        Err(e) if e.code == Some(AUTH_REQUIRED as f64) => Err(sign_in(&spec.program)),
        Err(e) => {
            warnings.push(warning(&format!(
                "The agent couldn't continue the session ({}), so the conversation starts again.",
                e.text()
            )));
            fresh(agent, spec, servers, warnings).await
        }
        Ok(r) => Ok(Opened {
            session_id: id,
            session: decode_session(&r).unwrap_or_default(),
            fresh: false,
            warnings,
        }),
    }
}

async fn fresh(
    agent: &mut AcpAgent,
    spec: &AcpSpec,
    servers: &[Value],
    warnings: Vec<Line>,
) -> Result<Opened, Failure> {
    let session = new_session(agent, &spec.program, &spec.cwd, servers).await?;
    let Some(session_id) = session.session_id.clone() else {
        return Err(fail("session/new returned no session id"));
    };
    Ok(Opened {
        session_id,
        session,
        fresh: true,
        warnings,
    })
}

/// One setting made: the session as it is after it, and a warning if it couldn't be.
async fn apply(
    agent: &mut AcpAgent,
    session_id: &str,
    session: SessionResponse,
    choice: &Choice,
) -> (SessionResponse, Option<String>) {
    match choice {
        Choice::None => (session, None),
        Choice::Unavailable { what } => (
            session,
            Some(format!(
                "The agent doesn't offer {what}, so it runs with its own."
            )),
        ),
        Choice::Config { config_id, value } => {
            let r = call(
                agent,
                "session/set_config_option",
                json!({"sessionId": session_id, "configId": config_id, "value": value}),
                ANSWER_WITHIN,
            )
            .await;
            match r {
                Err(e) => {
                    let said = format!(
                        "Couldn't set the agent's {config_id} to {value}: {}",
                        e.text()
                    );
                    (session, Some(said))
                }
                // An agent that answers with nothing has the value set.
                Ok(r) => match r.get("configOptions").filter(|o| o.is_array()) {
                    Some(options) if r.is_object() => {
                        (with_config_options(&session, options), None)
                    }
                    _ => (with_value(&session, config_id, value), None),
                },
            }
        }
        Choice::SetModel { model_id } => {
            let r = call(
                agent,
                "session/set_model",
                json!({"sessionId": session_id, "modelId": model_id}),
                ANSWER_WITHIN,
            )
            .await;
            match r {
                Err(e) => {
                    let said =
                        format!("Couldn't set the agent's model to {model_id}: {}", e.text());
                    (session, Some(said))
                }
                Ok(_) => (with_model(&session, model_id), None),
            }
        }
        Choice::SetMode { mode_id } => {
            let r = call(
                agent,
                "session/set_mode",
                json!({"sessionId": session_id, "modeId": mode_id}),
                ANSWER_WITHIN,
            )
            .await;
            match r {
                Err(e) => {
                    let said = format!("Couldn't set the agent's mode to {mode_id}: {}", e.text());
                    (session, Some(said))
                }
                Ok(_) => {
                    let mut s = session;
                    if let Some(m) = s.modes.as_mut() {
                        m.current_mode_id = Some(mode_id.clone());
                    }
                    (s, None)
                }
            }
        }
    }
}

/// The board's mode set on the session. Out of "Bypass permissions" a session must not stay in a mode that asks
/// nothing: when it is in one, or was resumed, and its mode couldn't be changed, the run fails; and a resumed session
/// that reports no modes is set to the agent's `default` all the same (an agent without `session/set_mode` has none).
async fn apply_mode(
    agent: &mut AcpAgent,
    opened: &Opened,
    session: SessionResponse,
    mode: &str,
) -> Result<(SessionResponse, Option<String>), Failure> {
    let choice = mode_choice(&session, mode);
    if full_access(mode) {
        return Ok(apply(agent, &opened.session_id, session, &choice).await);
    }
    if !opened.fresh && !reports_modes(&session) {
        let r = call(
            agent,
            "session/set_mode",
            json!({"sessionId": opened.session_id, "modeId": "default"}),
            ANSWER_WITHIN,
        )
        .await;
        if let Err(e) = r
            && e.code != Some(METHOD_NOT_FOUND)
        {
            return Err(fail(format!(
                "couldn't set the continued session's mode to default for the board's {mode}: {}",
                e.text()
            )));
        }
        return Ok((session, None));
    }
    let (s, said) = apply(agent, &opened.session_id, session, &choice).await;
    let changing = matches!(choice, Choice::Config { .. } | Choice::SetMode { .. });
    if let Some(w) = &said
        && (asks_nothing(current_mode(&s).as_deref()) || (!opened.fresh && changing))
    {
        return Err(fail(format!(
            "the agent's session is in its {} mode and can't be taken out of it for the board's {mode}: {w}",
            current_mode(&s).unwrap_or_else(|| "own".into())
        )));
    }
    Ok((s, said))
}

/// The spec's model, effort and mode set on the session: the session after them, and the warnings to say.
pub async fn apply_settings(
    agent: &mut AcpAgent,
    opened: &Opened,
    spec: &AcpSpec,
) -> Result<(SessionResponse, Vec<Line>), Failure> {
    let mut warnings = vec![];
    let session = opened.session.clone();
    let choice = model_choice(&session, spec.model.as_deref());
    let (session, w) = apply(agent, &opened.session_id, session, &choice).await;
    warnings.extend(w.map(|w| warning(&w)));
    let choice = effort_choice(&session, spec.effort.as_deref());
    let (session, w) = apply(agent, &opened.session_id, session, &choice).await;
    warnings.extend(w.map(|w| warning(&w)));
    let (session, w) = apply_mode(agent, opened, session, &spec.mode).await?;
    warnings.extend(w.map(|w| warning(&w)));
    Ok((session, warnings))
}

/// The board's requests not answered yet, by their id on the output (in the order they were asked).
pub type PendingRequests = BTreeMap<u64, super::map::Pending>;
