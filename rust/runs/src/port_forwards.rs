//! A task's dev server shared with tailcat (apps/server/src/runs/PortForwards.ts; HE-81, HE-83, HE-84, HE-85), so a
//! client on another machine reaches it as its own localhost: the host runs `tailcat --json serve --key=new <port>`,
//! which prints a new address, and the client runs `tailcat forward <address> <port>`.
//!
//! One share per task and port, made when a client asks and kept while the task lists that server: asking again gives
//! the same address. A new key each time, so an address stops working once its share ends. The address is a secret, so
//! it is never logged.
//!
//! While a share lasts, the task's server says so (`TaskServer.forwarded`, when it started), written as it starts and
//! cleared as it ends (however it ends: tailcat exits, the server goes, the board stops), each as a `task` event;
//! [`PortForwards::reset`] clears what a board that stopped left. tailcat runs under the watchdog
//! ([`huntaway_platform::proc::WATCHDOG`]): when the board goes, so does it.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_platform::keyed_lock::{KeyedLock, LockKey};
use huntaway_platform::lines::TextLines;
use huntaway_platform::proc::{Proc, RunOptions, WATCHDOG};
use huntaway_protocol::contracts::{PortForward, TaskServer};
use huntaway_protocol::errors::RpcError;
use tokio::io::{AsyncReadExt, BufReader};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use crate::dev_servers::proc::{on_localhost, shared_since};
use crate::dev_servers::write_servers;

/// How long tailcat has to print its address.
pub const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a share looks whether its server is still listed.
pub const CHECK_EVERY: Duration = Duration::from_secs(5);
/// How long `tailcat serve --help` and `tailcat version` have to answer.
const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// What stays of tailcat's stderr, for the error when it doesn't start.
const STDERR_KEPT: usize = 2000;

fn unavailable(reason: impl Into<String>) -> RpcError {
    RpcError::Unavailable {
        what: "tailcat".into(),
        reason: reason.into(),
    }
}

/// The address in a line of `tailcat --json serve`'s stdout (`{"listenAddr":"tc…"}`), or None.
pub fn listen_address_of(line: &str) -> Option<String> {
    let v: serde_json::Value = huntaway_store::json_text::from_str(line.trim()).ok()?;
    let a = v.as_object()?.get("listenAddr")?.as_str()?;
    let rest = a.strip_prefix("tc")?;
    (!rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then(|| a.to_owned())
}

/// Why tailcat didn't start, from its exit code and the end of its stderr.
pub fn why_not_started(code: Option<i32>, stderr: &str, bin: &str) -> String {
    if code == Some(127) {
        return format!(
            "tailcat isn't installed on this host (looked for {bin}): see https://tailscale.com/tailcat"
        );
    }
    let last = stderr
        .split('\n')
        .map(|l| l.strip_prefix('#').map(str::trim_start).unwrap_or(l).trim())
        .rfind(|l| !l.is_empty())
        .unwrap_or("");
    if last.is_empty() {
        let with = code
            .map(|c| format!(" with exit code {c}"))
            .unwrap_or_default();
        format!("tailcat stopped{with} before it printed an address")
    } else {
        format!("tailcat: {last}")
    }
}

/// What `tailcat serve` is given for a server on `port` that the task lists on `address`: the port, proxied to
/// localhost, when it's reached as localhost; else (HE-85) a mapping, `port:address:port`, IPv6 in brackets.
pub fn serve_target(port: i64, address: &str) -> String {
    if on_localhost(address) {
        port.to_string()
    } else if address.contains(':') {
        format!("{port}:[{address}]:{port}")
    } else {
        format!("{port}:{address}:{port}")
    }
}

/// Whether `tailcat serve --help` tells of port mappings (after v0.7.0).
pub fn has_mappings(help: &str) -> bool {
    let lower = help.to_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(at) = lower[from..].find("port mapping") {
        let start = from + at;
        let mut end = start + "port mapping".len();
        if bytes.get(end) == Some(&b's') {
            end += 1;
        }
        let word = |b: Option<&u8>| b.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
        let before = start.checked_sub(1).and_then(|i| bytes.get(i));
        if !word(before) && !word(bytes.get(end)) {
            return true;
        }
        from = start + 1;
    }
    false
}

/// The server shown shared since `since`.
fn marked(since: &str) -> impl Fn(&TaskServer) -> TaskServer + '_ {
    move |s| {
        if s.forwarded.as_deref() == Some(since) {
            s.clone()
        } else {
            shared_since(s, Some(since))
        }
    }
}

/// The server shown not shared, if it was shown shared since `since` (any share, with None).
fn unmarked(since: Option<&str>) -> impl Fn(&TaskServer) -> TaskServer + '_ {
    move |s| match (&s.forwarded, since) {
        (None, _) => s.clone(),
        (Some(f), Some(since)) if f != since => s.clone(),
        _ => shared_since(s, None),
    }
}

/// Rewrites the task's servers on `port` (every port, for None) with `f`, and shows the task if that changed it.
fn rewrite(db: &Db, task: &str, port: Option<i64>, f: impl Fn(&TaskServer) -> TaskServer) {
    let done = write_servers(db, task, |servers| {
        let after: Vec<TaskServer> = servers
            .iter()
            .map(|s| {
                if port.is_none_or(|p| s.port == p) {
                    f(s)
                } else {
                    s.clone()
                }
            })
            .collect();
        (after.as_slice() != servers).then_some(after)
    });
    if let Err(e) = done {
        tracing::warn!(
            module = "servers",
            "task {task}: showing its servers: {e:?}"
        );
    }
}

struct Inner {
    db: Arc<Db>,
    tailcat: String,
    env: Vec<(String, Option<String>)>,
    check_every: Duration,
    /// The shares that printed their address, by `task:port`.
    shared: Mutex<HashMap<String, PortForward>>,
    /// Each share's task (its tailcat), by `task:port`, with its generation.
    shares: Mutex<HashMap<String, (u64, AbortHandle)>>,
    next: Mutex<u64>,
}

/// What a share undoes as it ends, however it ends (its task returned or aborted): it's gone from `shared`, and the
/// task no longer shows it shared.
struct Ended {
    inner: Weak<Inner>,
    key: String,
    task: String,
    port: i64,
    since: Option<String>,
    generation: u64,
}

impl Drop for Ended {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let mut shared = inner.shared.lock().unwrap_or_else(|e| e.into_inner());
        // A later share of the key keeps its own.
        if self.since.is_some()
            && shared.get(&self.key).and_then(|f| f.since.as_deref()) == self.since.as_deref()
        {
            shared.remove(&self.key);
        }
        drop(shared);
        let mut shares = inner.shares.lock().unwrap_or_else(|e| e.into_inner());
        if shares
            .get(&self.key)
            .is_some_and(|(g, _)| *g == self.generation)
        {
            shares.remove(&self.key);
        }
        drop(shares);
        if let Some(since) = &self.since {
            rewrite(
                &inner.db,
                &self.task,
                Some(self.port),
                unmarked(Some(since)),
            );
        }
    }
}

pub struct PortForwards {
    inner: Arc<Inner>,
    locks: KeyedLock,
    proc: Proc,
}

impl PortForwards {
    /// `tailcat` is the program (`ServerConfig::tailcat_bin`, `HUNTAWAY_TAILCAT`); `env` what it's started with over the
    /// server's environment (`ServerConfig::agent_env`).
    pub fn new(
        db: Arc<Db>,
        tailcat: String,
        env: Vec<(String, Option<String>)>,
        locks: KeyedLock,
    ) -> PortForwards {
        PortForwards::with_check_every(db, tailcat, env, locks, CHECK_EVERY)
    }

    /// With another [`CHECK_EVERY`] (tests).
    pub fn with_check_every(
        db: Arc<Db>,
        tailcat: String,
        env: Vec<(String, Option<String>)>,
        locks: KeyedLock,
        check_every: Duration,
    ) -> PortForwards {
        PortForwards {
            inner: Arc::new(Inner {
                db,
                tailcat,
                env,
                check_every,
                shared: Mutex::default(),
                shares: Mutex::default(),
                next: Mutex::new(0),
            }),
            locks,
            proc: Proc::new(),
        }
    }

    /// Runs `tailcat <args>` to its end and gives its stdout, or why it couldn't.
    async fn ask(&self, args: &[&str]) -> Result<String, RpcError> {
        match self
            .proc
            .run(
                &self.inner.tailcat,
                args,
                RunOptions {
                    timeout: Some(ASK_TIMEOUT),
                    env: self.inner.env.clone(),
                    ..RunOptions::default()
                },
            )
            .await
        {
            Ok(r) => Ok(r.stdout),
            Err(e) if e.reason.contains("No such file or directory") => Err(unavailable(
                why_not_started(Some(127), "", &self.inner.tailcat),
            )),
            Err(e) => Err(unavailable(format!(
                "tailcat {}: {}",
                args.join(" "),
                e.reason
            ))),
        }
    }

    /// The target `tailcat serve` can proxy to a server on `port` listed on `address` (HE-85).
    async fn target_of(&self, port: i64, address: &str) -> Result<String, RpcError> {
        let target = serve_target(port, address);
        if target == port.to_string() || has_mappings(&self.ask(&["serve", "--help"]).await?) {
            return Ok(target);
        }
        let version = self
            .ask(&["version"])
            .await
            .unwrap_or_default()
            .trim()
            .to_owned();
        let which = if version.is_empty() {
            "here".to_owned()
        } else {
            version
        };
        Err(unavailable(format!(
            "listens only on {address}; tailcat {which} can only share servers on localhost"
        )))
    }

    /// Share the task's server on `port` (one it lists) with tailcat, or give the share it has. Fails `Invalid` for a
    /// bad port, `NotFound` for a task that isn't there or a port it doesn't list, `Unavailable` when tailcat isn't
    /// there or doesn't start, or can't reach the server.
    pub async fn forward(&self, task: &str, port: i64) -> Result<PortForward, Fail> {
        if port <= 0 || port > 65535 {
            return Err(RpcError::invalid("port", "bad port").into());
        }
        let row = self
            .inner
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, task))?
            .ok_or_else(|| RpcError::not_found("task", task))?;
        let Some(server) = row.servers.iter().find(|s| s.port == port).cloned() else {
            return Err(RpcError::not_found("server", port.to_string()).into());
        };
        let key = format!("{task}:{port}");
        // One start per share at a time; another port's or task's doesn't wait for it (HE-84).
        let _held = self.locks.lock(LockKey::Forward(key.clone())).await;
        let have = self
            .inner
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        if let Some(have) = have {
            if let Some(since) = &have.since {
                rewrite(&self.inner.db, task, Some(port), marked(since));
            }
            return Ok(have);
        }
        let target = self.target_of(port, &server.address).await?;
        let (ready, made) = oneshot::channel();
        let generation = {
            let mut next = self.inner.next.lock().unwrap_or_else(|e| e.into_inner());
            *next += 1;
            *next
        };
        let share = tokio::spawn(share(
            self.inner.clone(),
            task.to_owned(),
            port,
            target,
            key.clone(),
            generation,
            ready,
        ));
        if let Some((_, old)) = self
            .inner
            .shares
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone(), (generation, share.abort_handle()))
        {
            old.abort();
        }
        match tokio::time::timeout(START_TIMEOUT, made).await {
            Ok(Ok(r)) => r.map_err(Fail::from),
            Ok(Err(_)) => Err(unavailable("tailcat stopped").into()),
            Err(_) => {
                share.abort();
                Err(unavailable("tailcat didn't print an address in time").into())
            }
        }
    }

    /// As the board starts: no server is shown shared, as the shares ended with the board that made them.
    pub fn reset(&self) -> Result<(), Fail> {
        let ids: Vec<String> = self.inner.db.read(|c| -> rusqlite::Result<Vec<String>> {
            let mut st =
                c.prepare_cached("SELECT id FROM tasks WHERE servers LIKE '%\"forwarded\"%'")?;
            st.query_map([], |r| r.get(0))?.collect()
        })?;
        for id in ids {
            rewrite(&self.inner.db, &id, None, unmarked(None));
        }
        Ok(())
    }

    /// Ends every share (the board stops).
    pub fn shutdown(&self) {
        for (_, (_, h)) in self
            .inner
            .shares
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
        {
            h.abort();
        }
    }
}

impl Drop for PortForwards {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Whether the task still lists a server on `port`.
fn listed(db: &Db, task: &str, port: i64) -> bool {
    db.read(|c| huntaway_board::tasks::repo::get(c, task))
        .ok()
        .flatten()
        .is_some_and(|t| t.servers.iter().any(|s| s.port == port))
}

/// tailcat's share of `port` (proxied to `target`) until it stops or the task no longer lists the server; `ready`
/// gets its address, or why there is none.
async fn share(
    inner: Arc<Inner>,
    task: String,
    port: i64,
    target: String,
    key: String,
    generation: u64,
    ready: oneshot::Sender<Result<PortForward, RpcError>>,
) {
    let mut ended = Ended {
        inner: Arc::downgrade(&inner),
        key: key.clone(),
        task: task.clone(),
        port,
        since: None,
        generation,
    };
    let mut cmd = tokio::process::Command::new("bash");
    cmd.args([
        "-c",
        WATCHDOG,
        "huntaway-tailcat",
        &inner.tailcat,
        "--json",
        "serve",
        "--key=new",
        &target,
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .process_group(0)
    .kill_on_drop(true);
    for (k, v) in &inner.env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(unavailable(format!("couldn't start tailcat: {e}"))));
            return;
        }
    };
    // Held open while the share lasts: the watchdog kills tailcat's group once it closes.
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let reading = tokio::spawn(async move {
        let mut kept = String::new();
        if let Some(mut s) = stderr {
            let mut buf = vec![0u8; 4096];
            while let Ok(n) = s.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                kept.push_str(&String::from_utf8_lossy(&buf[..n]));
                let count = kept.chars().count();
                if count > STDERR_KEPT {
                    kept = kept.chars().skip(count - STDERR_KEPT).collect();
                }
            }
        }
        kept
    });
    let mut lines = stdout.map(|s| TextLines::new(BufReader::new(s)));
    // Its address, or its exit before it printed one: the watchdog holds its stdout open after it exits, so the exit is
    // watched for too.
    let find = async {
        if let Some(lines) = &mut lines {
            while let Some(line) = lines.next().await {
                if let Some(a) = listen_address_of(&line) {
                    return Some(a);
                }
            }
        }
        None
    };
    let (address, exit) = tokio::select! {
        a = find => (a, None),
        status = child.wait() => (None, Some(status.ok().and_then(|s| s.code()))),
    };
    let Some(address) = address else {
        let code = match exit {
            Some(code) => code,
            None => child.wait().await.ok().and_then(|s| s.code()),
        };
        // The watchdog goes with its group, and the last of tailcat's stderr, which has its reason, is read to its end
        // (HE-84: it may come after the exit is seen).
        drop(stdin);
        let stderr = reading.await.unwrap_or_default();
        tracing::warn!(
            module = "servers",
            "task {task}: sharing port {port} with tailcat: it didn't start"
        );
        let _ = ready.send(Err(unavailable(why_not_started(
            code,
            &stderr,
            &inner.tailcat,
        ))));
        return;
    };
    let since = huntaway_board::now();
    let made = PortForward {
        address,
        port,
        since: Some(since.clone()),
    };
    inner
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.clone(), made.clone());
    ended.since = Some(since.clone());
    rewrite(&inner.db, &task, Some(port), marked(&since));
    let _ = ready.send(Ok(made));
    tracing::info!(
        module = "servers",
        "task {task}: sharing its server on port {port} with tailcat"
    );
    let check_every = inner.check_every;
    let db = inner.db.clone();
    let gone = async {
        loop {
            tokio::time::sleep(check_every).await;
            if !listed(&db, &task, port) {
                return "its server is gone".to_owned();
            }
            // Listed again after a scan that missed it (and wrote it without `forwarded`): shown shared again.
            rewrite(&db, &task, Some(port), marked(&since));
        }
    };
    // stdout is still read, so tailcat never blocks writing it.
    let drain = async {
        if let Some(lines) = &mut lines {
            while lines.next().await.is_some() {}
        }
        std::future::pending::<()>().await
    };
    let exited = async {
        match child.wait().await {
            Ok(s) => format!(
                "tailcat exited with {}",
                s.code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "a signal".into())
            ),
            Err(_) => "tailcat ended".to_owned(),
        }
    };
    let why = tokio::select! {
        w = gone => w,
        w = exited => w,
        () = drain => unreachable!(),
    };
    reading.abort();
    drop(inner);
    tracing::info!(
        module = "servers",
        "task {task}: no longer sharing port {port}: {why}"
    );
    // `ended` (dropped here) forgets the share and shows it ended; the child, dropped, is killed with its group.
}
