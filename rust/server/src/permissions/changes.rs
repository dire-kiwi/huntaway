//! What agents ask of the board that the user has to approve: to add a project, change what a project runs or may do, or
//! delete a task. What was asked is kept with the call, so that it is asked once and done as it was approved.

use std::path::{Component, Path, PathBuf};

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Asker, approve, repo};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, invalid};
use crate::git::relocation;
use crate::mcp::{Told, no};
use crate::platform::changes::Actor;
use crate::platform::proc::proc;
use crate::platform::text::{secs, some};
use crate::runs::run;
use crate::{projects, runs, settings, tasks};

/// The settings of a project that only change once the user approved it.
pub const NEED_APPROVAL: [&str; 13] = [
    "permission_mode",
    "github_account",
    "claude_config_ids",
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
/// In the order they are shown.
const FIELDS: [&str; 34] = [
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
    "output_style",
    "claude_config_ids",
    "github_account",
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
    "pull_requests",
    "watch_pull_requests",
    "pr_preview_url",
    "merge_approval",
    "require_pr_approval",
    "done_when_merged",
    "archived",
    "copy_files",
    "link_folders",
];

pub struct Creation {
    pub board: Profile,
    pub name: Option<String>,
    pub repo_path: String,
    pub reason: Option<String>,
}
pub struct Change {
    pub project: Project,
    pub patch: ProjectPatch,
    pub reason: Option<String>,
}
pub struct Deletion {
    pub task: Task,
    pub delete_branch: bool,
    pub reason: Option<String>,
}

fn what(tool: &str, input: &Value) -> String {
    let text = |v: &Value, or: &str| v.as_str().unwrap_or(or).to_owned();
    match tool {
        "create_project" => format!("adding {} as a project", text(&input["repo_path"], "the folder")),
        "delete_task" => format!("deleting {}", text(&input["delete"]["key"], "the task")),
        _ => {
            let changes = input["changes"].as_array().into_iter().flatten().filter(|c| c["needs_approval"] == true);
            format!("changing {}", changes.map(|c| text(&c["field"], "")).collect::<Vec<_>>().join(", "))
        }
    }
}
/// Said to an agent that isn't on this host, whom the user can't be asked for.
fn elsewhere(tool: &str, input: &Value) -> String {
    let (of, instead) = match tool {
        "create_project" => ("board", "ask the user to add it on the board"),
        "delete_task" => ("task", "ask the user to delete it on the board"),
        _ => ("project", "ask the user to do it in the project's settings"),
    };
    format!("{} needs the user's approval, which only an agent on the {of}'s own host can ask for; {instead}", what(tool, input))
}
async fn ask(app: &App, asker: Option<&Asker>, kind: &str, tool: &str, input: &Value) -> Told<Value> {
    let asker = asker.ok_or_else(|| no(elsewhere(tool, input)))?;
    let nothing = match tool {
        "create_project" => "added",
        "delete_task" => "deleted",
        _ => "changed",
    };
    let answer = approve(app, asker, kind, tool, input).await?;
    answer.map_err(|why| no(format!("The user didn't approve {}, so nothing was {nothing}: {why}", what(tool, input))))
}
/// What this call asked already, before the board restarted, say.
pub fn saved(app: &App, asker: Option<&Asker>) -> Res<Option<Value>> {
    asker.map_or(Ok(None), |a| app.read(|t| Ok(repo::asked(t, &a.call)?.map(|r| r.input()))))
}
pub fn approved<T: serde::de::DeserializeOwned>(input: Value) -> Told<T> {
    serde_json::from_value(input).map_err(|_| no("the approved change doesn't read: call it again"))
}

/// The same without the key of a thread that has none.
pub fn asked_by_thread(c: &Connection, asker: &Asker) -> Res<Value> {
    let mut by = asked_by(c, Some(asker))?;
    if by["key"].is_null()
        && let Some(by) = by.as_object_mut()
    {
        by.shift_remove("key");
    }
    Ok(by)
}
fn asked_by(c: &Connection, asker: Option<&Asker>) -> Res<Value> {
    let task = asker.map_or(Ok(None), |a| tasks::repo::get(c, &a.run.task_id))?;
    Ok(task.map_or(Value::Null, |t| json!({"id": t.id, "key": (t.kind == TaskKind::Task).then_some(&t.key), "title": t.title})))
}
pub fn project_ref(app: &Inner, p: &Project) -> Value {
    json!({"id": p.id, "key": p.key, "name": p.name, "host": app.identity.host_name})
}

/// The folder a project is to have, with links on its way followed, and whether it is there.
fn folder(app: &Inner, given: &str) -> Res<(PathBuf, bool)> {
    let no = |why: String| invalid("repo_path", why);
    let given = app.config.expand(given.trim());
    if !given.starts_with('/') {
        return Err(no("repo_path must be an absolute path, or start with ~/".into()));
    }
    let path = Path::new(&given);
    let base = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("/"));
    let rest = path.strip_prefix(base).unwrap_or(Path::new(""));
    if rest.components().any(|c| c == Component::ParentDir) {
        return Err(no(format!("{given} isn't a folder that exists or can be created")));
    }
    let real = base.canonicalize().map_err(|e| no(format!("{}: {e}", base.display())))?;
    let exists = rest.as_os_str().is_empty();
    if !real.is_dir() {
        return Err(no(format!("{} is not a directory", real.display())));
    }
    Ok((if exists { real } else { real.join(rest) }, exists))
}

async fn creation(app: &App, asker: Option<&Asker>, r: Creation) -> Told<Value> {
    let (path, exists) = folder(app, &r.repo_path)?;
    let own_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = r.name.as_deref().and_then(some).or(own_name).unwrap_or_else(|| "Project".into());
    let path = path.to_string_lossy().into_owned();
    let git = proc("git").args(["-C", &path, "rev-parse", "--git-dir"]).limit(secs(20));
    let git = exists && git.run().await.is_ok_and(|o| o.ok());
    Ok(app.read(|t| {
        let key = projects::keys::new(&projects::repo::of_profile(t, &r.board.id)?, &name);
        Ok(json!({
            "op": "create",
            "project": {"id": "", "key": key, "name": name, "host": app.identity.host_name},
            "task": asked_by(t, asker)?,
            "board": r.board.name,
            "repo_path": path,
            "exists": exists,
            "git": git,
            "permission_mode": settings::host::get(t)?.default_permission_mode.unwrap_or_default(),
            "changes": [
                {"field": "name", "from": null, "to": name, "needs_approval": false},
                {"field": "repo_path", "from": null, "to": path, "needs_approval": true},
            ],
            "apply": {"profile_id": r.board.id, "name": name, "repo_path": path},
            "reason": r.reason,
        }))
    })?)
}
pub async fn create_project(app: &App, asker: Option<&Asker>, wanted: impl FnOnce() -> Told<Creation>) -> Told<Project> {
    #[derive(Deserialize)]
    struct Saved {
        apply: NewProject,
    }
    let input = match saved(app, asker)? {
        Some(before) => before,
        None => creation(app, asker, wanted()?).await?,
    };
    let Saved { apply } = approved(ask(app, asker, "project", "create_project", &input).await?)?;
    Ok(projects::create(app, &apply).await?)
}

/// A project's fields as they are compared and shown.
fn fields_of(p: &Project) -> Res<Value> {
    let mut all = serde_json::to_value(p)?;
    all["archived"] = p.archived_at.is_some().into();
    Ok(all)
}
/// The change, and whether the user is to be asked about it.
async fn change(app: &App, asker: Option<&Asker>, r: &Change) -> Told<(Value, bool)> {
    let patch = serde_json::to_value(&r.patch).map_err(Error::from)?;
    let given = patch.as_object().cloned().unwrap_or_default();
    if given.is_empty() {
        return Err(invalid("patch", "nothing to change").into());
    }
    let p = &r.project;
    let moves = r.patch.move_repo == Some(true);
    let after = projects::preview(app, &p.id, &ProjectPatch { move_repo: None, ..r.patch.clone() }).await?;
    let (was, is) = (fields_of(p)?, fields_of(&after)?);
    let mut changed: Vec<&str> = FIELDS.into_iter().filter(|k| given.contains_key(*k) && was[*k] != is[*k]).collect();
    if changed.contains(&"repo_path") {
        relocation::check(app, p, &after.repo_path, moves).await?;
        if moves {
            changed.push("move_repo");
        }
    } else if moves {
        return Err(invalid("move_repo", "move_repo needs a new repo_path to move the folder to").into());
    }
    let apply: Map<String, Value> = changed.iter().map(|k| ((*k).to_owned(), given[*k].clone())).collect();
    let changes = changed.iter().map(|k| match *k {
        "move_repo" => json!({"field": k, "from": false, "to": true, "needs_approval": true}),
        _ => json!({"field": k, "from": was[*k], "to": is[*k], "needs_approval": NEED_APPROVAL.contains(k)}),
    });
    let changes: Vec<Value> = changes.collect();
    let task = app.read(|t| asked_by(t, asker))?;
    let input = json!({"project": project_ref(app, p), "task": task, "changes": changes, "apply": apply, "reason": r.reason});
    Ok((input, changed.iter().any(|k| NEED_APPROVAL.contains(k))))
}
pub async fn update_project(app: &App, asker: Option<&Asker>, wanted: impl FnOnce() -> Told<Change>) -> Told<Project> {
    #[derive(Deserialize)]
    struct Saved {
        project: Id,
        apply: Map<String, Value>,
    }
    #[derive(Deserialize)]
    struct Id {
        id: String,
    }
    let (input, asks) = match saved(app, asker)? {
        Some(before) => (before, true),
        None => change(app, asker, &wanted()?).await?,
    };
    let input = if asks { ask(app, asker, "project", "update_project", &input).await? } else { input };
    let Saved { project, apply } = approved(input)?;
    if apply.is_empty() {
        return Ok(projects::get(app, &project.id)?);
    }
    Ok(relocation::update(app, &project.id, &approved(apply.into())?).await?)
}

fn deletion(app: &App, asker: Option<&Asker>, r: Deletion) -> Told<Value> {
    let t = r.task;
    if t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant) {
        return Err(no("the profile's assistant can't be deleted"));
    }
    if asker.is_some_and(|a| a.run.task_id == t.id) {
        return Err(no("you can't delete your own task"));
    }
    Ok(app.read(|c| {
        let project = t.project_id.as_deref().map_or(Ok(None), |p| projects::repo::get(c, p))?;
        Ok(json!({
            "project": project.map(|p| project_ref(app, &p)),
            "task": asked_by(c, asker)?,
            "delete": {"id": t.id, "key": t.key, "title": t.title, "status": t.status, "branch": t.branch, "running": run::has_active(c, &t.id)?},
            "delete_branch": r.delete_branch,
            "reason": r.reason,
        }))
    })?)
}
pub async fn delete_task(app: &App, asker: Option<&Asker>, wanted: impl FnOnce() -> Told<Deletion>) -> Told<Value> {
    let input = match saved(app, asker)? {
        Some(before) => before,
        None => deletion(app, asker, wanted()?)?,
    };
    let (Some(id), Some(key)) = (input["delete"]["id"].as_str(), input["delete"]["key"].as_str()) else {
        return Err(no("the approved change doesn't read: call it again"));
    };
    let find = || app.read(|t| tasks::repo::get(t, id));
    let gone = json!({"deleted": false, "key": key, "note": "It was deleted meanwhile (not by this call)."});
    if let Err(e) = ask(app, asker, "delete_task", "delete_task", &input).await {
        return if find()?.is_none() { Ok(gone) } else { Err(e) };
    }
    let Some(task) = find()? else { return Ok(gone) };
    let by = Actor::Agent(asker.map(|a| a.run.task_id.clone()));
    match runs::deletion::delete(app, id, input["delete_branch"] == true, by).await {
        Ok(()) => Ok(json!({"deleted": true, "key": key, "title": task.title})),
        Err(Error::NotFound { what, .. }) if what == "task" => Ok(gone),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::board;

    #[tokio::test]
    async fn a_folder_is_named_as_it_is_or_would_be() {
        let board = board().await;
        let home = projects::canonical(&board.config.home);
        std::fs::create_dir_all(format!("{home}/code")).unwrap();
        std::os::unix::fs::symlink(format!("{home}/code"), format!("{home}/link")).unwrap();
        std::fs::write(format!("{home}/file"), "").unwrap();
        let of = |path: &str| folder(&board, path).map(|(p, exists)| (p.to_string_lossy().into_owned(), exists)).map_err(|e| e.text());
        assert_eq!(of("~/link"), Ok((format!("{home}/code"), true)));
        assert_eq!(of("~/link/new/one"), Ok((format!("{home}/code/new/one"), false)));
        assert!(of("code").unwrap_err().contains("absolute path"));
        assert!(of("~/nowhere/../x").unwrap_err().contains("can be created"));
        assert!(of("~/file").unwrap_err().contains("not a directory"));
    }

    #[tokio::test]
    async fn only_what_needs_it_is_asked_about() {
        let board = board().await;
        let new = NewProject { profile_id: "p".into(), repo_path: format!("{}/code", board.config.home), ..NewProject::default() };
        let project = projects::create(&board, &new).await.unwrap();
        let with = |patch: ProjectPatch| Change { project: project.clone(), patch, reason: None };
        let quiet = with(ProjectPatch { name: Some("Other".into()), auto_review: Some(project.auto_review), ..ProjectPatch::default() });
        let (input, asks) = change(&board, None, &quiet).await.unwrap();
        assert!(!asks);
        assert_eq!(input["changes"], json!([{"field": "name", "from": project.name, "to": "Other", "needs_approval": false}]));
        assert_eq!(update_project(&board, None, || Ok(quiet)).await.unwrap().name, "Other");
        // Another host's agent can't have the user asked.
        let script = with(ProjectPatch { setup_script: Some(Some("make".into())), ..ProjectPatch::default() });
        let why = update_project(&board, None, || Ok(script)).await.unwrap_err().message;
        assert_eq!(
            why,
            "changing setup_script needs the user's approval, which only an agent on the project's own host can ask for; ask the user to do it in the project's settings"
        );
        assert!(change(&board, None, &with(ProjectPatch::default())).await.is_err());
    }
}
