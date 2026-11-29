//! agents/Tokens.test.ts and SideCalls.test.ts: runs counted once, oldest first for each task, from their output or
//! their cost; scaled to what the board charged; killed runs' tails; the cache writes' split columns; and the side
//! calls' rows. On a database in memory and run folders in a temp data folder.

use std::sync::Arc;

use huntaway_agents::tokens::Tokens;
use huntaway_agents::tokens::calls::Spent;
use huntaway_agents::tokens::counts::{ByModel, Counts};
use huntaway_agents::tokens::side_calls::{Purpose, SideCalls};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use rusqlite::params;
use serde_json::{Value, json};

const AT: &str = "2026-11-12T00:00:00.000Z";

struct Board {
    tmp: tempfile::TempDir,
    db: Arc<Db>,
    tokens: Arc<Tokens>,
}

impl Board {
    fn new() -> Board {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let tokens = Tokens::new(db.clone(), tmp.path().to_owned(), tmp.path().join("home"));
        Board { tmp, db, tokens }
    }

    fn sql(&self, sql: &str) {
        self.db.tx(|tx| tx.execute_batch(sql)).unwrap();
    }

    fn fake_task(&self) -> String {
        let task = uuid::Uuid::new_v4().to_string();
        self.db
            .tx(|tx| -> rusqlite::Result<()> {
                tx.execute(
                    "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
                    [AT],
                )?;
                tx.execute(
                    "INSERT INTO tasks (id, profile_id, title, status, last_activity_at, created_at, updated_at)
                     VALUES (?1, 'p', 'A task', 'in_progress', ?2, ?2, ?2)",
                    [&task, AT],
                )?;
                Ok(())
            })
            .unwrap();
        task
    }

    /// A run of `task`, in the order they start.
    fn new_run(&self, task: &str, o: RunOptions) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .tx(|tx| {
                let seq: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM runs",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO runs (id, task_id, seq, status, cost_usd, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        id,
                        task,
                        seq,
                        if o.exited { "exited" } else { "running" },
                        o.cost,
                        AT
                    ],
                )
            })
            .unwrap();
        if let Some(lines) = o.lines {
            let dir = self.tmp.path().join("runs").join(&id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("out.jsonl"), lines.join("\n")).unwrap();
            if o.codex {
                std::fs::write(
                    dir.join("codex.json"),
                    json!({"model": "gpt-6.1-sol"}).to_string(),
                )
                .unwrap();
            }
            if o.acp {
                std::fs::write(dir.join("acp.json"), json!({"model": null}).to_string()).unwrap();
            }
        }
        id
    }

    fn rows(&self, run: &str) -> Vec<(String, i64, Option<f64>, bool)> {
        self.db
            .read(|c| {
                let mut st = c.prepare(
                    "SELECT model, output_tokens, cost_usd, estimated FROM token_usage WHERE run_id = ?1 ORDER BY model",
                )?;
                st.query_map([run], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, i64>(3)? != 0,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    }

    /// Counts runs of one task with these outputs, the last with the cost the board charged it: each one's output
    /// tokens and whether they're estimated.
    async fn counted_in_db(&self, outs: &[Vec<String>], cost: f64) -> Vec<(i64, bool)> {
        let task = self.fake_task();
        let mut ids = vec![];
        for (i, lines) in outs.iter().enumerate() {
            ids.push(self.new_run(
                &task,
                RunOptions {
                    lines: Some(lines.clone()),
                    cost: if i == outs.len() - 1 { cost } else { 0.0 },
                    ..RunOptions::default()
                },
            ));
        }
        self.tokens.count_pending(None).await;
        ids.iter()
            .map(|id| {
                let r = self.rows(id);
                (r.iter().map(|x| x.1).sum(), r.iter().any(|x| x.3))
            })
            .collect()
    }
}

struct RunOptions {
    lines: Option<Vec<String>>,
    exited: bool,
    cost: f64,
    codex: bool,
    acp: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            lines: None,
            exited: true,
            cost: 0.0,
            codex: false,
            acp: false,
        }
    }
}

fn lines(l: &[String]) -> Option<Vec<String>> {
    Some(l.to_vec())
}

fn result(session: &str, models: Value) -> String {
    json!({"type": "result", "subtype": "success", "session_id": session, "modelUsage": models})
        .to_string()
}

fn opus(input: i64, output: i64, read: i64, cost: f64) -> Value {
    json!({"inputTokens": input, "outputTokens": output, "cacheReadInputTokens": read,
           "cacheCreationInputTokens": 10, "costUSD": cost, "thinkingTokens": 1})
}

fn opus_split(output: i64, w1h: i64, w5m: i64) -> Value {
    let mut v = opus(1, output, 100, 0.1);
    let o = v.as_object_mut().unwrap();
    o.insert("cacheCreationInputTokens".into(), json!(w1h + w5m));
    o.insert("cacheCreationEphemeral1hInputTokens".into(), json!(w1h));
    o.insert("cacheCreationEphemeral5mInputTokens".into(), json!(w5m));
    v
}

fn reply(id: &str, model: &str, input: i64, output: i64) -> String {
    json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": id, "model": model,
        "content": [{"type": "text", "text": "…"}],
        "usage": {"input_tokens": input, "output_tokens": output, "cache_read_input_tokens": 100}}})
    .to_string()
}

fn init() -> String {
    json!({"type": "system", "subtype": "init", "session_id": "s1"}).to_string()
}

fn usage(thread: &str, total: [i64; 3], last: [i64; 3]) -> String {
    let tu =
        |t: [i64; 3]| json!({"inputTokens": t[0], "cachedInputTokens": t[1], "outputTokens": t[2]});
    json!({"method": "thread/tokenUsage/updated",
           "params": {"threadId": thread, "tokenUsage": {"total": tu(total), "last": tu(last)}}})
    .to_string()
}

fn near(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-9)
}

#[tokio::test]
async fn counts_runs_once_from_their_output_or_their_cost() {
    let b = Board::new();
    let task = b.fake_task();
    b.sql(&format!(
        "UPDATE tasks SET model = 'opus' WHERE id = '{task}'"
    ));
    let first = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s1",
                json!({"claude-opus-5-5": opus(5, 100, 1000, 1.0)}),
            )]),
            ..RunOptions::default()
        },
    );
    let second = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s1",
                json!({"claude-opus-5-5": opus(6, 160, 1500, 1.25)}),
            )]),
            cost: 0.25,
            exited: false,
            ..RunOptions::default()
        },
    );
    let third = b.new_run(
        &task,
        RunOptions {
            cost: 0.75,
            ..RunOptions::default()
        },
    );
    assert_eq!(b.tokens.count_pending(None).await, 2);
    b.sql(&format!(
        "UPDATE runs SET status = 'exited' WHERE id = '{second}'"
    ));
    assert_eq!(b.tokens.count_pending(Some(&task)).await, 1);
    assert_eq!(b.tokens.count_pending(None).await, 0);
    assert_eq!(
        b.rows(&first),
        vec![("claude-opus-5-5".into(), 100, Some(1.0), false)]
    );
    assert_eq!(
        b.rows(&second),
        vec![("claude-opus-5-5".into(), 60, Some(0.25), false)]
    );
    assert_eq!(b.rows(&third), vec![("opus".into(), 0, Some(0.75), true)]);
}

#[tokio::test]
async fn a_run_counted_from_nothing_is_scaled_to_its_cost() {
    let b = Board::new();
    let task = b.fake_task();
    let id = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s1",
                json!({"claude-opus-5-5": opus(10, 400, 4000, 4.0)}),
            )]),
            cost: 1.0,
            ..RunOptions::default()
        },
    );
    b.tokens.count_pending(None).await;
    let r = b.rows(&id);
    assert_eq!((r[0].1, r[0].3), (100, true));
    assert!(near(r[0].2, 1.0));
}

#[tokio::test]
async fn a_run_killed_before_its_result_doesnt_hide_its_sessions_totals() {
    let b = Board::new();
    let counted = b
        .counted_in_db(
            &[
                vec![
                    init(),
                    result("s1", json!({"claude-opus-5-5": opus(5, 100, 1000, 1.0)})),
                ],
                vec![init(), reply("m1", "claude-opus-5-5", 2, 40)],
                vec![
                    init(),
                    reply("m2", "claude-opus-5-5", 802, 30),
                    result("s1", json!({"claude-opus-5-5": opus(9, 170, 2000, 1.5)})),
                ],
            ],
            0.5,
        )
        .await;
    assert_eq!(counted, vec![(100, false), (40, true), (30, false)]);
    let unkept = b
        .counted_in_db(
            &[
                vec![
                    init(),
                    result("s1", json!({"claude-opus-5-5": opus(5, 100, 1000, 1.0)})),
                ],
                vec![init(), reply("m1", "claude-haiku-5-5", 2, 40)],
                vec![
                    init(),
                    result("s1", json!({"claude-opus-5-5": opus(9, 130, 2000, 1.5)})),
                ],
            ],
            0.5,
        )
        .await;
    assert_eq!(unkept, vec![(100, false), (40, true), (30, false)]);
}

#[tokio::test]
async fn a_resumed_runs_own_requests_say_whether_an_unkept_tail_is_in_its_totals_saved_so() {
    let b = Board::new();
    let a = vec![
        init(),
        result("s1", json!({"claude-opus-5-5": opus(5, 100, 1000, 1.0)})),
    ];
    let r = vec![init(), reply("m1", "claude-opus-5-5", 2, 40)];
    let lost = vec![
        init(),
        reply("m2", "claude-opus-5-5", 900, 100),
        result("s1", json!({"claude-opus-5-5": opus(905, 200, 1100, 1.5)})),
    ];
    assert_eq!(
        b.counted_in_db(&[a, r, lost], 0.5).await,
        vec![(100, false), (40, true), (100, false)]
    );
}

#[tokio::test]
async fn cache_write_splits_are_kept_where_known_and_null_where_not() {
    let b = Board::new();
    let task = b.fake_task();
    let split = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s1",
                json!({"claude-opus-5-5": opus_split(10, 300, 20)}),
            )]),
            ..RunOptions::default()
        },
    );
    let unknown = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s2",
                json!({"claude-opus-5-5": opus(1, 10, 100, 0.1)}),
            )]),
            ..RunOptions::default()
        },
    );
    let codex = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[usage("main", [100, 40, 10], [100, 40, 10])]),
            codex: true,
            ..RunOptions::default()
        },
    );
    let acp = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[
                json!({"method": "huntaway/model", "params": {"model": "gemini-3-pro"}})
                    .to_string(),
                usage("sess", [100, 40, 10], [100, 40, 10]),
            ]),
            acp: true,
            ..RunOptions::default()
        },
    );
    b.tokens.count_pending(None).await;
    let cols = |id: &str| -> Vec<(Option<i64>, Option<i64>, String)> {
        b.db.read(|c| {
            let mut st = c.prepare(
                "SELECT cache_write_1h_tokens AS h, cache_write_5m_tokens AS m, runtime FROM token_usage WHERE run_id = ?1",
            )?;
            st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
    };
    assert_eq!(cols(&split), vec![(Some(300), Some(20), "claude".into())]);
    assert_eq!(cols(&unknown), vec![(None, None, "claude".into())]);
    assert_eq!(cols(&codex), vec![(None, None, "codex".into())]);
    assert_eq!(cols(&acp), vec![(None, None, "acp".into())]);
    assert_eq!(b.rows(&acp), vec![("gemini-3-pro".into(), 10, None, false)]);
}

#[tokio::test]
async fn scaling_a_run_keeps_its_cache_write_split_adding_up() {
    let b = Board::new();
    let task = b.fake_task();
    let mut m = opus_split(400, 333, 333);
    m.as_object_mut()
        .unwrap()
        .insert("costUSD".into(), json!(3.0));
    let id = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result("s1", json!({"claude-opus-5-5": m}))]),
            cost: 1.0,
            ..RunOptions::default()
        },
    );
    b.tokens.count_pending(None).await;
    let (w, h, m): (i64, i64, i64) = b
        .db
        .read(|c| {
            c.query_row(
                "SELECT cache_write_tokens AS w, cache_write_1h_tokens AS h, cache_write_5m_tokens AS m FROM token_usage WHERE run_id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })
        .unwrap();
    assert_eq!(h + m, w);
    assert_eq!(h, 111);
}

#[tokio::test]
async fn a_run_that_cant_be_counted_is_marked_counted_and_a_runs_end_counts_in_the_background() {
    let b = Board::new();
    let task = b.fake_task();
    let id = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s1",
                json!({"claude-opus-5-5": opus(5, 100, 1000, 1.0)}),
            )]),
            ..RunOptions::default()
        },
    );
    // The database refuses the row, as a full disk would.
    b.sql("CREATE TRIGGER full BEFORE INSERT ON token_usage BEGIN SELECT RAISE(FAIL, 'database or disk is full'); END");
    assert_eq!(b.tokens.count_pending(None).await, 1);
    assert_eq!(b.tokens.count_pending(None).await, 0);
    b.sql("DROP TRIGGER full");
    assert!(b.rows(&id).is_empty());

    let later = b.new_run(
        &task,
        RunOptions {
            lines: lines(&[result(
                "s2",
                json!({"claude-opus-5-5": opus(1, 7, 10, 0.1)}),
            )]),
            ..RunOptions::default()
        },
    );
    b.tokens.run_ended(&task);
    b.tokens.settled().await;
    assert_eq!(
        b.rows(&later),
        vec![("claude-opus-5-5".into(), 7, Some(0.1), false)]
    );
}

fn spent(output: f64) -> Spent {
    Spent {
        runtime: "claude".into(),
        models: ByModel::from([(
            "haiku".into(),
            Counts {
                output,
                cost: 0.01,
                ..Counts::default()
            },
        )]),
    }
}

#[tokio::test]
async fn a_side_calls_rows_one_for_each_model_sharing_its_id_for_its_task_or_its_config() {
    let b = Board::new();
    let calls = SideCalls::new(b.db.clone());
    let task = b.fake_task();
    calls.record(Purpose::Title, Some(&task), Some("a"), &spent(1.0));
    calls.record(Purpose::Window, None, Some("a"), &spent(2.0));
    calls.record(Purpose::Window, None, Some("b"), &spent(4.0));
    calls.record(
        Purpose::Window,
        None,
        Some("a"),
        &Spent {
            runtime: "claude".into(),
            models: ByModel::from([("haiku".into(), Counts::default())]),
        },
    );
    calls.record(Purpose::Title, Some("gone"), None, &spent(16.0));
    let two = Spent {
        runtime: "claude".into(),
        models: ByModel::from([
            (
                "haiku".into(),
                Counts {
                    output: 32.0,
                    ..Counts::default()
                },
            ),
            (
                "opus".into(),
                Counts {
                    output: 64.0,
                    ..Counts::default()
                },
            ),
        ]),
    };
    calls.record(Purpose::Window, None, Some("b"), &two);
    calls.record(Purpose::Window, None, Some("b"), &two);
    let twice: Vec<String> =
        b.db.read(|c| {
            let mut st = c.prepare("SELECT call_id FROM call_usage WHERE output_tokens >= 32")?;
            st.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap();
    assert_eq!(twice.len(), 4);
    assert_eq!(
        twice.iter().collect::<std::collections::HashSet<_>>().len(),
        2
    );
    b.sql("DELETE FROM call_usage WHERE output_tokens >= 32");
    type Row = (String, Option<String>, Option<String>, i64, Option<f64>);
    let rows = || -> Vec<Row> {
        b.db.read(|c| {
            let mut st = c.prepare(
                "SELECT purpose, task_id, config_id, output_tokens, cost_usd FROM call_usage ORDER BY output_tokens",
            )?;
            st.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
    };
    assert_eq!(
        rows(),
        vec![
            (
                "title".into(),
                Some(task.clone()),
                Some("a".into()),
                1,
                Some(0.01)
            ),
            ("window".into(), None, Some("a".into()), 2, Some(0.01)),
            ("window".into(), None, Some("b".into()), 4, Some(0.01)),
        ]
    );
    b.sql(&format!("DELETE FROM tasks WHERE id = '{task}'"));
    assert_eq!(rows().iter().map(|r| r.3).collect::<Vec<_>>(), vec![2, 4]);
}
