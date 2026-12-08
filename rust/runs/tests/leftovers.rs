//! Leftovers.test.ts (HA-186): a done task's test servers, their shims and agents are stopped, and nothing else is.
//! Real processes: fakes started by this file (with Node), each marked with this run's marker in its environment, and
//! only those are ever signalled. Each fake also exits once this test process has gone, so a failed test leaves none.
//! (The file's other cases are TaskTmp's: its folder's removal and sweep, which aren't in this crate.)

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use huntaway_runs::leftovers::{LeftoverProc, LeftoverScope, Leftovers, folders_in};

/// Ends a fake once the test process (`IA_LT_PARENT`) has gone. No quotes, so it nests in the fakes' `-e` strings.
const WATCH: &str = "const P=+process.env.IA_LT_PARENT;setInterval(()=>{try{process.kill(P,0)}catch{process.exit(0)}},200);";

/// A fake server: starts a child (as a TS server's `sh` wrapper starts `node`), then waits to be stopped.
fn server_js() -> String {
    format!(
        r#"const {{ spawn }} = require("node:child_process");
{WATCH}
const tag = process.argv[process.argv.indexOf("--name") + 1];
spawn(process.execPath, ["-e", "{WATCH} setInterval(() => {{}}, 1e9) /* fake:" + tag + "-child */"], {{ stdio: "ignore" }});
setInterval(() => {{}}, 1e9);
"#
    )
}

/// A fake ia-shim: starts its agent in a process group of its own, which starts a helper in it.
fn shim_js() -> String {
    format!(
        r#"const {{ spawn }} = require("node:child_process");
{WATCH}
const tag = process.argv[process.argv.length - 1];
const helper = "{WATCH} require('node:child_process').spawn(process.execPath, ['-e', '{WATCH} setInterval(() => {{}}, 1e9) /* fake:" + tag + "-helper */'], {{ stdio: 'ignore' }}); setInterval(() => {{}}, 1e9)";
spawn(process.execPath, ["-e", helper + " /* fake:" + tag + "-agent */"], {{ stdio: "ignore", detached: true }});
setInterval(() => {{}}, 1e9);
"#
    )
}

struct Run {
    marker: String,
    /// Each waits on one fake, so one that's stopped is gone at once and no zombie `ps` still lists.
    children: Vec<std::thread::JoinHandle<()>>,
}

impl Run {
    fn new() -> Run {
        Run {
            marker: format!(
                "IA_LEFTOVERS_TEST_RUN={}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ),
            children: vec![],
        }
    }

    /// Starts a fake, marked as this run's, in a process group of its own.
    fn start(&mut self, args: &[&str], cwd: Option<&Path>) {
        let (k, v) = self.marker.split_once('=').unwrap();
        let mut c = Command::new("node");
        c.args(args)
            .env(k, v)
            .env("IA_LT_PARENT", std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        if let Some(d) = cwd {
            c.current_dir(d);
        }
        let mut child = c.spawn().expect("node runs");
        self.children.push(std::thread::spawn(move || {
            let _ = child.wait();
        }));
    }

    fn mine(&self, pid: i32) -> bool {
        std::fs::read(format!("/proc/{pid}/environ"))
            .map(|e| {
                String::from_utf8_lossy(&e)
                    .split('\0')
                    .any(|kv| kv == self.marker)
            })
            .unwrap_or(false)
    }

    /// This run's fakes running now, by their tags.
    async fn fakes(&self, l: &Leftovers) -> HashMap<String, LeftoverProc> {
        let mut out = HashMap::new();
        for p in l.list().await.unwrap_or_default() {
            if let Some(tag) = tag_of(&p)
                && self.mine(p.pid)
            {
                out.insert(tag, p);
            }
        }
        out
    }

    /// Waits (up to a minute: they're real processes, and the machine may be loaded) until the fakes tagged `tags` are
    /// all running.
    async fn running(&self, l: &Leftovers, tags: &[String]) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            let f = self.fakes(l).await;
            if tags.iter().all(|t| f.contains_key(t)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let f = self.fakes(l).await;
        let missing: Vec<&String> = tags.iter().filter(|t| !f.contains_key(*t)).collect();
        panic!("these didn't start: {missing:?}");
    }

    /// Stops every fake of this run that's left.
    async fn clean(&mut self, l: &Leftovers) {
        for _ in 0..5 {
            let left: Vec<LeftoverProc> = self.fakes(l).await.into_values().collect();
            if left.is_empty() {
                break;
            }
            l.stop(&left, Duration::from_secs(2)).await;
        }
        for c in self.children.drain(..) {
            let _ = c.join();
        }
    }
}

/// A fake's tag: an agent's command line has its helper's tag in it too, before its own.
fn tag_of(p: &LeftoverProc) -> Option<String> {
    let re = regex::Regex::new(r"/\* fake:(\S+) \*/").unwrap();
    if let Some(m) = re.captures_iter(&p.cmd).last() {
        return Some(m[1].to_owned());
    }
    let re = regex::Regex::new(r"--name (\S+)|-- agent (\S+)$").unwrap();
    let m = re.captures(&p.cmd)?;
    m.get(1).or(m.get(2)).map(|t| t.as_str().to_owned())
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[tokio::test]
async fn a_tasks_servers_shims_and_agents_are_stopped_and_nothing_else() {
    stops_a_tasks_and_nothing_else(Leftovers::new()).await;
}

/// The same with `ps` and `lsof`, as on macOS.
#[tokio::test]
async fn a_tasks_servers_shims_and_agents_are_stopped_without_proc_too() {
    for tool in ["ps", "lsof"] {
        if Command::new(tool).arg("-v").output().is_err() {
            eprintln!("skipped: no {tool} here");
            return;
        }
    }
    stops_a_tasks_and_nothing_else(Leftovers::with_ps()).await;
}

async fn stops_a_tasks_and_nothing_else(leftovers: Leftovers) {
    // The test tells its own fakes by `/proc`.
    if !cfg!(target_os = "linux") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("leftovers");
    let troot = base.join("tmp-root");
    let mine = troot.join("aaaaaaaaaaaa");
    let theirs = troot.join("bbbbbbbbbbbb");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::create_dir_all(&theirs).unwrap();
    // The board names the temp folder through a link; some processes name it either way.
    let link = base.join("link");
    std::os::unix::fs::symlink(&troot, &link).unwrap();
    let wt = base.join("worktrees/1-task");
    let other_wt = base.join("worktrees/2-other");
    let board = base.join("board");
    let elsewhere = base.join("release");
    let main = |d: &Path| d.join("server-ts/src/main.js");
    for d in [&wt, &other_wt, &elsewhere] {
        write(&main(d), &server_js());
    }
    let wt_shim = wt.join("server/target/debug/ia-shim");
    write(&wt_shim, &shim_js());
    write(&elsewhere.join("ia-shim"), &shim_js());
    let stopped = [
        "by-tmp",
        "by-link",
        "by-wt",
        "relative",
        "shim-of-dead",
        "shim-by-wt",
    ];
    let kept = ["their-tmp", "their-wt", "board", "board-shim", "their-shim"];

    let mut run = Run::new();
    let serve = |exe: String, data: String, tag: &str| -> Vec<String> {
        [
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--data-dir",
            &data,
            "--name",
            tag,
        ]
        .iter()
        .map(|w| (*w).to_owned())
        .fold(vec![exe], |mut v, w| {
            v.push(w);
            v
        })
    };
    let shim = |exe: String, run_dir: String, tag: &str| -> Vec<String> {
        vec![exe, run_dir, "--".into(), "agent".into(), tag.into()]
    };
    let mut start = |args: Vec<String>, cwd: Option<&Path>| {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        run.start(&a, cwd);
    };
    // Its data in the temp folder, by its real path and through the link; a release build, not the worktree's.
    start(
        serve(s(&main(&elsewhere)), s(&mine.join("ia-test-1")), "by-tmp"),
        None,
    );
    start(
        serve(
            s(&main(&elsewhere)),
            s(&link.join("aaaaaaaaaaaa/ia-test-2")),
            "by-link",
        ),
        None,
    );
    // The worktree's build, with its data in a custom folder.
    start(
        serve(s(&main(&wt)), s(&base.join("custom/ia-test-3")), "by-wt"),
        None,
    );
    // Started in the worktree, by relative paths.
    start(
        serve(
            "server-ts/src/main.js".into(),
            "rel-data".into(),
            "relative",
        ),
        Some(&wt),
    );
    // A run of a server already gone, in the temp folder, and one by the worktree's ia-shim elsewhere.
    start(
        shim(
            s(&elsewhere.join("ia-shim")),
            s(&link.join("aaaaaaaaaaaa/ia-test-9/runs/r1")),
            "shim-of-dead",
        ),
        None,
    );
    start(
        shim(
            s(&wt_shim),
            s(&base.join("custom/ia-test-3/runs/r2")),
            "shim-by-wt",
        ),
        None,
    );
    // Left alone: another task's temp folder (even on this worktree's build), another worktree's server, the board
    // itself (on this worktree's build), the board's own runs, and another task's run.
    start(
        serve(s(&main(&wt)), s(&theirs.join("ia-test-4")), "their-tmp"),
        None,
    );
    start(
        serve(
            s(&main(&other_wt)),
            s(&base.join("custom/ia-test-5")),
            "their-wt",
        ),
        None,
    );
    start(serve(s(&main(&wt)), s(&board), "board"), None);
    start(
        shim(s(&wt_shim), s(&board.join("runs/r3")), "board-shim"),
        None,
    );
    start(
        shim(
            s(&elsewhere.join("ia-shim")),
            s(&theirs.join("ia-test-4/runs/r4")),
            "their-shim",
        ),
        None,
    );

    let shims = ["shim-of-dead", "shim-by-wt", "board-shim", "their-shim"];
    let servers: Vec<&str> = stopped
        .iter()
        .chain(&kept)
        .copied()
        .filter(|t| !shims.contains(t))
        .collect();
    let mut all: Vec<String> = servers.iter().map(|t| (*t).to_owned()).collect();
    all.extend(servers.iter().map(|t| format!("{t}-child")));
    all.extend(shims.iter().map(|t| (*t).to_owned()));
    all.extend(
        shims
            .iter()
            .flat_map(|t| [format!("{t}-agent"), format!("{t}-helper")]),
    );
    run.running(&leftovers, &all).await;
    let ours = |tag: &str| {
        stopped
            .iter()
            .any(|s| tag == *s || tag.starts_with(&format!("{s}-")))
    };

    let scope = LeftoverScope {
        tmp: vec![s(&link.join("aaaaaaaaaaaa"))],
        worktrees: vec![s(&wt)],
        data_dir: s(&board),
        tmp_root: Some(s(&link)),
    };
    let by_tag: HashMap<i32, String> = run
        .fakes(&leftovers)
        .await
        .into_iter()
        .map(|(t, p)| (p.pid, t))
        .collect();
    let listed = leftovers.list().await.unwrap();
    let mut found: Vec<String> = leftovers
        .find(&listed, &scope)
        .await
        .iter()
        .filter_map(|p| by_tag.get(&p.pid).cloned())
        .collect();
    found.sort();
    let mut want: Vec<String> = all.iter().filter(|t| ours(t)).cloned().collect();
    want.sort();
    let check = found == want;

    // The task folders the processes name.
    let mut folders: Vec<String> = folders_in(&listed, &[s(&troot)]).into_iter().collect();
    folders.sort();

    let gone = leftovers.stop_task(&scope, "test", None).await;
    let left = run.fakes(&leftovers).await;
    let ours_left: Vec<&String> = left.keys().filter(|t| ours(t)).collect();
    let others_gone: Vec<&String> = all
        .iter()
        .filter(|t| !ours(t) && !left.contains_key(*t))
        .collect();
    run.clean(&leftovers).await;
    assert!(check, "found {found:?}, wanted {want:?}");
    assert!(gone.len() >= want.len());
    assert!(
        ours_left.is_empty(),
        "the task's processes are stopped: {ours_left:?}"
    );
    assert!(
        others_gone.is_empty(),
        "the others are left alone: {others_gone:?}"
    );
    assert_eq!(folders, ["aaaaaaaaaaaa", "bbbbbbbbbbbb"]);
}
