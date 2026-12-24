//! Which models and efforts an agent can run with (apps/web/src/agents.ts), and the login it has.

use serde::Deserialize;

use crate::api::Board;
use crate::model::{Config, Project, Task};

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub const ALIASES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];

/// A model as an agent that lists its own has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AgentModel {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub is_default: bool,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
}

/// Whether the agent of `config` says which models it has: Claude has aliases instead.
pub fn lists(config: Option<&Config>) -> bool {
    config.is_some_and(|c| matches!(c.agent.as_str(), "codex" | "acp"))
}

pub fn claudes(model: &str) -> bool {
    let m = model.trim().to_lowercase();
    ALIASES.contains(&m.as_str()) || m == "default" || m == "opusplan" || m.starts_with("claude")
}

/// The models to pick from, by id and name.
pub fn options(config: Option<&Config>, models: &[AgentModel]) -> Vec<(String, String)> {
    if lists(config) {
        return models.iter().map(|m| (m.id.clone(), if m.name.is_empty() { m.id.clone() } else { m.name.clone() })).collect();
    }
    ALIASES.iter().map(|m| ((*m).to_owned(), format!("{}{}", m[..1].to_uppercase(), &m[1..]))).collect()
}

pub fn placeholder(config: Option<&Config>) -> &'static str {
    match config.map(|c| c.agent.as_str()) {
        Some("codex") => "model id, e.g. gpt-6.1-sol",
        Some("acp") => "model id, as the agent lists it",
        _ => "model id, e.g. claude-opus-5-5",
    }
}

/// The efforts `model` can work with.
pub fn efforts(config: Option<&Config>, models: &[AgentModel], model: &str) -> Vec<String> {
    let of = models.iter().find(|m| m.id == model).or_else(|| models.iter().find(|m| m.is_default)).or_else(|| models.first());
    let own = of.filter(|_| lists(config)).map(|m| m.efforts.iter().filter(|e| EFFORTS.contains(&e.as_str())).cloned().collect::<Vec<_>>());
    own.filter(|e| !e.is_empty()).unwrap_or_else(|| EFFORTS.map(str::to_owned).to_vec())
}

/// The model a thread runs with when it has none of its own: the first of `from` that the agent can have.
pub fn inherited<'a>(config: Option<&Config>, models: &'a [AgentModel], from: impl IntoIterator<Item = Option<&'a str>>) -> Option<&'a str> {
    let own = lists(config);
    let first = from.into_iter().flatten().find(|m| !m.trim().is_empty() && !(own && claudes(m)));
    first.or_else(|| models.iter().find(|m| own && m.is_default).map(|m| m.id.as_str()))
}

/// The logins a new thread can pick from: the project's own, else the profile's, the default first.
pub fn available<'a>(board: &'a Board, host: &str, profile: &str, project: Option<&Project>) -> Vec<&'a Config> {
    let own = project.and_then(|p| p.claude_config_ids.as_ref()).filter(|ids| !ids.is_empty());
    let of = || board.profiles.iter().find(|p| p.host_id == host && p.id == profile).map(|p| &p.claude_config_ids);
    let ids = own.or_else(of).map_or(&[][..], Vec::as_slice);
    ids.iter().filter_map(|id| board.configs.iter().find(|c| c.host_id == host && c.id == *id)).collect()
}

/// The login a task's agent runs with. None for one that started with none, which stays in Claude's default one.
pub fn config_of<'a>(board: &'a Board, task: &Task) -> Option<&'a Config> {
    let own = board.configs.iter().find(|c| c.host_id == task.host_id && Some(&c.id) == task.claude_config_id.as_ref());
    if own.is_some() || (task.claude_config_id.is_none() && task.session_id.is_some()) {
        return own;
    }
    let project = board.projects.iter().find(|p| p.host_id == task.host_id && Some(&p.id) == task.project_id.as_ref());
    available(board, &task.host_id, &task.profile_id, project).into_iter().next()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_agent_that_lists_its_models_has_only_those() {
        let codex = Config { agent: "codex".into(), ..Config::default() };
        let models: Vec<AgentModel> = serde_json::from_value(json!([
            { "id": "sol", "name": "Sol", "is_default": true, "efforts": ["low", "high", "odd"] }, { "id": "luna", "name": "", "is_default": false, "efforts": [] },
        ]))
        .unwrap();
        assert_eq!(options(Some(&codex), &models), [("sol".into(), "Sol".into()), ("luna".into(), "luna".into())]);
        assert_eq!(options(None, &models)[1], ("opus".into(), "Opus".into()));
        assert_eq!(efforts(Some(&codex), &models, ""), ["low", "high"]);
        assert_eq!((efforts(Some(&codex), &models, "luna").len(), efforts(None, &models, "sol").len()), (5, 5));
        assert_eq!(inherited(Some(&codex), &models, [None, Some("opus")]), Some("sol"), "Claude's models aren't Codex's");
        assert_eq!(inherited(None, &[], [Some(" "), Some("opus")]), Some("opus"));
    }

    #[test]
    fn a_task_runs_with_its_own_login_or_the_first_on_offer() {
        let board = Board {
            configs: serde_json::from_value(json!([{ "host_id": "h", "id": "1", "name": "One" }, { "host_id": "h", "id": "2", "name": "Two" }, { "host_id": "h", "id": "3", "name": "Three" }])).unwrap(),
            profiles: serde_json::from_value(json!([{ "host_id": "h", "id": "p", "claude_config_ids": ["2", "1"] }])).unwrap(),
            projects: serde_json::from_value(json!([{ "host_id": "h", "id": "x", "profile_id": "p", "claude_config_ids": ["3"] }])).unwrap(),
            ..Board::default()
        };
        let of = |v: serde_json::Value| {
            let task = Task { host_id: "h".into(), profile_id: "p".into(), ..serde_json::from_value(v).unwrap() };
            config_of(&board, &task).map(|c| c.name.clone())
        };
        assert_eq!(of(json!({ "claude_config_id": "1" })).as_deref(), Some("One"));
        assert_eq!(of(json!({})).as_deref(), Some("Two"));
        assert_eq!(of(json!({ "project_id": "x", "claude_config_id": "gone" })).as_deref(), Some("Three"));
        assert_eq!(of(json!({ "session_id": "s" })), None);
    }
}
