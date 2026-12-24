//! Pull requests merged or closed on GitHub, by the user or by auto-merge, rather than through Ready for merge. A task
//! whose pull request was merged is done, and its worktree goes if nothing in it would be lost; one whose was closed
//! needs attention. Each is acted on once: the state last acted on is kept with the task.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};

use super::{change, say};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git::base::account;
use crate::git::run::Tried;
use crate::git::worktrees::{Removal, agent_in, remove_if_merged};
use crate::github::accounts::Account;
use crate::github::pr::{CHECKS, Check, checks_of, errors_of};
use crate::github::target::{Target, of_url};
use crate::github::watch::{graphql, record_checks};
use crate::platform::changes::Actor;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::secs;
use crate::platform::time;
use crate::tasks::repo::{self, Edit, put};
use crate::{error, warn};

/// The most pull requests that one query reads.
const CHUNK: usize = 50;
const FIRST: Duration = secs(30);
const POLL: Duration = secs(180);

/// A pull request as it is on GitHub.
struct Found {
    /// `open`, `merged` or `closed`.
    state: String,
    head: String,
    checks: Vec<Check>,
}
/// Reads pull requests of one host in one query: nothing for one that GitHub doesn't return.
async fn states(app: &App, account: Option<&str>, host: &str, of: &[Target]) -> Tried<Vec<Option<Found>>> {
    let (mut params, mut fields, mut names) = (vec![], String::new(), vec![]);
    for (i, t) in of.iter().enumerate() {
        params.push(format!("$o{i}: String!, $n{i}: String!, $p{i}: Int!"));
        let checks = CHECKS.replace("$number", &format!("$p{i}"));
        let _ = writeln!(fields, "  pr{i}: repository(owner: $o{i}, name: $n{i}) {{ pullRequest(number: $p{i}) {{ state {checks} }} }}");
        names.push((format!("o{i}"), format!("n{i}"), format!("p{i}"), t));
    }
    let query = format!("query({}) {{\n{fields}}}", params.join(", "));
    let vars: Vec<(&str, &str)> = names.iter().flat_map(|(o, n, _, t)| [(o.as_str(), t.owner.as_str()), (n, &t.name)]).collect();
    let numbers: Vec<(&str, i64)> = names.iter().map(|(_, _, p, t)| (p.as_str(), t.number)).collect();
    let answer = graphql(app, account, host, &query, &vars, &numbers).await?;
    if !answer["data"].is_object() {
        return Err(errors_of(&answer, "GitHub didn't return the pull requests"));
    }
    let read = |i: usize| {
        let pr: &Value = &answer["data"][format!("pr{i}")]["pullRequest"];
        Some(Found { state: pr["state"].as_str()?.to_lowercase(), head: pr["headRefOid"].as_str().unwrap_or_default().into(), checks: checks_of(pr) })
    };
    Ok((0..of.len()).map(read).collect())
}

fn last_state(c: &Connection, task: &str, url: &str) -> Res<Option<String>> {
    c.one("SELECT state FROM pr_states WHERE task_id = ?1 AND pr_url = ?2", [task, url])
}

/// Changes a task that is as it was when its pull request was read: open and idle, with the same one. Whether it was.
async fn change_if(app: &App, read: &Task, to: impl FnOnce(&mut Edit)) -> Res<bool> {
    let mut changed = false;
    let decide = |t: &Task| {
        let open = matches!(t.status, Status::InReview | Status::NeedsAttention);
        changed = open && !t.running && !t.merging && t.pr_url == read.pr_url;
        changed.then(|| {
            let mut edit = Edit::of(t);
            to(&mut edit);
            edit
        })
    };
    let there = change(app, &read.id, Actor::Board, decide).await?.is_some();
    Ok(there && changed)
}

/// Whether it was acted on: a task that changed meanwhile, or whose agent started, is looked at again.
async fn merged(app: &App, t: &Task, target: &Target) -> Res<bool> {
    let id = t.id.as_str();
    let done = |edit: &mut Edit| {
        put!(edit.status = Status::Done);
        put!(edit.resolution = Some(Resolution::Done));
        put!(edit.attention_reason = None);
        put!(edit.waiting = false);
    };
    if agent_in(app, id)? || !change_if(app, t, done).await? {
        return Ok(false);
    }
    say(app, id, "info", &format!("PR #{} was merged on GitHub, so the task is done.", target.number), Some(&target.url()));
    app.tx(|tx| {
        crate::telemetry::of_task(tx, id, json!({"event": "merge", "outcome": "merged", "attrs": {"pr": target.number}}));
        Ok(())
    })?;
    match remove_if_merged(app, id, true).await {
        Err(e) => say(app, id, "warning", "The worktree couldn't be removed", Some(&e.text())),
        Ok(Removal::Kept(why)) if why != "it has no worktree" => say(app, id, "info", &format!("The worktree was kept: {why}."), None),
        Ok(_) => {}
    }
    Ok(true)
}
async fn closed(app: &App, t: &Task, target: &Target) -> Res<bool> {
    let text = format!("PR #{} was closed on GitHub without being merged", target.number);
    let flag = |edit: &mut Edit| {
        put!(edit.status = Status::NeedsAttention);
        put!(edit.attention_reason = Some(text.clone()));
    };
    if t.status == Status::InReview && !change_if(app, t, flag).await? {
        return Ok(false);
    }
    say(app, &t.id, "warning", &format!("{text}."), Some(&target.url()));
    Ok(true)
}
async fn act(app: &App, t: &Task, target: &Target, found: &Found) -> Res<()> {
    let (url, state) = (target.url(), found.state.as_str());
    if state == "open" {
        app.tx(|c| record_checks(c, &t.id, target, &found.head, &found.checks))?;
    }
    if app.read(|c| last_state(c, &t.id, &url))?.as_deref() == Some(state) {
        return Ok(());
    }
    let done = match state {
        "merged" => merged(app, t, target).await?,
        "closed" => closed(app, t, target).await?,
        _ => true,
    };
    if !done {
        return Ok(());
    }
    app.tx(|c| {
        c.run("DELETE FROM pr_states WHERE task_id = ?1 AND pr_url = ?2", [&t.id, &url])?;
        c.insert("pr_states", &Cols::new().set("task_id", &t.id).set("pr_url", &url).set("state", state).set("updated_at", time::now()))
    })
}

/// A pull request and the tasks that have it.
type Shared = (Target, Vec<Task>);
/// A GitHub account and the host it reads.
type Reach = (Option<String>, String);
/// The last failure of each account and host, so that one that lasts is logged once.
type Failing = HashMap<Reach, String>;

/// Reads the pull requests of the tasks that wait for one, each as its own account, and acts on what changed.
pub async fn check(app: &App, failing: &mut Failing) -> Res<()> {
    let sql = "SELECT t.id FROM tasks t JOIN projects p ON p.id = t.project_id
        WHERE t.kind = 'task' AND t.status IN ('in_review', 'needs_attention') AND t.pr_url IS NOT NULL AND t.merging = 0 AND t.running = 0
          AND t.task_type IS NULL AND p.done_when_merged = 1 ORDER BY t.project_id, t.number";
    let mut groups: BTreeMap<Reach, Vec<Shared>> = BTreeMap::new();
    for id in app.read(|t| t.list::<String>(sql, []))? {
        let Some(task) = app.read(|t| repo::get(t, &id))? else { continue };
        let Some(target) = of_url(task.pr_url.as_deref()).filter(|_| !agent_in(app, &id).unwrap_or(true)) else { continue };
        let account = account(app, &task)?;
        if account.as_deref().and_then(Account::parse).is_some_and(|a| a.host != target.host) {
            continue;
        }
        let group = groups.entry((account, target.host.clone())).or_default();
        match group.iter_mut().find(|(t, _)| t.key() == target.key()) {
            Some((_, tasks)) => tasks.push(task),
            None => group.push((target, vec![task])),
        }
    }
    for (key, prs) in groups {
        let (account, host) = (key.0.as_deref(), key.1.as_str());
        for chunk in prs.chunks(CHUNK) {
            let targets: Vec<Target> = chunk.iter().map(|(t, _)| t.clone()).collect();
            let found = match states(app, account, host, &targets).await {
                Ok(found) => found,
                Err(why) => {
                    if failing.get(&key) != Some(&why) {
                        warn!("merge", "reading tasks' pull requests as {} on {host} failed: {why}", account.unwrap_or("gh's active account"));
                        failing.insert(key.clone(), why);
                    }
                    break;
                }
            };
            failing.remove(&key);
            for ((target, tasks), found) in chunk.iter().zip(&found) {
                let Some(found) = found else { continue };
                for t in tasks {
                    if let Err(e) = act(app, t, target, found).await {
                        error!("merge", "task {}: acting on {} failed: {e}", t.id, target.label());
                    }
                }
            }
        }
    }
    Ok(())
}

pub async fn watching(app: App) -> Res<()> {
    let mut failing = Failing::new();
    tokio::time::sleep(FIRST).await;
    loop {
        if let Err(e) = check(&app, &mut failing).await {
            error!("merge", "reading tasks' pull requests: {e}");
        }
        tokio::time::sleep(POLL).await;
    }
}
