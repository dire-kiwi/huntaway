//! What the board reads from a short-lived `codex app-server` (apps/server/src/agents/codex/queries.ts, CodexQueries.ts
//! and CodexQueriesLive.ts; inventory 01 §2 Housekeeping, inventory 02): a config's models (for the model picker and a
//! run's effort, cached 10 minutes per config folder), its skills in a folder (a minute), and its account's plan and
//! rate limits (for the usage page, and from a run's `account/rateLimits/updated`). Each question is an app-server with
//! the config's `CODEX_HOME`, killed once it has answered or after 20 seconds.
//!
//! Not ported: `title` (a task's title from the config's cheapest model), whose caller (`TitleModel`) isn't on the
//! Rust host yet.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_protocol::contracts::{AgentModel, UsageLimit};
use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::items::{field, integer, str_field};
use super::rpc::{AppServer, AppServerOptions, error_text};

/// A model a Codex config can use, as `model/list` lists it (the wire's `AgentModel`).
pub type CodexModel = AgentModel;

/// A skill a Codex config has in a folder, for the composer.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexSkill {
    pub name: String,
    pub description: String,
}

/// The models in a reply to `model/list`, hidden ones left out.
pub fn parse_models(reply: &Value) -> Vec<CodexModel> {
    let Some(data) = field(reply, "data").as_array() else {
        return vec![];
    };
    data.iter()
        .filter_map(|m| {
            if field(m, "hidden") == &Value::Bool(true) {
                return None;
            }
            let id = str_field(m, "model")
                .or_else(|| str_field(m, "id"))
                .unwrap_or("");
            if id.is_empty() {
                return None;
            }
            let efforts = field(m, "supportedReasoningEfforts")
                .as_array()
                .map(|e| {
                    e.iter()
                        .filter_map(|x| str_field(x, "reasoningEffort").map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            Some(AgentModel {
                id: id.to_owned(),
                name: str_field(m, "displayName")
                    .or_else(|| str_field(m, "model"))
                    .unwrap_or("")
                    .to_owned(),
                description: Some(str_field(m, "description").unwrap_or("").to_owned()),
                is_default: field(m, "isDefault") == &Value::Bool(true),
                efforts,
                default_effort: str_field(m, "defaultReasoningEffort").map(str::to_owned),
            })
        })
        .collect()
}

/// The enabled skills in a reply to `skills/list` (its short description, else its description).
pub fn parse_skills(reply: &Value) -> Vec<CodexSkill> {
    let Some(data) = field(reply, "data").as_array() else {
        return vec![];
    };
    data.iter()
        .flat_map(|entry| {
            field(entry, "skills")
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|s| {
            if field(&s, "enabled") == &Value::Bool(false) {
                return None;
            }
            let name = str_field(&s, "name")?.to_owned();
            let description = match str_field(&s, "shortDescription") {
                Some(short) if !short.is_empty() => short.to_owned(),
                _ => str_field(&s, "description").unwrap_or("").to_owned(),
            };
            Some(CodexSkill { name, description })
        })
        .collect()
}

/// Codex's windows, told apart by their length (`windowDurationMins`), as Codex's own status does: 5 hours is the
/// session one and a week the weekly one, whichever of `primary` and `secondary` has it. Without a length, `primary`
/// is the session and `secondary` the weekly one; another length is named by it.
pub fn rate_limits(rl: &Value) -> Vec<UsageLimit> {
    let mut out: Vec<UsageLimit> = vec![];
    for (key, session) in [("primary", true), ("secondary", false)] {
        let w = field(rl, key);
        let Some(used) = field(w, "usedPercent").as_f64() else {
            continue;
        };
        let (id, label) = match integer(field(w, "windowDurationMins")) {
            None if session => ("session".to_owned(), "Session".to_owned()),
            None => ("weekly".to_owned(), "Weekly".to_owned()),
            Some(300) => ("session".to_owned(), "Session".to_owned()),
            Some(10080) => ("weekly".to_owned(), "Weekly".to_owned()),
            Some(m) if m % 1440 == 0 => (format!("window:{m}"), format!("{}-day", m / 1440)),
            Some(m) if m % 60 == 0 => (format!("window:{m}"), format!("{}-hour", m / 60)),
            Some(m) => (format!("window:{m}"), format!("{m}-minute")),
        };
        if out.iter().any(|l| l.id == id) {
            continue;
        }
        out.push(UsageLimit {
            id,
            label,
            percent: used,
            resets_at: integer(field(w, "resetsAt")).map(huntaway_board::usage::limits::rfc3339),
        });
    }
    out
}

/// The plan a rate limits answer names (`planType`).
pub fn plan_type(rl: &Value) -> Option<String> {
    str_field(rl, "planType").map(str::to_owned)
}

/// The config folder, with the agent's default for an empty one, `~` expanded against `home` (`configDir`).
pub fn config_dir(cfg: &AgentConfigRow, home: &str) -> String {
    let d = crate::json::js_trim(&cfg.config_dir);
    let dir = if d.is_empty() {
        match cfg.agent {
            Agent::Codex => "~/.codex",
            Agent::Acp => "~/.gemini",
            _ => "~/.claude",
        }
    } else {
        d
    };
    if dir == "~" {
        home.to_owned()
    } else if let Some(rest) = dir.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        dir.to_owned()
    }
}

/// How long the models and the skills are kept.
const MODELS_FOR: Duration = Duration::from_secs(600);
const SKILLS_FOR: Duration = Duration::from_secs(60);
const QUERY_TIMEOUT: Duration = Duration::from_secs(20);

/// What the queries need of the server.
#[derive(Debug, Clone)]
pub struct QueriesConfig {
    /// `--codex-bin`.
    pub program: String,
    /// Where a query's app-server runs.
    pub tmp_dir: PathBuf,
    pub home: PathBuf,
    /// The board's version, for `initialize`.
    pub version: String,
    /// The server's own settings, taken out of the app-server's environment (`agentEnv`).
    pub env_remove: Vec<String>,
}

/// The queries' answers as tests give them (`CodexQueries.layerTest`): models, and nothing else.
pub type ScriptedModels = Arc<Mutex<Vec<CodexModel>>>;

/// One-off questions to Codex (`CodexQueries`).
pub struct CodexQueries {
    config: QueriesConfig,
    models: Mutex<HashMap<String, (Instant, Vec<CodexModel>)>>,
    skills: Mutex<HashMap<String, (Instant, Vec<CodexSkill>)>>,
    /// Tests' models: no Codex is started.
    scripted: Option<ScriptedModels>,
}

impl CodexQueries {
    pub fn new(config: QueriesConfig) -> CodexQueries {
        CodexQueries {
            config,
            models: Mutex::default(),
            skills: Mutex::default(),
            scripted: None,
        }
    }

    /// For tests: the models given (settable), no skills, no rate limits.
    pub fn scripted(models: ScriptedModels) -> CodexQueries {
        CodexQueries {
            config: QueriesConfig {
                program: String::new(),
                tmp_dir: std::env::temp_dir(),
                home: PathBuf::new(),
                version: String::new(),
                env_remove: vec![],
            },
            models: Mutex::default(),
            skills: Mutex::default(),
            scripted: Some(models),
        }
    }

    fn home_of(&self, cfg: &AgentConfigRow) -> String {
        config_dir(cfg, &self.config.home.display().to_string())
    }

    /// `work` against a short-lived app-server for `cfg`, its handshake done, given up after 20 seconds.
    async fn query(
        &self,
        cfg: &AgentConfigRow,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let options = AppServerOptions {
            program: self.config.program.clone(),
            cwd: self.config.tmp_dir.display().to_string(),
            env: vec![("CODEX_HOME".into(), self.home_of(cfg))],
            env_remove: self.config.env_remove.clone(),
            inherit_stderr: false,
            ..AppServerOptions::default()
        };
        let version = self.config.version.clone();
        let work = async move {
            let server = AppServer::start(&options)?;
            server.initialize(&version).await?;
            server.request(method, params).await
        };
        match tokio::time::timeout(QUERY_TIMEOUT, work).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(error_text(&e)),
            Err(_) => Err("codex app-server didn't answer".into()),
        }
    }

    /// The models config `cfg` can use.
    pub async fn models(&self, cfg: &AgentConfigRow) -> Result<Vec<CodexModel>, String> {
        if let Some(s) = &self.scripted {
            return Ok(s.lock().unwrap_or_else(|e| e.into_inner()).clone());
        }
        let key = self.home_of(cfg);
        if let Some((at, list)) = self
            .models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            && at.elapsed() < MODELS_FOR
        {
            return Ok(list.clone());
        }
        let reply = self.query(cfg, "model/list", json!({})).await?;
        let list = parse_models(&reply);
        self.models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (Instant::now(), list.clone()));
        Ok(list)
    }

    /// The skills config `cfg` has in folder `cwd` (None: its own).
    pub async fn skills(
        &self,
        cfg: &AgentConfigRow,
        cwd: Option<&str>,
    ) -> Result<Vec<CodexSkill>, String> {
        if self.scripted.is_some() {
            return Ok(vec![]);
        }
        let key = format!("{}\0{}", self.home_of(cfg), cwd.unwrap_or(""));
        if let Some((at, list)) = self
            .skills
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            && at.elapsed() < SKILLS_FOR
        {
            return Ok(list.clone());
        }
        let cwds: Vec<&str> = cwd.into_iter().collect();
        let reply = self
            .query(cfg, "skills/list", json!({ "cwds": cwds }))
            .await?;
        let list = parse_skills(&reply);
        self.skills
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (Instant::now(), list.clone()));
        Ok(list)
    }

    /// The config's account's plan and rate limits.
    pub async fn rate_limits(
        &self,
        cfg: &AgentConfigRow,
    ) -> Result<(Option<String>, Vec<UsageLimit>), String> {
        if self.scripted.is_some() {
            return Err("no Codex in tests".into());
        }
        let reply = self
            .query(cfg, "account/rateLimits/read", Value::Null)
            .await?;
        let rl = field(&reply, "rateLimits");
        Ok((plan_type(rl), rate_limits(rl)))
    }
}
