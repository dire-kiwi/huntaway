//! The tools about the board's projects. Those that change one are the settings server's.

use serde_json::{Value, json};

use super::reach::Reach;
use super::{given, look, task_model};
use crate::app::App;
use crate::contract::types::{AgentConfig, Profile, Project};
use crate::error::Res;
use crate::mcp::{Caller, Told, missing};
use crate::profiles;
use crate::projects::repo;
use crate::prompts::project_defaults::{DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START};

const SETTINGS: [&str; 29] = [
    "former_keys",
    "base_branch",
    "model",
    "claude_config_ids",
    "unlimited_agent_messages",
    "github_account",
    "permission_mode",
    "use_worktrees",
    "worktrees_root",
    "setup_script",
    "teardown_script",
    "copy_files",
    "link_folders",
    "status_script",
    "status_scripts",
    "is_git",
    "auto_review",
    "use_workflows",
    "review_rounds",
    "pull_requests",
    "watch_pull_requests",
    "pr_preview_url",
    "merge_approval",
    "require_pr_approval",
    "done_when_merged",
    "reviewers",
    "auto_summary",
    "summarizers",
    "group_name",
];

pub fn project_json(app: &App, p: &Project, board: &Profile) -> Value {
    json!({"id": p.id, "key": p.key, "name": p.name, "repo_path": p.repo_path, "profile": board.name, "host": app.identity.host_name})
}
pub fn settings_json(app: &App, p: &Project, board: &Profile, configs: Option<&[AgentConfig]>) -> Res<Value> {
    let all = serde_json::to_value(p)?;
    let mut told = project_json(app, p, board);
    for name in SETTINGS {
        told[name] = all[name].clone();
    }
    if let Some(configs) = configs {
        let one = |(i, c): (usize, &AgentConfig)| json!({"id": c.id, "name": c.name, "agent": c.agent, "default": i == 0});
        told["agent_configs"] = configs.iter().enumerate().map(one).collect();
    }
    told["output_style"] = json!(p.output_style);
    told["profile_reviewers"] = json!(board.reviewers);
    told["profile_summarizers"] = json!(board.summarizers);
    told["archived"] = p.archived_at.is_some().into();
    let prompts = [
        ("start_prompt", &p.start_prompt, DEFAULT_START),
        ("review_prompt", &p.review_prompt, DEFAULT_REVIEW),
        ("merge_prompt", &p.merge_prompt, DEFAULT_MERGE),
    ];
    for (name, own, default) in prompts {
        told[name] = json!({"instructions": own.as_deref().unwrap_or(default), "default": own.is_none()});
    }
    Ok(told)
}

pub fn list(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let mut out = vec![];
        for b in Reach::of(c, app, caller).pick_boards(given(args, "profile"))? {
            out.extend(repo::of_profile(c, &b.id)?.iter().filter(|p| p.archived_at.is_none()).map(|p| project_json(app, p, &b)));
        }
        Ok(out.into())
    })
}

pub fn get(app: &App, caller: &Caller, args: &Value) -> Told<Value> {
    look(app, |c| {
        let p = Reach::of(c, app, caller).project_or_own(given(args, "project_id"), given(args, "profile"))?;
        let board = profiles::get(c, &p.profile_id)?.ok_or_else(|| missing("profile"))?;
        let configs = task_model::available(c, &board.id, Some(&p.id))?;
        Ok(settings_json(app, &p, &board, Some(&configs))?)
    })
}
