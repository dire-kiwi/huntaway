//! Golden tests of the database reads against the TS server: `fixtures/demo.sql` is a `.dump` of a TS demo board
//! (`scripts/test-server.sh --demo --no-agents`), `fixtures/ts-board-capture.jsonl` the frames of the React UI's
//! websocket to that server, and `fixtures/ts-reads.jsonl` its answers over HTTP to the read methods (`tasks.list`,
//! `tasks.get`, `profiles.list`, `projects.list`, `projects.get`). What the Rust reads give must encode to the same
//! bytes.

#[path = "../src/db.rs"]
#[allow(dead_code)]
mod db;

use db::{Db, Fail};
use huntaway_protocol::domain::{ProjectsGet, ProjectsList, TasksGet, TasksList};
use serde_json::Value;

const DEMO: &str = include_str!("fixtures/demo.sql");
const CAPTURE: &str = include_str!("fixtures/ts-board-capture.jsonl");
const READS: &str = include_str!("fixtures/ts-reads.jsonl");

fn demo() -> Db {
    Db::from_sql(DEMO).unwrap_or_else(|e| panic!("demo.sql: {e:?}"))
}

/// The raw text between `prefix` and `suffix` of `line`.
fn between<'a>(line: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    line.strip_prefix(prefix)?.strip_suffix(suffix)
}

#[test]
fn snapshot_is_the_ts_servers() {
    // The board.watch Chunk: `{"_tag":"Chunk","requestId":3,"values":[<hello>,<snapshot>]}`.
    let frame = CAPTURE
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|l| l["kind"] == "s2c")
        .map(|l| l["data"].as_str().unwrap().trim_end().to_owned())
        .find(|d| d.contains(r#""type":"snapshot""#))
        .expect("a snapshot frame in the capture");
    let at = frame.find(r#",{"type":"snapshot""#).unwrap();
    let ts = &frame[at + 1..frame.len() - 2];
    let rust = serde_json::to_string(&demo().snapshot(0).unwrap()).unwrap();
    assert_eq!(rust, ts);
}

#[test]
fn reads_are_the_ts_servers() {
    let db = demo();
    let mut checked = 0;
    for line in READS.lines() {
        let call: Value = serde_json::from_str(line).unwrap();
        let tag = call["tag"].as_str().unwrap();
        let payload = call["payload"].clone();
        let response = call["response"].as_str().unwrap();
        let rust: Result<String, Fail> = match tag {
            "tasks.list" => {
                let p: TasksList = serde_json::from_value(payload.clone()).unwrap();
                db.tasks_list(&p.filter)
                    .map(|v| serde_json::to_string(&v).unwrap())
            }
            "tasks.get" => {
                let p: TasksGet = serde_json::from_value(payload.clone()).unwrap();
                db.tasks_get(&p.id)
                    .map(|v| serde_json::to_string(&v).unwrap())
            }
            "profiles.list" => db
                .profiles_list()
                .map(|v| serde_json::to_string(&v).unwrap()),
            "projects.list" => {
                let p: ProjectsList = serde_json::from_value(payload.clone()).unwrap();
                db.projects_list(&p)
                    .map(|v| serde_json::to_string(&v).unwrap())
            }
            "projects.get" => {
                let p: ProjectsGet = serde_json::from_value(payload.clone()).unwrap();
                db.projects_get(&p)
                    .map(|v| serde_json::to_string(&v).unwrap())
            }
            other => panic!("no read for {other}"),
        };
        let head = &response[..response.find(r#","exit":"#).unwrap()];
        let success = between(
            response,
            &format!(r#"{head},"exit":{{"_tag":"Success","value":"#),
            "}}",
        );
        let failure = between(
            response,
            &format!(r#"{head},"exit":{{"_tag":"Failure","cause":[{{"_tag":"Fail","error":"#),
            "}]}}",
        );
        match (rust, success, failure) {
            (Ok(value), Some(ts), _) => assert_eq!(value, ts, "{tag} {payload}"),
            (Err(Fail::Error(e)), _, Some(ts)) => {
                assert_eq!(serde_json::to_string(&e).unwrap(), ts, "{tag} {payload}")
            }
            (rust, _, _) => panic!("{tag} {payload}: Rust gave {rust:?}, TS {response}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 28);
}
