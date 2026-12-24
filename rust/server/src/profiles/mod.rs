//! Profiles: each with its own agent configs, projects and settings (docs/plan/03-domain.md).

pub mod archives;
pub mod checks;
pub mod configs;
pub mod limits;
pub mod login;
pub mod usage;

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, params};
use serde_json::json;

use crate::app::App;
use crate::contract::types::{Agent, NewProfile, Profile, ProfilePatch};
use crate::error::{Res, invalid, not_found};
use crate::platform::config::expand;
use crate::platform::data_dir::private_dir;
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows, json as to_json};
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::{info, warn};
use checks::{Reviewing, blank, blanked, is_are, is_in};

pub fn all(c: &Connection) -> Res<Vec<Profile>> {
    c.rows("SELECT * FROM profiles ORDER BY created_at, rowid", [])
}
pub fn get(c: &Connection, id: &str) -> Res<Option<Profile>> {
    c.row("SELECT * FROM profiles WHERE id = ?", [id])
}
pub fn need(c: &Connection, id: &str) -> Res<Profile> {
    get(c, id)?.ok_or_else(|| not_found("profile", id))
}

/// The config a pick stands for: the one picked when the profile has it, else its first.
pub fn picked<'a>(ids: &'a [String], pick: Option<&str>) -> Option<&'a str> {
    ids.iter().find(|c| Some(c.as_str()) == pick).or_else(|| ids.first()).map(String::as_str)
}

/// Whether the assistant's agent is another after a change: the model and effort picked for the one don't suit the other.
pub fn assistant_agent_moved(before: (&[String], Option<&str>), after: (&[String], Option<&str>), agents: &HashMap<String, Agent>) -> bool {
    let agent = |(ids, pick)| picked(ids, pick).and_then(|id| agents.get(id)).copied().unwrap_or(Agent::Claude);
    agent(before) != agent(after)
}

/// Which of a profile's threads start with something else after a change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moves {
    pub assistant: bool,
    pub threads: bool,
}

pub fn moves(before: &Profile, after: &Profile) -> Moves {
    let assistant =
        |p: &Profile| (picked(&p.claude_config_ids, p.assistant_config_id.as_deref()).map(str::to_owned), p.assistant_model.clone(), p.assistant_effort);
    let threads = |p: &Profile| picked(&p.claude_config_ids, p.threads_config_id.as_deref()).map(str::to_owned);
    Moves { assistant: assistant(before) != assistant(after), threads: threads(before) != threads(after) }
}

/// Moves the profile's assistant and pen threads to what they start with now, where they haven't started.
pub async fn repick(app: &App, profile: &str, which: Moves) {
    if which.assistant || which.threads {
        crate::runs::repick::run(app, profile, which).await;
    }
}

fn make_scratch(app: &App, id: &str) {
    let _ = private_dir(&app.dir.profile(id).join("scratch"));
}

fn assistant_host(app: &App, t: &Tx<'_>, v: Option<&String>) -> Res<Option<String>> {
    match blank(v).filter(|id| *id != app.identity.host_id) {
        Some(id) if t.count("SELECT COUNT(*) FROM links WHERE id = ?", [&id])? == 0 => Err(invalid("assistant_host", "assistant_host must be a linked host")),
        id => Ok(id),
    }
}

pub fn insert(t: &Tx<'_>, id: &str, cols: Cols) -> Res<()> {
    t.insert("profiles", &cols.set("id", id).set("created_at", time::now()))?;
    named(t, id)
}
/// Notes the name it had until now.
pub fn renamed(t: &Tx<'_>, id: &str, before: &str) -> Res<()> {
    t.run("INSERT INTO profile_former_names (name, profile_id) VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET profile_id = excluded.profile_id", [before, id])?;
    named(t, id)
}
/// Sees to the folders of profiles that another host's settings made and deleted.
pub fn settle(app: &App, made: &[String], deleted: &[String]) {
    made.iter().for_each(|id| make_scratch(app, id));
    if deleted.is_empty() {
        return;
    }
    match app.read(|t| used_paths(t)) {
        Ok(used) => deleted.iter().for_each(|id| remove_unused(&app.dir.profile(id), &used, "profile")),
        Err(e) => warn!("profiles", "{e}"),
    }
}
/// A name in use is nobody's former name.
fn named(t: &Tx<'_>, id: &str) -> Res<()> {
    t.run("DELETE FROM profile_former_names WHERE name = (SELECT name FROM profiles WHERE id = ?)", [id])?;
    Ok(())
}

pub fn create(app: &App, input: &NewProfile) -> Res<Profile> {
    let id = uuid();
    let account = checks::github_account(input.github_account.as_ref().and_then(Option::as_ref))?;
    let clone_dir = checks::clone_dir(input.clone_dir.as_ref().and_then(Option::as_ref), &app.config.home)?;
    let tint = checks::tint(input.tint.as_ref().and_then(Option::as_ref))?;
    configs::refresh(app, &[])?;
    let profile = app.tx(|t| {
        let name = checks::profile_name(&input.name, None, &all(t)?)?;
        let known = configs::ids(t)?;
        let ids = checks::config_ids(input.claude_config_ids.as_deref().unwrap_or_default(), &known)?;
        let with = Reviewing { saved: vec![], configs: &known, defaults_too: true };
        let list = |given: &Option<Option<Vec<_>>>, summarizers| checks::reviewers_value(given.as_ref().and_then(Option::as_ref), &with, summarizers);
        let thread = |field: &str, v: &Option<Option<String>>| checks::thread_config(field, v.as_ref().and_then(Option::as_ref), &ids);
        let cols = Cols::new()
            .set("name", &name)
            .json("claude_config_ids", &ids)
            .set("default_model", blanked(&input.default_model).flatten())
            .set("default_output_style", blanked(&input.default_output_style).flatten())
            .json("agent_access", &checks::agent_access(&name, input.agent_access.as_deref().unwrap_or_default()))
            .set("github_account", account)
            .set("clone_dir", clone_dir)
            .set("asana_enabled", input.asana_enabled.unwrap_or(true))
            .set("limit_wait", input.limit_wait.unwrap_or(false))
            .set("limit_switch", input.limit_switch.unwrap_or(false))
            .json("reviewers", &list(&input.reviewers, false)?)
            .json("summarizers", &list(&input.summarizers, true)?)
            .set("merge_approval", input.merge_approval.unwrap_or(false))
            .set("require_pr_approval", input.require_pr_approval.unwrap_or(false))
            .set("assistant_host", assistant_host(app, t, input.assistant_host.as_ref().and_then(Option::as_ref))?)
            .set("assistant_config_id", thread("assistant_config_id", &input.assistant_config_id)?)
            .set("assistant_model", blanked(&input.assistant_model).flatten())
            .set("assistant_effort", input.assistant_effort.flatten())
            .set("threads_config_id", thread("threads_config_id", &input.threads_config_id)?)
            .set("tint", tint);
        insert(t, &id, cols)?;
        configs::emit_changed(app, t)?;
        need(t, &id)
    })?;
    make_scratch(app, &id);
    Ok(profile)
}

pub async fn update(app: &App, id: &str, patch: &ProfilePatch) -> Res<Profile> {
    // Asana is asked who the token is before it is kept.
    let asana = match blanked(&patch.asana_token) {
        Some(Some(token)) => {
            let me = crate::asana::me(app, &token).await.map_err(|e| invalid("asana_token", e.text()))?;
            Some((Some(token), Some(me)))
        }
        Some(None) => Some((None, None)),
        None => None,
    };
    let checked = |v: &Option<Option<String>>, check: &dyn Fn(Option<&String>) -> Res<Option<String>>| v.as_ref().map(|v| check(v.as_ref())).transpose();
    let account = checked(&patch.github_account, &checks::github_account)?;
    let clone_dir = checked(&patch.clone_dir, &|v| checks::clone_dir(v, &app.config.home))?;
    let tint = checked(&patch.tint, &checks::tint)?;
    configs::refresh(app, &[])?;
    let (before, after) = app.tx(|t| {
        let current = need(t, id)?;
        let known = configs::ids(t)?;
        let name = match &patch.name {
            None => None,
            Some(name) if name.trim() == current.name => Some(current.name.clone()),
            Some(name) => Some(checks::profile_name(name, Some(id), &all(t)?)?),
        };
        let saved = current.reviewers.iter().chain(&current.summarizers).collect();
        let with = Reviewing { saved, configs: &known, defaults_too: true };
        let ids = patch.claude_config_ids.as_ref().map(|ids| checks::config_ids(ids, &known)).transpose()?;
        let has = ids.as_ref().unwrap_or(&current.claude_config_ids);
        // One that was picked goes when the profile no longer has it.
        let thread = |field: &str, given: &Option<Option<String>>, now: &Option<String>| match given {
            Some(given) => checks::thread_config(field, given.as_ref(), has).map(Some),
            None => Ok(now.as_ref().filter(|c| !has.contains(c)).map(|_| None)),
        };
        let assistant = thread("assistant_config_id", &patch.assistant_config_id, &current.assistant_config_id)?;
        let agents = configs::rows(t)?.into_iter().map(|c| (c.id, c.agent)).collect();
        let pick = assistant.clone().unwrap_or_else(|| current.assistant_config_id.clone());
        let moved = assistant_agent_moved((&current.claude_config_ids, current.assistant_config_id.as_deref()), (has, pick.as_deref()), &agents);

        let mut cols = Cols::new();
        cols.put_given("name", &name);
        cols.put_given("default_model", &blanked(&patch.default_model));
        cols.put_given("default_output_style", &blanked(&patch.default_output_style));
        if let Some(access) = &patch.agent_access {
            cols.put_json("agent_access", &checks::agent_access(name.as_ref().unwrap_or(&current.name), access));
        }
        cols.put_given("github_account", &account);
        cols.put_given("clone_dir", &clone_dir);
        if let Some((token, user)) = &asana {
            cols.put("asana_token", token);
            cols.put("asana_user", user);
        }
        cols.put_given("asana_enabled", &patch.asana_enabled);
        cols.put_given("limit_wait", &patch.limit_wait);
        cols.put_given("limit_switch", &patch.limit_switch);
        cols.put_given("merge_approval", &patch.merge_approval);
        cols.put_given("require_pr_approval", &patch.require_pr_approval);
        cols.put_given("telemetry", &patch.telemetry);
        cols.put_given("telemetry_titles", &patch.telemetry_titles);
        if let Some(list) = &patch.reviewers {
            cols.put_json("reviewers", &checks::reviewers_value(list.as_ref(), &with, false)?);
        }
        if let Some(list) = &patch.summarizers {
            cols.put_json("summarizers", &checks::reviewers_value(list.as_ref(), &with, true)?);
        }
        if let Some(ids) = &ids {
            cols.put_json("claude_config_ids", ids);
        }
        if let Some(host) = &patch.assistant_host {
            cols.put("assistant_host", assistant_host(app, t, host.as_ref())?);
        }
        cols.put_given("assistant_config_id", &assistant);
        cols.put_given("assistant_model", &blanked(&patch.assistant_model).or(moved.then_some(None)));
        cols.put_given("assistant_effort", &patch.assistant_effort.or(moved.then_some(None)));
        cols.put_given("threads_config_id", &thread("threads_config_id", &patch.threads_config_id, &current.threads_config_id)?);
        cols.put_given("tint", &tint);
        t.update("profiles", id, &cols)?;
        if let Some(name) = &name {
            named(t, id)?;
            if *name != current.name {
                t.run(
                    "INSERT INTO profile_former_names (name, profile_id) VALUES (?, ?) ON CONFLICT (name) DO UPDATE SET profile_id = excluded.profile_id",
                    params![current.name, id],
                )?;
            }
        }
        configs::emit_changed(app, t)?;
        Ok((current, need(t, id)?))
    })?;
    repick(app, id, moves(&before, &after)).await;
    Ok(after)
}

/// The folders some project or task uses, which stay when what they are in is deleted.
pub fn used_paths(c: &Connection) -> Res<Vec<String>> {
    c.list(
        "SELECT repo_path AS p FROM projects UNION SELECT scratch_path FROM projects UNION SELECT worktrees_root FROM projects
        UNION SELECT worktree_path FROM tasks WHERE worktree_path IS NOT NULL UNION SELECT work_dir FROM tasks WHERE work_dir IS NOT NULL",
        [],
    )
}

/// Removes a folder of the board's own whose `what` was deleted, unless something still in use is in it.
pub fn remove_unused(dir: &Path, used: &[String], what: &str) {
    if !dir.is_dir() {
        return;
    }
    let shown = dir.display();
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().into_owned();
    let roots = [real(dir), dir.to_string_lossy().into_owned()];
    if let Some(p) = used.iter().filter(|p| p.starts_with('/')).find(|p| roots.iter().any(|r| is_in(&real(Path::new(p)), r) || is_in(p, r))) {
        warn!("profiles", "keeping {shown} after deleting its {what}: {p} is in it");
    } else if let Err(e) = std::fs::remove_dir_all(dir) {
        warn!("profiles", "removing {shown} after deleting its {what}: {e}");
    }
}

pub fn delete(app: &App, id: &str) -> Res<()> {
    configs::refresh(app, &[])?;
    let (projects, used) = app.tx(|t| {
        need(t, id)?;
        let running = t.count("SELECT COUNT(*) FROM tasks WHERE profile_id = ? AND running = 1", [id])?;
        checks::refuse_while_running(running, |n| format!("{n} of the profile's agents {} running; stop them first", is_are(n)))?;
        let projects: Vec<String> = t.list("SELECT id FROM projects WHERE profile_id = ?", [id])?;
        let tasks: Vec<String> = t.list("SELECT id FROM tasks WHERE profile_id = ? AND project_id IS NULL AND kind = 'task'", [id])?;
        t.run("DELETE FROM tasks WHERE profile_id = ? AND kind = 'review'", [id])?;
        t.run("DELETE FROM tasks WHERE profile_id = ?", [id])?;
        t.run("DELETE FROM projects WHERE profile_id = ?", [id])?;
        t.run("DELETE FROM profiles WHERE id = ?", [id])?;
        for project in &projects {
            t.emit(json!({"type": "project_deleted", "id": project}));
        }
        for task in tasks {
            t.emit(json!({"type": "task_deleted", "id": task, "project_id": null}));
        }
        configs::emit_changed(app, t)?;
        Ok((projects, used_paths(t)?))
    })?;
    for project in &projects {
        remove_unused(&app.dir.project(project), &used, "project");
    }
    remove_unused(&app.dir.profile(id), &used, "profile");
    Ok(())
}

/// Makes sure of a profile of this name, on this Claude config folder. Answers whether it was made.
pub fn ensure(app: &App, name: &str, dir: &str) -> Res<Option<Profile>> {
    configs::refresh(app, &[dir])?;
    let id = uuid();
    let made = app.tx(|t| {
        if all(t)?.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
            return Ok(None);
        }
        let config = configs::for_dir(t, name, dir)?;
        insert(t, &id, Cols::new().set("name", name).set("claude_config_ids", to_json(&[config])))?;
        configs::emit_changed(app, t)?;
        need(t, &id).map(Some)
    })?;
    if made.is_some() {
        make_scratch(app, &id);
    }
    Ok(made)
}

/// The profiles named on the command line, and the folders of every profile there is.
pub fn at_start(app: &App) -> Res<()> {
    for (name, dir) in &app.config.profiles {
        if ensure(app, name, dir)?.is_some() {
            info!("profiles", "made profile {name} with the Claude config in {dir}");
            if !Path::new(&expand(dir, &app.config.home)).is_dir() {
                warn!("profiles", "profile {name}'s Claude config {dir} isn't a directory here");
            }
        }
    }
    for profile in app.read(|t| all(t))? {
        make_scratch(app, &profile.id);
    }
    Ok(())
}

/// The name an Asana account goes by here.
pub fn label(name: &str, email: Option<&str>) -> String {
    match email.and_then(some) {
        Some(email) => format!("{name} ({email})"),
        None => name.to_owned(),
    }
}
