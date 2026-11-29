//! agents/ContextMeter.test.ts, at the meter: `feed` makes the calls the run's line handler makes for each line.

use std::sync::Arc;

use huntaway_agents::claude::lines::{ClaudeLine, CompactMetadata, decode_line};
use huntaway_agents::context_meter::ContextMeter;
use huntaway_board::Areas;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Context, NewTask};
use huntaway_store::rows::run::{RunKind, RunRow};
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::{Threads, UserMessageMeta};
use serde_json::{Value, json};

const AT: &str = "2026-11-12T00:00:00.000Z";

/// A `context_stats` row: run, kind, tokens, post tokens, source, cost, start tokens.
type Stat = (
    String,
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<f64>,
    Option<i64>,
);

struct Board {
    _tmp: tempfile::TempDir,
    areas: Arc<Areas>,
    threads: Threads,
    meter: Arc<ContextMeter>,
}

impl Board {
    async fn new() -> (Board, String) {
        let tmp = tempfile::tempdir().unwrap();
        let areas = Arc::new(Areas::test(tmp.path()));
        let threads = Threads::new(areas.db.clone(), "boot", Arc::new(NoTaskEvents));
        let meter = ContextMeter::new(
            areas.db.clone(),
            Arc::new(ThreadReaders::new(areas.db.clone())),
        );
        areas
            .db
            .tx(|tx| {
                tx.execute(
                    "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
                    [AT],
                )
            })
            .unwrap();
        let input: NewTask =
            serde_json::from_value(json!({"profile_id": "p", "title": "A task"})).unwrap();
        let task = areas.tasks_create(&input, &Actor::User).await.unwrap().id;
        (
            Board {
                _tmp: tmp,
                areas,
                threads,
                meter,
            },
            task,
        )
    }

    /// A run of `task`, started now.
    fn new_run(&self, task: &str, kind: RunKind) -> RunRow {
        let id = uuid::Uuid::new_v4().to_string();
        let at = huntaway_board::now();
        self.areas
            .db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO runs (id, task_id, kind, status, created_at) VALUES (?1, ?2, ?3, 'running', ?4)",
                    rusqlite::params![id, task, kind.as_str(), at],
                )
            })
            .unwrap();
        self.areas
            .db
            .read(|c| huntaway_store::rows::run::get(c, &id))
            .unwrap()
            .unwrap()
    }

    fn ctx(&self, task: &str) -> Context {
        self.areas
            .tasks_get_by_id(task)
            .unwrap()
            .context
            .expect("a context")
    }

    /// What the line handler does with each line for the meter.
    fn feed(&self, r: &RunRow, lines: &[Value], input: &mut Vec<String>) {
        for v in lines {
            let line = decode_line(&v.to_string()).unwrap_or_else(|p| panic!("not a line: {p:?}"));
            match &line {
                ClaudeLine::Assistant(a) => self.meter.on_assistant(r, a).unwrap(),
                ClaudeLine::Result(res) => {
                    self.meter.on_result(&r.task_id, res).unwrap();
                    input.push(self.meter.request_line());
                    self.meter
                        .record_turn(r, huntaway_agents::json::flat(&res.total_cost_usd).copied())
                        .unwrap();
                }
                ClaudeLine::ControlResponse(c) => {
                    self.meter.on_control_response(&r.task_id, c).unwrap();
                }
                ClaudeLine::CompactBoundary(c) => {
                    self.meter
                        .on_compacted(r, huntaway_agents::json::flat(&c.compact_metadata))
                        .unwrap();
                }
                _ => {}
            }
        }
    }

    fn stats(&self) -> Vec<Stat> {
        self.areas
            .db
            .read(|c| {
                let mut s = c.prepare(
                    "SELECT run_id, kind, tokens, post_tokens, source, cost_usd, start_tokens FROM context_stats ORDER BY id",
                )?;
                s.query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    }
}

fn result(subtype: &str, cost: f64, more: Value) -> Value {
    let mut v = json!({"type": "result", "subtype": subtype, "is_error": subtype != "success", "session_id": "s", "total_cost_usd": cost});
    if let Value::Object(m) = more {
        v.as_object_mut().unwrap().extend(m);
    }
    v
}

fn reply(parent: Option<&str>, written: i64) -> Value {
    json!({"type": "assistant", "parent_tool_use_id": parent, "message": {"model": "claude-x", "content": [{"type": "text", "text": "hi"}],
        "usage": {"input_tokens": 2, "cache_creation_input_tokens": written, "cache_read_input_tokens": 1000, "output_tokens": 50}}})
}

/// An `assistant` message whose usage has no output count.
fn short(written: i64) -> Value {
    json!({"type": "assistant", "parent_tool_use_id": null, "message": {"model": "claude-x", "content": [{"type": "text", "text": "hi"}],
        "usage": {"input_tokens": 2, "cache_creation_input_tokens": written, "cache_read_input_tokens": 1000}}})
}

fn last_request(input: &[String]) -> (String, Value) {
    let v: Value = serde_json::from_str(input.last().expect("a request")).unwrap();
    assert_eq!(v["type"], "control_request");
    (
        v["request_id"].as_str().unwrap().to_owned(),
        v["request"].clone(),
    )
}

fn compacted(meta: Value) -> Value {
    json!({"type": "system", "subtype": "compact_boundary", "compact_metadata": meta})
}

fn meta(v: Value) -> CompactMetadata {
    serde_json::from_value(v).unwrap()
}

#[tokio::test]
async fn follows_how_full_the_context_is() {
    let (b, task) = Board::new().await;
    let r = b.new_run(&task, RunKind::Prompt);
    let mut input = vec![];

    b.feed(&r, &[reply(None, 500)], &mut input);
    assert_eq!((b.ctx(&task).tokens, b.ctx(&task).max_tokens), (1502, None));
    // A subagent's context is its own.
    b.feed(&r, &[reply(Some("toolu_sub"), 90_000)], &mut input);
    assert_eq!(b.ctx(&task).tokens, 1502);

    // The turn's end gives the model's window, and asks for the breakdown.
    b.feed(
        &r,
        &[result(
            "success",
            0.1,
            json!({"modelUsage": {"claude-haiku": {"contextWindow": 1000}, "claude-x": {"contextWindow": 200_000}}}),
        )],
        &mut input,
    );
    assert_eq!(b.ctx(&task).max_tokens, Some(200_000));
    let (ask_id, ask) = last_request(&input);
    assert_eq!(ask["subtype"], "get_context_usage");
    // Not the full recount, which calls the token-counting API.
    assert!(input.last().unwrap().contains(r#""detail":"summary""#));
    assert_eq!(b.ctx(&task).detail_at, None);

    // Other control responses aren't breakdowns.
    b.feed(
        &r,
        &[json!({"type": "control_response", "response": {"subtype": "success", "request_id": "stop-1", "response": {"totalTokens": 5}}})],
        &mut input,
    );
    assert_eq!(b.ctx(&task).tokens, 1502);
    let breakdown = json!({
        "categories": [{"id": "messages", "name": "Messages", "tokens": 600, "kind": "used"}],
        "totalTokens": 1600,
        "maxTokens": 1_000_000,
        "autoCompactThreshold": 967_000,
        "isAutoCompactEnabled": true,
        "model": "claude-x",
        "gridRows": [[{"color": "x"}]],
    });
    b.feed(
        &r,
        &[json!({"type": "control_response", "response": {"subtype": "success", "request_id": ask_id, "response": breakdown}})],
        &mut input,
    );
    let c = b.ctx(&task);
    assert_eq!(
        (c.tokens, c.max_tokens, c.compact_at, c.model.as_deref()),
        (1600, Some(1_000_000), Some(967_000), Some("claude-x"))
    );
    assert!(c.detail_at.is_some());
    let got = b.meter.get(&task).unwrap();
    assert!(got.detail.to_string().contains(r#""tokens":600"#));
    assert!(!got.detail.to_string().contains("gridRows"));

    // Compacting starts again from the summary.
    b.feed(
        &r,
        &[compacted(
            json!({"trigger": "auto", "pre_tokens": 1600, "post_tokens": 300}),
        )],
        &mut input,
    );
    assert_eq!(
        (b.ctx(&task).tokens, b.ctx(&task).max_tokens),
        (300, Some(1_000_000))
    );

    // A new session forgets it.
    b.meter.clear(&task).unwrap();
    let got = b.meter.get(&task).unwrap();
    assert_eq!((got.context, got.detail), (None, Value::Null));
}

#[tokio::test]
async fn records_context_sizes_and_compactions() {
    let (b, task) = Board::new().await;
    let r = b.new_run(&task, RunKind::Prompt);
    let mut input = vec![];
    let rows = |b: &Board| {
        b.stats()
            .into_iter()
            .map(|s| (s.0, s.1, s.2, s.3, s.4, s.5))
            .collect::<Vec<_>>()
    };
    let starts = |b: &Board| {
        b.stats()
            .into_iter()
            .filter(|s| s.1 == "turn")
            .map(|s| s.6)
            .collect::<Vec<_>>()
    };

    // Each turn's end records the context it started from (its first request) and leaves, and what it cost.
    b.feed(
        &r,
        &[short(100), short(500), result("success", 0.25, json!({}))],
        &mut input,
    );
    assert_eq!(
        rows(&b),
        vec![(
            r.id.clone(),
            "turn".into(),
            Some(1502),
            None,
            None,
            Some(0.25)
        )]
    );
    assert_eq!(starts(&b), vec![Some(1102)]);
    // The breakdown asked for changes the task's context, but a turn the model then didn't answer isn't one to count.
    let (ask_id, _) = last_request(&input);
    b.feed(
        &r,
        &[json!({"type": "control_response", "response": {"subtype": "success", "request_id": ask_id,
            "response": {"totalTokens": 1600, "maxTokens": 200_000, "model": "claude-x"}}})],
        &mut input,
    );
    b.feed(
        &r,
        &[result("error_during_execution", 0.25, json!({}))],
        &mut input,
    );
    assert_eq!(rows(&b).len(), 1);
    // A session started afresh on the thread starts small, whatever the last turn left.
    b.feed(
        &r,
        &[short(10), result("success", 0.3, json!({}))],
        &mut input,
    );
    assert_eq!(
        rows(&b).iter().map(|s| s.2).collect::<Vec<_>>(),
        vec![Some(1502), Some(1012)]
    );
    assert_eq!(starts(&b), vec![Some(1102), Some(1012)]);

    // The agent compacting by itself mid-turn.
    b.feed(
        &r,
        &[compacted(
            json!({"trigger": "auto", "pre_tokens": 1600, "post_tokens": 300}),
        )],
        &mut input,
    );
    assert_eq!(
        rows(&b)[2],
        (
            r.id.clone(),
            "compact".into(),
            Some(1600),
            Some(300),
            Some("auto".into()),
            None
        )
    );
    // A compaction alone isn't a turn either.
    b.feed(&r, &[result("success", 0.0, json!({}))], &mut input);
    assert_eq!(rows(&b).len(), 3);

    // The board's `/compact` after the session sat idle, and the user's.
    let manual = meta(json!({"trigger": "manual", "pre_tokens": 300, "post_tokens": 100}));
    let idle = b.new_run(&task, RunKind::Compact);
    b.meter.on_compacted(&idle, Some(&manual)).unwrap();
    let user = b.new_run(&task, RunKind::Compact);
    b.threads
        .user_message(&task, "/compact", &UserMessageMeta::default())
        .unwrap();
    b.meter.on_compacted(&user, Some(&manual)).unwrap();
    // Without `pre_tokens` (Codex), it's the latest count.
    b.meter
        .on_compacted(&user, Some(&meta(json!({"trigger": "manual"}))))
        .unwrap();
    assert_eq!(
        rows(&b)[3..]
            .iter()
            .map(|s| (s.0.clone(), s.2, s.4.clone()))
            .collect::<Vec<_>>(),
        vec![
            (idle.id.clone(), Some(300), Some("idle".into())),
            (user.id.clone(), Some(300), Some("user".into())),
            (user.id.clone(), Some(100), Some("user".into())),
        ]
    );
    // A `/compact`'s turn isn't one of the agent's.
    b.meter.record_turn(&user, Some(0.01)).unwrap();
    assert_eq!(rows(&b).len(), 6);
}

// HE-8: a reply's repeated lines are noted once; the next turn's first line, the same size as the last turn's end,
// still starts the next turn.
#[tokio::test]
async fn a_turn_that_starts_the_size_the_last_one_ended_still_has_its_start() {
    let (b, task) = Board::new().await;
    let r = b.new_run(&task, RunKind::Prompt);
    let mut input = vec![];
    b.feed(
        &r,
        &[
            short(100),
            short(100),
            short(100),
            result("success", 0.1, json!({})),
        ],
        &mut input,
    );
    b.feed(
        &r,
        &[short(100), short(200), result("success", 0.1, json!({}))],
        &mut input,
    );
    let starts: Vec<_> = b
        .stats()
        .into_iter()
        .filter(|s| s.1 == "turn")
        .map(|s| (s.6, s.2))
        .collect();
    assert_eq!(
        starts,
        vec![(Some(1102), Some(1102)), (Some(1102), Some(1202))]
    );
}
