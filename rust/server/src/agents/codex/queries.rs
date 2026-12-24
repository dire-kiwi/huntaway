//! What the board itself asks Codex: which models and skills it has, how much of its limits is used, and for titles.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};
use tokio::process::Command;

use super::items::{list, text_of};
use super::rpc::{AppServer, Incoming};
use crate::agents::tokens::counts::Spent;
use crate::app::Inner;
use crate::contract::types::{Agent, AgentConfig, AgentModel, TaskSkill, UsageLimit};
use crate::platform::lock::held;
use crate::platform::proc::set_env;
use crate::platform::text::some;
use crate::platform::time;

const MODELS_FOR: Duration = Duration::from_secs(600);
const SKILLS_FOR: Duration = Duration::from_secs(60);
const LIMIT: Duration = Duration::from_secs(20);
const TITLE_LIMIT: Duration = Duration::from_secs(60);

/// What was asked lately, by the folder of the login it is about.
pub struct Lately<T>(LazyLock<Mutex<HashMap<String, (Instant, T)>>>);
impl<T: Clone> Lately<T> {
    pub const fn new() -> Self {
        Self(LazyLock::new(Mutex::default))
    }
    pub fn get(&self, key: &str, within: Duration) -> Option<T> {
        held(&self.0).get(key).filter(|(at, _)| at.elapsed() < within).map(|(_, value)| value.clone())
    }
    pub fn keep(&self, key: &str, value: &T) {
        held(&self.0).insert(key.to_owned(), (Instant::now(), value.clone()));
    }
}
static MODELS: Lately<Vec<AgentModel>> = Lately::new();
static SKILLS: Lately<Vec<TaskSkill>> = Lately::new();

fn parse_models(reply: &Value) -> Vec<AgentModel> {
    let one = |m: &Value| {
        let id = m["model"].as_str().or_else(|| m["id"].as_str()).filter(|id| !id.is_empty() && m["hidden"] != true)?;
        let efforts = list(&m["supportedReasoningEfforts"]).iter();
        Some(AgentModel {
            id: id.to_owned(),
            name: m["displayName"].as_str().or_else(|| m["model"].as_str()).unwrap_or_default().to_owned(),
            description: Some(text_of(m, "description").to_owned()),
            is_default: m["isDefault"] == true,
            efforts: efforts.filter_map(|e| e["reasoningEffort"].as_str()).map(str::to_owned).collect(),
            default_effort: m["defaultReasoningEffort"].as_str().map(str::to_owned),
        })
    };
    list(&reply["data"]).iter().filter_map(one).collect()
}
fn parse_skills(reply: &Value) -> Vec<TaskSkill> {
    let one = |s: &Value| {
        let about = s["shortDescription"].as_str().filter(|d| !d.is_empty()).unwrap_or_else(|| text_of(s, "description"));
        Some(TaskSkill { name: s["name"].as_str().filter(|_| s["enabled"] != false)?.to_owned(), description: about.to_owned() })
    };
    list(&reply["data"]).iter().flat_map(|e| list(&e["skills"])).filter_map(one).collect()
}

/// The model that writes titles, a small one when there is one, and its effort.
fn title_model(all: &[AgentModel]) -> (Option<&str>, &str) {
    static CHEAP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:mini|nano|lite|small|spark|fast|faster|affordable|efficient|cheap|cheaper|lightweight)\b").expect("a pattern"));
    static OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:older|legacy|deprecated|previous)\b").expect("a pattern"));
    let says = |m: &AgentModel| format!("{} {} {}", m.id, m.name, m.description.as_deref().unwrap_or_default());
    let best = all.iter().filter(|m| CHEAP.is_match(&says(m))).min_by_key(|m| (OLD.is_match(&says(m)), !m.is_default));
    let effort = best.map_or("low", |m| match m.efforts.first() {
        Some(first) if !m.efforts.iter().any(|e| e == "low") => first,
        _ => "low",
    });
    (best.map(|m| m.id.as_str()), effort)
}

/// How much of a login's limits is used, from what Codex says of them.
pub fn limits(said: &Value) -> Vec<UsageLimit> {
    let mut out: Vec<UsageLimit> = vec![];
    for (key, usual) in [("primary", ("session", "Session")), ("secondary", ("weekly", "Weekly"))] {
        let window = &said[key];
        let Some(percent) = window["usedPercent"].as_f64() else { continue };
        let (id, label) = match window["windowDurationMins"].as_i64() {
            None => (usual.0.to_owned(), usual.1.to_owned()),
            Some(300) => ("session".into(), "Session".into()),
            Some(10_080) => ("weekly".into(), "Weekly".into()),
            Some(m) => {
                let label = if m % 1440 == 0 {
                    format!("{}-day", m / 1440)
                } else if m % 60 == 0 {
                    format!("{}-hour", m / 60)
                } else {
                    format!("{m}-minute")
                };
                (format!("window:{m}"), label)
            }
        };
        if !out.iter().any(|l| l.id == id) {
            let resets_at = window["resetsAt"].as_i64().map(|s| time::iso(s * 1000));
            out.push(UsageLimit { id, label, group: None, percent, resets_at });
        }
    }
    out
}
pub fn plan(said: &Value) -> Option<String> {
    said["planType"].as_str().map(str::to_owned)
}

pub fn home(app: &Inner, config: &AgentConfig) -> String {
    app.config.expand(&some(&config.config_dir).unwrap_or_else(|| "~/.codex".into()))
}

/// A server of a config's login, or of the CLI's own.
pub async fn start(app: &Inner, config: Option<&AgentConfig>, cwd: &str) -> Result<(AppServer, Incoming), String> {
    let mut command = Command::new(&app.config.codex_bin);
    command.current_dir(cwd);
    set_env(&mut command, app.config.agent_env().into_iter().chain(config.map(|c| ("CODEX_HOME".to_owned(), Some(home(app, c))))));
    let (server, incoming) = AppServer::start(&app.config.codex_bin, command, &[], true)?;
    server.initialize(&app.config.version).await?;
    Ok((server, incoming))
}
async fn ask(app: &Inner, config: &AgentConfig, method: &str, params: Value) -> Result<Value, String> {
    let asked = async {
        let (server, _incoming) = start(app, Some(config), &app.config.tmp_dir).await?;
        server.request(method, &params).await
    };
    tokio::time::timeout(LIMIT, asked).await.unwrap_or_else(|_| Err("codex app-server didn't answer".into()))
}

pub async fn models(app: &Inner, config: &AgentConfig) -> Result<Vec<AgentModel>, String> {
    let key = home(app, config);
    if let Some(known) = MODELS.get(&key, MODELS_FOR) {
        return Ok(known);
    }
    let all = parse_models(&ask(app, config, "model/list", json!({})).await?);
    MODELS.keep(&key, &all);
    Ok(all)
}
pub async fn skills(app: &Inner, config: &AgentConfig, cwd: &str) -> Result<Vec<TaskSkill>, String> {
    let key = format!("{}\0{cwd}", home(app, config));
    if let Some(known) = SKILLS.get(&key, SKILLS_FOR) {
        return Ok(known);
    }
    let all = parse_skills(&ask(app, config, "skills/list", json!({"cwds": [cwd]})).await?);
    SKILLS.keep(&key, &all);
    Ok(all)
}
pub async fn used(app: &Inner, config: &AgentConfig) -> Result<(Option<String>, Vec<UsageLimit>), String> {
    let said = ask(app, config, "account/rateLimits/read", Value::Null).await?;
    Ok((plan(&said["rateLimits"]), limits(&said["rateLimits"])))
}

/// Each MCP server of the user's own turned off, by what `config/read` said.
pub fn no_servers(read: &Value) -> Value {
    let all = read["config"]["mcp_servers"].as_object().into_iter().flatten();
    Value::Object(all.map(|(name, _)| (name.clone(), json!({"enabled": false}))).collect())
}

async fn write(app: &Inner, config: &AgentConfig, system: &str, input: &str, spent: &mut Option<Spent>) -> Result<String, String> {
    let cwd = &app.dir.text();
    let (server, mut incoming) = start(app, Some(config), cwd).await?;
    let read = server.request("config/read", &json!({"includeLayers": false, "cwd": cwd})).await?;
    let key = home(app, config);
    let all = match MODELS.get(&key, MODELS_FOR) {
        Some(known) => known,
        None => match server.request("model/list", &json!({})).await {
            Ok(reply) => {
                let all = parse_models(&reply);
                MODELS.keep(&key, &all);
                all
            }
            Err(why) => {
                crate::warn!("codex", "listing models for a title: {why}");
                vec![]
            }
        },
    };
    let (model, effort) = title_model(&all);
    let mut thread = json!({
        "cwd": cwd,
        "ephemeral": true,
        "approvalPolicy": "never",
        "sandbox": "read-only",
        "baseInstructions": system,
        "developerInstructions": "",
        "config": {
            "mcp_servers": no_servers(&read),
            "project_doc_max_bytes": 0,
            "web_search": "disabled",
            "features.shell_tool": false,
            "features.apply_patch_freeform": false,
            "features.multi_agent": false,
            "features.apps": false,
        },
    });
    if let Some(model) = model {
        thread["model"] = json!(model);
    }
    let started = server.request("thread/start", &thread).await?;
    let id = started["thread"]["id"].as_str().ok_or("no title thread id")?;
    let model = started["model"].as_str().filter(|m| !m.is_empty()).unwrap_or("codex");
    let said = json!([{"type": "text", "text": input, "text_elements": []}]);
    server.request("turn/start", &json!({"threadId": id, "effort": effort, "input": said})).await?;
    let mut title = String::new();
    while let Some(msg) = incoming.recv().await {
        if let Some(asked) = msg.get("id") {
            server.respond_error(asked, "Tools are unavailable while writing a task title");
            continue;
        }
        let p = &msg["params"];
        match text_of(&msg, "method") {
            _ if p["threadId"] != id => {}
            "thread/tokenUsage/updated" => *spent = Some(Spent::total(Agent::Codex, model, &p["tokenUsage"])),
            "item/completed" if p["item"]["type"] == "agentMessage" => title = text_of(&p["item"], "text").to_owned(),
            "turn/completed" => return if p["turn"]["status"] == "completed" { Ok(title) } else { Err("codex title turn failed".into()) },
            _ => {}
        }
    }
    Err("codex app-server exited before writing a title".into())
}
/// What a small model of Codex's answers, and what that used.
pub async fn title(app: &Inner, config: &AgentConfig, system: &str, input: &str) -> (Result<String, String>, Option<Spent>) {
    let mut spent = None;
    let reply = tokio::time::timeout(TITLE_LIMIT, write(app, config, system, input, &mut spent)).await;
    (reply.unwrap_or_else(|_| Err("codex title timed out: deadline has elapsed".into())), spent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, about: &str, is_default: bool, efforts: &[&str]) -> AgentModel {
        let efforts = efforts.iter().map(|e| (*e).to_owned()).collect();
        AgentModel { id: id.into(), name: id.into(), description: Some(about.into()), is_default, efforts, default_effort: Some("medium".into()) }
    }

    #[test]
    fn limits_are_named_by_how_long_they_last() {
        let of = |primary: Value, secondary: Value| {
            let window = |mins: Value| json!({"usedPercent": 10, "windowDurationMins": mins, "resetsAt": 1_793_521_800});
            let all = limits(&json!({"primary": window(primary), "secondary": window(secondary)}));
            all.iter().map(|l| format!("{} {}", l.id, l.label)).collect::<Vec<_>>().join(", ")
        };
        assert_eq!(of(json!(300), json!(10080)), "session Session, weekly Weekly");
        assert_eq!(of(Value::Null, Value::Null), "session Session, weekly Weekly");
        assert_eq!(of(json!(120), json!(43200)), "window:120 2-hour, window:43200 30-day");
        assert_eq!(of(json!(10080), json!(10080)), "weekly Weekly");
    }

    #[test]
    fn titles_are_written_by_a_small_model() {
        let sol = model("gpt-6.1-sol", "Most capable model for hard work.", true, &["low"]);
        let old = model("gpt-5.6-luna", "Older fast and efficient model.", false, &["low"]);
        let luna = model("gpt-6-luna", "Fast and affordable model.", false, &["low"]);
        let mini = model("gpt-6-codex-mini", "", false, &["medium", "high"]);
        assert_eq!(title_model(&[sol.clone(), old, luna, mini.clone()]), (Some("gpt-6-luna"), "low"));
        assert_eq!(title_model(&[sol.clone(), mini]), (Some("gpt-6-codex-mini"), "medium"));
        assert_eq!(title_model(&[sol]), (None, "low"));
    }
}
