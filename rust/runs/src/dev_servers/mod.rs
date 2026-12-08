//! Dev servers (apps/server/src/runs/DevServers.ts; HA-405, HA-409): the TCP ports the processes a task's agents
//! started listen on, shown on the task (`Task.servers`) with Open and Stop.
//!
//! Every agent run has `HUNTAWAY_TASK_ID` in its environment, and every process it starts inherits it. Every few
//! seconds ([`SCAN_EVERY`]), while any task has a live run, ended one lately ([`AFTER_RUN`]) or has servers listed, the
//! board reads the listening sockets in `/proc/net/tcp` and `tcp6`, finds the processes whose `/proc/<pid>/environ`
//! names one of those tasks, and matches their open sockets (`/proc/<pid>/fd`) to the listening ones. A server that
//! outlives its run is still found, as its environment still names the task: it is listed as `detached`.
//!
//! Stop signals the server's process group (TERM, then KILL [`STOP_GRACE`] later), never the agent's, its shim's or the
//! board's: a server in one of those has just its own process tree signalled. Linux only: elsewhere nothing is found.
//!
//! Once a task is done with no agent left in it, or as it's deleted, what its agents left running is stopped
//! ([`DevServers::stop_left`]).

pub mod proc;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_board::Fail;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{Task, TaskServer};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use tokio::task::JoinHandle;

use crate::dir::RunDir;
use crate::leftovers::{GRACE, Leftovers, signal};
use proc::{
    Listening, SessionProc, command_line, left_running, on_localhost, parse_stat, parse_tcp,
    shells_serve, shown, socket_inode, task_of,
};

/// How often the board looks.
pub const SCAN_EVERY: Duration = Duration::from_secs(4);
/// For how long after a task's run ends the board still looks for servers it left.
pub const AFTER_RUN: Duration = Duration::from_secs(5 * 60);
/// How long a stopped server has after TERM before KILL.
pub const STOP_GRACE: Duration = Duration::from_secs(5);
/// When the board looks again after a stop, to show it gone.
pub const RESCAN_AFTER_STOP: Duration = Duration::from_millis(500);

/// Whether this host can find servers.
pub const SUPPORTED: bool = cfg!(target_os = "linux");

/// The clock in milliseconds (`Clock.currentTimeMillis`): the wall clock, a test's own.
pub type Millis = Arc<dyn Fn() -> i64 + Send + Sync>;

fn read_text(path: &str) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn pids() -> Vec<i32> {
    crate::leftovers::proc_pids()
}

fn stat(pid: i32) -> Option<proc::Stat> {
    parse_stat(&read_text(&format!("/proc/{pid}/stat"))?)
}

/// The listening sockets now, by inode.
fn listening() -> HashMap<String, Listening> {
    let mut all = HashMap::new();
    // In the order the tables list them: a port's first socket is what a scan meets first.
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Some(text) = read_text(file) {
            for l in parse_tcp(&text) {
                all.insert(l.inode.clone(), l);
            }
        }
    }
    all
}

/// The socket inodes a process has open.
fn sockets(pid: i32) -> Vec<String> {
    let dir = format!("/proc/{pid}/fd");
    let Ok(fds) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    fds.filter_map(|e| {
        let link = std::fs::read_link(e.ok()?.path()).ok()?;
        socket_inode(&link.to_string_lossy())
    })
    .collect()
}

/// Whether every background shell the agent `agent` has going listens on a TCP port, as `/proc` says now (HA-409, see
/// [`shells_serve`]): the dev servers the run's input may leave running as it ends the run. False off Linux.
pub fn shells_listen(agent: i32) -> bool {
    if !SUPPORTED || agent <= 1 {
        return false;
    }
    let stats: HashMap<i32, proc::Stat> = pids()
        .into_iter()
        .filter_map(|p| Some((p, stat(p)?)))
        .collect();
    let shells: HashSet<i32> = stats
        .iter()
        .filter(|(pid, st)| st.ppid == agent && st.sid == **pid)
        .map(|(pid, _)| *pid)
        .collect();
    if shells.is_empty() {
        return false;
    }
    let listening: HashSet<String> = listening().into_keys().collect();
    // Only the shells' sessions' processes' sockets are read.
    let procs: Vec<SessionProc> = stats
        .iter()
        .filter(|(_, st)| shells.contains(&st.sid))
        .map(|(pid, st)| SessionProc {
            pid: *pid,
            ppid: st.ppid,
            sid: st.sid,
            sockets: sockets(*pid),
        })
        .collect();
    shells_serve(&procs, &listening, agent)
}

/// Rewrites the task's servers with `f` (given what it lists, None for no change) and publishes the task, in one
/// transaction. Nothing for a task that's gone.
pub fn write_servers(
    db: &Db,
    task: &str,
    f: impl FnOnce(&[TaskServer]) -> Option<Vec<TaskServer>>,
) -> Result<(), Fail> {
    db.tx(|tx| -> Result<(), Fail> {
        let Some(before) = huntaway_board::tasks::repo::get(tx, task)? else {
            return Ok(());
        };
        let Some(list) = f(&before.servers) else {
            return Ok(());
        };
        huntaway_board::tasks::repo::write(
            tx,
            task,
            &TaskColumns {
                servers: Some(list),
                ..TaskColumns::default()
            },
            &huntaway_board::now(),
        )?;
        crate::input::publish_in(tx, task)?;
        Ok(())
    })
}

pub struct DevServers {
    db: Arc<Db>,
    dir: Arc<RunDir>,
    leftovers: Arc<Leftovers>,
    now: Millis,
    /// When each task's last run ended, while the board still looks for what it left.
    ended: Mutex<HashMap<String, i64>>,
    /// Per pid, the task its environment names, read once.
    env_cache: Mutex<HashMap<i32, Option<String>>>,
    /// One scan at a time.
    scanning: tokio::sync::Mutex<()>,
    /// A stop's KILL and rescans, and `stop_left`s, which outlive their calls.
    later: Mutex<Vec<JoinHandle<()>>>,
    me: Weak<DevServers>,
}

impl DevServers {
    pub fn new(db: Arc<Db>, dir: Arc<RunDir>, leftovers: Arc<Leftovers>) -> Arc<DevServers> {
        DevServers::with_clock(
            db,
            dir,
            leftovers,
            Arc::new(|| chrono::Utc::now().timestamp_millis()),
        )
    }

    /// With a clock of the caller's (tests).
    pub fn with_clock(
        db: Arc<Db>,
        dir: Arc<RunDir>,
        leftovers: Arc<Leftovers>,
        now: Millis,
    ) -> Arc<DevServers> {
        Arc::new_cyclic(|me| DevServers {
            db,
            dir,
            leftovers,
            now,
            ended: Mutex::default(),
            env_cache: Mutex::default(),
            scanning: tokio::sync::Mutex::new(()),
            later: Mutex::default(),
            me: me.clone(),
        })
    }

    fn later(&self, work: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut later = self.later.lock().unwrap_or_else(|e| e.into_inner());
        later.retain(|h| !h.is_finished());
        later.push(tokio::spawn(work));
    }

    /// Waits until what stops and rescans left to do is done (tests).
    pub async fn settled(&self) {
        loop {
            let all: Vec<JoinHandle<()>> =
                std::mem::take(&mut *self.later.lock().unwrap_or_else(|e| e.into_inner()));
            if all.is_empty() {
                return;
            }
            for h in all {
                let _ = h.await;
            }
        }
    }

    /// A run of `task` ended: what it left listening is still looked for, for [`AFTER_RUN`].
    pub fn notify_run_ended(&self, task: &str) {
        let at = (self.now)();
        self.ended
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(task.to_owned(), at);
    }

    fn active_runs(&self) -> Vec<crate::Run> {
        self.db
            .read(huntaway_store::rows::run::active)
            .unwrap_or_default()
    }

    /// The pids of the task's live runs' agents and shims, which are never listed or stopped: each run's agent, then its
    /// shim. An ACP run's recorded agent is the board's adapter: the agent itself (`agy acp`, which listens on two ports
    /// of its own) is its child (HE-149).
    fn run_pids(&self, task: &str) -> Vec<i32> {
        let mut out = vec![];
        for run in self.active_runs() {
            if run.task_id != task {
                continue;
            }
            let folder = self.dir.folder(&run.id);
            let (shim, agent) = folder.pids();
            for pid in [agent, shim].into_iter().flatten() {
                if pid > 1 {
                    out.push(pid);
                }
            }
            if let Some(adapter) = agent.filter(|a| *a > 1)
                && folder.is_acp()
            {
                out.extend(
                    pids()
                        .into_iter()
                        .filter(|p| stat(*p).is_some_and(|s| s.ppid == adapter)),
                );
            }
        }
        out
    }

    /// The tasks to look for servers of: those with a live run, one that ended lately, or servers listed.
    fn wanted(&self) -> Vec<String> {
        let mut ids: Vec<String> = vec![];
        let mut add = |id: String| {
            if !ids.contains(&id) {
                ids.push(id);
            }
        };
        for r in self.active_runs() {
            add(r.task_id);
        }
        let cutoff = (self.now)() - AFTER_RUN.as_millis() as i64;
        {
            let mut ended = self.ended.lock().unwrap_or_else(|e| e.into_inner());
            ended.retain(|_, at| *at >= cutoff);
            for id in ended.keys() {
                add(id.clone());
            }
        }
        let listed: Vec<String> = self
            .db
            .read(|c| -> rusqlite::Result<Vec<String>> {
                let mut st = c.prepare_cached(
                    "SELECT id FROM tasks WHERE servers IS NOT NULL AND servers != '[]'",
                )?;
                st.query_map([], |r| r.get(0))?.collect()
            })
            .unwrap_or_default();
        for id in listed {
            add(id);
        }
        ids
    }

    /// The processes whose environment names one of `wanted`, by task.
    fn processes(&self, wanted: &[String]) -> HashMap<String, Vec<i32>> {
        let all = pids();
        let live: HashSet<i32> = all.iter().copied().collect();
        let mut cache = self.env_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|pid, _| live.contains(pid));
        let mut by_task: HashMap<String, Vec<i32>> = HashMap::new();
        for pid in all {
            let task = cache
                .entry(pid)
                .or_insert_with(|| {
                    read_text(&format!("/proc/{pid}/environ")).and_then(|e| task_of(&e))
                })
                .clone();
            if let Some(t) = task
                && wanted.contains(&t)
            {
                by_task.entry(t).or_default().push(pid);
            }
        }
        by_task
    }

    /// Whether `pid` descends from `ancestor`.
    fn descends(pid: i32, ancestor: i32) -> bool {
        let mut p = pid;
        for _ in 0..64 {
            if p <= 1 {
                break;
            }
            if p == ancestor {
                return true;
            }
            match stat(p) {
                Some(s) => p = s.ppid,
                None => return false,
            }
        }
        false
    }

    /// `pid` and its descendants.
    fn tree(pid: i32) -> Vec<i32> {
        let parent: Vec<(i32, i32)> = pids()
            .into_iter()
            .map(|p| (p, stat(p).map(|s| s.ppid).unwrap_or(0)))
            .collect();
        let mut out = vec![pid];
        let mut i = 0;
        while i < out.len() {
            for (p, pp) in &parent {
                if *pp == out[i] && !out.contains(p) {
                    out.push(*p);
                }
            }
            i += 1;
        }
        out
    }

    fn scan_once(&self) {
        let ids = self.wanted();
        if ids.is_empty() {
            return;
        }
        let now = listening();
        let by_task = if now.is_empty() {
            HashMap::new()
        } else {
            self.processes(&ids)
        };
        let since = huntaway_board::now();
        let me = std::process::id() as i32;
        for task in &ids {
            let mut found: Vec<TaskServer> = vec![];
            let own = self.run_pids(task);
            let agent = own.first().copied();
            for &pid in by_task.get(task).map(Vec::as_slice).unwrap_or(&[]) {
                if own.contains(&pid) || pid == me {
                    continue;
                }
                let held: Vec<&Listening> =
                    sockets(pid).iter().filter_map(|i| now.get(i)).collect();
                for l in &held {
                    if found
                        .iter()
                        .any(|f| f.port == l.port && f.pid == i64::from(pid))
                    {
                        continue;
                    }
                    // A port on several addresses: listed on one reached as localhost if it has one (HE-85).
                    let address = held
                        .iter()
                        .find(|h| h.port == l.port && on_localhost(&h.address))
                        .map(|h| h.address.clone())
                        .unwrap_or_else(|| l.address.clone());
                    found.push(TaskServer {
                        port: l.port,
                        address,
                        pid: i64::from(pid),
                        pgid: i64::from(stat(pid).map(|s| s.pgid).unwrap_or(pid)),
                        command: command_line(
                            &read_text(&format!("/proc/{pid}/cmdline")).unwrap_or_default(),
                        ),
                        since: since.clone(),
                        detached: agent.is_none_or(|a| !Self::descends(pid, a)),
                        forwarded: None,
                    });
                }
            }
            if let Err(e) = write_servers(&self.db, task, |before| shown(before, &found)) {
                tracing::warn!(
                    module = "servers",
                    "task {task}: showing its servers: {e:?}"
                );
            }
        }
    }

    /// Look once for the servers of the tasks the board looks at, and show those that changed. One at a time.
    pub async fn scan(&self) {
        if !SUPPORTED {
            return;
        }
        let _one = self.scanning.lock().await;
        self.scan_once();
    }

    /// Stop the task's server on `port`: TERM to its process group (or, if that is the agent's, its shim's or the
    /// board's, to its own process tree), then KILL to what is left after [`STOP_GRACE`]. Fails `Invalid` for a bad
    /// port, `NotFound` for a task that isn't there or a port it does not list, `Conflict` when its process no longer
    /// names the task or no longer listens there. Answers the task (as it was before the stop).
    pub async fn stop(&self, task: &str, port: i64) -> Result<Task, Fail> {
        if port <= 0 || port > 65535 {
            return Err(RpcError::invalid("port", "bad port").into());
        }
        let row = self
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, task))?
            .ok_or_else(|| RpcError::not_found("task", task))?;
        let Some(server) = row.servers.iter().find(|s| s.port == port).cloned() else {
            return Err(RpcError::not_found("server", port.to_string()).into());
        };
        let pid = i32::try_from(server.pid).unwrap_or(0);
        // Still the task's, and still listening there: its pid may be another process's by now.
        let environ = read_text(&format!("/proc/{pid}/environ")).unwrap_or_default();
        let now = listening();
        let holds = sockets(pid)
            .iter()
            .any(|i| now.get(i).is_some_and(|l| l.port == port));
        if pid <= 0 || task_of(&environ).as_deref() != Some(task) || !holds {
            self.scan().await;
            return Err(RpcError::Conflict {
                reason: ConflictReason::ChangedMeanwhile,
                detail: "that server isn't running any more".into(),
            }
            .into());
        }
        let me = std::process::id() as i32;
        let mut own: HashSet<i32> = self.run_pids(task).into_iter().collect();
        own.insert(me);
        let pgid = stat(pid).map(|s| s.pgid).unwrap_or(pid);
        // The groups not to signal: the agent's (its pid leads it), its shim's, the board's own.
        let mut groups: HashSet<i32> = HashSet::from([me]);
        for p in &own {
            groups.insert(stat(*p).map(|s| s.pgid).unwrap_or(*p));
        }
        let targets: Vec<i32> = if pgid > 1 && !groups.contains(&pgid) && !own.contains(&pgid) {
            vec![-pgid]
        } else {
            Self::tree(pid)
                .into_iter()
                .filter(|p| !own.contains(p))
                .collect()
        };
        let which = if targets.first().is_some_and(|t| *t < 0) {
            format!("group {pgid}")
        } else {
            format!(
                "pids {}",
                targets
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        };
        tracing::info!(
            module = "servers",
            "task {task}: stopping its server on port {port} (pid {pid}, {which})"
        );
        for t in &targets {
            signal(*t, libc::SIGTERM);
        }
        let me_arc = self.me.clone();
        self.later(async move {
            tokio::time::sleep(RESCAN_AFTER_STOP).await;
            if let Some(me) = me_arc.upgrade() {
                me.scan().await;
            }
        });
        let me_arc = self.me.clone();
        self.later(async move {
            tokio::time::sleep(STOP_GRACE).await;
            for t in &targets {
                signal(*t, libc::SIGKILL);
            }
            if let Some(me) = me_arc.upgrade() {
                me.scan().await;
            }
        });
        Ok(row)
    }

    async fn stop_left_now(&self, task: &str, why: &str) {
        let Some(all) = self.leftovers.list().await else {
            return;
        };
        // Read afresh, not from the cache: a pid may be another process's since.
        let named: HashMap<i32, Option<String>> = all
            .iter()
            .map(|p| {
                (
                    p.pid,
                    read_text(&format!("/proc/{}/environ", p.pid)).and_then(|e| task_of(&e)),
                )
            })
            .collect();
        let own: HashSet<i32> = self.run_pids(task).into_iter().collect();
        let found = left_running(&all, &named, task, std::process::id() as i32, &own);
        if found.is_empty() {
            return;
        }
        for p in &found {
            let cmd: String = p.cmd.chars().take(300).collect();
            tracing::info!(
                module = "servers",
                "task {task}: {why}; stopping pid {}, which its agent left running: {cmd}",
                p.pid
            );
        }
        self.leftovers.stop(&found, GRACE).await;
        self.scan().await;
    }

    /// In the background, stop every process whose environment names the task (TERM, then KILL), never the board
    /// itself, what it descends from or what it started, nor a live run's agent or shim: once the task is done, or as
    /// it's deleted. `why` is for the log.
    pub fn stop_left(&self, task: &str, why: &str) {
        if !SUPPORTED {
            return;
        }
        let me = self.me.clone();
        let (task, why) = (task.to_owned(), why.to_owned());
        self.later(async move {
            if let Some(me) = me.upgrade() {
                me.stop_left_now(&task, &why).await;
            }
        });
    }

    /// Looks for servers every [`SCAN_EVERY`], from now, as long as the task runs (Linux only: None elsewhere).
    pub fn spawn_scanner(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        if !SUPPORTED {
            return None;
        }
        let me = Arc::downgrade(self);
        Some(tokio::spawn(async move {
            loop {
                match me.upgrade() {
                    Some(s) => s.scan().await,
                    None => return,
                }
                tokio::time::sleep(SCAN_EVERY).await;
            }
        }))
    }
}

impl Drop for DevServers {
    fn drop(&mut self) {
        for h in self
            .later
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            h.abort();
        }
    }
}
