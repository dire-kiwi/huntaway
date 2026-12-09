//! PortForwards.test.ts (HE-81, HE-83, HE-84, HE-85): sharing a task's dev server with tailcat, against fake tailcats
//! (bash scripts in a temp folder): one that prints an address as `tailcat --json serve` does and stays, one that fails
//! as tailcat does when it can't reach a relay, and none at all; one slow to start beside a quick one, and one whose
//! reason comes after it exits; one whose help tells of port mappings and one whose help doesn't (v0.7.0's). The
//! fakes run under the watchdog, so they go with this process.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::TestRuns;
use huntaway_board::Fail;
use huntaway_platform::keyed_lock::KeyedLock;
use huntaway_protocol::contracts::TaskServer;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::events::BoardEvent;
use huntaway_runs::port_forwards::{
    PortForwards, has_mappings, listen_address_of, serve_target, why_not_started,
};
use tokio::sync::mpsc;

/// How often a share looks at its task here.
const CHECK: Duration = Duration::from_millis(50);

fn fake(dir: &Path, name: &str, body: &str) -> String {
    let file = dir.join(name);
    huntaway_platform::proc::write_executable(&file, format!("#!/bin/bash\n{body}\n")).unwrap();
    file.to_string_lossy().into_owned()
}

fn args_file(dir: &Path) -> PathBuf {
    dir.join("args")
}

fn args_of(dir: &Path) -> String {
    std::fs::read_to_string(args_file(dir)).unwrap_or_default()
}

fn serving(dir: &Path) -> String {
    let args = args_file(dir).display().to_string();
    fake(
        dir,
        "tailcat",
        &format!(
            "echo \"$*\" >> {args}\necho \"# 🐈 Server listening with new address: tcFAKE$$\" >&2\necho '{{\"listenAddr\":\"tcFAKE'$$'\"}}'\nexec sleep 600"
        ),
    )
}

const HELP_V070: &str = "The arguments are port numbers, port ranges, and service names, either as separate arguments or\ncomma-separated. Ports are proxied to the same port on localhost.";
const HELP_MAPPINGS: &str = "The arguments are port numbers, port ranges, port mappings, Unix\nsocket paths, and service names. A\nport mapping \"port:target\" proxies a port elsewhere instead.";

fn with_help(help: &'static str, version: &'static str) -> impl Fn(&Path) -> String {
    move |dir| {
        let args = args_file(dir).display().to_string();
        let quoted = help.replace('\'', "'\\''");
        fake(
            dir,
            "tailcat-help",
            &format!(
                "if [ \"$1 $2\" = \"serve --help\" ]; then printf '%s\\n' '{quoted}'; exit 0; fi\nif [ \"$1\" = version ]; then echo {version}; exit 0; fi\necho \"$*\" >> {args}\necho '{{\"listenAddr\":\"tcFAKE'$$'\"}}'\nexec sleep 600"
            ),
        )
    }
}

fn failing(dir: &Path) -> String {
    fake(
        dir,
        "tailcat-fails",
        "echo \"# Selected bootstrap relay region 302, San Francisco\" >&2\necho \"2026/11/23 11:53:01 couldn't reach the relay\" >&2\nexit 1",
    )
}

/// One whose reason comes after it exits: written by a process in a session of its own once tailcat is gone.
fn failing_late(dir: &Path) -> String {
    let late = dir.join("late").display().to_string();
    fake(
        dir,
        "tailcat-fails-late",
        &format!(
            "setsid bash -c 'touch \"$2\"; while kill -0 \"$1\" 2>/dev/null; do sleep 0.01; done; sleep 0.2; echo \"# no relay would take us\" >&2' _ $$ {late} </dev/null >/dev/null &\necho \"# Selected bootstrap relay region 302, San Francisco\" >&2\nwhile [ ! -e {late} ]; do sleep 0.01; done\nexit 1"
        ),
    )
}

/// Port 5101's is slow: it prints its address once sent SIGUSR1 (its pid in `slow.pid`). Every other port's is quick.
fn slow_on_5101(dir: &Path) -> String {
    let args = args_file(dir).display().to_string();
    let pid = dir.join("slow.pid").display().to_string();
    fake(
        dir,
        "tailcat-slow",
        &format!(
            "echo \"$4\" >> {args}\nif [ \"$4\" != 5101 ]; then echo '{{\"listenAddr\":\"tcQUICK'$$'\"}}'; exec sleep 600; fi\ntrap 'echo \"{{\\\"listenAddr\\\":\\\"tcSLOW$$\\\"}}\"' USR1\necho $$ > {pid}.new && mv {pid}.new {pid}\nwhile :; do sleep 600 & wait $!; done"
        ),
    )
}

struct Board {
    runs: TestRuns,
    forwards: Arc<PortForwards>,
    dir: tempfile::TempDir,
}

fn board(tailcat: Option<&dyn Fn(&Path) -> String>) -> Board {
    let runs = TestRuns::new();
    let dir = tempfile::tempdir().unwrap();
    let bin = match tailcat {
        Some(f) => f(dir.path()),
        None => runs
            .tmp
            .path()
            .join("no-tailcat-in-tests")
            .display()
            .to_string(),
    };
    let forwards = Arc::new(PortForwards::with_check_every(
        runs.db.clone(),
        bin,
        vec![],
        KeyedLock::new(),
        CHECK,
    ));
    Board {
        runs,
        forwards,
        dir,
    }
}

impl Board {
    fn task(&self) -> String {
        self.runs.fake_task()
    }

    fn list_on(&self, task: &str, ports: &[i64], address: &str) {
        let servers: Vec<TaskServer> = ports
            .iter()
            .map(|&port| TaskServer {
                port,
                address: address.into(),
                pid: 1,
                pgid: 1,
                command: "vite".into(),
                since: "2026-11-23T00:00:00.000Z".into(),
                detached: false,
                forwarded: None,
            })
            .collect();
        self.write(task, servers);
    }

    fn write(&self, task: &str, servers: Vec<TaskServer>) {
        self.runs
            .db
            .tx(|tx| {
                huntaway_board::tasks::repo::write(
                    tx,
                    task,
                    &huntaway_board::tasks::columns::TaskColumns {
                        servers: Some(servers),
                        ..Default::default()
                    },
                    "2026-11-23T00:00:00.000Z",
                )
            })
            .unwrap();
    }

    /// What the task shows of its servers: port and since when it's shared.
    fn shown(&self, task: &str) -> Vec<(i64, Option<String>)> {
        self.runs
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, task))
            .unwrap()
            .unwrap()
            .servers
            .into_iter()
            .map(|s| (s.port, s.forwarded))
            .collect()
    }

    fn watch(&self) -> mpsc::Receiver<BoardEvent> {
        self.runs.db.events().watch(None).live
    }
}

/// The `forwarded` of the first server of the next task event.
async fn next_shown(live: &mut mpsc::Receiver<BoardEvent>) -> Option<String> {
    loop {
        let e = live.recv().await.expect("an event");
        if e.0.get("type").and_then(|t| t.as_str()) == Some("task") {
            return e.0["task"]["servers"][0]["forwarded"]
                .as_str()
                .map(str::to_owned);
        }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// How long a real process (tailcat, a fake's script) is waited for: long, as a loaded machine may be slow, and only
/// spent when it doesn't come.
const REAL: Duration = Duration::from_secs(60);

/// Whether the process `pid` is gone, waiting for it a while (tailcat's exit is real).
async fn gone(pid: i32) -> bool {
    let deadline = std::time::Instant::now() + REAL;
    while std::time::Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

fn rpc(e: Fail) -> RpcError {
    match e {
        Fail::Error(e) => e,
        Fail::Defect(d) => panic!("a defect: {d}"),
    }
}

fn reason(e: Fail) -> String {
    match rpc(e) {
        RpcError::Unavailable { reason, .. } => reason,
        other => panic!("not Unavailable: {other:?}"),
    }
}

fn pid_of(address: &str, prefix: &str) -> i32 {
    address.strip_prefix(prefix).unwrap().parse().unwrap()
}

#[test]
fn reads_the_address_from_tailcat_json_serve() {
    assert_eq!(
        listen_address_of("{\"listenAddr\":\"tcpGFwWCAniKg-_x9\"}\n").as_deref(),
        Some("tcpGFwWCAniKg-_x9")
    );
    assert_eq!(
        listen_address_of("# 🐈 Server listening with new address: tcX"),
        None
    );
    assert_eq!(
        listen_address_of("{\"listenAddr\":\"not an address\"}"),
        None
    );
}

#[test]
fn says_why_it_didnt_start() {
    assert!(why_not_started(Some(127), "", "tailcat").contains("isn't installed on this host"));
    assert_eq!(
        why_not_started(
            Some(1),
            "# Selected region\n2026 couldn't reach the relay\n\n",
            "tailcat"
        ),
        "tailcat: 2026 couldn't reach the relay"
    );
    assert_eq!(
        why_not_started(Some(2), "", "tailcat"),
        "tailcat stopped with exit code 2 before it printed an address"
    );
}

#[test]
fn serves_a_server_on_another_address_through_a_port_mapping() {
    for local in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
        assert_eq!(serve_target(5173, local), "5173");
    }
    assert_eq!(serve_target(5173, "192.168.1.5"), "5173:192.168.1.5:5173");
    assert_eq!(serve_target(5173, "fd7a::1"), "5173:[fd7a::1]:5173");
    assert!(!has_mappings(HELP_V070));
    assert!(has_mappings(HELP_MAPPINGS));
}

#[tokio::test]
async fn shares_a_tasks_server_once_until_the_task_no_longer_lists_it() {
    let b = board(Some(&serving));
    let task = b.task();
    b.list_on(&task, &[4173], "127.0.0.1");
    let mut live = b.watch();
    let first = b.forwards.forward(&task, 4173).await.unwrap();
    assert!(first.address.starts_with("tcFAKE"), "{}", first.address);
    assert_eq!(first.port, 4173);
    // The task shows it shared, since the share started, and every client is told.
    assert!(first.since.is_some());
    assert_eq!(b.shown(&task), vec![(4173, first.since.clone())]);
    assert_eq!(next_shown(&mut live).await, first.since);
    assert!(args_of(b.dir.path()).contains("--json serve --key=new 4173"));
    // Asked again: the same share.
    assert_eq!(b.forwards.forward(&task, 4173).await.unwrap(), first);
    // A port the task doesn't list, and one that isn't a port.
    let other = rpc(b.forwards.forward(&task, 4174).await.unwrap_err());
    assert!(
        matches!(&other, RpcError::NotFound { what, .. } if what == "server"),
        "{other:?}"
    );
    assert!(matches!(
        rpc(b.forwards.forward(&task, 0).await.unwrap_err()),
        RpcError::Invalid { .. }
    ));
    // Its server goes: so does tailcat, and the next share has a new address.
    let pid = pid_of(&first.address, "tcFAKE");
    b.list_on(&task, &[], "127.0.0.1");
    assert!(gone(pid).await);
    b.list_on(&task, &[4173], "127.0.0.1");
    let second = b.forwards.forward(&task, 4173).await.unwrap();
    assert_ne!(second.address, first.address);
}

#[tokio::test]
async fn shows_the_share_ended_when_tailcat_exits_and_asks_again() {
    let b = board(Some(&serving));
    let task = b.task();
    b.list_on(&task, &[4180], "127.0.0.1");
    let first = b.forwards.forward(&task, 4180).await.unwrap();
    assert_eq!(b.shown(&task), vec![(4180, first.since.clone())]);
    // A scan that missed the server and found it again wrote it without `forwarded`: shown shared again.
    let mut live = b.watch();
    b.list_on(&task, &[4180], "127.0.0.1");
    assert_eq!(next_shown(&mut live).await, first.since);
    assert_eq!(b.shown(&task), vec![(4180, first.since.clone())]);
    // tailcat exits on the host: the task no longer shows it shared.
    let mut live = b.watch();
    huntaway_runs::leftovers::signal(pid_of(&first.address, "tcFAKE"), libc::SIGTERM);
    assert_eq!(next_shown(&mut live).await, None);
    assert_eq!(b.shown(&task), vec![(4180, None)]);
    let second = b.forwards.forward(&task, 4180).await.unwrap();
    assert_ne!(second.address, first.address);
    assert_eq!(b.shown(&task), vec![(4180, second.since.clone())]);
}

#[tokio::test]
async fn shows_no_server_shared_as_the_board_starts() {
    let b = board(None);
    let task = b.task();
    let server = |port, forwarded: Option<&str>| TaskServer {
        port,
        address: "127.0.0.1".into(),
        pid: 1,
        pgid: 1,
        command: "vite".into(),
        since: "2026-11-23T00:00:00.000Z".into(),
        detached: false,
        forwarded: forwarded.map(str::to_owned),
    };
    b.write(
        &task,
        vec![
            server(4190, Some("2026-11-23T00:00:00.000Z")),
            server(4191, None),
        ],
    );
    b.forwards.reset().unwrap();
    assert_eq!(b.shown(&task), vec![(4190, None), (4191, None)]);
}

#[tokio::test]
async fn says_what_tailcat_said_when_it_doesnt_start() {
    let b = board(Some(&failing));
    let task = b.task();
    b.list_on(&task, &[5000], "127.0.0.1");
    let e = b.forwards.forward(&task, 5000).await.unwrap_err();
    assert_eq!(
        reason(e),
        "tailcat: 2026/11/23 11:53:01 couldn't reach the relay"
    );
}

#[tokio::test]
async fn says_tailcat_isnt_installed() {
    let b = board(None);
    let task = b.task();
    b.list_on(&task, &[5000], "127.0.0.1");
    let e = b.forwards.forward(&task, 5000).await.unwrap_err();
    let r = reason(e);
    assert!(r.contains("tailcat isn't installed on this host"), "{r}");
}

#[tokio::test]
async fn says_tailcats_reason_when_the_last_of_its_stderr_comes_after_it_exits() {
    let b = board(Some(&failing_late));
    let task = b.task();
    b.list_on(&task, &[5000], "127.0.0.1");
    let e = b.forwards.forward(&task, 5000).await.unwrap_err();
    assert_eq!(reason(e), "tailcat: no relay would take us");
}

#[tokio::test]
async fn a_slow_start_doesnt_hold_up_another_ports_and_two_asks_start_one_tailcat() {
    let b = board(Some(&slow_on_5101));
    let task = b.task();
    let other = b.task();
    b.list_on(&task, &[5101, 5102], "127.0.0.1");
    b.list_on(&other, &[5103], "127.0.0.1");
    // Two clicks on the slow port, and its tailcat started.
    let (f, t) = (b.forwards.clone(), task.clone());
    let first = tokio::spawn(async move { f.forward(&t, 5101).await });
    let (f, t) = (b.forwards.clone(), task.clone());
    let second = tokio::spawn(async move { f.forward(&t, 5101).await });
    let file = b.dir.path().join("slow.pid");
    let mut pid = 0;
    let deadline = std::time::Instant::now() + REAL;
    while std::time::Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(&file) {
            pid = text.trim().parse().unwrap();
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(pid > 0, "{} never appeared", file.display());
    // Meanwhile, the task's other port and another task's: no wait for it.
    assert!(
        b.forwards
            .forward(&task, 5102)
            .await
            .unwrap()
            .address
            .starts_with("tcQUICK")
    );
    assert!(
        b.forwards
            .forward(&other, 5103)
            .await
            .unwrap()
            .address
            .starts_with("tcQUICK")
    );
    // It prints its address: both clicks get it, from the one tailcat.
    huntaway_runs::leftovers::signal(pid, libc::SIGUSR1);
    let a = first.await.unwrap().unwrap();
    assert_eq!(a.address, format!("tcSLOW{pid}"));
    assert_eq!(second.await.unwrap().unwrap(), a);
    let starts = args_of(b.dir.path())
        .split('\n')
        .filter(|l| *l == "5101")
        .count();
    assert_eq!(starts, 1);
}

#[tokio::test]
async fn shares_a_server_on_another_address_with_a_tailcat_that_has_port_mappings() {
    let help = with_help(HELP_MAPPINGS, "v0.8.0");
    let b = board(Some(&help));
    let task = b.task();
    let other = b.task();
    b.list_on(&task, &[5200], "192.168.1.5");
    b.list_on(&other, &[5201], "fd7a::1");
    assert!(
        b.forwards
            .forward(&task, 5200)
            .await
            .unwrap()
            .address
            .starts_with("tcFAKE")
    );
    assert!(
        b.forwards
            .forward(&other, 5201)
            .await
            .unwrap()
            .address
            .starts_with("tcFAKE")
    );
    assert_eq!(
        args_of(b.dir.path()).trim().split('\n').collect::<Vec<_>>(),
        [
            "--json serve --key=new 5200:192.168.1.5:5200",
            "--json serve --key=new 5201:[fd7a::1]:5201"
        ]
    );
}

#[tokio::test]
async fn says_why_it_cant_share_a_server_on_another_address_without_port_mappings() {
    let help = with_help(HELP_V070, "v0.7.0");
    let b = board(Some(&help));
    let task = b.task();
    let other = b.task();
    b.list_on(&task, &[5300], "192.168.1.5");
    let e = b.forwards.forward(&task, 5300).await.unwrap_err();
    assert_eq!(
        reason(e),
        "listens only on 192.168.1.5; tailcat v0.7.0 can only share servers on localhost"
    );
    assert!(!args_file(b.dir.path()).exists());
    // One on every address it shares as before.
    b.list_on(&other, &[5301], "0.0.0.0");
    assert!(
        b.forwards
            .forward(&other, 5301)
            .await
            .unwrap()
            .address
            .starts_with("tcFAKE")
    );
    assert_eq!(args_of(b.dir.path()), "--json serve --key=new 5301\n");
}

#[tokio::test]
async fn says_tailcat_isnt_installed_when_asked_to_share_a_server_on_another_address() {
    let b = board(None);
    let task = b.task();
    b.list_on(&task, &[5400], "192.168.1.5");
    let r = reason(b.forwards.forward(&task, 5400).await.unwrap_err());
    assert!(r.contains("tailcat isn't installed on this host"), "{r}");
}
