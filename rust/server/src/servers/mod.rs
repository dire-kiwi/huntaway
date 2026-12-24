//! Dev servers: what the tasks' agents start and leave running for the user to look at. They are found as Linux tells
//! of them, by which processes listen and the task in their environment.

pub mod forward;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use crate::app::App;
use crate::contract::types::{ConflictReason, Task, TaskServer};
use crate::error::{Error, Res, conflict, invalid, not_found};
use crate::platform::lock::held;
use crate::platform::proc::{signal, signal_group};
use crate::platform::row::Rows;
use crate::platform::text::{clip, head};
use crate::platform::time;
use crate::runs::listen::{self, Listening, SUPPORTED};
use crate::runs::run;
use crate::tasks::leftovers::{self, Process};
use crate::tasks::repo::{self, Edit, put};
use crate::{info, warn};

const EVERY: Duration = Duration::from_secs(4);
/// How long after its run a task's servers are still looked for, unless it has one.
const AFTER_RUN: Duration = Duration::from_secs(5 * 60);
const GRACE: Duration = Duration::from_secs(5);
const SOON: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct State {
    ended: Mutex<HashMap<String, Instant>>,
    /// The task each process names in its environment, which doesn't change.
    named: Mutex<HashMap<u32, Option<String>>>,
    scanning: tokio::sync::Mutex<()>,
    forwards: forward::State,
}

fn task_of(environ: &str) -> Option<String> {
    environ.split('\0').find_map(|v| v.strip_prefix("HUNTAWAY_TASK_ID=")).filter(|t| !t.is_empty()).map(str::to_owned)
}
fn named_by(pid: u32) -> Option<String> {
    task_of(&String::from_utf8_lossy(&fs::read(format!("/proc/{pid}/environ")).ok()?))
}
fn command_of(pid: u32) -> String {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    clip(&String::from_utf8_lossy(&raw).split('\0').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "), 200)
}
pub fn on_localhost(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "0.0.0.0" | "::")
}

/// The processes there are, as a tree.
struct Tree(HashMap<u32, listen::Proc>);
impl Tree {
    fn read() -> Self {
        Self(listen::processes().into_iter().map(|p| (p.pid, p)).collect())
    }
    fn group(&self, pid: u32) -> u32 {
        self.0.get(&pid).map_or(pid, |p| p.group)
    }
    fn is_under(&self, pid: u32, above: u32) -> bool {
        let up = std::iter::successors(Some(pid), |p| self.0.get(p).map(|p| p.parent).filter(|p| *p > 1));
        up.take(64).any(|p| p == above)
    }
    fn under(&self, pid: u32) -> Vec<u32> {
        let mut out = vec![pid];
        let mut at = 0;
        while let Some(of) = out.get(at).copied() {
            let more: Vec<u32> = self.0.values().filter(|p| p.parent == of && !out.contains(&p.pid)).map(|p| p.pid).collect();
            out.extend(more);
            at += 1;
        }
        out
    }
}

/// A task's runs' own processes, the first the agent's when it is there.
fn own_pids(app: &App, tree: &Tree, task: &str) -> Res<(Option<u32>, HashSet<u32>)> {
    let (mut agent, mut out) = (None, HashSet::new());
    for run in app.read(|t| run::active(t))?.iter().filter(|r| r.task_id == task) {
        let dir = app.run_dir(&run.id);
        let pid = dir.agent_pid();
        agent = agent.or(pid).or(dir.shim_pid());
        out.extend(pid.into_iter().chain(dir.shim_pid()));
        // The agent of an adapter is the program below it.
        if let Some(pid) = pid.filter(|_| dir.is_acp()) {
            out.extend(tree.0.values().filter(|p| p.parent == pid).map(|p| p.pid));
        }
    }
    Ok((agent, out))
}

/// The tasks whose servers are looked for.
fn wanted(app: &App) -> Res<HashSet<String>> {
    let mut ids: HashSet<String> = app.read(|t| {
        let listed: Vec<String> = t.list("SELECT id FROM tasks WHERE servers IS NOT NULL AND servers != '[]'", [])?;
        Ok(run::active(t)?.into_iter().map(|r| r.task_id).chain(listed).collect())
    })?;
    let mut ended = held(&app.servers.ended);
    ended.retain(|_, at| at.elapsed() < AFTER_RUN);
    ids.extend(ended.keys().cloned());
    Ok(ids)
}

/// What to show of the servers found, when it isn't what is shown already.
fn shown(before: &[TaskServer], found: &[TaskServer]) -> Option<Vec<TaskServer>> {
    let mut list: Vec<TaskServer> = vec![];
    for f in found {
        let is_best = found.iter().find(|g| g.port == f.port && on_localhost(&g.address)).or_else(|| found.iter().find(|g| g.port == f.port));
        if !is_best.is_some_and(|g| std::ptr::eq(g, f)) {
            continue;
        }
        let since = before.iter().find(|b| b.port == f.port && b.pid == f.pid).map_or(&f.since, |b| &b.since).clone();
        let forwarded = before.iter().find(|b| b.port == f.port).and_then(|b| b.forwarded.clone());
        list.push(TaskServer { since, forwarded, ..f.clone() });
    }
    list.sort_by_key(|s| s.port);
    (list != before).then_some(list)
}
/// Changes what is shown of a task's servers.
fn show(app: &App, task: &str, change: impl FnOnce(&[TaskServer]) -> Option<Vec<TaskServer>>) -> Res<()> {
    app.tx(|t| {
        let Some(before) = repo::get(t, task)? else { return Ok(()) };
        let Some(servers) = change(&before.servers) else { return Ok(()) };
        let mut edit = Edit::of(&before);
        put!(edit.servers = servers);
        repo::write(t, task, &edit, &time::now())?;
        repo::told(t, &repo::need(t, task)?);
        Ok(())
    })
}

fn found_of(app: &App, task: &str, pids: &[u32], open: &HashMap<String, Listening>, tree: &Tree, since: &str) -> Res<Vec<TaskServer>> {
    let (agent, own) = own_pids(app, tree, task)?;
    let mut found: Vec<TaskServer> = vec![];
    for pid in pids.iter().copied().filter(|p| !own.contains(p) && *p != std::process::id()) {
        let holds: Vec<&Listening> = listen::sockets(pid).iter().filter_map(|s| open.get(s)).collect();
        for l in &holds {
            if found.iter().any(|f| f.port == i64::from(l.port) && f.pid == i64::from(pid)) {
                continue;
            }
            let address = holds.iter().find(|h| h.port == l.port && on_localhost(&h.address)).unwrap_or(l).address.clone();
            found.push(TaskServer {
                port: l.port.into(),
                address,
                pid: pid.into(),
                pgid: tree.group(pid).into(),
                command: command_of(pid),
                since: since.into(),
                detached: !agent.is_some_and(|a| tree.is_under(pid, a)),
                forwarded: None,
            });
        }
    }
    Ok(found)
}
fn look(app: &App) -> Res<()> {
    let ids = wanted(app)?;
    if ids.is_empty() {
        return Ok(());
    }
    let open: HashMap<String, Listening> = listen::listening().into_iter().map(|l| (l.inode.clone(), l)).collect();
    let (tree, now) = (Tree::read(), time::now());
    let mut by_task: HashMap<String, Vec<u32>> = HashMap::new();
    if !open.is_empty() {
        let mut named = held(&app.servers.named);
        named.retain(|pid, _| tree.0.contains_key(pid));
        let mut pids: Vec<u32> = tree.0.keys().copied().collect();
        pids.sort_unstable();
        for pid in pids {
            if let Some(task) = named.entry(pid).or_insert_with(|| named_by(pid)).as_ref().filter(|t| ids.contains(*t)) {
                by_task.entry(task.clone()).or_default().push(pid);
            }
        }
    }
    for task in ids {
        let pids = by_task.get(&task).map(Vec::as_slice).unwrap_or_default();
        let found = found_of(app, &task, pids, &open, &tree, &now)?;
        show(app, &task, |before| shown(before, &found))?;
    }
    Ok(())
}
/// Looks at which servers the tasks have now.
pub async fn scan(app: &App) -> Res<()> {
    if !SUPPORTED {
        return Ok(());
    }
    let _one = app.servers.scanning.lock().await;
    let own = app.clone();
    tokio::task::spawn_blocking(move || look(&own)).await.map_err(|e| Error::Defect(e.to_string()))?
}
async fn scan_logged(app: &App) {
    if let Err(e) = scan(app).await {
        warn!("servers", "looking for tasks' servers: {e}");
    }
}
pub async fn scanning(app: App) -> Res<()> {
    forward::reset(&app)?;
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while SUPPORTED {
        every.tick().await;
        scan_logged(&app).await;
    }
    Ok(())
}

pub fn run_ended(app: &App, task: &str) {
    held(&app.servers.ended).insert(task.to_owned(), Instant::now());
}

/// The task's server on a port, as it is shown.
fn server(app: &App, task: &str, port: i64) -> Res<(Task, TaskServer)> {
    if !(1..=65535).contains(&port) {
        return Err(invalid("port", "bad port"));
    }
    let task = app.read(|t| repo::need(t, task))?;
    let server = task.servers.iter().find(|s| s.port == port).cloned().ok_or_else(|| not_found("server", &port.to_string()))?;
    Ok((task, server))
}
/// Stops a server of a task's, with what it runs in, but never the agent.
pub async fn stop(app: &App, id: &str, port: i64) -> Res<Task> {
    let (task, server) = server(app, id, port)?;
    let pid = u32::try_from(server.pid).unwrap_or_default();
    let open = listen::listening();
    let holds = listen::sockets(pid).iter().any(|s| open.iter().any(|l| l.inode == *s && i64::from(l.port) == port));
    if named_by(pid).as_deref() != Some(id) || !holds {
        scan(app).await?;
        return Err(conflict(ConflictReason::ChangedMeanwhile, "that server isn't running any more"));
    }
    let tree = Tree::read();
    let (_, mut own) = own_pids(app, &tree, id)?;
    own.insert(std::process::id());
    let group = tree.group(pid);
    let alone = group > 1 && !own.contains(&group) && !own.iter().any(|p| tree.group(*p) == group);
    let pids: Vec<u32> = if alone { vec![] } else { tree.under(pid).into_iter().filter(|p| !own.contains(p)).collect() };
    info!("servers", "task {id}: stopping its server on port {port} (pid {pid}, {})", if alone { format!("group {group}") } else { format!("pids {pids:?}") });
    let send = move |sig: i32| {
        if alone {
            signal_group(group, sig);
        }
        for pid in &pids {
            signal(*pid, sig);
        }
    };
    send(libc::SIGTERM);
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(SOON).await;
        scan_logged(&app).await;
        tokio::time::sleep(GRACE.saturating_sub(SOON)).await;
        send(libc::SIGKILL);
        scan_logged(&app).await;
    });
    Ok(task)
}

/// What a task's agents left running: never the board or another's server or supervisor, nor what is under one.
fn left_running<'a>(all: &'a [Process], named: &HashMap<u32, Option<String>>, task: &str, me: u32, own: &HashSet<u32>) -> Vec<&'a Process> {
    let by_pid: HashMap<u32, &Process> = all.iter().map(|p| (p.pid, p)).collect();
    let up = |pid: u32| std::iter::successors(Some(pid), |p| by_pid.get(p).map(|p| p.parent).filter(|p| *p > 1)).take(64);
    let above: HashSet<u32> = up(me).collect();
    let is_guarded = |pid: u32| pid == me || by_pid.get(&pid).is_some_and(|p| p.is_a_boards());
    let is_left = |p: &&Process| {
        named.get(&p.pid).is_some_and(|t| t.as_deref() == Some(task)) && !above.contains(&p.pid) && !own.contains(&p.pid) && !up(p.pid).any(is_guarded)
    };
    all.iter().filter(is_left).collect()
}
async fn stop_all_left(app: &App, task: &str, why: &str) -> Res<()> {
    let all = leftovers::list().await.map_err(Error::Defect)?;
    let named = all.iter().map(|p| (p.pid, named_by(p.pid))).collect();
    let (_, own) = own_pids(app, &Tree::read(), task)?;
    let found = left_running(&all, &named, task, std::process::id(), &own);
    if found.is_empty() {
        return Ok(());
    }
    for p in &found {
        info!("servers", "task {task}: {why}; stopping pid {}, which its agent left running: {}", p.pid, head(&p.cmd, 300));
    }
    leftovers::stop(found).await;
    scan(app).await
}
/// Stops what a task left running, on its own, as nothing waits for it.
pub fn stop_left(app: &App, task: &str, why: &'static str) {
    if !SUPPORTED {
        return;
    }
    let (app, task) = (app.clone(), task.to_owned());
    tokio::spawn(async move {
        if let Err(e) = stop_all_left(&app, &task, why).await {
            warn!("servers", "task {task}: stopping what its agents left running: {e}");
        }
    });
}

#[cfg(test)]
mod tests;
