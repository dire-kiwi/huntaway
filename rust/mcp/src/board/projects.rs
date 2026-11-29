//! The board's project tools (mcp/tools/projects.ts; docs/plan/inventory/03-mcp.md 2.5, 2.6): `list_projects`,
//! `get_project`, and the two that ask the user first, through the approvals: `update_project` (its risky settings)
//! and `create_project`.

use std::sync::Arc;

use huntaway_prompts::build::project::{project_merge, project_review, project_start};
use huntaway_protocol::contracts::{Project, Status};
use huntaway_store::rows::profile::ProfileRow;
use serde_json::{Map, Value, json};

use super::approvals::{Asker, ChangeRequest, CreationRequest};
use super::common::{given, quoted};
use super::{Board, object, tool, tool_with};
use crate::servers::RegisteredTool;
use crate::tool::{Caller, ToolError};

fn v<T: serde::Serialize>(x: &T) -> Value {
    serde_json::to_value(x).unwrap_or(Value::Null)
}

/// A project as `list_projects` gives it.
pub fn project_json(host: &str, p: &Project, board: &ProfileRow) -> Map<String, Value> {
    let mut o = Map::new();
    o.insert("id".into(), json!(p.id));
    o.insert("key".into(), json!(p.key));
    o.insert("name".into(), json!(p.name));
    o.insert("repo_path".into(), json!(p.repo_path));
    o.insert("profile".into(), json!(board.name));
    o.insert("host".into(), json!(host));
    o
}

/// `get_project`: a project's settings, with each prompt's instructions in effect and whether they're the default.
pub fn project_settings_json(host: &str, p: &Project, board: &ProfileRow) -> Map<String, Value> {
    let mut o = project_json(host, p, board);
    let all = v(p);
    for k in [
        "former_keys",
        "base_branch",
        "model",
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
        "reviewers",
        "auto_summary",
        "summarizers",
    ] {
        o.insert(k.into(), all.get(k).cloned().unwrap_or(Value::Null));
    }
    o.insert(
        "profile_reviewers".into(),
        v(&board.reviewers.clone().unwrap_or_default()),
    );
    o.insert(
        "profile_summarizers".into(),
        v(&board.summarizers.clone().unwrap_or_default()),
    );
    o.insert("group_name".into(), v(&p.group_name));
    o.insert("archived".into(), json!(p.archived_at.is_some()));
    o.insert(
        "start_prompt".into(),
        json!({ "instructions": project_start(p.start_prompt.as_deref()), "default": p.start_prompt.is_none() }),
    );
    o.insert(
        "review_prompt".into(),
        json!({ "instructions": project_review(p.review_prompt.as_deref()), "default": p.review_prompt.is_none() }),
    );
    o.insert(
        "merge_prompt".into(),
        json!({ "instructions": project_merge(p.merge_prompt.as_deref()), "default": p.merge_prompt.is_none() }),
    );
    o
}

/// A reviewer or summarizer an agent gives, as a project keeps it.
fn reviewer(r: &Value) -> Value {
    let mut o = Map::new();
    for k in ["claude_config_id", "model", "effort"] {
        o.insert(k.into(), r.get(k).cloned().unwrap_or(Value::Null));
    }
    for k in ["name", "skills", "prompt"] {
        if let Some(x) = r.get(k) {
            o.insert(k.into(), x.clone());
        }
    }
    Value::Object(o)
}

fn reviewers(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(reviewer).collect()),
        _ => json!([]),
    }
}

/// A rough `localeCompare` for the keys of `status_scripts`: case-insensitive first.
fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// `update_project`'s arguments as a change to a project (`projectPatch`).
pub fn project_patch(args: &Map<String, Value>) -> Result<Map<String, Value>, ToolError> {
    let mut patch = Map::new();
    for k in ["name", "key", "repo_path"] {
        if let Some(s) = args.get(k).and_then(Value::as_str) {
            if s.trim().is_empty() {
                return Err(ToolError::other(format!("{k} can't be blank")));
            }
            patch.insert(k.into(), json!(s));
        }
    }
    if args.contains_key("base_branch") {
        patch.insert("base_branch".into(), v(&given(args, "base_branch")));
    }
    if args.contains_key("model") {
        patch.insert("model".into(), v(&given(args, "model")));
    }
    if let Some(m) = args.get("permission_mode") {
        patch.insert(
            "permission_mode".into(),
            if m == "" { Value::Null } else { m.clone() },
        );
    }
    for k in [
        "start_prompt",
        "review_prompt",
        "merge_prompt",
        "setup_script",
        "teardown_script",
        "status_script",
        "group_name",
        "copy_files",
        "link_folders",
        "worktrees_root",
        "auto_review",
        "auto_summary",
        "use_workflows",
        "use_worktrees",
        "move_repo",
        "review_rounds",
    ] {
        if let Some(x) = args.get(k) {
            patch.insert(k.into(), x.clone());
        }
    }
    if let Some(r) = args.get("reviewers") {
        patch.insert("reviewers".into(), reviewers(r));
    }
    if let Some(s) = args.get("summarizers") {
        patch.insert("summarizers".into(), reviewers(s));
    } else if let Some(s) = args.get("summarizer") {
        patch.insert(
            "summarizers".into(),
            if s.is_null() {
                json!([])
            } else {
                json!([reviewer(s)])
            },
        );
    }
    if let Some(scripts) = args.get("status_scripts").and_then(Value::as_object) {
        let mut entries: Vec<(&String, &Value)> = scripts.iter().collect();
        entries.sort_by(|(a, _), (b, _)| locale_cmp(a, b));
        let mut out = Map::new();
        for (status, script) in entries {
            if !Status::ALL.iter().any(|s| s.as_str() == status) {
                let names: Vec<String> = Status::ALL.iter().map(|s| quoted(s.as_str())).collect();
                return Err(ToolError::other(format!(
                    "unknown status {} in status_scripts; statuses are [{}]",
                    quoted(status),
                    names.join(", ")
                )));
            }
            out.insert(status.clone(), script.clone());
        }
        patch.insert("status_scripts".into(), Value::Object(out));
    }
    if patch.is_empty() {
        return Err(ToolError::other("nothing to change"));
    }
    Ok(patch)
}

fn asker(caller: &Caller) -> Option<Asker<'_>> {
    caller.run.as_ref().map(|run| Asker {
        run,
        call_id: &caller.call_id,
    })
}

fn board_of(b: &Board, p: &Project) -> Result<ProfileRow, ToolError> {
    b.reach
        .profile(&p.profile_id)?
        .ok_or_else(|| ToolError::not_found("profile"))
}

/// The project tools' handlers, in the order runs are shown them.
pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![
        tool(
            board,
            "list_projects",
            false,
            |b, args, caller| async move {
                let mut out = vec![];
                for board in b
                    .reach
                    .pick_boards(&caller, given(&args, "profile").as_deref())?
                {
                    for p in b.reach.projects_of(&board)? {
                        if p.archived_at.is_none() {
                            out.push(object(project_json(&b.reach.host_name, &p, &board)));
                        }
                    }
                }
                Ok(Value::Array(out))
            },
        ),
        tool(board, "get_project", false, |b, args, caller| async move {
            let profile = given(&args, "profile");
            let p = b.reach.project_or_own(
                &caller,
                given(&args, "project_id").as_deref(),
                profile.as_deref(),
            )?;
            let board = board_of(&b, &p)?;
            Ok(object(project_settings_json(
                &b.reach.host_name,
                &p,
                &board,
            )))
        }),
        // An explicit null reviewers or summarizers goes back to the profile's; any other null is "not given".
        tool_with(
            board,
            "update_project",
            |args| {
                args.into_iter()
                    .filter(|(k, v)| {
                        !v.is_null()
                            || matches!(k.as_str(), "reviewers" | "summarizer" | "summarizers")
                    })
                    .collect()
            },
            |b, args, caller| async move {
                let profile = given(&args, "profile");
                let request = || -> Result<ChangeRequest, ToolError> {
                    let patch = project_patch(&args)?;
                    Ok(ChangeRequest {
                        project: b.reach.project_or_own(
                            &caller,
                            given(&args, "project_id").as_deref(),
                            profile.as_deref(),
                        )?,
                        patch,
                        reason: given(&args, "reason"),
                    })
                };
                let p = b.approve_update_project(asker(&caller), request).await?;
                let board = board_of(&b, &p)?;
                Ok(object(project_settings_json(
                    &b.reach.host_name,
                    &p,
                    &board,
                )))
            },
        ),
        tool(
            board,
            "create_project",
            false,
            |b, args, caller| async move {
                let profile = given(&args, "profile");
                let request = || -> Result<CreationRequest, ToolError> {
                    let boards = b.reach.pick_boards(&caller, profile.as_deref())?;
                    let found = if profile.is_some() {
                        boards.into_iter().next()
                    } else {
                        boards
                            .into_iter()
                            .find(|x| caller.profile.id.as_deref() == Some(x.id.as_str()))
                    };
                    let Some(board) = found else {
                        return Err(ToolError::not_found(format!(
                            "profile {} on host {}",
                            caller.profile.name, b.reach.host_name
                        )));
                    };
                    Ok(CreationRequest {
                        board,
                        name: given(&args, "name"),
                        repo_path: args
                            .get("repo_path")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        reason: given(&args, "reason"),
                    })
                };
                let p = b.approve_create_project(asker(&caller), request).await?;
                let board = board_of(&b, &p)?;
                Ok(object(project_json(&b.reach.host_name, &p, &board)))
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_patch_is_what_was_given() {
        assert_eq!(
            project_patch(&args(json!({"name": " "})))
                .unwrap_err()
                .message,
            "name can't be blank"
        );
        assert_eq!(
            project_patch(&args(json!({"profile": "x"})))
                .unwrap_err()
                .message,
            "nothing to change"
        );
        assert_eq!(
            project_patch(&args(json!({"status_scripts": {"done": "a", "nope": "b"}})))
                .unwrap_err()
                .message,
            "unknown status \"nope\" in status_scripts; statuses are [\"backlog\", \"todo\", \"in_progress\", \"needs_attention\", \"in_review\", \"ready_for_merge\", \"done\"]"
        );
        assert_eq!(
            Value::Object(
                project_patch(&args(json!({
                    "base_branch": "",
                    "permission_mode": "",
                    "summarizer": {"model": "m"},
                    "reviewers": null
                })))
                .unwrap()
            ),
            json!({
                "base_branch": null,
                "permission_mode": null,
                "reviewers": [],
                "summarizers": [{"claude_config_id": null, "model": "m", "effort": null}]
            })
        );
    }
}
