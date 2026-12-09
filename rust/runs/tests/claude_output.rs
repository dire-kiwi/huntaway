//! The Claude driver's line handler (runs/claude/output.ts) against the TypeScript's: the lines fake-claude wrote for
//! three runs on a TypeScript test server (`--seed --fake-claude`: task TES-1 sent "fake-subagent" twice, TES-2
//! "fake-ask-permission", its run left waiting on the prompt; tests/fixtures/ts-claude-thread), replayed through
//! `ClaudeOutput` with the board's own messages written where the TypeScript wrote them, give the thread the
//! TypeScript server answered `threads.page` with, and the same run rows. Then a run of this crate's fake-claude under
//! ia-shim, launched as the Claude driver launches it, followed, and watched: the thread fills as it works.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::{TestRuns, ensure_shim, fake_claude};
use huntaway_agents::claude::launch::{ClaudeLaunchInput, claude_launch};
use huntaway_platform::db::Db;
use huntaway_protocol::thread::{Item, ThreadEvent, ThreadMessage};
use huntaway_runs::claude::{ClaudeOutput, NoHooks};
use huntaway_runs::follower::RunFollower;
use huntaway_runs::output::RunOutput;
use huntaway_runs::shim::ProcessSpec;
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::{Threads, UserMessageMeta};
use serde_json::{Map, Value, json};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/ts-claude-thread"
);

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
}

fn task(db: &Db, id: &str) {
    db.tx(|tx| -> rusqlite::Result<()> {
        tx.execute(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', '2026-11-29T12:59:00.000Z')",
            [],
        )?;
        tx.execute(
            "INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'A task', 'in_progress', 1, '2026-11-29T12:59:00.000Z', '2026-11-29T12:59:00.000Z', '2026-11-29T12:59:00.000Z')",
            [id],
        )?;
        Ok(())
    })
    .unwrap();
}

/// A run of `task` as Runs starts one: inserted, its folder made with the prompt it awaits, running.
fn start(t: &TestRuns, id: &str, task: &str, awaited: &str) -> Run {
    t.repo
        .insert(&NewRun {
            id: id.into(),
            task_id: task.into(),
            kind: RunKind::Prompt,
            hops: 0,
            created_at: "2026-11-29T12:59:00.000Z".into(),
        })
        .unwrap();
    let folder = t.dir.folder(id);
    folder.make().unwrap();
    folder.set_awaited(Some(awaited)).unwrap();
    t.repo.set_phase(id, RunPhase::Running).unwrap();
    t.repo.get(id).unwrap().unwrap()
}

/// Each line of `out`, handed to `output` with the offset after it, as the follower does.
async fn replay(output: &ClaudeOutput, run: &Run, out: &str) {
    let mut end = 0u64;
    for line in out.split_inclusive('\n') {
        end += line.len() as u64;
        let text = line.strip_suffix('\n').unwrap_or(line);
        if text.trim().is_empty() {
            continue;
        }
        output.handle(run, text, end).await.unwrap();
    }
}

/// A thread's JSON as compared: `legacy:<n>` ids renumbered in the order they first appear (the write numbers are
/// board-wide, and the TypeScript board numbered other tasks' writes between these), without the times.
fn normalized(v: &Value) -> Value {
    let mut numbers: Vec<String> = vec![];
    fn walk(v: &Value, numbers: &mut Vec<String>) -> Value {
        match v {
            Value::String(s) => {
                if let Some(rest) = s.strip_prefix("legacy:") {
                    let (n, block) = rest
                        .split_once(':')
                        .map_or((rest, None), |(n, b)| (n, Some(b)));
                    let at = match numbers.iter().position(|x| x == n) {
                        Some(at) => at,
                        None => {
                            numbers.push(n.to_owned());
                            numbers.len() - 1
                        }
                    };
                    return Value::String(match block {
                        Some(b) => format!("legacy:#{at}:{b}"),
                        None => format!("legacy:#{at}"),
                    });
                }
                v.clone()
            }
            Value::Array(a) => Value::Array(a.iter().map(|x| walk(x, numbers)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "created_at" | "ended_at"))
                    .map(|(k, x)| (k.clone(), walk(x, numbers)))
                    .collect::<Map<_, _>>(),
            ),
            other => other.clone(),
        }
    }
    walk(v, &mut numbers)
}

fn run_columns(t: &TestRuns, id: &str) -> Value {
    let r = t.repo.get(id).unwrap().unwrap();
    json!({
        "id": r.id, "out_offset": r.out_offset, "stop": r.stop.as_str(), "between_turns": i64::from(r.between_turns),
        "saw_result": i64::from(r.saw_result), "result_error": r.result_error, "session_id": r.session_id,
        "session_cost": r.session_cost.map(|c| c as i64), "cost_usd": r.cost_usd as i64,
        "code_mode": i64::from(r.code_mode), "agent_at": r.agent_at,
    })
}

#[tokio::test]
async fn the_typescripts_lines_make_the_typescripts_thread() {
    let t = TestRuns::new();
    let threads = Arc::new(Threads::new(t.db.clone(), "boot", Arc::new(NoTaskEvents)));
    let output = ClaudeOutput::new(
        t.db.clone(),
        t.dir.clone(),
        threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(NoHooks),
    );
    let (tes1, tes2) = (
        "4c5783d2-5b99-4d32-9c2a-03dd892a5f43",
        "0148a689-34ca-4e05-afbb-2f2565804b02",
    );
    task(&t.db, tes1);
    task(&t.db, tes2);
    let say = |task: &str, text: &str| {
        threads
            .user_message(task, text, &UserMessageMeta::default())
            .unwrap();
    };
    // In the order the TypeScript board wrote them: TES-1's first message and run, TES-2's (left waiting), TES-1's
    // second.
    say(tes1, "Go on: fake-subagent");
    let run1 = start(
        &t,
        "613b9e49-3885-4b57-91df-4a7d6575960b",
        tes1,
        "a04568fc-f849-4b75-840f-20795fbf94bf",
    );
    replay(&output, &run1, &fixture("tes-1-run-1.jsonl")).await;
    t.repo.end(&run1.id, "2026-11-29T12:59:30.000Z").unwrap();
    output.released(&run1);
    say(tes2, "Please fake-ask-permission");
    let run3 = start(
        &t,
        "10351d3d-171b-4211-89a4-dc424f4599d1",
        tes2,
        "c402c936-c751-4f14-a43b-0647e607e977",
    );
    replay(&output, &run3, &fixture("tes-2-run-1.jsonl")).await;
    say(tes1, "Again — fake-subagent ✨ 😀");
    let run2 = start(
        &t,
        "40b1bebc-6b8d-4c50-8364-788e513ea117",
        tes1,
        "b3f439c4-cd2d-4532-9934-2dc200aef70b",
    );
    replay(&output, &run2, &fixture("tes-1-run-2.jsonl")).await;

    let page = serde_json::to_value(threads.page(tes1, 100, 100).unwrap()).unwrap();
    let want: Value = serde_json::from_str(&fixture("tes-1-page.json")).unwrap();
    assert_eq!(page["items"].as_array().map(Vec::len), Some(10));
    assert_eq!(
        (page["seq"].clone(), want["seq"].clone()),
        (json!(18), json!(18))
    );
    assert_eq!(
        serde_json::to_string_pretty(&normalized(&page)).unwrap(),
        serde_json::to_string_pretty(&normalized(&want)).unwrap()
    );
    // TES-2's request is the board's (AgentRequests, R3.4): its items are the translator's.
    let page = serde_json::to_value(threads.page(tes2, 100, 100).unwrap()).unwrap();
    let want: Value = serde_json::from_str(&fixture("tes-2-page.json")).unwrap();
    assert_eq!(
        serde_json::to_string(&normalized(&page["items"])).unwrap(),
        serde_json::to_string(&normalized(&want["items"])).unwrap()
    );
    // The runs' rows as the TypeScript left them, but for what R3.4 writes (the turn's `write_no`).
    let want: Vec<Value> = serde_json::from_str(&fixture("runs.json")).unwrap();
    for w in want {
        let mut w = w.as_object().unwrap().clone();
        w.remove("kind");
        w.remove("write_no");
        assert_eq!(run_columns(&t, w["id"].as_str().unwrap()), Value::Object(w));
    }
    // The task's session, as its runs' results left it.
    let session: Option<String> =
        t.db.read(|c| {
            c.query_row("SELECT session_id FROM tasks WHERE id = ?1", [tes1], |r| {
                r.get(0)
            })
        })
        .unwrap();
    assert_eq!(
        session.as_deref(),
        Some("a4f472c4-a961-4c75-9b35-83718c52318f")
    );
}

/// A fresh board's thread and run row after `out` is replayed as task-1's run-1.
async fn replayed(out: &str) -> (Value, Value) {
    let t = TestRuns::new();
    let threads = Arc::new(Threads::new(t.db.clone(), "boot", Arc::new(NoTaskEvents)));
    let output = ClaudeOutput::new(
        t.db.clone(),
        t.dir.clone(),
        threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(NoHooks),
    );
    task(&t.db, "task-1");
    let run = start(&t, "run-1", "task-1", "nothing");
    replay(&output, &run, out).await;
    let page = serde_json::to_value(threads.page("task-1", 100, 100).unwrap()).unwrap();
    let mut row = run_columns(&t, "run-1");
    row.as_object_mut().unwrap().remove("out_offset");
    (normalized(&page), row)
}

#[tokio::test]
async fn lines_with_a_cut_emoji_read_as_json_parse_reads_them() {
    // Claude Code cuts text in UTF-16 units (a tool's result cut by length), so a line may have half an emoji: a lone
    // surrogate escape, which serde_json refuses. The subagent's call and its result, the tool result that ends the
    // subagent, the reply and the turn's `result` each have one here.
    let out = fixture("tes-1-run-1.jsonl");
    let cut = out
        .replace(
            r#""description":"Look around""#,
            r#""description":"Look around\ud83d""#,
        )
        .replace(
            r##""content":"# Readme""##,
            r##""content":"# Readme\ud83d""##,
        )
        .replace(
            r#""content":"It has a README.""#,
            r#""content":"It has a README.\ud83d""#,
        )
        .replace(
            r#""text":"Fake reply to:"#,
            r#""text":"\ud83dFake reply to:"#,
        )
        .replace(
            r#""result":"Fake reply to:"#,
            r#""result":"\ud83dFake reply to:"#,
        );
    let refused = cut
        .lines()
        .filter(|l| serde_json::from_str::<Value>(l).is_err())
        .count();
    assert_eq!(refused, 6);
    let (want_page, want_row) = replayed(&out).await;
    let (page, row) = replayed(&cut).await;
    // Every line was taken in: the same thread and run, the half emoji read as U+FFFD, as a browser shows it. The turn
    // ended (`saw_result`), and the tool calls have their results.
    let text = serde_json::to_string(&page).unwrap();
    assert!(text.matches('\u{FFFD}').count() >= 5, "{text}");
    assert_eq!(text.replace('\u{FFFD}', ""), want_page.to_string());
    assert_eq!(row, want_row);
    assert_eq!(row["saw_result"], json!(1));
    let calls: Vec<Value> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "tool_call")
        .map(|i| json!([i["status"], i["result"]["content"]]))
        .collect();
    assert_eq!(
        calls,
        [
            json!(["completed", "It has a README.\u{FFFD}"]),
            json!(["completed", "# Readme\u{FFFD}"])
        ]
    );
    assert!(
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["type"] == "turn_result" && i["ok"] == json!(true))
    );
}

#[tokio::test]
async fn a_tool_input_a_thousand_objects_deep_is_recorded_without_overflowing() {
    // A tool call whose input nests 1,000 objects (the deepest JSON.parse-like read is 1024 levels): decoded,
    // translated, written into the thread and handed to the hooks, on this test's 2 MiB stack, the size of a tokio
    // worker's. A debug build aborted the whole server on it (serde_json::from_value of the line on the worker's
    // stack), and again on every restart, which reads the line again.
    let levels = 1000;
    let deep = format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels));
    let line = format!(
        r#"{{"type":"assistant","session_id":"s-1","uuid":"u-1","parent_tool_use_id":null,"message":{{"id":"msg_1","role":"assistant","model":"haiku","content":[{{"type":"tool_use","id":"toolu_deep","name":"Bash","input":{{"command":"ls","deep":{deep}}}}}]}}}}"#
    );
    let t = TestRuns::new();
    let threads = Arc::new(Threads::new(t.db.clone(), "boot", Arc::new(NoTaskEvents)));
    let output = ClaudeOutput::new(
        t.db.clone(),
        t.dir.clone(),
        threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(NoHooks),
    );
    task(&t.db, "task-1");
    let run = start(&t, "run-1", "task-1", "nothing");
    let out = format!(
        "{}\n{line}\n",
        fixture("tes-1-run-1.jsonl").lines().nth(1).unwrap()
    );
    replay(&output, &run, &out).await;
    // The call is in the thread, its input stored whole (read as text: a Value this deep is only handled on a grown
    // stack).
    let data: String = t
        .db
        .read(|c| {
            c.query_row(
                "SELECT data FROM thread_items WHERE task_id = 'task-1' AND data LIKE '%toolu_deep%'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(data.contains(r#""type":"tool_call""#), "{}", &data[..200]);
    assert!(data.contains(&deep), "the input isn't stored whole");
    // The thread's page, read back and written as the RPC answer is, here too.
    let page = serde_json::to_string(&threads.page("task-1", 100, 100).unwrap()).unwrap();
    assert!(page.contains(&deep));
    let offset = run_columns(&t, "run-1")["out_offset"].as_u64().unwrap();
    assert_eq!(offset, out.len() as u64);
}

#[tokio::test]
async fn a_line_read_again_after_a_crash_adds_nothing_twice() {
    let t = TestRuns::new();
    let threads = Arc::new(Threads::new(t.db.clone(), "boot", Arc::new(NoTaskEvents)));
    let output = ClaudeOutput::new(
        t.db.clone(),
        t.dir.clone(),
        threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(NoHooks),
    );
    let id = "task-1";
    task(&t.db, id);
    let run = start(&t, "run-1", id, "nothing");
    let out = fixture("tes-1-run-1.jsonl");
    replay(&output, &run, &out).await;
    let once = serde_json::to_value(threads.page(id, 100, 100).unwrap()).unwrap();
    // A restarted server's handler: no state kept, the thread rebuilt from what is stored. The follower resumes at the
    // saved offset, so nothing is read again; and a run that has ended is not written to at all.
    let fresh = ClaudeOutput::new(
        t.db.clone(),
        t.dir.clone(),
        threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(NoHooks),
    );
    let saved = t.repo.get(&run.id).unwrap().unwrap().out_offset;
    assert_eq!(saved as usize, out.len());
    t.repo.end(&run.id, "2026-11-29T13:00:00.000Z").unwrap();
    let ended = t.repo.get(&run.id).unwrap().unwrap();
    replay(&fresh, &ended, &out).await;
    assert_eq!(
        serde_json::to_value(threads.page(id, 100, 100).unwrap()).unwrap(),
        once
    );
}

#[tokio::test]
async fn a_fake_claude_run_launched_as_the_driver_does_fills_its_thread() {
    let shim_bin = ensure_shim().expect("ia-shim builds (cargo build -p ia-shim)");
    let t = TestRuns::with(common::Options {
        shim_bin: Some(shim_bin),
        ..common::Options::default()
    });
    let threads = Arc::new(Threads::new(t.db.clone(), "boot", Arc::new(NoTaskEvents)));
    let output = Arc::new(ClaudeOutput::new(
        t.db.clone(),
        t.dir.clone(),
        threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(NoHooks),
    ));
    let follower = Arc::new(RunFollower::new(
        t.dir.clone(),
        t.repo.clone(),
        t.shim.clone(),
        t.changes.clone(),
        output,
    ));
    let id = t.fake_task();
    let mut watch = threads.watch(&id, 50, None).unwrap();
    let run = t
        .repo
        .insert(&NewRun {
            id: "run-fake".into(),
            task_id: id.clone(),
            kind: RunKind::Prompt,
            hops: 0,
            created_at: common::AT.into(),
        })
        .unwrap();
    let cwd = t.tmp.path().to_string_lossy().into_owned();
    let run_dir = t.dir.path(&run.id).to_string_lossy().into_owned();
    // The driver's launch, as Runs would give it the facts.
    let input: ClaudeLaunchInput = serde_json::from_value(json!({
        "run": run.id, "runDir": run_dir, "kind": "prompt",
        "task": {"id": id, "kind": "task", "merging": false, "session_id": null},
        "cwd": cwd, "program": fake_claude().to_string_lossy(), "exe": null, "home": cwd,
        "configDir": null, "apiEnv": [], "telemetryEnv": [], "tmp": null, "resumeAt": null,
        "model": "fake-model", "effort": null, "permissionMode": "bypassPermissions", "rules": null,
        "tools": {"skills_dir": null, "mcp_servers": {}, "allowed": [], "disallowed": []},
        "served": {"gh": false, "desktop": false},
        "githubAccount": null, "addDirs": [], "attachmentDirs": [],
        "prompt": "hello fake-subagent", "promptId": "prompt-1", "systemPrompt": "Be brief.",
        "mcp": {"url": "http://127.0.0.1:1/api/mcp/run-fake/", "secret": "s",
                "manifest": {"initializeResult": {}, "toolsListResult": {"tools": []}}},
    }))
    .unwrap();
    let spec = claude_launch(&input);
    // The board writes the user's message; the agent's output is the driver's.
    threads
        .user_message(&id, "hello fake-subagent", &UserMessageMeta::default())
        .unwrap();
    t.dir.prepare(&run.id, &spec.launch()).unwrap();
    let process = ProcessSpec {
        program: spec.program.clone(),
        args: spec.args.clone(),
        env: [
            ("HUNTAWAY_FAKE_CLAUDE_SLEEP".to_owned(), "0".to_owned()),
            (
                "HUNTAWAY_FAKE_CLAUDE_STREAM_SLEEP".to_owned(),
                "0".to_owned(),
            ),
        ]
        .into_iter()
        .chain(spec.env.iter().cloned())
        .collect(),
        cwd: spec.cwd.clone(),
    };
    t.shim.spawn(&run.id, &process).await.unwrap();
    t.repo.set_phase(&run.id, RunPhase::Running).unwrap();
    follower.follow(t.repo.get(&run.id).unwrap().unwrap());

    // The thread fills as the agent works: its calls, its subagent's, its reply (streamed first), the turn's end.
    let mut seen = vec![];
    let mut streamed = String::new();
    while !seen.iter().any(|s: &String| s.starts_with("turn_result")) {
        match watch.next().await.expect("the thread goes on") {
            ThreadMessage::ThreadEvent(ThreadEvent::ItemAdded(e)) => seen.push(format!(
                "{} {}",
                e.item.kind(),
                e.item.parent_id().map(|_| "(subagent)").unwrap_or("")
            )),
            ThreadMessage::ThreadPreview(p) => streamed.push_str(&p.text),
            _ => {}
        }
    }
    let stored = threads.stored(&id).unwrap();
    let kinds: Vec<&str> = stored.entries.iter().map(|e| e.item.kind()).collect();
    assert_eq!(
        kinds,
        [
            "user_message",
            "tool_call",
            "tool_call",
            "assistant_message",
            "turn_result"
        ],
        "{seen:?}"
    );
    let Item::AssistantMessage(reply) = &stored.entries[3].item else {
        panic!("a reply")
    };
    assert!(reply.text.contains("hello fake-subagent"), "{}", reply.text);
    assert_eq!(streamed, reply.text);
    let Item::ToolCall(call) = &stored.entries[1].item else {
        panic!("a call")
    };
    assert_eq!(
        (call.kind.as_str(), call.status.as_str()),
        ("subagent", "completed")
    );
    // What the lines told the run: its session, a turn ended.
    let row = t.repo.get(&run.id).unwrap().unwrap();
    assert!(row.session_id.is_some());
    assert!(row.saw_result && row.between_turns);
    // Its input closed (R3.4 does it at the turn's end), it exits, every line applied.
    t.dir.folder(&run.id).close_input().unwrap();
    let (exited, _, exit, _) = t.exited().await;
    assert_eq!((exited, exit.code), (run.id.clone(), Some(0)));
    let size = std::fs::metadata(t.dir.folder(&run.id).file("out.jsonl"))
        .unwrap()
        .len();
    assert_eq!(
        t.repo.get(&run.id).unwrap().unwrap().out_offset as u64,
        size
    );
}
