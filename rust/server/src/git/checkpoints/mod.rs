//! What a task's files were before and after each run (commits kept by refs of their own), so that a turn's changes can
//! be shown and gone back on.

mod changed;
mod restore;
mod snapshot;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};
use std::future::poll_fn;
use std::path::Path;
use std::task::Poll;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use snapshot::{Snap, ok, ok_with, take, text};

use super::run::{Git, Tried, failed, git};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid, not_found};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{clip, head as start_of, plural};
use crate::platform::time;
use crate::profiles::configs;
use crate::runs::output::TurnEnd;
use crate::runs::run::{Kind, Run};
use crate::tasks::repo::{self, Edit, put};
use crate::threads::readers::{self, UserMessage};
use crate::threads::store;
use crate::{tasks, threads, warn};

const KEPT: i64 = 200;
const MAX_DIFF: usize = 4 * 1024 * 1024;

fn ref_prefix(task: &str) -> String {
    format!("refs/huntaway/checkpoints/{task}/")
}
fn ref_name(task: &str, n: i64) -> String {
    format!("{}{n}", ref_prefix(task))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum What {
    /// Before a run, when the files weren't as the last turn left them.
    Start,
    #[default]
    Turn,
    /// Before a rewind, to go back on it.
    Rewind,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Checkpoint {
    n: i64,
    kind: What,
    sha: String,
    tree: String,
    head: Option<String>,
    before_n: Option<i64>,
    run_id: Option<String>,
    turn: Option<i64>,
    /// The message the turn started with.
    write_no: Option<i64>,
    status: Option<TurnStatus>,
    session: Option<String>,
    agent_at: Option<String>,
    stats: Option<TurnStats>,
    /// 1 when a rewind has gone back to before it, 2 when the conversation did too.
    stale: i64,
    created_at: String,
}

const COLUMNS: &str = "n, kind, sha, tree, head, before_n, run_id, turn, write_no, status, session, agent_at, stats, stale, created_at";

fn list(t: &Tx<'_>, task: &str) -> Res<Vec<Checkpoint>> {
    t.rows(&format!("SELECT {COLUMNS} FROM checkpoints WHERE task_id = ? ORDER BY n"), [task])
}
fn latest(t: &Tx<'_>, task: &str) -> Res<Option<Checkpoint>> {
    t.row(&format!("SELECT {COLUMNS} FROM checkpoints WHERE task_id = ? AND stale = 0 ORDER BY n DESC LIMIT 1"), [task])
}
fn insert(t: &Tx<'_>, task: &str, c: &Checkpoint) -> Res<()> {
    let stats = c.stats.as_ref().map(serde_json::to_string).transpose()?;
    let kind = serde_json::to_value(c.kind)?;
    let cols = Cols::new().set("task_id", task).set("n", c.n).set("kind", kind.as_str()).set("sha", &c.sha).set("tree", &c.tree);
    let cols = cols.set("head", &c.head).set("before_n", c.before_n).set("run_id", &c.run_id).set("turn", c.turn).set("write_no", c.write_no);
    let cols = cols.set("status", c.status).set("session", &c.session).set("agent_at", &c.agent_at).set("stats", stats);
    t.insert("checkpoints", &cols.set("stale", c.stale).set("created_at", &c.created_at))
}

/// The task's worktree, when it has one of its own that is there.
fn own_worktree(app: &App, task: &Task) -> Option<String> {
    let own_folder = task.work_dir.is_some() || matches!(task.task_type, Some(TaskType::Scratch | TaskType::Pen | TaskType::Learning));
    if task.kind != TaskKind::Task || !task.use_worktree || task.worktree_state != WorktreeState::Ready || own_folder {
        return None;
    }
    task.worktree_path.as_ref().map(|p| app.config.expand(p)).filter(|p| Path::new(p).is_dir())
}
async fn top_of(app: &App, task: &Task) -> Option<String> {
    git(app, &own_worktree(app, task)?).says(&["rev-parse", "--show-toplevel"]).await
}
async fn top(app: &App, id: &str) -> Tried<String> {
    let task = app.read(|t| repo::need(t, id)).map_err(|e| e.text())?;
    top_of(app, &task).await.ok_or_else(|| "no worktree".into())
}

/// Writes a checkpoint down, and gives it a ref so that git keeps it.
async fn keep(app: &App, task: &str, g: Git<'_>, snap: &Snap, about: Checkpoint) -> Tried<Checkpoint> {
    let n = app.read(|t| t.count("SELECT COALESCE(MAX(n), -1) + 1 FROM checkpoints WHERE task_id = ?", [task])).map_err(|e| e.text())?;
    let name = ref_name(task, n);
    ok(g, &["update-ref", &name, &snap.sha]).await?;
    let (sha, tree, head) = (snap.sha.clone(), snap.tree.clone(), snap.head.clone());
    let c = Checkpoint { n, sha, tree, head, created_at: time::now(), ..about };
    if let Err(e) = app.tx(|t| insert(t, task, &c)) {
        g.holds(&["update-ref", "-d", &name]).await;
        return Err(e.text());
    }
    Ok(c)
}
async fn prune(app: &App, task: &str, g: Git<'_>) -> Tried<()> {
    let sql = "SELECT n FROM checkpoints WHERE task_id = ? ORDER BY n DESC LIMIT -1 OFFSET ?";
    let old: Vec<i64> = app.read(|t| t.list(sql, params![task, KEPT])).map_err(|e| e.text())?;
    let Some(newest) = old.iter().max() else { return Ok(()) };
    let list: String = old.iter().map(|n| format!("delete {}\n", ref_name(task, *n))).collect();
    ok_with(g, &["update-ref", "--stdin"], None, list.into_bytes()).await?;
    app.tx(|t| t.run("DELETE FROM checkpoints WHERE task_id = ? AND n <= ?", params![task, newest]).map(drop)).map_err(|e| e.text())
}

pub async fn before_run(app: &App, task: &Task, run: &Run) {
    if run.kind == Kind::Compact || own_worktree(app, task).is_none() {
        return;
    }
    let id = &task.id;
    let _turn = app.lock(Lock::Checkpoints, id).await;
    let work = async {
        let top = top(app, id).await?;
        let g = git(app, &top);
        let last = app.read(|t| latest(t, id)).map_err(|e| e.text())?;
        let snap = take(g, last.as_ref()).await?;
        if last.is_none_or(|l| l.tree != snap.tree || l.head != snap.head) {
            let about = Checkpoint { kind: What::Start, run_id: Some(run.id.clone()), session: task.session_id.clone(), ..Checkpoint::default() };
            keep(app, id, g, &snap, about).await?;
            prune(app, id, g).await?;
        }
        Ok::<_, String>(())
    };
    if let Err(why) = work.await {
        warn!("checkpoints", "task={id} couldn't take a checkpoint before the run: {why}");
    }
}

/// Takes a checkpoint of what a turn left, on its own: whoever asks for the checkpoints next waits for it.
pub async fn after_turn(app: &App, run: &Run, how: TurnEnd) {
    let Ok(Some(task)) = app.read(|t| repo::get(t, &run.task_id)) else { return };
    if run.kind == Kind::Compact || own_worktree(app, &task).is_none() {
        return;
    }
    let (own, id) = (app.clone(), task.id.clone());
    let mut place = Box::pin(async move { own.lock(Lock::Checkpoints, &id).await });
    // Its place among those that wait is taken here, not whenever the work below first runs.
    let held = poll_fn(|cx| Poll::Ready(if let Poll::Ready(held) = place.as_mut().poll(cx) { Some(held) } else { None })).await;
    let (app, run) = (app.clone(), run.clone());
    tokio::spawn(async move {
        let _turn = match held {
            Some(held) => held,
            None => place.await,
        };
        if let Err(why) = turn_ended(&app, &task, &run, how).await {
            warn!("checkpoints", "task={} couldn't take a checkpoint after a turn: {why}", task.id);
        }
    });
}
async fn turn_ended(app: &App, task: &Task, run: &Run, how: TurnEnd) -> Tried<()> {
    let id = &task.id;
    let top = top(app, id).await?;
    let g = git(app, &top);
    let before = app.read(|t| latest(t, id)).map_err(|e| e.text())?;
    let snap = take(g, before.as_ref()).await?;
    let stats = match &before {
        Some(before) => {
            changed::turn_stats(g, before, &snap).await.map_err(|why| warn!("checkpoints", "task={id} couldn't count a turn's changes: {why}")).ok()
        }
        None => None,
    };
    let turn = app.read(|t| t.count("SELECT COALESCE(MAX(turn), 0) + 1 FROM checkpoints WHERE task_id = ?", [id])).map_err(|e| e.text())?;
    let status = match how {
        TurnEnd::Done => TurnStatus::Done,
        TurnEnd::Failed => TurnStatus::Failed,
        TurnEnd::Stopped => TurnStatus::Stopped,
    };
    let about = Checkpoint {
        before_n: before.map(|b| b.n),
        run_id: Some(run.id.clone()),
        turn: Some(turn),
        write_no: run.write_no,
        status: Some(status),
        session: task.session_id.clone(),
        agent_at: run.agent_at.clone(),
        stats,
        ..Checkpoint::default()
    };
    keep(app, id, g, &snap, about).await?;
    prune(app, id, g).await?;
    changed_there(app, id).map_err(|e| e.text())
}
fn changed_there(app: &App, id: &str) -> Res<()> {
    app.tx(|t| {
        t.emit(json!({"type": "checkpoints", "task_id": id}));
        Ok(())
    })
}

/// Lets go of a task's checkpoints, whose worktree is gone.
pub async fn forget(app: &App, task: &str, repo: &str) {
    let _turn = app.lock(Lock::Checkpoints, task).await;
    let g = git(app, repo);
    let work = async {
        let refs = ok(g, &["for-each-ref", "--format=delete %(refname)", &ref_prefix(task)]).await?;
        if !refs.is_empty() {
            ok_with(g, &["update-ref", "--stdin"], None, refs).await?;
        }
        app.tx(|t| t.run("DELETE FROM checkpoints WHERE task_id = ?", [task]).map(drop)).map_err(|e| e.text())
    };
    if let Err(why) = work.await {
        warn!("checkpoints", "task={task} couldn't drop the task's checkpoints: {why}");
    }
}

/// Whether a run only wrote its task's plan, and changed nothing in its repository.
pub async fn plan_only(app: &App, task: &Task, run: &Run) -> Res<bool> {
    if task.kind != TaskKind::Task || run.kind != Kind::Prompt || !task.labels.contains(&DocumentLabel::Plan) {
        return Ok(false);
    }
    let published = "SELECT COUNT(*) FROM mcp_calls
        WHERE task_id = ? AND tool = 'publish_document' AND status = 'done' AND error IS NULL AND created_at >= ?";
    let made = "SELECT COUNT(*) FROM tasks WHERE created_by = ? AND created_at >= ?";
    let since = [&task.id, &run.created_at];
    if !app.read(|t| Ok(t.count(published, since)? > 0 && t.count(made, since)? == 0))? {
        return Ok(false);
    }
    if task.work_dir.is_some() || matches!(task.task_type, Some(TaskType::Scratch | TaskType::Pen | TaskType::Learning)) {
        return Ok(true);
    }
    if own_worktree(app, task).is_none() {
        return Ok(false);
    }
    let _turn = app.lock(Lock::Checkpoints, &task.id).await;
    let all = app.read(|t| list(t, &task.id))?;
    let theirs: Vec<_> = all.iter().filter(|c| c.kind == What::Turn && c.run_id.as_ref() == Some(&run.id)).collect();
    let unchanged = |c: &&Checkpoint| {
        let before = all.iter().find(|b| Some(b.n) == c.before_n);
        c.stats.as_ref().is_some_and(|s| s.files == 0) && before.is_some_and(|b| b.head == c.head)
    };
    Ok(!theirs.is_empty() && theirs.iter().all(unchanged))
}

/// What going back to before a turn does to the agent's conversation.
#[derive(Clone, Debug, PartialEq)]
enum Convo {
    /// It has none.
    Nothing,
    /// The next message starts a new one.
    Fresh,
    Back(Rewind),
}

fn conversation(session: Option<&str>, rows: &[Checkpoint], c: &Checkpoint, agent: Agent, first: Option<i64>) -> Result<Convo, &'static str> {
    const CHANGED: &str = "the agent's conversation has changed since this message (a new session)";
    let Some(session) = session else { return Ok(Convo::Nothing) };
    let (Some(turn), Some(message_id)) = (c.turn, c.write_no) else { return Err("the message this turn started with isn't known") };
    let back = |resume_at, before_turn| Convo::Back(Rewind { turn, message_id, session: session.into(), resume_at, before_turn });
    if first == Some(message_id) {
        return Ok(Convo::Fresh);
    }
    match agent {
        Agent::Acp => Err("an ACP agent can't take its conversation back to before a turn"),
        Agent::Codex => match (&c.session, &c.agent_at) {
            (Some(own), Some(at)) if own == session => Ok(back(None, Some(at.clone()))),
            (Some(own), _) if own != session => Err(CHANGED),
            _ => Err("Codex didn't say which of its turns this was"),
        },
        Agent::Claude => {
            for r in rows.iter().rev().filter(|r| r.kind == What::Turn && r.n < c.n && r.stale < 2) {
                if r.session.as_deref() != Some(session) {
                    return Err(CHANGED);
                }
                if let Some(at) = &r.agent_at {
                    return Ok(back(Some(at.clone()), None));
                }
            }
            Err("the conversation from before this message wasn't recorded (it's from before checkpoints were taken)")
        }
    }
}

fn agent_of(t: &Tx<'_>, task: &Task) -> Res<Agent> {
    let config = task.claude_config_id.as_deref().map(|c| configs::get(t, c)).transpose()?.flatten();
    Ok(config.map_or(Agent::Claude, |c| c.agent))
}

fn label(m: &UserMessage) -> String {
    clip(m.meta.user_text.as_deref().unwrap_or(&m.text).trim(), 300)
}

/// A task's turns, for its Changes tab.
pub async fn turns(app: &App, id: &str) -> Res<Value> {
    let task = app.read(|t| repo::need(t, id))?;
    let Some(top) = top_of(app, &task).await else {
        let why = if task.use_worktree { "the task's worktree isn't set up" } else { "the task works in its project's repository, not a worktree of its own" };
        return Ok(json!({"available": false, "reason": why, "turns": [], "rewind": task.rewind}));
    };
    let g = git(app, &top);
    let refs = g.ok(&["for-each-ref", "--format=%(refname:lstrip=-1)", &ref_prefix(id)]).await.unwrap_or_default();
    let have: HashSet<i64> = refs.lines().filter_map(|l| l.trim().parse().ok()).collect();
    let head = snapshot::head(g).await;
    app.read(|t| {
        let (rows, agent, first) = (list(t, id)?, agent_of(t, &task)?, store::first_user_message(t, id)?);
        let mut messages = BTreeMap::new();
        for no in rows.iter().filter_map(|r| r.write_no) {
            if let Some(m) = readers::user_message(t, id, no)? {
                messages.insert(no, m);
            }
        }
        let turn = |r: &Checkpoint| {
            let before = rows.iter().find(|x| Some(x.n) == r.before_n && have.contains(&x.n));
            let m = r.write_no.and_then(|no| messages.get(&no));
            let not = if task.running {
                Some("the agent is running")
            } else if r.stale > 0 {
                Some("a rewind has gone back to before this turn")
            } else if before.is_none() {
                Some("there's no checkpoint from before this turn")
            } else if r.write_no.is_none() {
                Some("the message this turn started with isn't known")
            } else {
                None
            };
            let rewind = match not {
                Some(why) => json!({"ok": false, "reason": why}),
                None => {
                    let conversation = match conversation(task.session_id.as_deref(), &rows, r, agent, first) {
                        Ok(convo) => json!({"ok": true, "fresh": convo == Convo::Fresh}),
                        Err(why) => json!({"ok": false, "reason": why}),
                    };
                    json!({"ok": true, "conversation": conversation})
                }
            };
            Turn {
                turn: r.turn.unwrap_or(0),
                n: r.n,
                before_n: before.map(|b| b.n),
                run_id: r.run_id.clone(),
                message_id: r.write_no,
                text: m.map(label).unwrap_or_default(),
                auto: m.is_some_and(|m| m.meta.auto),
                review_round: m.and_then(|m| m.meta.review_round).filter(|n| *n >= 0),
                status: r.status,
                stale: r.stale > 0,
                at: r.created_at.clone(),
                head: r.head.clone(),
                before_head: before.and_then(|b| b.head.clone()),
                stats: r.stats.clone(),
                diff: before.is_some() && have.contains(&r.n),
                rewind,
            }
        };
        let turns: Vec<Turn> = rows.iter().filter(|r| r.kind == What::Turn).map(turn).collect();
        Ok(json!({"available": true, "turns": turns, "head": head, "rewind": task.rewind, "agent": agent}))
    })
}

async fn still_there(g: Git<'_>, task: &str, c: &Checkpoint, gone: &str) -> Res<()> {
    if g.commit(&ref_name(task, c.n)).await.as_ref() == Some(&c.sha) { Ok(()) } else { Err(conflict(ConflictReason::ChangedMeanwhile, gone)) }
}

/// What changed between two checkpoints.
pub async fn turn_diff(app: &App, p: &CheckpointsTurnDiffPayload) -> Res<TurnDiff> {
    let id = &p.task_id;
    let (task, rows) = app.read(|t| Ok((repo::need(t, id)?, list(t, id)?)))?;
    let top = top_of(app, &task).await.ok_or_else(|| invalid("task_id", "the task has no worktree"))?;
    let g = git(app, &top);
    let find = |n: i64| rows.iter().find(|r| r.n == n).ok_or_else(|| not_found("checkpoint", &n.to_string()));
    let (from, to) = (find(p.from)?, find(p.to)?);
    for c in [from, to] {
        still_there(g, id, c, &format!("checkpoint {} is gone from the repository", c.n)).await?;
    }
    let work = async {
        let excluded = changed::brought_in(g, from.head.as_deref(), to.head.as_deref(), &to.tree).await?;
        let (stats, excluded) = changed::numstat(g, &from.sha, &to.sha, &excluded).await?;
        let args = ["-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/"];
        let raw = ok(g, &[&args[..], &[&from.sha, &to.sha, "--"]].concat()).await?;
        let patch = changed::without_files(&String::from_utf8_lossy(&raw), &excluded);
        let too_large = patch.len() > MAX_DIFF;
        Ok::<_, String>(TurnDiff { patch: if too_large { String::new() } else { patch }, too_large, stats, excluded })
    };
    work.await.map_err(failed)
}

fn busy(app: &App, task: &Task) -> Res<Option<String>> {
    if task.running {
        return Ok(Some("The agent is running: stop it before rewinding".into()));
    }
    app.read(|t| {
        if repo::review_threads(t, &task.id)?.iter().any(|r| r.running) {
            return Ok(Some("A review of the task is running in its worktree: wait for it or stop it first".into()));
        }
        let lead = if task.lead_id.is_some() { repo::held_by(t, &task.id)? } else { None };
        Ok(lead.map(|l| format!("Its set's lead, {}, is working in its worktree: wait for its run to end or stop it first", l.key)))
    })
}

const UNDER_WAY: [&str; 5] = ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"];

/// Puts a task's files, its branch and its agent's conversation back to before the turn a message started.
pub async fn rewind(app: &App, id: &str, message: i64, with_conversation: bool, with_branch: bool) -> Res<RewindResult> {
    let refused = |why: String| conflict(ConflictReason::ChangedMeanwhile, why);
    app.read(|t| repo::need(t, id))?;
    let _turn = app.lock(Lock::Checkpoints, id).await;
    let task = app.read(|t| repo::need(t, id))?;
    if let Some(why) = busy(app, &task)? {
        return Err(conflict(ConflictReason::AgentRunning, why));
    }
    let top = top_of(app, &task).await.ok_or_else(|| invalid("task_id", "the task has no worktree of its own to rewind"))?;
    let g = git(app, &top);
    let git_dir = text(&ok(g, &["rev-parse", "--absolute-git-dir"]).await.map_err(failed)?);
    if UNDER_WAY.iter().any(|f| Path::new(&git_dir).join(f).exists()) {
        return Err(conflict(ConflictReason::InUse, "A merge, rebase or cherry-pick is in progress in the worktree: finish or abort it first"));
    }
    let (rows, agent, first) = app.read(|t| Ok((list(t, id)?, agent_of(t, &task)?, store::first_user_message(t, id)?)))?;
    let turn = rows
        .iter()
        .find(|r| r.kind == What::Turn && r.write_no == Some(message) && r.stale == 0)
        .ok_or_else(|| invalid("message_id", "there's no checkpoint for this message's turn (or a rewind has gone back past it)"))?;
    let before = rows.iter().find(|r| Some(r.n) == turn.before_n);
    let before = before.ok_or_else(|| refused("there's no checkpoint from before this turn".into()))?;
    still_there(g, id, before, "the checkpoint from before this turn is gone from the repository").await?;
    let convo = if with_conversation {
        let found = conversation(task.session_id.as_deref(), &rows, turn, agent, first);
        found.map_err(|why| refused(format!("Can't take the conversation back: {why}")))?
    } else {
        Convo::Nothing
    };

    let last = app.read(|t| latest(t, id))?;
    let snap = take(g, last.as_ref()).await.map_err(failed)?;
    let about = Checkpoint { kind: What::Rewind, session: task.session_id.clone(), stale: 1, ..Checkpoint::default() };
    let kept = keep(app, id, g, &snap, about).await.map_err(failed)?;
    let kept_ref = ref_name(id, kept.n);

    let moved = match (&before.head, &snap.head) {
        (Some(old), Some(now)) if with_branch && old != now => {
            if !g.is_ancestor(old, now).await {
                let why = "The branch has been rewritten since (a rebase or reset), so it can't be moved back: rewind the files only";
                return Err(refused(why.into()));
            }
            Some((old, now))
        }
        _ => None,
    };
    let put_back = async {
        let done = restore::restore(g, &snap.tree, &before.tree).await?;
        let mut unstage = done.changed.clone();
        if let Some((old, now)) = moved {
            ok(g, &["reset", "-q", "--soft", old]).await?;
            unstage.extend(changed::names(g, old, now).await?.into_iter().filter(|p| !done.hidden.contains(p)));
        }
        restore::unstage(g, &unstage).await?;
        Ok::<_, String>(done)
    };
    let restored =
        put_back.await.map_err(|why| refused(format!("The rewind stopped part way: {why}. The files as they were are kept in {kept_ref} ({}).", kept.sha)))?;

    let level = if convo == Convo::Nothing { 1 } else { 2 };
    let stale = "UPDATE checkpoints SET stale = MAX(stale, ?) WHERE task_id = ? AND n > ? AND n <> ?";
    app.tx(|t| t.run(stale, params![level, id, before.n, kept.n]))?;
    let said = match &convo {
        Convo::Nothing if with_conversation => "the agent had no conversation to take back",
        Convo::Nothing => "the agent's conversation is kept as it is",
        Convo::Fresh => "the next message starts a new conversation",
        Convo::Back(_) => "the agent's next run goes on from before that message",
    };
    let decide = |t: &Task| {
        let mut edit = Edit::of(t);
        match convo {
            Convo::Nothing => return None,
            Convo::Back(to) => put!(edit.rewind = Some(to)),
            Convo::Fresh => {
                put!(edit.session_id = None);
                put!(edit.rewind = None);
                put!(edit.context = None);
            }
        }
        Some(edit)
    };
    let after = tasks::change(app, id, Actor::User, decide).await?;
    let branch = moved.map_or_else(String::new, |(old, now)| format!("; the branch is back at {} (from {})", start_of(old, 8), start_of(now, 8)));
    let mut detail = format!("The files as they were are kept in {kept_ref} ({}).", kept.sha);
    if !restored.skipped.is_empty() {
        detail += "\nLeft as they are (submodules and other repositories, files marked skip-worktree or assume-unchanged, and files or folders the \
             checkpoints don't have, such as ignored ones): ";
        detail += &restored.skipped.join(", ");
    }
    let (n, files) = (turn.turn.unwrap_or(0), |n| plural(n, "file"));
    let text = format!("Rewound to before turn {n}: {} restored, {} removed{branch}; {said}", files(restored.written), files(restored.removed));
    let m = app.tx(|t| {
        threads::notice_with(t, id, "info", &text, &detail)?;
        readers::user_message(t, id, message)
    })?;
    changed_there(app, id)?;
    let count = |n: usize| n.try_into().unwrap_or(i64::MAX);
    Ok(RewindResult {
        message: RewindResultMessage { auto: m.as_ref().is_some_and(|m| m.meta.auto), text: m.map(|m| m.meta.user_text.unwrap_or(m.text)) },
        task: Some(after),
        written: count(restored.written),
        removed: count(restored.removed),
        skipped: restored.skipped,
        branch: moved.map(|(old, now)| RewindResultBranch { from: now.clone(), to: old.clone() }),
        kept: kept_ref,
    })
}

/// Lets the agent's conversation go on as it was, after a rewind.
pub async fn cancel_rewind(app: &App, id: &str) -> Res<Task> {
    let clear = |t: &Task| {
        t.rewind.as_ref()?;
        let mut edit = Edit::of(t);
        put!(edit.rewind = None);
        Some(edit)
    };
    tasks::change(app, id, Actor::User, clear).await
}
