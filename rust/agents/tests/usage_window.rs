//! agents/UsageWindow.test.ts: the prompt is a fake that prints what each test gives it; nothing reaches the network
//! (no config has a login, and the HTTP client fails every request); the clock is the test's.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_agents::titles::BoxFuture;
use huntaway_agents::usage_window::{
    PromptOutput, UsageWindow, Watch, Window, WindowPrompt, window_of,
};
use huntaway_board::usage::http::{Http, Request, Sending};
use huntaway_board::usage::limits::rfc3339;
use huntaway_board::usage::{SessionReset, Usages};
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::UsageLimit;
use huntaway_store::rows::agent_config::AgentConfigRow;
use serde_json::{Value, json};

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
/// 2026-11-12T00:00:00Z.
const NOW: i64 = 1_794_441_600_000;

fn secs(t: i64) -> i64 {
    t.div_euclid(1000)
}

struct NoNetwork;

impl Http for NoNetwork {
    fn send(&self, _request: Request) -> Sending {
        Box::pin(async { Err("no network in tests".to_owned()) })
    }
}

enum Output {
    Ok(String),
    Err(String),
}

#[derive(Default)]
struct Script {
    outputs: Mutex<VecDeque<Output>>,
    pings: Mutex<Vec<String>>,
}

impl WindowPrompt for Script {
    fn send<'a>(
        &'a self,
        config: &'a AgentConfigRow,
    ) -> BoxFuture<'a, Result<PromptOutput, String>> {
        Box::pin(async move {
            let Some(out) = self.outputs.lock().unwrap().pop_front() else {
                return Err("no prompt in tests".into());
            };
            self.pings.lock().unwrap().push(config.id.clone());
            match out {
                Output::Err(e) => Err(e),
                Output::Ok(stdout) => Ok(PromptOutput {
                    stdout,
                    error: None,
                }),
            }
        })
    }
}

struct T {
    _tmp: tempfile::TempDir,
    db: Arc<Db>,
    usage: Arc<Usages>,
    window: Arc<UsageWindow>,
    script: Arc<Script>,
    clock: Arc<AtomicI64>,
    made: Mutex<usize>,
}

impl T {
    fn new() -> T {
        let tmp = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let clock = Arc::new(AtomicI64::new(NOW));
        let c = clock.clone();
        let now: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || c.load(Ordering::SeqCst));
        let usage = Arc::new(Usages::with(
            db.clone(),
            tmp.path().to_owned(),
            Arc::new(NoNetwork),
            now.clone(),
        ));
        let script = Arc::new(Script::default());
        let window = UsageWindow::with_clock(db.clone(), usage.clone(), script.clone(), now);
        T {
            _tmp: tmp,
            db,
            usage,
            window,
            script,
            clock,
            made: Mutex::new(0),
        }
    }

    /// A config with the setting on and no login (so fetching its usage fails without the network).
    fn config(&self) -> String {
        let n = {
            let mut m = self.made.lock().unwrap();
            *m += 1;
            *m
        };
        let id = format!("cfg-{n}");
        let dir = self._tmp.path().join(format!("claude-{n}"));
        self.db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO agent_configs (id, name, config_dir, created_at, restart_window) VALUES (?1, 'work', ?2, '2026-01-01T00:00:00.000Z', 1)",
                    rusqlite::params![id, dir.display().to_string()],
                )
            })
            .unwrap();
        id
    }

    fn session(&self, id: &str, resets_at: Option<i64>) {
        let l = UsageLimit {
            group: None,
            id: "session".into(),
            label: "Session".into(),
            percent: 40.0,
            resets_at: resets_at.map(|r| rfc3339(secs(r))),
        };
        self.usage.set_limits(id, &[l], None);
    }

    fn push(&self, out: Output) {
        self.script.outputs.lock().unwrap().push_back(out);
    }

    fn pings(&self) -> usize {
        self.script.pings.lock().unwrap().len()
    }

    async fn tick_at(&self, at: i64) {
        self.clock.store(at, Ordering::SeqCst);
        self.window.tick().await;
    }

    fn watch_of(&self, id: &str) -> Watch {
        self.window.watch(id).unwrap_or_default()
    }
}

fn event(windows: Value) -> String {
    json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "unifiedWindows": windows}}).to_string()
}

fn five_hour(resets: i64) -> String {
    let r = secs(resets);
    event(
        json!({"five_hour": {"utilization": 0.01, "resetsAt": r}, "seven_day": {"utilization": 0.3, "resetsAt": r + 86400}}),
    )
}

#[tokio::test]
async fn a_window_that_ended_is_started_again_once() {
    let t = T::new();
    let c = t.config();
    t.session(&c, Some(NOW + HOUR));
    t.tick_at(NOW).await;
    assert_eq!(t.pings(), 0, "still running");
    t.tick_at(NOW + HOUR + 30_000).await;
    assert_eq!(t.pings(), 0);
    let later = NOW + HOUR + 2 * MIN;
    let next = later + 5 * HOUR;
    let result = json!({"type": "result", "modelUsage": {"claude-haiku-5-5": {"inputTokens": 3, "outputTokens": 2,
        "cacheCreationInputTokens": 600, "costUSD": 0.0002}}});
    t.push(Output::Ok(format!("{}\n{}\n", five_hour(next), result)));
    t.tick_at(later).await;
    assert_eq!(t.pings(), 1);
    type Row = (String, String, Option<String>, String, i64, i64);
    let kept: Vec<Row> = t
        .db
        .read(|c| {
            let mut st = c.prepare(
                "SELECT purpose, config_id, task_id, model, output_tokens, cache_write_tokens FROM call_usage",
            )?;
            st.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap();
    assert_eq!(
        kept,
        vec![(
            "window".into(),
            c.clone(),
            None,
            "claude-haiku-5-5".into(),
            2,
            600
        )]
    );
    assert_eq!(
        t.usage.session_reset(&c),
        SessionReset::At(secs(next) * 1000)
    );
    t.tick_at(later + MIN).await;
    assert_eq!(t.pings(), 1, "the next window is running");
}

#[tokio::test]
async fn a_plan_without_the_window_is_sent_nothing() {
    let t = T::new();
    let c = t.config();
    let weekly = UsageLimit {
        group: None,
        id: "weekly".into(),
        label: "Weekly".into(),
        percent: 30.0,
        resets_at: Some(rfc3339(secs(NOW + 3 * 24 * HOUR))),
    };
    t.usage.set_limits(&c, &[weekly], None);
    t.config();
    t.tick_at(NOW).await;
    assert_eq!(t.pings(), 0);
}

#[test]
fn a_window_seen_once_counts_while_its_usage_leaves_it_out() {
    let now = NOW;
    let (ended, seen) = window_of(&SessionReset::At(now - HOUR), &Watch::default(), now);
    assert_eq!(ended, Window::Ended);
    assert_eq!(window_of(&SessionReset::None, &seen, now).0, Window::Ended);
    assert_eq!(
        window_of(&SessionReset::None, &Watch::default(), now).0,
        Window::None
    );
    assert_eq!(
        window_of(&SessionReset::Unknown, &Watch::default(), now).0,
        Window::Ended
    );
}

#[tokio::test]
async fn a_failed_prompt_is_tried_again_later() {
    let t = T::new();
    let c = t.config();
    t.session(&c, Some(NOW - 5 * MIN));
    t.push(Output::Err("claude exited with 1".into()));
    t.tick_at(NOW).await;
    assert_eq!((t.pings(), t.watch_of(&c).failures), (1, 1));
    t.tick_at(NOW + 4 * MIN).await;
    assert_eq!(t.pings(), 1, "backing off");
    t.push(Output::Ok(r#"{"type":"result"}"#.into()));
    t.tick_at(NOW + 5 * MIN).await;
    let w = t.watch_of(&c);
    assert_eq!(
        (t.pings(), w.failures, w.retry_at),
        (2, 2, Some(NOW + 15 * MIN))
    );
    t.push(Output::Ok(five_hour(NOW + 5 * HOUR)));
    t.tick_at(NOW + 15 * MIN).await;
    let w = t.watch_of(&c);
    assert_eq!((t.pings(), w.failures, w.retry_at), (3, 0, None));
}

#[tokio::test]
async fn a_prompt_that_shows_no_window_stops_the_restarts() {
    let t = T::new();
    let c = t.config();
    t.session(&c, Some(NOW - 5 * MIN));
    t.push(Output::Ok(event(
        json!({"seven_day": {"utilization": 0.3, "resetsAt": secs(NOW + 3 * 24 * HOUR)}}),
    )));
    t.tick_at(NOW).await;
    assert!(t.watch_of(&c).no_window);
    t.tick_at(NOW + 2 * HOUR).await;
    assert_eq!(t.pings(), 1);
}

#[tokio::test]
async fn a_prompt_that_reports_the_window_that_just_ended_carries_on() {
    let t = T::new();
    let c = t.config();
    let ended = NOW - MIN;
    t.session(&c, Some(ended));
    let stale = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "resetsAt": secs(ended),
        "rateLimitType": "five_hour", "unifiedWindows": {"seven_day": {"utilization": 0.3, "resetsAt": secs(NOW + 3 * 24 * HOUR)},
        "seven_day_overage_included": {"utilization": 0.1}}}});
    t.push(Output::Ok(stale.to_string()));
    t.tick_at(NOW).await;
    let w = t.watch_of(&c);
    assert!(!w.no_window);
    assert_eq!((t.pings(), w.failures), (1, 1), "tried again later");
    let next = NOW + 5 * HOUR;
    t.push(Output::Ok(five_hour(next)));
    t.tick_at(NOW + 5 * MIN).await;
    let w = t.watch_of(&c);
    assert_eq!((t.pings(), w.failures, w.no_window), (2, 0, false));
    assert_eq!(
        window_of(&t.usage.session_reset(&c), &w, NOW + 5 * MIN).0,
        Window::Open(secs(next) * 1000)
    );
}

#[tokio::test]
async fn a_config_out_of_usage_waits_for_its_reset() {
    let t = T::new();
    let c = t.config();
    t.session(&c, Some(NOW - 5 * MIN));
    t.usage.on_rate_limit(
        &c,
        &json!({"rate_limit_info": {"status": "rejected", "resetsAt": secs(NOW + 24 * HOUR)}}),
    );
    t.tick_at(NOW).await;
    assert_eq!(t.pings(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_loop_looks_at_once_then_every_30_seconds() {
    // Counted by its prompts: a config whose window has always just ended, and a prompt that always fails would back
    // off, so the loop's looks are counted as the clock's reads instead.
    let t = T::new();
    let reads = Arc::new(AtomicI64::new(0));
    let r = reads.clone();
    let counted = UsageWindow::with_clock(
        t.db.clone(),
        t.usage.clone(),
        t.script.clone(),
        Arc::new(move || {
            r.fetch_add(1, Ordering::SeqCst);
            NOW
        }),
    );
    t.config();
    let looks = || reads.load(Ordering::SeqCst);
    let handle = counted.spawn_loop();
    tokio::task::yield_now().await;
    while looks() == 0 {
        tokio::task::yield_now().await;
    }
    assert_eq!(looks(), 1);
    tokio::time::sleep(Duration::from_secs(29)).await;
    assert_eq!(looks(), 1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(looks(), 2);
    tokio::time::sleep(Duration::from_secs(30)).await;
    tokio::task::yield_now().await;
    assert_eq!(looks(), 3);
    handle.abort();
}
