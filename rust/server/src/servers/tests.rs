use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use super::*;
use crate::runs::run::Kind;
use crate::testing::{Board, board};

fn listed(port: i64, pid: i64, since: &str, address: &str) -> TaskServer {
    TaskServer { port, address: address.into(), pid, pgid: pid, command: "x".into(), since: since.into(), detached: true, forwarded: None }
}

#[test]
fn a_server_keeps_when_it_was_first_seen_and_is_shown_once_for_its_port() {
    let at = |port, pid, since: &str| listed(port, pid, since, "127.0.0.1");
    let before = [at(3000, 1, "a")];
    assert_eq!(shown(&before, &[at(3000, 1, "b")]), None);
    let more = [at(4000, 2, "b"), at(3000, 1, "b"), listed(3000, 1, "b", "::")];
    assert_eq!(shown(&before, &more), Some(vec![at(3000, 1, "a"), at(4000, 2, "b")]));
    assert_eq!(shown(&before, &[]), Some(vec![]));
    let local = listed(3000, 2, "a", "0.0.0.0");
    assert_eq!(shown(&[], &[listed(3000, 1, "a", "192.168.1.5"), local.clone()]), Some(vec![local]));
    // That it is shared is by its port.
    let shared = |s: TaskServer| TaskServer { forwarded: Some("then".into()), ..s };
    let before = [shared(at(3000, 1, "a"))];
    assert_eq!(shown(&before, &[at(3000, 2, "b"), at(4000, 3, "b")]), Some(vec![shared(at(3000, 2, "b")), at(4000, 3, "b")]));
}

#[test]
fn only_what_the_agents_left_running_is_stopped() {
    // Numbers that no real process has.
    const N: u32 = 900_000_000;
    let p = |pid: u32, parent: u32, cmd: &str| Process {
        pid: N + pid,
        parent: if parent == 1 { 1 } else { N + parent },
        group: N + pid,
        argv: Some(cmd.split(' ').map(str::to_owned).collect()),
        cmd: cmd.into(),
        ..Process::default()
    };
    let all = [
        p(10, 1, "systemd --user"),
        p(20, 10, "node main.ts serve"),
        p(21, 20, "git status"),
        p(30, 10, "/opt/huntaway serve --data-dir /d"),
        p(40, 1, "/x/ia-shim /d/runs/r -- claude"),
        p(41, 40, "claude"),
        p(42, 41, "bash -c dev"),
        p(50, 1, "node vite"),
        p(60, 1, "node vite"),
    ];
    let named = all.iter().map(|p| (p.pid, Some(if p.pid == N + 60 { "other" } else { "t" }.to_owned()))).collect();
    let left = |own: &[u32]| left_running(&all, &named, "t", N + 20, &own.iter().map(|p| N + p).collect()).iter().map(|p| p.pid - N).collect::<Vec<_>>();
    assert_eq!((left(&[]), left(&[50])), (vec![50], vec![]));
}

/// A program of a task's that listens on a port, and its port.
async fn dev_server(task: &str, detached: bool) -> (Child, i64) {
    let listens = "import socket,sys; s=socket.create_server(('127.0.0.1', 0)); print(s.getsockname()[1], flush=True); sys.stdin.read()";
    let mut command = Command::new("python3");
    command.args(["-I", "-c", listens]).env("HUNTAWAY_TASK_ID", task).stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true);
    if detached {
        command.process_group(0);
    }
    let mut child = command.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let port = lines.next_line().await.unwrap().unwrap().parse().unwrap();
    (child, port)
}
fn servers_of(b: &Board, task: &str) -> Vec<TaskServer> {
    b.read(|t| repo::need(t, task)).unwrap().servers
}

#[tokio::test]
async fn a_tasks_server_is_found_and_stopped() {
    if !SUPPORTED {
        return;
    }
    let b = board().await;
    let id = crate::platform::text::uuid();
    b.thread(&id);
    let (mut child, port) = dev_server(&id, true).await;
    scan(&b).await.unwrap();
    assert_eq!(servers_of(&b, &id), []);
    run_ended(&b, &id);
    scan(&b).await.unwrap();
    let found = servers_of(&b, &id);
    let pid = i64::from(child.id().unwrap());
    assert_eq!((found[0].port, found[0].pid, found[0].pgid, found[0].detached), (port, pid, pid, true));
    assert!(found[0].command.starts_with("python3 -I -c import socket"));
    assert_eq!(stop(&b, &id, 0).await.unwrap_err().text(), "bad port");
    assert_eq!(stop(&b, &id, 1).await.unwrap_err().text(), "server 1 not found");
    stop(&b, &id, port).await.unwrap();
    child.wait().await.unwrap();
    assert_eq!(stop(&b, &id, port).await.unwrap_err().text(), "that server isn't running any more");
    assert_eq!(servers_of(&b, &id), []);
}

#[tokio::test]
async fn a_live_runs_server_is_stopped_alone() {
    if !SUPPORTED {
        return;
    }
    let b = board().await;
    let id = crate::platform::text::uuid();
    b.thread(&id);
    b.tx(|t| run::insert(t, "r", &id, Kind::Prompt, 0, &time::now())).unwrap();
    let dir = b.dir.run("r");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pid"), std::process::id().to_string()).unwrap();
    let (mut child, port) = dev_server(&id, false).await;
    scan(&b).await.unwrap();
    let found = servers_of(&b, &id);
    assert_eq!((found.len(), found[0].port, found[0].detached), (1, port, false));
    // Its group is the agent's too, which is this test.
    stop(&b, &id, port).await.unwrap();
    child.wait().await.unwrap();
}

#[tokio::test]
async fn a_server_is_shared_while_it_is_there() {
    let b = crate::testing::board_with(|c| {
        c.tailcat_bin = format!("{}/tailcat", c.home);
        std::fs::create_dir_all(&c.home).unwrap();
        crate::testing::script(&c.tailcat_bin, "#!/bin/sh\necho '{\"listenAddr\":\"tcFAKE\"}'\necho \"$@\" >&2\nexec sleep 60\n");
    })
    .await;
    b.thread("t");
    show(&b, "t", |_| Some(vec![listed(4173, 7, "a", "127.0.0.1")])).unwrap();
    let made = forward::forward(&b, "t", 4173).await.unwrap();
    assert_eq!((made.address.as_str(), made.port), ("tcFAKE", 4173));
    assert_eq!(servers_of(&b, "t")[0].forwarded, made.since);
    assert_eq!(forward::forward(&b, "t", 4173).await.unwrap(), made);
    forward::reset(&b).unwrap();
    assert_eq!(servers_of(&b, "t")[0].forwarded, None);
}
