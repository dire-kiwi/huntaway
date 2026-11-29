//! `Terminals` (apps/server/src/terminal/Terminals.ts): each task can have a tmux session in its working directory,
//! and one per terminal tool (a TUI program in the host's settings) run in the same directory. The sessions live on
//! this data folder's own tmux server ([`super::tmux`]), so they keep running when the browser disconnects or this
//! server restarts, and a TypeScript host on the same folder finds them. A socket attaches `tmux attach-session` in a
//! pty ([`super::pty`]) and relays it ([`super::relay`]).
//!
//! Tool sessions last as long as a board has them open: the board renews a lease on each while it is open (and an
//! attached socket renews it with each ping), and sessions that nobody is attached to and whose lease ran out are ended
//! by the reaper. The reaper also ends the sessions of tasks that are gone.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use huntaway_platform::db::Db;
use huntaway_platform::proc::{Proc, ProcFailed, ProcResult, RunOptions};
use huntaway_protocol::contracts::TerminalTool;
use huntaway_protocol::rpc::terminal::TerminalStatus;
use huntaway_store::rows::json::Status;
use huntaway_store::rows::settings::host_settings;
use huntaway_store::rows::task::{self, TaskRow};
use tokio::sync::{OnceCell, mpsc};

use super::places::Places;
use super::pty::{self, PtyProcess};
use super::relay::{Incoming, Outgoing, READY, RelayEnd, relay};
use super::tmux::{
    TOOL_WRAPPER, parse_session, parse_sessions, server_args, session_name, socket_path,
    socket_problem, target, tmux_env,
};

/// How long a tool session nobody is attached to outlives the board's last keepalive.
pub const TOOL_LEASE: Duration = Duration::from_millis(90_000);
pub const REAP_EVERY: Duration = Duration::from_secs(30);
/// How long a ticket opens the terminal's socket.
pub const TICKET_FOR: Duration = Duration::from_millis(60_000);

/// Why a terminal call didn't happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalError {
    TaskNotFound(String),
    /// No terminal tool with this id in the host's settings.
    ToolNotFound(String),
    /// The host can't have terminals: no tmux, or a data folder whose path is too long for tmux's socket.
    Unavailable(String),
    /// A socket's ticket that was never given, was used already, or expired.
    TicketInvalid,
    /// The database couldn't be read.
    Defect(String),
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the terminals run: tmux commands to their end (`Proc`), and `tmux attach-session` in a pty (`Pty`). A test
/// records them.
pub trait Commands: Send + Sync {
    fn run<'a>(
        &'a self,
        command: &'a str,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        timeout: Duration,
    ) -> BoxFut<'a, Result<ProcResult, ProcFailed>>;

    fn spawn(
        &self,
        command: &str,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        cols: u16,
        rows: u16,
    ) -> std::io::Result<PtyProcess>;
}

/// The machine's: [`Proc`] and [`pty::spawn`].
pub struct RealCommands;

impl Commands for RealCommands {
    fn run<'a>(
        &'a self,
        command: &'a str,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        timeout: Duration,
    ) -> BoxFut<'a, Result<ProcResult, ProcFailed>> {
        Box::pin(async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            Proc::new()
                .run(
                    command,
                    &args,
                    RunOptions {
                        timeout: Some(timeout),
                        env,
                        ..Default::default()
                    },
                )
                .await
        })
    }

    fn spawn(
        &self,
        command: &str,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        cols: u16,
        rows: u16,
    ) -> std::io::Result<PtyProcess> {
        pty::spawn(command, &args, &env, cols, rows)
    }
}

/// The time leases and tickets are measured on: since some start, moved by hand in tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

/// The machine's monotonic clock.
pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// What a ticket opens: a task's shell, or one of its tools.
#[derive(Debug, Clone)]
struct Ticket {
    task: String,
    tool: Option<TerminalTool>,
    expires: Duration,
}

/// The terminal's size, from the socket's query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

pub struct Terminals {
    db: Arc<Db>,
    places: Arc<dyn Places>,
    commands: Arc<dyn Commands>,
    clock: Arc<dyn Clock>,
    socket: PathBuf,
    env: Vec<(String, Option<String>)>,
    /// When a board last kept each tool session, by session name.
    leases: Mutex<HashMap<String, Duration>>,
    tickets: Mutex<HashMap<String, Ticket>>,
    /// Whether tmux is installed, asked once.
    installed: OnceCell<bool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn nonempty(tool: Option<&str>) -> Option<&str> {
    tool.filter(|t| !t.is_empty())
}

impl Terminals {
    /// The terminals of the data folder `data_dir`; `agent_env` is `ServerConfig::agent_env` (what tmux's environment
    /// takes out of the server's).
    pub fn new(
        db: Arc<Db>,
        data_dir: &Path,
        agent_env: Vec<(String, Option<String>)>,
        places: Arc<dyn Places>,
        commands: Arc<dyn Commands>,
        clock: Arc<dyn Clock>,
    ) -> Arc<Terminals> {
        Arc::new(Terminals {
            db,
            places,
            commands,
            clock,
            socket: socket_path(data_dir),
            env: tmux_env(agent_env),
            leases: Mutex::default(),
            tickets: Mutex::default(),
            installed: OnceCell::new(),
        })
    }

    /// This data folder's tmux server's socket.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    async fn tmux(&self, args: &[&str]) -> Result<ProcResult, ProcFailed> {
        let all = server_args(&self.socket)
            .into_iter()
            .chain(args.iter().map(|a| (*a).to_owned()))
            .collect();
        self.commands
            .run("tmux", all, self.env.clone(), Duration::from_secs(30))
            .await
    }

    /// Why this host can't have terminals, or None.
    pub async fn unavailable(&self) -> Option<String> {
        if let Some(problem) = socket_problem(&self.socket) {
            return Some(problem);
        }
        let installed = *self
            .installed
            .get_or_init(|| async {
                self.commands
                    .run(
                        "tmux",
                        vec!["-V".into()],
                        self.env.clone(),
                        Duration::from_secs(10),
                    )
                    .await
                    .is_ok_and(|o| o.code == 0)
            })
            .await;
        (!installed).then(|| "tmux is not installed on this host".to_owned())
    }

    fn set_lease(&self, name: &str, at: Option<Duration>) {
        let mut leases = lock(&self.leases);
        match at {
            None => leases.remove(name),
            Some(at) => leases.insert(name.to_owned(), at),
        };
    }

    fn touch(&self, name: &str) {
        self.set_lease(name, Some(self.clock.now()));
    }

    fn load(&self, id: &str) -> Result<TaskRow, TerminalError> {
        self.db
            .read(|c| task::get(c, id))
            .map_err(|e| TerminalError::Defect(e.to_string()))?
            .ok_or_else(|| TerminalError::TaskNotFound(id.to_owned()))
    }

    fn find_tool(&self, id: Option<&str>) -> Result<Option<TerminalTool>, TerminalError> {
        let Some(id) = nonempty(id) else {
            return Ok(None);
        };
        let settings = self
            .db
            .read(host_settings)
            .map_err(|e| TerminalError::Defect(e.to_string()))?;
        settings
            .terminal_tools
            .into_iter()
            .find(|t| t.id == id)
            .map(|t| TerminalTool {
                id: t.id,
                name: t.name,
                command: t.command,
            })
            .map(Some)
            .ok_or_else(|| TerminalError::ToolNotFound(id.to_owned()))
    }

    async fn exists(&self, task: &str, tool: Option<&str>) -> bool {
        if self.unavailable().await.is_some() {
            return false;
        }
        self.tmux(&["has-session", "-t", &target(task, tool)])
            .await
            .is_ok_and(|o| o.code == 0)
    }

    /// Our sessions, with how many clients are attached to each; none when the server isn't running.
    async fn sessions(&self) -> Vec<super::tmux::Listed> {
        match self
            .tmux(&["list-sessions", "-F", "#{session_name} #{session_attached}"])
            .await
        {
            Ok(o) if o.code == 0 => parse_sessions(&o.stdout),
            _ => vec![],
        }
    }

    async fn kill_session(&self, name: &str) {
        let _ = self
            .tmux(&["kill-session", "-t", &format!("={name}")])
            .await;
        self.set_lease(name, None);
    }

    /// The session for `tool` (else the task's shell), made if it isn't there.
    async fn ensure(
        &self,
        task: &TaskRow,
        tool: Option<&TerminalTool>,
        size: TerminalSize,
    ) -> Result<(), TerminalError> {
        let tool_id = tool.map(|t| t.id.as_str());
        if self.exists(&task.id, tool_id).await {
            return Ok(());
        }
        let work = self.places.work_env(task);
        let _ = std::fs::create_dir_all(&work.cwd);
        let mut vars: Vec<String> = work.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        // The temp folder the task's agents use, until it's done and the folder goes.
        if task.status != Status::Done
            && let Some(tmp) = self.places.task_tmp(task)
        {
            vars.push(format!("TMPDIR={tmp}"));
        }
        if let Some(tool) = tool {
            vars.push(format!("IA_TOOL_NAME={}", tool.name));
            vars.push(format!("IA_TOOL_COMMAND={}", tool.command));
        }
        let name = session_name(&task.id, tool_id);
        let (cols, rows) = (size.cols.to_string(), size.rows.to_string());
        let mut args: Vec<&str> = vec![
            "new-session",
            "-d",
            "-s",
            &name,
            "-c",
            &work.cwd,
            "-x",
            &cols,
            "-y",
            &rows,
        ];
        for v in &vars {
            args.extend(["-e", v.as_str()]);
        }
        // More than one argument: tmux runs it directly rather than through its default shell, which may not be a
        // POSIX one.
        if tool.is_some() {
            args.extend(["--", "/bin/sh", "-c", TOOL_WRAPPER]);
            self.touch(&name);
        }
        let made = self
            .tmux(&args)
            .await
            .map_err(|e| TerminalError::Unavailable(e.reason))?;
        if made.code != 0 && !self.exists(&task.id, tool_id).await {
            return Err(TerminalError::Unavailable(format!(
                "tmux new-session failed: {}",
                made.stderr.trim()
            )));
        }
        // The board already says which task this is. With the mouse on, the wheel scrolls tmux's history instead of
        // sending arrow keys, and selections reach the browser's clipboard (OSC 52); Shift+drag still selects.
        let t = format!("{}:", target(&task.id, tool_id));
        let _ = self
            .tmux(&[
                "set-option",
                "-t",
                &t,
                "status",
                "off",
                ";",
                "set-option",
                "-t",
                &t,
                "mouse",
                "on",
            ])
            .await;
        Ok(())
    }

    /// The task's terminal (`tool`'s, else its shell's): whether there can be one, whether it runs, where it starts.
    pub async fn status(
        &self,
        id: &str,
        tool: Option<&str>,
    ) -> Result<TerminalStatus, TerminalError> {
        let task = self.load(id)?;
        let tool = self.find_tool(tool)?;
        if let Some(reason) = self.unavailable().await {
            return Ok(TerminalStatus {
                available: false,
                running: false,
                cwd: None,
                reason: Some(reason),
                tool,
            });
        }
        let running = self
            .exists(&task.id, tool.as_ref().map(|t| t.id.as_str()))
            .await;
        let cwd = self.places.work_env(&task).cwd;
        Ok(TerminalStatus {
            available: true,
            running,
            cwd: Some(cwd),
            reason: None,
            tool,
        })
    }

    /// A ticket for the terminal's socket (single use, for a minute).
    pub async fn open(&self, id: &str, tool: Option<&str>) -> Result<String, TerminalError> {
        let task = self.load(id)?;
        let tool = self.find_tool(tool)?;
        if let Some(reason) = self.unavailable().await {
            return Err(TerminalError::Unavailable(reason));
        }
        let mut bytes = [0u8; 24];
        getrandom::fill(&mut bytes).map_err(|e| TerminalError::Defect(e.to_string()))?;
        let ticket: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let now = self.clock.now();
        let mut tickets = lock(&self.tickets);
        tickets.retain(|_, t| t.expires > now);
        tickets.insert(
            ticket.clone(),
            Ticket {
                task: task.id,
                tool,
                expires: now + TICKET_FOR,
            },
        );
        Ok(ticket)
    }

    /// The ticket's task and tool, once: it's gone after.
    fn redeem(&self, ticket: &str) -> Result<Ticket, TerminalError> {
        let found = lock(&self.tickets).remove(ticket);
        match found {
            Some(t) if t.expires > self.clock.now() => Ok(t),
            _ => Err(TerminalError::TicketInvalid),
        }
    }

    /// The first half of the terminal's socket, before the upgrade: `ticket`'s task and tool checked (a bad ticket, a
    /// task that's gone or a host without tmux is answered without one). The [`Attach`] it gives runs the socket.
    pub async fn prepare(
        self: &Arc<Self>,
        ticket: &str,
        size: TerminalSize,
    ) -> Result<Attach, TerminalError> {
        let t = self.redeem(ticket)?;
        let task = self.load(&t.task)?;
        if let Some(reason) = self.unavailable().await {
            return Err(TerminalError::Unavailable(reason));
        }
        Ok(Attach {
            terminals: self.clone(),
            task,
            tool: t.tool,
            size,
        })
    }

    /// End the task's shell session, or a tool's (`tool` as given: a tool taken out of the settings can still be
    /// ended).
    pub async fn kill(&self, id: &str, tool: Option<&str>) -> Result<(), TerminalError> {
        self.load(id)?;
        let t = nonempty(tool);
        if self.exists(id, t).await {
            let _ = self.tmux(&["kill-session", "-t", &target(id, t)]).await;
        }
        if let Some(t) = t {
            self.set_lease(&session_name(id, Some(t)), None);
        }
        Ok(())
    }

    /// End all of a task's sessions: its shell and its tools (it's done, deleted, or its worktree is going).
    pub async fn kill_all(&self, id: &str) {
        if self.unavailable().await.is_some() {
            return;
        }
        for s in self.sessions().await {
            if parse_session(&s.name).is_some_and(|of| of.task == id) {
                self.kill_session(&s.name).await;
            }
        }
    }

    /// A board still has this tool's session open.
    pub fn keepalive(&self, id: &str, tool: &str) -> Result<(), TerminalError> {
        self.load(id)?;
        self.touch(&session_name(id, Some(tool)));
        Ok(())
    }

    /// End the tool sessions no board keeps (none attached, the lease run out) and the sessions of tasks that are gone.
    pub async fn reap(&self) {
        if self.unavailable().await.is_some() {
            return;
        }
        let now = self.clock.now();
        let live = self.sessions().await;
        // Leases of sessions that went by other means are dropped.
        lock(&self.leases).retain(|name, _| live.iter().any(|s| &s.name == name));
        for s in live {
            let Some(of) = parse_session(&s.name) else {
                continue;
            };
            match self.load(&of.task) {
                Err(TerminalError::TaskNotFound(_)) => {
                    tracing::info!(module = "terminal", "ending {}: its task is gone", s.name);
                    self.kill_session(&s.name).await;
                    continue;
                }
                Err(_) => continue,
                Ok(_) => {}
            }
            if of.tool.is_none() {
                continue;
            }
            let lease = lock(&self.leases).get(&s.name).copied();
            // Sessions from before a restart get a full lease to be claimed again; one with a client attached is kept.
            match lease {
                Some(at) if s.attached == 0 => {
                    if now.saturating_sub(at) > TOOL_LEASE {
                        tracing::info!(
                            module = "terminal",
                            "ending {}: no board has it open",
                            s.name
                        );
                        self.kill_session(&s.name).await;
                    }
                }
                _ => self.set_lease(&s.name, Some(now)),
            }
        }
    }

    /// `Terminals.registered`: a worktree that is going takes its task's terminals with it (`Worktrees::before_teardown`,
    /// before its teardown script).
    pub fn register_teardown(self: &Arc<Self>, worktrees: &huntaway_git::Worktrees) {
        let me = self.clone();
        worktrees.before_teardown(Arc::new(move |task: String| {
            let me = me.clone();
            Box::pin(async move { me.kill_all(&task).await })
        }));
    }

    /// The reaper: now, and every [`REAP_EVERY`] after, until the handle is aborted.
    pub fn spawn_reaper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                me.reap().await;
                tokio::time::sleep(REAP_EVERY).await;
            }
        })
    }
}

/// A terminal's socket whose ticket was good: [`Attach::run`] makes the session if it isn't there, attaches it, and
/// relays it until either ends.
pub struct Attach {
    terminals: Arc<Terminals>,
    task: TaskRow,
    tool: Option<TerminalTool>,
    size: TerminalSize,
}

impl Attach {
    /// Runs the socket (`from` its frames, `to` what is sent; a closed `from` is the socket gone). A failure closes it
    /// with 1011 and the reason; the session's end closes it with 1000 "Session ended"; a silent board 1001.
    pub async fn run(self, mut from: mpsc::Receiver<Incoming>, to: mpsc::Sender<Outgoing>) {
        let close = |code: u16, why: &str| {
            let to = to.clone();
            let why: String = why.chars().take(120).collect();
            async move {
                let _ = to.send(Outgoing::Close(code, why)).await;
            }
        };
        match self.attached(&mut from, &to).await {
            Ok(RelayEnd::Ended) => close(1000, "Session ended").await,
            Ok(RelayEnd::Silent) => close(1001, "The board stopped answering").await,
            // The socket went: nothing to say, and no one to say it to.
            Ok(RelayEnd::Closed) => {}
            Err(reason) => {
                tracing::warn!(
                    module = "terminal",
                    "terminal (task {}): {reason}",
                    self.task.id
                );
                close(1011, &reason).await;
            }
        }
    }

    async fn attached(
        &self,
        from: &mut mpsc::Receiver<Incoming>,
        to: &mpsc::Sender<Outgoing>,
    ) -> Result<RelayEnd, String> {
        let ts = &self.terminals;
        let task = &self.task;
        let tool_id = self.tool.as_ref().map(|t| t.id.as_str());
        ts.ensure(task, self.tool.as_ref(), self.size)
            .await
            .map_err(|e| match e {
                TerminalError::Unavailable(r) | TerminalError::Defect(r) => r,
                other => format!("{other:?}"),
            })?;
        // Copying in tmux reaches the browser's clipboard (OSC 52). When the session ends, the client ends with it
        // rather than switch to another task's session.
        let tg = target(&task.id, tool_id);
        let mut args = server_args(&ts.socket);
        args.extend(
            [
                "set-option",
                "-q",
                "-s",
                "set-clipboard",
                "external",
                ";",
                "set-option",
                "-t",
                &format!("{tg}:"),
                "detach-on-destroy",
                "on",
                ";",
                "attach-session",
                "-t",
                &tg,
            ]
            .map(str::to_owned),
        );
        let mut term = ts
            .commands
            .spawn("tmux", args, ts.env.clone(), self.size.cols, self.size.rows)
            .map_err(|e| format!("starting the terminal: {e}"))?;
        if to.send(Outgoing::Text(READY.into())).await.is_err() {
            return Ok(RelayEnd::Closed);
        }
        let lease = tool_id.map(|t| session_name(&task.id, Some(t)));
        let input = term.input.clone();
        let end = relay(&mut term.output, &input, from, to, || {
            if let Some(name) = &lease {
                ts.touch(name);
            }
        })
        .await;
        // The shell or tool exited (or the session was killed): the attach client has gone too.
        if end == RelayEnd::Ended {
            term.exited().await;
        }
        Ok(end)
    }
}
