//! DevServers.test.ts (HA-405, HA-409, HE-85): reading /proc's tables, and finding a task's server and stopping it,
//! against real processes on a free port. Each test signals only the servers it started (by pid); each server also
//! exits when its stdin closes, so one a failed test leaves behind goes with the test process.

mod common;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use common::TestRuns;
use huntaway_board::Fail;
use huntaway_protocol::contracts::TaskServer;
use huntaway_protocol::errors::RpcError;
use huntaway_runs::dev_servers::proc::{
    SessionProc, TASK_ENV, left_running, parse_stat, parse_tcp, shared_since, shells_serve, shown,
    task_of,
};
use huntaway_runs::dev_servers::{DevServers, SUPPORTED};
use huntaway_runs::leftovers::{LeftoverProc, Leftovers};
use tokio::io::AsyncBufReadExt;

fn listed(port: i64, pid: i64, since: &str, address: &str) -> TaskServer {
    TaskServer {
        port,
        address: address.into(),
        pid,
        pgid: pid,
        command: "x".into(),
        since: since.into(),
        detached: true,
        forwarded: None,
    }
}

fn proc(pid: i32, ppid: i32, argv: &[&str]) -> LeftoverProc {
    LeftoverProc {
        pid,
        ppid,
        pgid: pid,
        uid: 1000,
        start: "1".into(),
        argv: Some(argv.iter().map(|s| (*s).to_owned()).collect()),
        cmd: argv.join(" "),
        exe: None,
    }
}

#[test]
fn reads_listening_sockets_from_proc_net_tcp() {
    let tcp = [
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode",
        "   0: 0100007F:10EB 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0",
        "   1: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4243 1 0000000000000000 100 0 0 10 0",
        // Connected, not listening.
        "   2: 0100007F:10EB 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 4244 1 0000000000000000 20 4 30 10 -1",
    ]
    .join("\n");
    let got: Vec<(String, String, i64)> = parse_tcp(&tcp)
        .into_iter()
        .map(|l| (l.inode, l.address, l.port))
        .collect();
    assert_eq!(
        got,
        [
            ("4242".into(), "127.0.0.1".into(), 4331),
            ("4243".into(), "0.0.0.0".into(), 8080)
        ]
    );
    let tcp6 = [
        "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode",
        "   0: 00000000000000000000000000000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5001 1",
        "   1: 00000000000000000000000001000000:0BB8 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5002 1",
        "   2: 0000000000000000FFFF00000100007F:0BB9 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5003 1",
    ]
    .join("\n");
    let got: Vec<(String, i64)> = parse_tcp(&tcp6)
        .into_iter()
        .map(|l| (l.address, l.port))
        .collect();
    assert_eq!(
        got,
        [
            ("::".into(), 8080),
            ("::1".into(), 3000),
            ("127.0.0.1".into(), 3001)
        ]
    );
}

#[test]
fn reads_the_task_from_a_processs_environment() {
    assert_eq!(
        task_of("PATH=/bin\0HUNTAWAY_TASK_ID=t1\0HOME=/h\0").as_deref(),
        Some("t1")
    );
    assert_eq!(task_of("PATH=/bin\0HUNTAWAY_TASK_ID_X=t1\0"), None);
    assert_eq!(task_of(""), None);
}

#[test]
fn tells_whether_each_background_shell_has_a_process_listening() {
    let s = parse_stat("42 (node (x) y) S 7 42 40 0 -1").unwrap();
    assert_eq!((s.ppid, s.pgid, s.sid), (7, 42, 40));
    let agent = 100;
    let p = |pid, ppid, sid, sockets: &[&str]| SessionProc {
        pid,
        ppid,
        sid,
        sockets: sockets.iter().map(|s| (*s).to_owned()).collect(),
    };
    // Its MCP server, in its own session; a shell, and the dev server under it, which listens.
    let procs = vec![
        p(101, agent, agent, &[]),
        p(200, agent, 200, &[]),
        p(201, 200, 200, &["9", "10"]),
    ];
    let set = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<HashSet<_>>();
    assert!(shells_serve(&procs, &set(&["10"]), agent));
    assert!(!shells_serve(&procs, &set(&["11"]), agent));
    // A second shell that listens on nothing.
    let mut more = procs.clone();
    more.push(p(300, agent, 300, &["9"]));
    assert!(!shells_serve(&more, &set(&["10"]), agent));
    // No shells at all.
    assert!(!shells_serve(&procs[..1], &set(&["10"]), agent));
}

#[test]
fn stops_only_what_a_tasks_agents_left_running() {
    let procs = vec![
        proc(10, 1, &["systemd", "--user"]),
        // The board, started by an agent of the task, and what it started.
        proc(20, 10, &["node", "main.ts", "serve"]),
        proc(21, 20, &["git", "status"]),
        // Another board, and a live run's shim, agent and shell.
        proc(30, 10, &["/opt/huntaway", "serve", "--data-dir", "/d"]),
        proc(40, 1, &["/x/ia-shim", "/d/runs/r", "--", "claude"]),
        proc(41, 40, &["claude"]),
        proc(42, 41, &["bash", "-c", "pnpm dev"]),
        // A dev server whose agent is gone, and another task's.
        proc(50, 1, &["node", "vite"]),
        proc(60, 1, &["node", "vite"]),
    ];
    let named: HashMap<i32, Option<String>> = procs
        .iter()
        .map(|p| {
            (
                p.pid,
                Some(if p.pid == 60 { "other" } else { "t" }.to_owned()),
            )
        })
        .collect();
    let pids: Vec<i32> = left_running(&procs, &named, "t", 20, &HashSet::new())
        .iter()
        .map(|p| p.pid)
        .collect();
    assert_eq!(pids, [50]);
    assert!(left_running(&procs, &named, "t", 20, &HashSet::from([50])).is_empty());
}

#[test]
fn keeps_when_a_server_was_first_seen_one_per_port() {
    let before = vec![listed(3000, 1, "a", "127.0.0.1")];
    assert_eq!(shown(&before, &[listed(3000, 1, "b", "127.0.0.1")]), None);
    assert_eq!(
        shown(
            &before,
            &[
                listed(4000, 2, "b", "127.0.0.1"),
                listed(3000, 1, "b", "127.0.0.1"),
                listed(3000, 1, "b", "::")
            ]
        ),
        Some(vec![
            listed(3000, 1, "a", "127.0.0.1"),
            listed(4000, 2, "b", "127.0.0.1")
        ])
    );
    assert_eq!(shown(&before, &[]), Some(vec![]));
    // HE-85: of a port's, one reached as localhost, whichever was found first.
    assert_eq!(
        shown(
            &[],
            &[
                listed(3000, 1, "a", "192.168.1.5"),
                listed(3000, 2, "a", "0.0.0.0")
            ]
        ),
        Some(vec![listed(3000, 2, "a", "0.0.0.0")])
    );
    assert_eq!(
        shown(&[], &[listed(3000, 1, "a", "192.168.1.5")]),
        Some(vec![listed(3000, 1, "a", "192.168.1.5")])
    );
}

#[test]
fn keeps_that_a_port_is_shared_by_port() {
    let forwarded = "2026-11-23T01:00:00.000Z";
    let before = vec![shared_since(
        &listed(3000, 1, "a", "127.0.0.1"),
        Some(forwarded),
    )];
    assert_eq!(shown(&before, &[listed(3000, 1, "b", "127.0.0.1")]), None);
    // Another process on the port: still shared (tailcat serves the port).
    assert_eq!(
        shown(
            &before,
            &[
                listed(3000, 2, "b", "127.0.0.1"),
                listed(4000, 3, "b", "127.0.0.1")
            ]
        ),
        Some(vec![
            shared_since(&listed(3000, 2, "b", "127.0.0.1"), Some(forwarded)),
            listed(4000, 3, "b", "127.0.0.1")
        ])
    );
}

// ---- against real processes ---------------------------------------------------------------------------------------

/// A server on a free port started for `task`, in a process group of its own (`detached`) or the test's, listening on
/// each of `hosts` in turn (a socket each, on one port). It exits when its stdin closes.
struct Server {
    pid: i32,
    port: i64,
    exited: tokio::sync::oneshot::Receiver<()>,
    _stdin: tokio::process::ChildStdin,
}

/// How a test server is started: a child of this process in its group, a child leading a group of its own, or (as an
/// agent's dev server whose agent has gone) orphaned, in a session of its own.
#[derive(PartialEq)]
enum How {
    Child,
    Detached,
    Orphan,
}

async fn server(task: &str, detached: bool, hosts: &[&str]) -> Server {
    start(
        task,
        if detached { How::Detached } else { How::Child },
        hosts,
    )
    .await
}

async fn start(task: &str, how: How, hosts: &[&str]) -> Server {
    let list = hosts
        .iter()
        .map(|h| format!("'{h}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let script = format!(
        "/* dev-server */ const net = require('node:net'); const hosts = [{list}];
process.stdin.resume(); process.stdin.on('end', () => process.exit(0));
let open = [];
// The first host's free port can be taken on the next (another test's server): then start again on a new one.
const next = (i, port) => {{
  if (i === hosts.length) return console.log('port ' + port);
  const srv = net.createServer();
  srv.once('error', () => {{ for (const o of open.splice(0)) o.close(); srv.close(); next(0, 0) }});
  srv.listen(port, hosts[i], function () {{ open.push(srv); next(i + 1, this.address().port) }});
}};
next(0, 0)"
    ).replace("console.log('port ' + port)", "console.log('port ' + port + ' ' + process.pid)");
    let mut cmd = if how == How::Orphan {
        let mut c = tokio::process::Command::new("setsid");
        c.args(["-f", "node"]);
        c
    } else {
        tokio::process::Command::new("node")
    };
    cmd.args(["-e", &script])
        .env(TASK_ENV, task)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    if how == How::Detached {
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().expect("node runs");
    let stdin = child.stdin.take().unwrap();
    let mut out = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let (mut port, mut pid) = (0, 0);
    while let Some(line) = out.next_line().await.unwrap() {
        if let Some((p, id)) = line.strip_prefix("port ").and_then(|l| l.split_once(' ')) {
            port = p.parse().unwrap();
            pid = id.parse().unwrap();
            break;
        }
    }
    assert!(port > 0, "the server didn't say its port");
    let (tx, exited) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = child.wait().await;
        // An orphan isn't this process's child: its end is when its stdout closes.
        while let Ok(Some(_)) = out.next_line().await {}
        let _ = tx.send(());
    });
    Server {
        pid,
        port,
        exited,
        _stdin: stdin,
    }
}

struct Board {
    runs: TestRuns,
    dev: Arc<DevServers>,
    clock: Arc<AtomicI64>,
}

fn board() -> Board {
    let runs = TestRuns::new();
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let c = clock.clone();
    let dev = DevServers::with_clock(
        runs.db.clone(),
        runs.dir.clone(),
        Arc::new(Leftovers::new()),
        Arc::new(move || c.load(Ordering::SeqCst)),
    );
    Board { runs, dev, clock }
}

impl Board {
    fn servers(&self, task: &str) -> Vec<TaskServer> {
        self.runs
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, task))
            .unwrap()
            .unwrap()
            .servers
    }

    fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }
}

fn rpc(e: Fail) -> RpcError {
    match e {
        Fail::Error(e) => e,
        Fail::Defect(d) => panic!("a defect: {d}"),
    }
}

#[tokio::test]
async fn finds_a_tasks_server_and_stops_it() {
    if !SUPPORTED {
        return;
    }
    let b = board();
    let task = b.runs.fake_task();
    let other = b.runs.fake_task();
    let s = server(&task, true, &["127.0.0.1"]).await;
    // Not looked for: no run, nor one that ended lately.
    b.dev.scan().await;
    assert_eq!(b.servers(&task), vec![]);
    // Its run ended, and left it going.
    b.dev.notify_run_ended(&task);
    b.dev.scan().await;
    let found = b.servers(&task).first().cloned().expect("listed");
    assert_eq!(
        (
            found.port,
            found.address.as_str(),
            found.pid,
            found.pgid,
            found.detached
        ),
        (
            s.port,
            "127.0.0.1",
            i64::from(s.pid),
            i64::from(s.pid),
            true
        )
    );
    assert!(found.command.contains("dev-server"), "{}", found.command);
    assert_eq!(b.servers(&other), vec![]);
    // Still there: what's shown doesn't change.
    b.advance(1000);
    b.dev.scan().await;
    assert_eq!(b.servers(&task)[0].since, found.since);
    // Another task's port isn't this one's to stop; nor is a port that isn't a number.
    let theirs = rpc(b.dev.stop(&other, s.port).await.unwrap_err());
    assert!(
        matches!(&theirs, RpcError::NotFound { what, .. } if what == "server"),
        "{theirs:?}"
    );
    assert!(matches!(
        rpc(b.dev.stop(&task, 0).await.unwrap_err()),
        RpcError::Invalid { .. }
    ));
    b.dev.stop(&task, s.port).await.unwrap();
    s.exited.await.unwrap();
    b.dev.scan().await;
    // Listed until it's gone, then not.
    assert_eq!(b.servers(&task), vec![]);
    // Once the five minutes after its run are over, the task isn't looked at any more.
    b.advance(5 * 60_000);
    let again = server(&task, true, &["127.0.0.1"]).await;
    b.dev.scan().await;
    assert_eq!(b.servers(&task), vec![]);
    assert!(again.port > 0);
}

#[tokio::test]
async fn a_server_its_live_run_started_is_the_runs_and_its_agents_group_is_left_alone() {
    if !SUPPORTED {
        return;
    }
    let b = board();
    // The run's agent is this test's process: the server, its child, is in its process group.
    let agent = b.runs.fake_agent("", None);
    std::fs::write(agent.dir.join("pid"), std::process::id().to_string()).unwrap();
    let task = agent.run.task_id.clone();
    let s = server(&task, false, &["127.0.0.1"]).await;
    // Looked for while the run is live.
    b.dev.scan().await;
    let found = b.servers(&task).first().cloned().expect("listed");
    assert_eq!(
        (found.port, found.pid, found.detached),
        (s.port, i64::from(s.pid), false)
    );
    // Its group is the agent's: only its own tree is signalled, and this process goes on.
    b.dev.stop(&task, s.port).await.unwrap();
    s.exited.await.unwrap();
    b.dev.scan().await;
    assert_eq!(b.servers(&task), vec![]);
}

/// An ACP agent as its adapter (this process) starts it: in a group of its own, listening on a port itself, with a dev
/// server it started in that group.
struct AcpAgent {
    port: i64,
    server: i64,
    lines: tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    child: tokio::process::Child,
}

impl Drop for AcpAgent {
    fn drop(&mut self) {
        // Its group (its dev server too), while it hasn't been waited for.
        if let Some(pid) = self.child.id() {
            huntaway_runs::leftovers::signal(-(pid as i32), libc::SIGKILL);
        }
    }
}

impl AcpAgent {
    async fn start(task: &str) -> AcpAgent {
        let listen = "require('node:net').createServer().listen(0, '127.0.0.1', function () { console.log(this.address().port) })";
        let script = format!(
            "require('node:net').createServer().listen(0, '127.0.0.1', function () {{
  const dev = require('node:child_process').spawn(process.execPath, ['-e', \"{listen}\"], {{ stdio: ['ignore', 'pipe', 'ignore'] }})
  dev.stdout.on('data', (d) => console.log('ports ' + this.address().port + ' ' + String(d).trim()))
  dev.on('exit', () => console.log('server gone'))
}})"
        );
        let mut child = tokio::process::Command::new("node")
            .args(["-e", &script])
            .env(TASK_ENV, task)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .expect("node runs");
        let out = child.stdout.take().unwrap();
        let mut agent = AcpAgent {
            port: 0,
            server: 0,
            lines: tokio::io::BufReader::new(out).lines(),
            child,
        };
        let line = agent.said().await;
        let (port, server) = line
            .strip_prefix("ports ")
            .and_then(|l| l.split_once(' '))
            .expect("the ports");
        (agent.port, agent.server) = (port.parse().unwrap(), server.parse().unwrap());
        agent
    }

    /// The next line it says; fails if it went first.
    async fn said(&mut self) -> String {
        self.lines
            .next_line()
            .await
            .unwrap()
            .expect("the agent goes on")
    }
}

/// HE-149.
#[tokio::test]
async fn an_acp_agent_its_adapters_child_isnt_listed_for_its_own_ports_but_a_server_it_started_is()
{
    if !SUPPORTED {
        return;
    }
    let b = board();
    // The run's recorded agent, the adapter, is this test's process.
    let run = b.runs.fake_agent("", None);
    std::fs::write(run.dir.join("pid"), std::process::id().to_string()).unwrap();
    std::fs::write(run.dir.join("acp.json"), "{}").unwrap();
    let task = run.run.task_id.clone();
    let mut agent = AcpAgent::start(&task).await;
    b.dev.scan().await;
    let listed: Vec<(i64, bool)> = b
        .servers(&task)
        .iter()
        .map(|s| (s.port, s.detached))
        .collect();
    assert_eq!(listed, [(agent.server, false)]);
    let own = rpc(b.dev.stop(&task, agent.port).await.unwrap_err());
    assert!(matches!(own, RpcError::NotFound { .. }), "{own:?}");
    // The server is in the agent's group: only the server is signalled.
    b.dev.stop(&task, agent.server).await.unwrap();
    assert_eq!(agent.said().await, "server gone");
    b.dev.scan().await;
    assert_eq!(b.servers(&task), vec![]);
}

#[tokio::test]
async fn a_server_that_stopped_by_itself_is_not_stopped_again() {
    if !SUPPORTED {
        return;
    }
    let b = board();
    let task = b.runs.fake_task();
    let s = server(&task, true, &["127.0.0.1"]).await;
    b.dev.notify_run_ended(&task);
    b.dev.scan().await;
    assert_eq!(b.servers(&task).len(), 1);
    huntaway_runs::leftovers::signal(s.pid, libc::SIGKILL);
    s.exited.await.unwrap();
    let gone = rpc(b.dev.stop(&task, s.port).await.unwrap_err());
    assert!(
        matches!(&gone, RpcError::Conflict { detail, .. } if detail == "that server isn't running any more"),
        "{gone:?}"
    );
    // The stop looked again.
    assert_eq!(b.servers(&task), vec![]);
}

#[tokio::test]
async fn lists_a_server_on_localhost_too_as_on_localhost() {
    if !SUPPORTED {
        return;
    }
    let b = board();
    let task = b.runs.fake_task();
    // 127.0.0.2 is loopback, but not localhost's address. Its socket comes first.
    let both = server(&task, true, &["127.0.0.2", "127.0.0.1"]).await;
    let only = server(&task, true, &["127.0.0.2"]).await;
    b.dev.notify_run_ended(&task);
    b.dev.scan().await;
    let mut got: Vec<(i64, String)> = b
        .servers(&task)
        .into_iter()
        .map(|s| (s.port, s.address))
        .collect();
    got.sort();
    let mut want = vec![
        (both.port, "127.0.0.1".to_owned()),
        (only.port, "127.0.0.2".to_owned()),
    ];
    want.sort();
    assert_eq!(got, want);
}

#[tokio::test]
async fn stop_left_stops_what_names_the_task_and_nothing_else() {
    if !SUPPORTED {
        return;
    }
    let b = board();
    let task = b.runs.fake_task();
    let other = b.runs.fake_task();
    // Orphans, as an agent's servers are once it has gone: what descends from the board is never stopped.
    let mine = start(&task, How::Orphan, &["127.0.0.1"]).await;
    let theirs = start(&other, How::Orphan, &["127.0.0.1"]).await;
    let child = server(&task, true, &["127.0.0.1"]).await;
    b.dev.stop_left(&task, "it's done");
    b.dev.settled().await;
    mine.exited.await.unwrap();
    // The other task's is still there, and so is the board's own child.
    assert!(std::path::Path::new(&format!("/proc/{}", theirs.pid)).exists());
    assert!(std::path::Path::new(&format!("/proc/{}", child.pid)).exists());
    huntaway_runs::leftovers::signal(theirs.pid, libc::SIGKILL);
    theirs.exited.await.unwrap();
}
