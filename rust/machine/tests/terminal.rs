//! apps/server/src/terminal/Terminals.test.ts: terminals on a real tmux, on the data folder's own tmux server, which
//! each test ends; the board is the git area's tests' (`rust/git/tests/common`: a database in memory, real
//! repositories), so a worktree's teardown is the git area's own. Leases and tickets are measured on a clock moved by
//! hand. Skipped where tmux isn't installed.

#[path = "../../git/tests/common/mod.rs"]
mod common;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::TestBoard;
use huntaway_machine::terminal::places::StorePlaces;
use huntaway_machine::terminal::pty::PtyProcess;
use huntaway_machine::terminal::relay::READY;
use huntaway_machine::terminal::service::{BoxFut, TICKET_FOR, TOOL_LEASE};
use huntaway_machine::terminal::{
    Clock, Commands, Incoming, Outgoing, RealCommands, TerminalError, TerminalSize, Terminals,
};
use huntaway_platform::config::{SERVE_ENV, ServerConfig};
use huntaway_platform::proc::{ProcFailed, ProcResult};
use huntaway_protocol::contracts::TerminalTool;
use huntaway_store::rows::json::Status;
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::settings::set;
use huntaway_store::rows::task::TaskRow;
use tokio::sync::mpsc;

fn has_tmux() -> bool {
    std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// What the terminals ran: tmux through `run`, and the pty's (`tmux attach-session`) through `spawn`.
#[derive(Debug, Clone)]
struct Ran {
    command: String,
    args: Vec<String>,
    env: Vec<(String, Option<String>)>,
}

/// The machine's commands, each recorded first.
#[derive(Default)]
struct Recording {
    ran: Mutex<Vec<Ran>>,
}

impl Recording {
    fn note(&self, command: &str, args: &[String], env: &[(String, Option<String>)]) {
        self.ran.lock().unwrap().push(Ran {
            command: command.to_owned(),
            args: args.to_vec(),
            env: env.to_vec(),
        });
    }
}

impl Commands for Recording {
    fn run<'a>(
        &'a self,
        command: &'a str,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        timeout: Duration,
    ) -> BoxFut<'a, Result<ProcResult, ProcFailed>> {
        self.note(command, &args, &env);
        Box::pin(async move { RealCommands.run(command, args, env, timeout).await })
    }

    fn spawn(
        &self,
        command: &str,
        args: Vec<String>,
        env: Vec<(String, Option<String>)>,
        cols: u16,
        rows: u16,
    ) -> std::io::Result<PtyProcess> {
        self.note(command, &args, &env);
        RealCommands.spawn(command, args, env, cols, rows)
    }
}

/// A clock moved by hand, in milliseconds.
#[derive(Default)]
struct TestClock(AtomicU64);

impl TestClock {
    fn adjust(&self, by: Duration) {
        self.0.fetch_add(by.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::SeqCst))
    }
}

struct World {
    tb: TestBoard,
    terminals: Arc<Terminals>,
    places: Arc<StorePlaces>,
    ran: Arc<Recording>,
    clock: Arc<TestClock>,
}

impl World {
    fn new() -> World {
        let tb = TestBoard::new();
        let data = Path::new(&tb.data).to_path_buf();
        let places = Arc::new(StorePlaces::new(
            tb.db.clone(),
            huntaway_store::datadir::DataDir::at(&data),
            &data,
            format!("{}/task-tmp", tb.data),
        ));
        let ran = Arc::new(Recording::default());
        let clock = Arc::new(TestClock::default());
        let terminals = Terminals::new(
            tb.db.clone(),
            &data,
            ServerConfig::test(&data).agent_env(),
            places.clone(),
            ran.clone(),
            clock.clone(),
        );
        terminals.register_teardown(&tb.worktrees);
        World {
            tb,
            terminals,
            places,
            ran,
            clock,
        }
    }

    fn sock(&self) -> String {
        self.terminals.socket().to_string_lossy().into_owned()
    }

    fn project(&self) -> ProjectRow {
        let repo = self.tb.repo_on_master(None);
        self.tb.project_on(&repo, "X")
    }

    fn tools(&self, tools: serde_json::Value) {
        self.tb
            .db
            .tx(|tx| set(tx, "terminal_tools", Some(&tools.to_string())))
            .unwrap();
    }

    /// The names of the data folder's tmux sessions, sorted.
    fn sessions(&self) -> Vec<String> {
        let out = std::process::Command::new("tmux")
            .args(["-S", &self.sock(), "list-sessions", "-F", "#{session_name}"])
            .output()
            .unwrap();
        let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        names.sort();
        names
    }

    /// The terminal of `task` (or its `tool`) attached to a socket in memory, in the background.
    async fn attach(&self, task: &TaskRow, tool: Option<&str>) -> Attached {
        let ticket = self.terminals.open(&task.id, tool).await.unwrap();
        let attach = self
            .terminals
            .prepare(
                &ticket,
                TerminalSize {
                    cols: 400,
                    rows: 30,
                },
            )
            .await
            .unwrap();
        let (send, from) = mpsc::channel(64);
        let (to, mut sent) = mpsc::channel(64);
        let run = tokio::spawn(attach.run(from, to));
        assert_eq!(sent.recv().await, Some(Outgoing::Text(READY.into())));
        Attached {
            send: Some(send),
            sent,
            run,
            ticket,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux")
            .args(["-S", &self.sock(), "kill-server"])
            .output();
    }
}

struct Attached {
    send: Option<mpsc::Sender<Incoming>>,
    sent: mpsc::Receiver<Outgoing>,
    run: tokio::task::JoinHandle<()>,
    ticket: String,
}

impl Attached {
    async fn kind(&self, text: &str) {
        self.send
            .as_ref()
            .unwrap()
            .send(Incoming::Binary(text.as_bytes().to_vec()))
            .await
            .unwrap();
    }

    /// Output until it has `want` (the screen as tmux draws it, escapes and all); the close, if one comes first.
    async fn until(&mut self, want: &str) -> Result<String, (u16, String)> {
        let mut seen = String::new();
        while !seen.contains(want) {
            match self.sent.recv().await.expect("the socket is open") {
                Outgoing::Close(c, r) => return Err((c, r)),
                Outgoing::Binary(b) => seen.push_str(&String::from_utf8_lossy(&b)),
                Outgoing::Text(t) => seen.push_str(&t),
            }
        }
        Ok(seen)
    }

    /// The close the server ended the socket with, past the output before it.
    async fn closed(&mut self) -> (u16, String) {
        loop {
            if let Outgoing::Close(c, r) = self.sent.recv().await.expect("a close") {
                return (c, r);
            }
        }
    }

    async fn hang_up(mut self) {
        self.send = None;
        self.run.await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tasks_shell_made_where_the_task_works_attached_typed_into_and_ended_with_its_socket_closed_1000()
 {
    if !has_tmux() {
        return;
    }
    let w = World::new();
    let p = w.project();
    let task = w.tb.task(&p, "Do it");
    let before = w.terminals.status(&task.id, None).await.unwrap();
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::json!({ "available": true, "running": false, "cwd": p.repo_path, "reason": null, "tool": null })
    );
    let mut t = w.attach(&task, None).await;
    assert!(w.terminals.status(&task.id, None).await.unwrap().running);
    t.kind("echo \"OK:$PWD:$TMPDIR:$COLORTERM\"\r").await;
    let tmp = w.places.tmp_dir(&task);
    t.until(&format!("OK:{}:{tmp}:truecolor", p.repo_path))
        .await
        .unwrap();
    w.terminals.kill(&task.id, None).await.unwrap();
    assert_eq!(t.closed().await, (1000, "Session ended".into()));
    t.run.await.unwrap();
    assert!(!w.terminals.status(&task.id, None).await.unwrap().running);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_tmux_it_runs_is_the_data_folders_own_server_by_its_sockets_path() {
    if !has_tmux() {
        return;
    }
    let w = World::new();
    let p = w.project();
    let task = w.tb.task(&p, "Do it");
    let mut t = w.attach(&task, None).await;
    t.kind("exit\r").await;
    assert_eq!(t.closed().await.0, 1000);
    let sock = w.sock();
    assert!(sock.starts_with(&format!("{}/", w.tb.data)));
    assert!(!sock.contains("/issue-agent/"));
    let ran: Vec<Ran> = w
        .ran
        .ran
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.command == "tmux")
        .cloned()
        .collect();
    assert!(ran.len() > 3, "{ran:?}");
    for r in ran {
        // `tmux -V` asks the program, not a server.
        if r.args == ["-V"] {
            continue;
        }
        assert_eq!(r.args[..2], ["-S".to_owned(), sock.clone()], "{:?}", r.args);
        assert!(!r.args.iter().any(|a| a == "-L"));
        // The tmux the server may run inside isn't the one these commands reach, and the shells don't get the
        // server's own settings and secrets.
        for name in std::iter::once("TMUX").chain(SERVE_ENV.iter().copied()) {
            assert!(
                r.env.iter().any(|(k, v)| k == name && v.is_none()),
                "{name} is taken out"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ticket_opens_one_socket_once_a_tools_session_runs_the_tool_kill_all_ends_the_shell_and_the_tools()
 {
    if !has_tmux() {
        return;
    }
    let w = World::new();
    let command = "printf 'TOOL-%s\\n' \"$IA_TOOL_NAME\"; exec cat";
    w.tools(serde_json::json!([{ "id": "lg", "name": "lazy", "command": command }]));
    let p = w.project();
    let task = w.tb.task(&p, "Do it");
    let other = w.tb.task(&p, "Other");
    let mut tool = w.attach(&task, Some("lg")).await;
    tool.until("TOOL-lazy").await.unwrap();
    let mut shell = w.attach(&task, None).await;
    let keep = w.attach(&other, None).await;
    assert_eq!(
        w.terminals.status(&task.id, Some("lg")).await.unwrap().tool,
        Some(TerminalTool {
            id: "lg".into(),
            name: "lazy".into(),
            command: command.into()
        })
    );
    // A ticket opens one socket only.
    let used = w
        .terminals
        .prepare(&tool.ticket, TerminalSize { cols: 80, rows: 24 })
        .await;
    assert!(matches!(used, Err(TerminalError::TicketInvalid)));
    assert_eq!(
        w.terminals.open(&task.id, Some("nope")).await.unwrap_err(),
        TerminalError::ToolNotFound("nope".into())
    );
    // A task that isn't there (the old routes' 404s).
    let gone = TerminalError::TaskNotFound("gone".into());
    assert_eq!(w.terminals.status("gone", None).await.unwrap_err(), gone);
    assert_eq!(w.terminals.open("gone", None).await.unwrap_err(), gone);
    assert_eq!(w.terminals.kill("gone", None).await.unwrap_err(), gone);
    assert_eq!(w.terminals.keepalive("gone", "lg").unwrap_err(), gone);
    let mut all = vec![
        format!("ia-{}", other.id),
        format!("ia-{}", task.id),
        format!("ia-{}~lg", task.id),
    ];
    all.sort();
    assert_eq!(w.sessions(), all);
    w.terminals.kill_all(&task.id).await;
    assert_eq!(tool.closed().await.0, 1000);
    assert_eq!(shell.closed().await.0, 1000);
    assert_eq!(w.sessions(), [format!("ia-{}", other.id)]);
    keep.hang_up().await;
    // The board went: the session stays.
    assert_eq!(w.sessions(), [format!("ia-{}", other.id)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn tickets_expire_after_a_minute_and_the_reaper_ends_tool_sessions_no_board_keeps_and_those_of_tasks_that_are_gone()
 {
    if !has_tmux() {
        return;
    }
    let w = World::new();
    w.tools(serde_json::json!([{ "id": "c", "name": "cat", "command": "exec cat" }]));
    let p = w.project();
    let task = w.tb.task(&p, "Do it");
    let late = w.terminals.open(&task.id, None).await.unwrap();
    w.clock.adjust(TICKET_FOR + Duration::from_millis(1));
    assert!(matches!(
        w.terminals
            .prepare(&late, TerminalSize { cols: 80, rows: 24 })
            .await,
        Err(TerminalError::TicketInvalid)
    ));
    // A tool's session and the shell's, with no board attached.
    for tool in [Some("c"), None] {
        w.attach(&task, tool).await.hang_up().await;
    }
    // A session of a task that's gone (deleted while the server was down, or with its project).
    let made = std::process::Command::new("tmux")
        .args(["-S", &w.sock(), "new-session", "-d", "-s", "ia-gone", "--"])
        .args(["/bin/sh", "-c", "exec cat"])
        .output()
        .unwrap();
    assert!(made.status.success());
    let mut both = vec![format!("ia-{}", task.id), format!("ia-{}~c", task.id)];
    both.sort();
    w.terminals.reap().await;
    assert_eq!(w.sessions(), both);
    // A board keeps the tool open.
    w.clock.adjust(TOOL_LEASE - Duration::from_secs(1));
    w.terminals.keepalive(&task.id, "c").unwrap();
    w.clock.adjust(TOOL_LEASE - Duration::from_secs(1));
    w.terminals.reap().await;
    assert_eq!(w.sessions(), both);
    // Then nobody does; the shell's session is never reaped.
    w.clock.adjust(Duration::from_secs(2));
    w.terminals.reap().await;
    assert_eq!(w.sessions(), [format!("ia-{}", task.id)]);
}

// The TypeScript case's Done and deletion are the reactor's (rust/server's lifecycle tests); its teardown is here.
#[tokio::test(flavor = "multi_thread")]
async fn a_tasks_terminals_end_when_its_worktree_is_torn_down_and_when_it_is_done_or_deleted() {
    if !has_tmux() {
        return;
    }
    let w = World::new();
    let p = w.project();
    let done = w.tb.task(&p, "Done");
    let torn = w.tb.task(&p, "Torn down");
    w.tb.set_up(&torn.id).await.unwrap();
    for t in [&done, &torn] {
        w.attach(t, None).await.hang_up().await;
    }
    assert_eq!(w.sessions().len(), 2);
    // Where a set-up task's terminal starts: its worktree.
    let wt = w.tb.get(&torn.id).worktree_path.unwrap();
    assert_eq!(
        w.terminals.status(&torn.id, None).await.unwrap().cwd,
        Some(wt)
    );
    w.tb.worktrees
        .teardown(&torn.id, false, true, false)
        .await
        .unwrap();
    assert_eq!(w.sessions(), [format!("ia-{}", done.id)]);
    // Done (the reactor calls kill_all): its temp folder isn't given to a new session either.
    w.tb.set(&done.id, |t| t.status = Status::Done);
    w.terminals.kill_all(&done.id).await;
    assert!(w.sessions().is_empty());
}
