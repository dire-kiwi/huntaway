//! What comes before an agent's first turn: that it is there, its session, and the model, effort and mode it is to have.

use std::time::Duration;

use serde_json::{Map, Value, json};

use super::map::{cancelled, warning};
use super::rpc::{AUTH_REQUIRED, Agent, METHOD_NOT_FOUND, Message};
use super::session::{
    Choice, asks_nothing, cheap_model, current_mode, effort_choice, full_access, lowest_effort, mode_choice, model_choice, reports_modes, set_value,
};
use crate::agents::codex::items::{list, text_of};

const ANSWER: u64 = 60;
const RESUME: u64 = 120;

/// Why something the agent was asked wasn't done.
#[derive(Debug)]
pub struct Refused {
    method: String,
    code: Option<i64>,
    why: String,
}
impl Refused {
    pub fn text(&self) -> String {
        format!("{}: {}", self.method, self.why)
    }
}

/// Why a run can't go on. Someone must sign in, for one.
#[derive(Debug)]
pub enum Failed {
    SignIn(String),
    Other(String),
}
impl Failed {
    pub fn is_sign_in(&self) -> bool {
        matches!(self, Self::SignIn(_))
    }
    pub fn text(self) -> String {
        let (Self::SignIn(why) | Self::Other(why)) = self;
        why
    }
}
impl From<Refused> for Failed {
    fn from(e: Refused) -> Self {
        Self::Other(e.text())
    }
}
impl From<String> for Failed {
    fn from(why: String) -> Self {
        Self::Other(why)
    }
}
fn sign_in(program: &str) -> Failed {
    Failed::SignIn(format!("the ACP agent needs a sign-in: run `{program}` once in a terminal and sign in"))
}

/// Answers a request that nothing here can do.
pub fn refuse(agent: &Agent, id: &Value, method: &str) {
    if method == "session/request_permission" {
        agent.respond(id, &cancelled());
    } else {
        agent.respond_error(id, METHOD_NOT_FOUND, &format!("Method not supported by Huntaway: {method}"));
    }
}

async fn call_within(agent: &mut Agent, method: &str, params: &Value, secs: u64) -> Result<Value, Refused> {
    let refused = |code, why| Refused { method: method.to_owned(), code, why };
    let id = agent.send(method, params);
    let answered = async {
        loop {
            match agent.next().await {
                None => return Err(refused(None, agent.gone(&format!("before answering {method}")).await)),
                Some(Message::Response { id: of, result }) if of == id => return result.map_err(|(code, why)| refused(code, why)),
                Some(Message::Request { id, method, .. }) => refuse(agent, &id, &method),
                Some(_) => {}
            }
        }
    };
    let late = || refused(None, format!("the agent didn't answer within {secs} seconds"));
    tokio::time::timeout(Duration::from_secs(secs), answered).await.unwrap_or_else(|_| Err(late()))
}
async fn call(agent: &mut Agent, method: &str, params: &Value) -> Result<Value, Refused> {
    call_within(agent, method, params, ANSWER).await
}

pub async fn initialize(agent: &mut Agent, version: &str) -> Result<Value, Refused> {
    let params = json!({"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
        "clientInfo": {"name": "huntaway", "title": "Huntaway", "version": version}});
    call(agent, "initialize", &params).await
}
pub async fn new_session(agent: &mut Agent, program: &str, cwd: &str, servers: &[Value]) -> Result<Value, Failed> {
    let made = call(agent, "session/new", &json!({"cwd": cwd, "mcpServers": servers})).await;
    made.map_err(|e| if e.code == Some(AUTH_REQUIRED) { sign_in(program) } else { e.into() })
}

/// The MCP servers as the agent can take them: one that takes none over http has `exe` speak with those.
pub fn agent_servers(servers: &[Value], http: bool, exe: &str) -> Vec<Value> {
    let one = |s: &Value| {
        if s["type"] != "http" || http {
            return s.clone();
        }
        let headers = list(&s["headers"]).iter().map(|h| (text_of(h, "name").to_owned(), h["value"].clone())).collect::<Map<_, _>>();
        let env = json!([{"name": "HUNTAWAY_MCP_HEADERS", "value": Value::from(headers).to_string()}]);
        json!({"name": s["name"], "command": exe, "args": ["mcp-stdio", s["url"]], "env": env})
    };
    servers.iter().map(one).collect()
}

/// Leaves what lets one in out of what is said.
#[derive(Clone, Debug, Default)]
pub struct Redactor(Vec<String>);
impl Redactor {
    pub fn new(servers: &[Value]) -> Self {
        let headers = servers.iter().filter(|s| s["type"] == "http").flat_map(|s| list(&s["headers"]));
        let mut secrets = vec![];
        for value in headers.filter(|h| text_of(h, "name").eq_ignore_ascii_case("authorization")).map(|h| text_of(h, "value")) {
            let words: Vec<&str> = value.split_whitespace().collect();
            let token = (words.len() == 2).then(|| words[1]);
            secrets.extend(token.into_iter().chain([value]).filter(|s| s.chars().count() >= 8).map(str::to_owned));
        }
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        Self(secrets)
    }
    pub fn text(&self, text: &str) -> String {
        self.0.iter().fold(text.to_owned(), |text, secret| text.replace(secret, "[redacted]"))
    }
    pub fn value(&self, value: &Value) -> Value {
        match value {
            _ if self.0.is_empty() => value.clone(),
            Value::String(s) => self.text(s).into(),
            Value::Array(all) => all.iter().map(|v| self.value(v)).collect(),
            Value::Object(all) => all.iter().map(|(k, v)| (self.text(k), self.value(v))).collect::<Map<_, _>>().into(),
            other => other.clone(),
        }
    }
}

pub struct Opened {
    pub id: String,
    pub session: Value,
    pub fresh: bool,
    pub warnings: Vec<Value>,
}

/// Goes on with the run's session, or begins one.
pub async fn open_session(agent: &mut Agent, init: &Value, spec: &Value, servers: &[Value]) -> Result<Opened, Failed> {
    let (program, cwd) = (text_of(spec, "program"), text_of(spec, "cwd"));
    let mut warnings = vec![];
    if let Some(id) = spec["session_id"].as_str() {
        let can = &init["agentCapabilities"];
        let method =
            if !can["sessionCapabilities"]["resume"].is_null() { Some("session/resume") } else { (can["loadSession"] == true).then_some("session/load") };
        match method {
            None => warnings.push(warning("This agent can't continue an earlier session, so the conversation starts again.")),
            Some(method) => match call_within(agent, method, &json!({"sessionId": id, "cwd": cwd, "mcpServers": servers}), RESUME).await {
                Ok(session) => return Ok(Opened { id: id.into(), session, fresh: false, warnings }),
                Err(e) if e.code == Some(AUTH_REQUIRED) => return Err(sign_in(program)),
                Err(e) => warnings.push(warning(&format!("The agent couldn't continue the session ({}), so the conversation starts again.", e.text()))),
            },
        }
    }
    let session = new_session(agent, program, cwd, servers).await?;
    let id = session["sessionId"].as_str().ok_or_else(|| "session/new returned no session id".to_owned())?.to_owned();
    Ok(Opened { id, session, fresh: true, warnings })
}

/// Does what was chosen, or says why it wasn't.
async fn apply(agent: &mut Agent, opened: &mut Opened, choice: &Choice) -> Option<String> {
    let (method, params, what) = match choice {
        Choice::None => return None,
        Choice::Unavailable(what) => return Some(format!("The agent doesn't offer {what}, so it runs with its own.")),
        Choice::Config { id, value } => {
            ("session/set_config_option", json!({"sessionId": opened.id, "configId": id, "value": value}), format!("{id} to {value}"))
        }
        Choice::Model(model) => ("session/set_model", json!({"sessionId": opened.id, "modelId": model}), format!("model to {model}")),
        Choice::Mode(mode) => ("session/set_mode", json!({"sessionId": opened.id, "modeId": mode}), format!("mode to {mode}")),
    };
    let answer = match call(agent, method, &params).await {
        Ok(answer) => answer,
        Err(e) => return Some(format!("Couldn't set the agent's {what}: {}", e.text())),
    };
    let session = &mut opened.session;
    match choice {
        Choice::Config { .. } if answer["configOptions"].is_array() => session["configOptions"] = answer["configOptions"].clone(),
        Choice::Config { id, value } => set_value(session, id, value),
        Choice::Model(model) => session["models"]["currentModelId"] = json!(model),
        Choice::Mode(mode) => session["modes"]["currentModeId"] = json!(mode),
        _ => {}
    }
    None
}
/// Sets the board's permission mode. But for the mode that asks nothing, the agent must not stay in one that doesn't.
async fn apply_mode(agent: &mut Agent, opened: &mut Opened, mode: &str) -> Result<Option<String>, Failed> {
    let choice = mode_choice(&opened.session, mode);
    if !full_access(mode) && !opened.fresh && !reports_modes(&opened.session) {
        let set = call(agent, "session/set_mode", &json!({"sessionId": opened.id, "modeId": "default"})).await;
        return match set {
            Err(e) if e.code != Some(METHOD_NOT_FOUND) => {
                Err(format!("couldn't set the continued session's mode to default for the board's {mode}: {}", e.text()).into())
            }
            _ => Ok(None),
        };
    }
    let failed = apply(agent, opened, &choice).await;
    let now = current_mode(&opened.session);
    let changing = matches!(choice, Choice::Config { .. } | Choice::Mode(_));
    match &failed {
        Some(why) if !full_access(mode) && (asks_nothing(now) || (!opened.fresh && changing)) => {
            let now = now.unwrap_or("own");
            Err(format!("the agent's session is in its {now} mode and can't be taken out of it for the board's {mode}: {why}").into())
        }
        _ => Ok(failed),
    }
}
/// Sets the run's model, effort and mode, with what is to be said of what couldn't be.
pub async fn apply_settings(agent: &mut Agent, opened: &mut Opened, spec: &Value) -> Result<Vec<Value>, Failed> {
    let cheap = spec["cheap_model"] == true;
    let wanted = |key: &str| spec[key].as_str().map(str::to_owned);
    let model = wanted("model").or_else(|| cheap.then(|| cheap_model(&opened.session)).flatten());
    let model = model_choice(&opened.session, model.as_deref());
    let mut warnings = vec![apply(agent, opened, &model).await];
    let effort = wanted("effort").or_else(|| cheap.then(|| lowest_effort(&opened.session)).flatten());
    let effort = effort_choice(&opened.session, effort.as_deref());
    warnings.push(apply(agent, opened, &effort).await);
    warnings.push(apply_mode(agent, opened, text_of(spec, "mode")).await?);
    Ok(warnings.into_iter().flatten().map(|w| warning(&w)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runs_token_is_not_said() {
        let http = |name: &str, value: &str| json!({"type": "http", "name": "s", "url": "http://127.0.0.1:1/x", "headers": [{"name": name, "value": value}]});
        let project = json!({"name": "project", "command": "node", "args": [], "env": [{"name": "PORT", "value": "12345678"}]});
        let servers = [http("Authorization", "Bearer s3cr3t-run-token-0123456789"), http("X-Workspace", "/home/a/proj"), project];
        let redact = Redactor::new(&servers);
        let line = json!({"cwd": "/home/a/proj", "note": ["Bearer s3cr3t-run-token-0123456789"], "n": 12_345_678});
        assert_eq!(redact.value(&line), json!({"cwd": "/home/a/proj", "note": ["[redacted]"], "n": 12_345_678}));
        assert_eq!(redact.text("it said s3cr3t-run-token-0123456789"), "it said [redacted]");
        let given = agent_servers(&servers, false, "/bin/huntaway");
        assert_eq!((&given[0]["command"], &given[0]["args"][0], &given[2]), (&json!("/bin/huntaway"), &json!("mcp-stdio"), &servers[2]));
        assert_eq!(given[0]["env"][0]["value"], json!(r#"{"Authorization":"Bearer s3cr3t-run-token-0123456789"}"#));
        assert_eq!(agent_servers(&servers, true, ""), servers);
    }
}
