//! The board's changes that always ask the user (permissions/Approvals.ts; docs/plan/07-agents.md, Board changes that
//! always ask; docs/plan/inventory/03-mcp.md 2.6): adding a project, a project's risky settings, deleting a task. Each
//! works out what would change, asks in the agent's thread (`Links::approve`, the permissions' `approve`: whatever its
//! mode, never "always"; the card shows the input), and once approved makes exactly what the input it showed says. A
//! call that was asking when the server stopped carries on with the input it asked about (`Links::asked`).
//!
//! A new `repo_path` for a project is checked before asking and made, once approved, by `Relocation`
//! (`Board.relocation`); without one it is refused before asking.

use std::path::Path;

use huntaway_board::Fail;
use huntaway_board::projects::expand_tilde;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{NewProject, Project, ProjectPatch, Task, TaskKind, TaskType};
use huntaway_shared::keys::{ProjectKeys, new_project_key};
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::{project as project_rows, settings};
use serde_json::{Map, Value, json};

use super::Board;
use super::common::told;
use super::links::ApprovalKind;
use crate::Run;
use crate::tool::ToolError;

/// The settings `update_project` only changes once the user approves.
pub const APPROVAL_FIELDS: &[&str] = &[
    "permission_mode",
    "setup_script",
    "teardown_script",
    "copy_files",
    "link_folders",
    "status_script",
    "status_scripts",
    "repo_path",
    "move_repo",
    "use_worktrees",
    "worktrees_root",
];

/// The order changes are shown and listed in.
const FIELD_ORDER: &[&str] = &[
    "name",
    "key",
    "repo_path",
    "base_branch",
    "setup_script",
    "teardown_script",
    "status_script",
    "status_scripts",
    "use_worktrees",
    "permission_mode",
    "model",
    "worktrees_root",
    "auto_review",
    "review_rounds",
    "reviewers",
    "auto_summary",
    "summarizers",
    "start_prompt",
    "review_prompt",
    "merge_prompt",
    "group_name",
    "use_workflows",
    "copy_files",
    "link_folders",
];

/// The call asking: its run and call id (`Asker`). None for an agent on another host.
#[derive(Clone, Copy)]
pub struct Asker<'a> {
    pub run: &'a Run,
    pub call_id: &'a str,
}

/// What `create_project` asks for.
pub struct CreationRequest {
    pub board: ProfileRow,
    pub name: Option<String>,
    pub repo_path: String,
    pub reason: Option<String>,
}

/// What `update_project` asks for: `patch` (a JSON `ProjectPatch`, only what was given) to `project`.
pub struct ChangeRequest {
    pub project: Project,
    pub patch: Map<String, Value>,
    pub reason: Option<String>,
}

/// What `delete_task` asks for.
pub struct DeletionRequest {
    pub task: Task,
    pub delete_branch: bool,
    pub reason: Option<String>,
}

/// Two JSON values alike, object keys in any order, absent and null alike (`sameJson`).
pub fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_json(a, b))
        }
        (Value::Array(_), _) | (_, Value::Array(_)) => false,
        (Value::Object(x), Value::Object(y)) => x.keys().chain(y.keys()).all(|k| {
            same_json(
                x.get(k).unwrap_or(&Value::Null),
                y.get(k).unwrap_or(&Value::Null),
            )
        }),
        _ => a == b,
    }
}

fn text<'a>(v: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or(fallback)
}

/// What an approval asks for, for the agent: "changing setup_script", "deleting KIW-2", "adding /x as a project".
pub fn approval_what(tool: &str, input: &Value) -> String {
    match tool {
        "create_project" => format!(
            "adding {} as a project",
            text(input, "repo_path", "the folder")
        ),
        "delete_task" => format!(
            "deleting {}",
            text(
                input.get("delete").unwrap_or(&Value::Null),
                "key",
                "the task"
            )
        ),
        _ => {
            let fields: Vec<&str> = input
                .get("changes")
                .and_then(Value::as_array)
                .map(|c| {
                    c.iter()
                        .filter(|c| c.get("needs_approval") == Some(&Value::Bool(true)))
                        .map(|c| text(c, "field", ""))
                        .collect()
                })
                .unwrap_or_default();
            format!("changing {}", fields.join(", "))
        }
    }
}

fn nothing(tool: &str) -> &'static str {
    match tool {
        "create_project" => "added",
        "delete_task" => "deleted",
        _ => "changed",
    }
}

/// The refusal of `tool`'s approval to an agent on another host.
pub fn approval_elsewhere(tool: &str, input: &Value) -> String {
    let (of, instead) = match tool {
        "create_project" => ("board", "ask the user to add it on the board"),
        "delete_task" => ("task", "ask the user to delete it on the board"),
        _ => ("project", "ask the user to do it in the project's settings"),
    };
    format!(
        "{} needs the user's approval, which only an agent on the {of}'s own host can ask for; {instead}",
        approval_what(tool, input)
    )
}

fn bad_folder(reason: impl Into<String>) -> ToolError {
    ToolError::other(reason)
}

fn unreadable() -> ToolError {
    ToolError::other("the approved change doesn't read: call it again")
}

fn as_path(parts: &[String]) -> String {
    format!("/{}", parts.join("/"))
}

impl Board {
    /// The project a change is to, as the approval shows it.
    fn project_ref(&self, id: &str, key: &str, name: &str) -> Value {
        json!({ "id": id, "key": key, "name": name, "host": self.reach.host_name })
    }

    /// The thread asking, as the approval shows it.
    fn asked_by(&self, asker: Option<Asker<'_>>) -> Result<Value, ToolError> {
        let Some(a) = asker else {
            return Ok(Value::Null);
        };
        let t = self
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &a.run.task_id))
            .map_err(told)?;
        Ok(match t {
            None => Value::Null,
            Some(t) => json!({
                "id": t.id,
                "key": if t.kind == TaskKind::Task { Value::String(t.key.clone()) } else { Value::Null },
                "title": t.title,
            }),
        })
    }

    /// Asks the user to approve `input` for `tool` in the asker's thread and waits: the input they approved.
    async fn ask(
        &self,
        asker: Option<Asker<'_>>,
        kind: ApprovalKind,
        tool: &str,
        input: &Value,
    ) -> Result<Value, ToolError> {
        let Some(a) = asker else {
            return Err(ToolError::other(approval_elsewhere(tool, input)));
        };
        match self
            .links
            .approve(a.run, a.call_id, kind, tool, input)
            .await?
        {
            Ok(v) => Ok(v),
            Err(why) => Err(ToolError::other(format!(
                "The user didn't approve {}, so nothing was {}: {why}",
                approval_what(tool, input),
                nothing(tool)
            ))),
        }
    }

    fn saved(&self, asker: Option<Asker<'_>>) -> Result<Option<Value>, ToolError> {
        match asker {
            None => Ok(None),
            Some(a) => self.links.asked(a.call_id),
        }
    }

    /// What `create_project` asks the user to approve.
    async fn creation(
        &self,
        asker: Option<Asker<'_>>,
        r: &CreationRequest,
    ) -> Result<Value, ToolError> {
        let home = self.areas.home.to_string_lossy().into_owned();
        let given = expand_tilde(r.repo_path.trim(), &home);
        if !given.starts_with('/') {
            return Err(bad_folder(
                "repo_path must be an absolute path, or start with ~/",
            ));
        }
        let mut missing: Vec<String> = vec![];
        let mut existing: Vec<String> = given
            .split('/')
            .filter(|x| !x.is_empty() && *x != ".")
            .map(str::to_owned)
            .collect();
        while !Path::new(&as_path(&existing)).exists() {
            let last = existing.last().cloned();
            match last {
                None => {
                    return Err(bad_folder(format!(
                        "{given} isn't a folder that exists or can be created"
                    )));
                }
                Some(l) if l == ".." => {
                    return Err(bad_folder(format!(
                        "{given} isn't a folder that exists or can be created"
                    )));
                }
                Some(l) => {
                    missing.push(l);
                    existing.pop();
                }
            }
        }
        let base = std::fs::canonicalize(as_path(&existing))
            .map_err(|e| bad_folder(format!("{}: {e}", as_path(&existing))))?
            .to_string_lossy()
            .into_owned();
        let mut parts = vec![base.trim_end_matches('/').to_owned()];
        parts.extend(missing.iter().rev().cloned());
        let mut path = parts.join("/");
        if path.is_empty() {
            path = "/".into();
        }
        if missing.is_empty() && !Path::new(&path).is_dir() {
            return Err(bad_folder(format!("{path} is not a directory")));
        }
        let trimmed = r.name.as_deref().unwrap_or("").trim().to_owned();
        let file_name = path.split('/').rfind(|x| !x.is_empty()).map(str::to_owned);
        let name = if !trimmed.is_empty() {
            trimmed
        } else {
            match file_name {
                Some(f) if f != ".." => f,
                _ => "Project".into(),
            }
        };
        let keyed: Vec<ProjectKeys> = self
            .db
            .read(|c| project_rows::list(c, &r.board.id))
            .map_err(super::common::store_told)?
            .into_iter()
            .map(|p| ProjectKeys {
                id: p.id,
                name: p.name,
                key: p.key,
                former_keys: p.former_keys,
            })
            .collect();
        let key = new_project_key(&keyed, &name);
        let git = missing.is_empty() && {
            let out = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio::process::Command::new("git")
                    .args(["-C", &path, "rev-parse", "--git-dir"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .status(),
            )
            .await;
            matches!(out, Ok(Ok(s)) if s.success())
        };
        let mode = self
            .db
            .read(settings::host_settings)
            .map_err(super::common::store_told)?
            .default_permission_mode
            .map(|m| serde_json::to_value(m).unwrap_or(Value::Null))
            .unwrap_or(json!("default"));
        Ok(json!({
            "op": "create",
            "project": { "id": "", "key": key, "name": name, "host": self.reach.host_name },
            "task": self.asked_by(asker)?,
            "board": r.board.name,
            "repo_path": path,
            "exists": missing.is_empty(),
            "git": git,
            "permission_mode": mode,
            "changes": [
                { "field": "name", "from": null, "to": name, "needs_approval": false },
                { "field": "repo_path", "from": null, "to": path, "needs_approval": true },
            ],
            "apply": { "profile_id": r.board.id, "name": name, "repo_path": path },
            "reason": r.reason,
        }))
    }

    /// `create_project`: asks to add the folder, and adds it once approved (made if missing). `request` is only read
    /// when this call hasn't asked before.
    pub async fn approve_create_project(
        &self,
        asker: Option<Asker<'_>>,
        request: impl FnOnce() -> Result<CreationRequest, ToolError>,
    ) -> Result<Project, ToolError> {
        let input = match self.saved(asker)? {
            Some(v) => v,
            None => self.creation(asker, &request()?).await?,
        };
        let approved = self
            .ask(asker, ApprovalKind::Project, "create_project", &input)
            .await?;
        let apply = approved.get("apply").ok_or_else(unreadable)?;
        let (Some(profile_id), Some(name), Some(repo_path)) = (
            apply.get("profile_id").and_then(Value::as_str),
            apply.get("name").and_then(Value::as_str),
            apply.get("repo_path").and_then(Value::as_str),
        ) else {
            return Err(unreadable());
        };
        let new: NewProject = serde_json::from_value(
            json!({ "profile_id": profile_id, "name": name, "repo_path": repo_path }),
        )
        .map_err(|_| unreadable())?;
        self.areas.projects_create(&new).await.map_err(told)
    }

    /// What a change to a project would change, and whether any of it needs asking.
    async fn change(
        &self,
        asker: Option<Asker<'_>>,
        r: &ChangeRequest,
    ) -> Result<(bool, Value), ToolError> {
        let mut patch = r.patch.clone();
        let move_repo = patch.remove("move_repo");
        if patch.is_empty() && move_repo.is_none() {
            return Err(ToolError::other("nothing to change"));
        }
        let p = &r.project;
        let typed: ProjectPatch =
            serde_json::from_value(Value::Object(patch.clone())).map_err(|e| {
                ToolError::defect(format!("Error: a project patch that doesn't decode: {e}"))
            })?;
        let after = self
            .areas
            .projects_preview(&p.id, &typed)
            .await
            .map_err(told)?;
        let before_v = serde_json::to_value(p).unwrap_or(Value::Null);
        let after_v = serde_json::to_value(&after).unwrap_or(Value::Null);
        let get = |v: &Value, k: &str| v.get(k).cloned().unwrap_or(Value::Null);
        let mut changed: Vec<&str> = FIELD_ORDER
            .iter()
            .copied()
            .filter(|k| patch.contains_key(*k) && !same_json(&get(&before_v, k), &get(&after_v, k)))
            .collect();
        let moving = move_repo == Some(Value::Bool(true));
        if changed.contains(&"repo_path") {
            // A new repository path has to be the project's folder, or where it can move to (`Relocation.check`).
            let Some(relocation) = self.relocation.get() else {
                return Err(ToolError::other(
                    "changing a project's repo_path isn't available on this host",
                ));
            };
            relocation
                .check(p, &after.repo_path, moving)
                .await
                .map_err(told)?;
            if moving {
                changed.push("move_repo");
            }
        } else if moving {
            return Err(ToolError::other(
                "move_repo needs a new repo_path to move the folder to",
            ));
        }
        let mut apply = Map::new();
        for k in &changed {
            apply.insert(
                (*k).to_owned(),
                if *k == "move_repo" {
                    json!(true)
                } else {
                    patch.get(*k).cloned().unwrap_or(Value::Null)
                },
            );
        }
        let asks = changed.iter().any(|k| APPROVAL_FIELDS.contains(k));
        let changes: Vec<Value> = changed
            .drain(..)
            .map(|k| {
                if k == "move_repo" {
                    return json!({ "field": k, "from": false, "to": true, "needs_approval": true });
                }
                json!({
                    "field": k,
                    "from": get(&before_v, k),
                    "to": get(&after_v, k),
                    "needs_approval": APPROVAL_FIELDS.contains(&k),
                })
            })
            .collect();
        Ok((
            asks,
            json!({
                "project": self.project_ref(&p.id, &p.key, &p.name),
                "task": self.asked_by(asker)?,
                "changes": changes,
                "apply": apply,
                "reason": r.reason,
            }),
        ))
    }

    /// Makes `input`'s `apply` (only the fields that differ) to its project.
    async fn apply_change(&self, input: &Value) -> Result<Project, ToolError> {
        let id = input
            .get("project")
            .and_then(|p| p.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(unreadable)?;
        let apply = input
            .get("apply")
            .and_then(Value::as_object)
            .ok_or_else(unreadable)?;
        if apply.is_empty() {
            return self.areas.projects_get(id).map_err(told);
        }
        if let Some(relocation) = self.relocation.get() {
            let patch: ProjectPatch =
                serde_json::from_value(Value::Object(apply.clone())).map_err(|_| unreadable())?;
            return relocation.update(id, &patch).await.map_err(told);
        }
        let mut rest = apply.clone();
        rest.remove("move_repo");
        let patch: ProjectPatch =
            serde_json::from_value(Value::Object(rest)).map_err(|_| unreadable())?;
        self.areas.projects_update(id, &patch).await.map_err(told)
    }

    /// `update_project`: the settings that differ from the project's, asked about if any is risky, else made at once.
    pub async fn approve_update_project(
        &self,
        asker: Option<Asker<'_>>,
        request: impl FnOnce() -> Result<ChangeRequest, ToolError>,
    ) -> Result<Project, ToolError> {
        if let Some(before) = self.saved(asker)? {
            let approved = self
                .ask(asker, ApprovalKind::Project, "update_project", &before)
                .await?;
            return self.apply_change(&approved).await;
        }
        let (asks, input) = self.change(asker, &request()?).await?;
        let input = if asks {
            self.ask(asker, ApprovalKind::Project, "update_project", &input)
                .await?
        } else {
            input
        };
        self.apply_change(&input).await
    }

    /// What `delete_task` asks the user to confirm.
    fn deletion(&self, asker: Option<Asker<'_>>, r: &DeletionRequest) -> Result<Value, ToolError> {
        let t = &r.task;
        if t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant) {
            return Err(ToolError::other("the profile's assistant can't be deleted"));
        }
        if asker.is_some_and(|a| a.run.task_id == t.id) {
            return Err(ToolError::other("you can't delete your own task"));
        }
        let project = match &t.project_id {
            None => None,
            Some(p) => self
                .db
                .read(|c| project_rows::get(c, p))
                .map_err(super::common::store_told)?,
        };
        Ok(json!({
            "project": project.map(|p| self.project_ref(&p.id, &p.key, &p.name)),
            "task": self.asked_by(asker)?,
            "delete": {
                "id": t.id,
                "key": t.key,
                "title": t.title,
                "status": t.status,
                "branch": t.branch,
                "running": self.links.is_running(&t.id),
            },
            "delete_branch": r.delete_branch,
            "reason": r.reason,
        }))
    }

    /// `delete_task`: asks to delete the task (not the asker's own, nor the assistant), then deletes it.
    pub async fn approve_delete_task(
        &self,
        asker: Option<Asker<'_>>,
        request: impl FnOnce() -> Result<DeletionRequest, ToolError>,
    ) -> Result<Value, ToolError> {
        let input = match self.saved(asker)? {
            Some(v) => v,
            None => self.deletion(asker, &request()?)?,
        };
        let doomed = input.get("delete").ok_or_else(unreadable)?;
        let (Some(id), Some(key)) = (
            doomed.get("id").and_then(Value::as_str),
            doomed.get("key").and_then(Value::as_str),
        ) else {
            return Err(unreadable());
        };
        let delete_branch = match input.get("delete_branch") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(unreadable()),
        };
        let gone = || -> Result<bool, ToolError> {
            Ok(self
                .db
                .read(|c| huntaway_store::rows::task::get(c, id))
                .map_err(super::common::store_told)?
                .is_none())
        };
        let already = json!({ "deleted": false, "key": key, "note": "It was deleted meanwhile (not by this call)." });
        if let Err(e) = self
            .ask(asker, ApprovalKind::DeleteTask, "delete_task", &input)
            .await
        {
            return if gone()? { Ok(already) } else { Err(e) };
        }
        let Some(t) = self
            .db
            .read(|c| huntaway_store::rows::task::get(c, id))
            .map_err(super::common::store_told)?
        else {
            return Ok(already);
        };
        let by = Actor::Agent {
            task_id: asker.map(|a| a.run.task_id.clone()),
        };
        match self
            .links
            .delete_task(&self.areas, &t.id, delete_branch, &by)
            .await
        {
            Ok(()) => Ok(json!({ "deleted": true, "key": key, "title": t.title })),
            Err(Fail::Error(huntaway_protocol::errors::RpcError::NotFound { what, .. }))
                if what == "task" =>
            {
                Ok(already)
            }
            Err(e) => Err(told(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_approval_asks_for() {
        assert_eq!(
            approval_what("create_project", &json!({"repo_path": "/x"})),
            "adding /x as a project"
        );
        assert_eq!(
            approval_what("delete_task", &json!({"delete": {"key": "KIW-2"}})),
            "deleting KIW-2"
        );
        assert_eq!(
            approval_what(
                "update_project",
                &json!({"changes": [
                    {"field": "name", "needs_approval": false},
                    {"field": "setup_script", "needs_approval": true},
                    {"field": "use_worktrees", "needs_approval": true}
                ]})
            ),
            "changing setup_script, use_worktrees"
        );
        assert_eq!(
            approval_elsewhere("delete_task", &json!({"delete": {"key": "A-1"}})),
            "deleting A-1 needs the user's approval, which only an agent on the task's own host can ask for; ask the user to delete it on the board"
        );
    }

    #[test]
    fn json_alike() {
        assert!(same_json(&json!({"a": 1, "b": null}), &json!({"a": 1})));
        assert!(same_json(&json!(null), &json!(null)));
        assert!(!same_json(&json!([1]), &json!([1, 2])));
        assert!(!same_json(&json!(""), &json!(null)));
    }
}
