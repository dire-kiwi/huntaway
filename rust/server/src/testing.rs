//! A board to test on: its own data folder, gone with it, and nothing running.

use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};

use crate::app::{App, Inner};
use crate::platform::config::Config;
use crate::platform::row::Rows;
use crate::platform::{text::uuid, time};
use crate::runs::run;
use crate::threads::store::{Metas, Written, patched, text};

pub struct Board {
    app: App,
    dir: String,
}
impl Deref for Board {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}
impl Drop for Board {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Puts a program there.
pub fn script(path: &str, text: &str) {
    std::fs::write(path, text).expect("a program");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("a program to run");
}

pub async fn board() -> Board {
    board_with(|_| ()).await
}
pub async fn board_with(change: impl FnOnce(&mut Config)) -> Board {
    let dir = format!("{}/huntaway-test-{}", std::env::temp_dir().display(), uuid());
    let mut config = Config {
        data_dir: format!("{dir}/data"),
        home: dir.clone(),
        task_tmp_root: Some(format!("{dir}/task-tmp")),
        more_env: vec![("GIT_SSH_COMMAND".into(), format!("{dir}/ssh")), ("GIT_SSH_VARIANT".into(), "ssh".into())],
        host: "127.0.0.1".into(),
        // No host is looked for on the network a test runs on.
        no_discovery: true,
        // Not there unless a test puts one there: nothing here runs the ones on this computer.
        gh_bin: format!("{dir}/gh"),
        claude_bin: format!("{dir}/claude"),
        shim_bin: Some(format!("{dir}/ia-shim")),
        ..Config::default()
    };
    change(&mut config);
    let app = Inner::open(config, &|_| {}).await.expect("a board opens");
    app.tx(|t| t.run("INSERT INTO profiles (id, name, created_at) VALUES ('p', 'Test', ?)", [time::now()])).expect("a profile");
    Board { app, dir }
}

impl Board {
    /// Has `gh` answer each query with this, a job's log with a line, and note the `gh pr` commands it is given.
    pub fn fake_gh(&self, answer: &Value) {
        let home = &self.config.home;
        std::fs::write(format!("{home}/answer.json"), answer.to_string()).expect("an answer");
        let log = "test\\tRun tests\\t2026-11-01T01:02:05.0000000Z FAILED a::b\\n";
        let script =
            format!("#!/bin/sh\ncase \"$1\" in\n  api) cat {home}/answer.json ;;\n  run) printf '{log}' ;;\n  pr) echo \"$@\" >> {home}/calls ;;\nesac\n");
        self::script(&self.config.gh_bin, &script);
    }
    /// Ends a thread's run as if its agent had: its id.
    pub fn end_run(&self, thread: &str) -> String {
        self.tx(|t| {
            let run = run::latest(t, thread)?.expect("a run").id;
            run::end(t, &run, &time::now())?;
            t.run("UPDATE tasks SET running = 0 WHERE id = ?", [thread])?;
            Ok(run)
        })
        .expect("an ended run")
    }
    /// A scratch thread with this id.
    pub fn thread(&self, id: &str) {
        let now = time::now();
        self.tx(|t| {
            t.run(
                "INSERT INTO tasks (id, profile_id, task_type, title, last_activity_at, created_at, updated_at) VALUES (?1, 'p', 'scratch', 'A thread', ?2, ?2, ?2)",
                [id, &now],
            )
        })
        .expect("a thread");
    }
}

/// A thread's items and requests with events applied to them, for what is checked without a board.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub items: Vec<Value>,
    pub requests: Vec<Value>,
    pub metas: Metas,
}
impl Snapshot {
    pub fn apply(&mut self, events: &[Value]) {
        let put = |all: &mut Vec<Value>, new: Value| match all.iter_mut().find(|x| x["id"] == new["id"]) {
            Some(slot) => *slot = new,
            None => all.push(new),
        };
        for e in events {
            match text(e, "type") {
                "item.added" => put(&mut self.items, e["item"].clone()),
                "item.updated" => {
                    if let Some(item) = self.items.iter_mut().find(|i| i["id"] == e["item_id"])
                        && let Some(next) = patched(item, &e["patch"])
                    {
                        *item = next;
                    }
                }
                "request.opened" => put(&mut self.requests, e["request"].clone()),
                "request.resolved" => {
                    if let Some(r) = self.requests.iter_mut().find(|r| r["id"] == e["request_id"]) {
                        r["resolution"] = e["resolution"].clone();
                    }
                }
                _ => {}
            }
        }
    }

    pub fn write(&mut self, written: &Written) {
        self.apply(&written.events);
        self.metas.extend(written.metas.clone());
    }
}

/// A recorded session of an agent, with the thread it makes (`packages/testing/fixtures/threads`).
pub struct Scenario {
    pub name: String,
    pub fixture: Value,
    pub session: Vec<Value>,
    pub expected: Snapshot,
}
pub fn scenarios(agent: &str) -> Vec<Scenario> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/testing/fixtures/threads").join(agent);
    let mut dirs: Vec<_> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().path()).collect();
    dirs.sort();
    let read = |dir: &std::path::Path, file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
    let lines = |text: String| -> Vec<Value> { text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect() };
    dirs.iter()
        .map(|dir| {
            let mut expected = Snapshot::default();
            expected.apply(&lines(read(dir, "expected.jsonl")));
            Scenario {
                name: dir.file_name().unwrap().to_string_lossy().into_owned(),
                fixture: serde_json::from_str(&read(dir, "fixture.json")).unwrap(),
                session: lines(read(dir, "session.jsonl")),
                expected,
            }
        })
        .collect()
}
/// An item without what differs between a recording and a replay.
pub fn plain(item: &Value) -> Value {
    let mut out = item.clone();
    let fields = out.as_object_mut().unwrap();
    // The last five are what other makers of threads write, which the contract leaves out.
    for k in ["created_at", "metadata", "client_id", "turn_id", "session", "usage", "user_messages"] {
        fields.remove(k);
    }
    if item["type"] != "tool_call" {
        fields.remove("id");
    }
    if let Some(s) = out["subagent"].as_object_mut() {
        s.remove("ended_at");
    }
    if out["subagent"].is_null() {
        out.as_object_mut().unwrap().remove("subagent");
    }
    if let Some(changes) = out.get_mut("changes").and_then(Value::as_array_mut) {
        for c in changes {
            *c = json!({"path": c["path"]});
        }
    }
    out
}
