//! The tokens each run used, per model, for statistics (agents/Tokens.ts, TokenRepo.ts, tokens/; huntaway's
//! agent/tokens.ts; docs/plan/07-agents.md, Titles, usage, tokens), in `token_usage`; and the board's own model calls'
//! (`call_usage`, [`side_calls::SideCalls`]).
//!
//! A run is counted from its output (`runs/<id>/out.jsonl`) once it has ended rather than as it streams in, so runs
//! from before this was kept are counted the same way while their folders are kept: when a run ends
//! ([`Tokens::run_ended`]), at startup, and before the run folders are pruned ([`Tokens::count_pending`]). The
//! algorithm is [`count`]'s; a run whose folder is gone gets a row with what it cost and no tokens, estimated.
//!
//! - [`counts`]: the arithmetic of counts (`Counts`, `ByModel`).
//! - [`count`]: counting a Claude, Codex or ACP run's lines.
//! - [`calls`]: what a side call's reply says it used (`Spent`).
//! - [`repo`]: the statements.
//! - [`side_calls`]: the side calls' rows.
//!
//! A run just counted is sent as telemetry's `run_usage` (one for each model) and `run_end` (6.9; the TypeScript's
//! `report`), its models in their names' order (the TypeScript's in the order its output named them).

pub mod calls;
pub mod count;
pub mod counts;
pub mod repo;
pub mod side_calls;

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Datelike, Duration, Local, Utc};
use huntaway_platform::db::Db;
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::task as task_rows;
use serde_json::Value;
use tokio::task::JoinHandle;

use count::{ClaudeCounter, Counted, Earlier, claude_line_counts, codex_line_counts};
use counts::Counts;
use repo::PendingRun;

/// Counting runs' tokens: one count at a time.
pub struct Tokens {
    counter: Counter,
    one: tokio::sync::Mutex<()>,
    background: Mutex<Vec<JoinHandle<()>>>,
}

/// What a count reads and writes, for the blocking thread it runs on.
#[derive(Clone)]
struct Counter {
    db: Arc<Db>,
    data: DataDir,
    home: PathBuf,
}

fn now() -> String {
    huntaway_store::columns::now_timestamp()
}

impl Tokens {
    /// Over the board's database, its data folder (`<data dir>/runs/<id>`), and the home `~` expands to (a Codex
    /// config's folder).
    pub fn new(db: Arc<Db>, data_dir: PathBuf, home: PathBuf) -> Arc<Tokens> {
        Arc::new(Tokens {
            counter: Counter {
                db,
                data: DataDir::at(data_dir),
                home,
            },
            one: tokio::sync::Mutex::new(()),
            background: Mutex::new(vec![]),
        })
    }

    /// Count the runs that have ended and haven't been counted (only `task`'s, if given), oldest first for each task,
    /// so each goes on from its task's earlier runs. Returns how many it counted. A run that can't be counted is
    /// marked counted, so it isn't tried again and again.
    pub async fn count_pending(&self, task: Option<&str>) -> usize {
        let _one = self.one.lock().await;
        let counter = self.counter.clone();
        let task = task.map(str::to_owned);
        match tokio::task::spawn_blocking(move || counter.count_pending(task.as_deref())).await {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!(module = "tokens", "counting runs' tokens: {e}");
                0
            }
        }
    }

    /// A run of `task` ended: count it, and any of the task's before it, in the background.
    pub fn run_ended(self: &Arc<Self>, task: &str) {
        let me = self.clone();
        let task = task.to_owned();
        let handle = tokio::spawn(async move {
            me.count_pending(Some(&task)).await;
        });
        let mut bg = self.background.lock().unwrap_or_else(|e| e.into_inner());
        bg.retain(|h| !h.is_finished());
        bg.push(handle);
    }

    /// Waits for the counts `run_ended` started (tests).
    pub async fn settled(&self) {
        loop {
            let handles: Vec<JoinHandle<()>> =
                std::mem::take(&mut *self.background.lock().unwrap_or_else(|e| e.into_inner()));
            if handles.is_empty() {
                return;
            }
            for h in handles {
                let _ = h.await;
            }
        }
    }
}

/// The lines of a file that `keep` wants, or none if it can't be read.
fn lines_of(path: &Path, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let Ok(f) = File::open(path) else {
        return vec![];
    };
    BufReader::new(f)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|b| {
            let mut s = String::from_utf8_lossy(&b).into_owned();
            if s.ends_with('\r') {
                s.pop();
            }
            s
        })
        .filter(|l| keep(l))
        .collect()
}

/// A JSON file's object, leniently: None if it isn't there or isn't an object.
fn read_object(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let text = huntaway_platform::files::read_text(path).ok()?;
    match huntaway_store::json_text::from_str::<Value>(&text).ok()? {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

impl Counter {
    fn count_pending(&self, task: Option<&str>) -> usize {
        let runs = match self.db.read(|c| repo::pending(c, task)) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(module = "tokens", "listing the runs to count: {e}");
                return 0;
            }
        };
        for run in &runs {
            if let Err(e) = self.count_run(run) {
                tracing::warn!(
                    module = "tokens",
                    "tokens: run={} counting the run's tokens: {e}",
                    run.id
                );
                // So it isn't tried again and again.
                let at = now();
                if let Err(e) = self.db.tx(|tx| repo::mark_counted(tx, &run.id, &at)) {
                    tracing::warn!(module = "tokens", "run={} marking it counted: {e}", run.id);
                }
            }
        }
        runs.len()
    }

    fn task(&self, id: &str) -> Result<Option<task_rows::TaskRow>, Fail> {
        self.db.read(|c| task_rows::get(c, id).map_err(Fail::from))
    }

    fn count_run(&self, run: &PendingRun) -> Result<(), Fail> {
        let dir = self.data.run_dir(&run.id);
        let out_file = dir.join("out.jsonl");
        let saved = self
            .db
            .read(|c| repo::saved_before(c, &run.task_id, run.seq))?;
        let earlier = |key: &str| repo::saved_for(&saved, key).and_then(repo::before_of);
        let earlier: Earlier = &earlier;
        let result = if !out_file.exists() {
            self.estimate(run)?
        } else if dir.join("codex.json").exists() {
            let model = self.codex_model(run, &dir)?;
            let lines = lines_of(&out_file, codex_line_counts);
            count::count_codex(lines.iter().map(String::as_str), &model, earlier)
        } else if dir.join("acp.json").exists() {
            let model = self.acp_model(run, &dir)?;
            let lines = lines_of(&out_file, codex_line_counts);
            count::count_acp(lines.iter().map(String::as_str), &model)
        } else {
            let mut result = claude_count(&out_file, earlier);
            // More than the board charged the run: it was counted from nothing, its session's earlier runs' totals
            // being gone.
            let cost: f64 = result.models.values().map(|c| c.cost).sum();
            if run.cost_usd > 0.0 && cost > run.cost_usd * 1.05 + 0.01 {
                let f = run.cost_usd / cost;
                for c in result.models.values_mut() {
                    c.scale(f);
                }
                result.estimated = true;
            }
            result
        };
        let at = now();
        if self.db.tx(|tx| repo::save(tx, &run.id, &result, &at))? {
            self.report(run, &result, &dir);
        }
        Ok(())
    }

    /// 6.9: telemetry's `run_usage` (one for each model) and `run_end` for a run just counted: the run's own share of
    /// its session's cost, as `token_usage` has it, not its `result`'s totals.
    fn report(&self, run: &PendingRun, c: &Counted, dir: &Path) {
        use huntaway_platform::telemetry::{elapsed_ms, js_num, row};
        let Some(t) = self.db.telemetry().filter(|t| t.on()) else {
            return;
        };
        type Facts = (
            String,
            String,
            Option<String>,
            Option<String>,
            i64,
            Option<String>,
            String,
            i64,
        );
        let facts: Option<Facts> = self
            .db
            .read(|db| {
                use rusqlite::OptionalExtension;
                db.query_row(
                    "SELECT kind, created_at, ended_at, result_error, saw_result, attention, stop, finished FROM runs WHERE id = ?1",
                    [&run.id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()
            })
            .ok()
            .flatten();
        let Some((kind, created_at, ended_at, result_error, saw_result, attention, stop, finished)) =
            facts
        else {
            return;
        };
        let ts = ended_at.unwrap_or_else(now);
        let claude = c.runtime == "claude";
        let session = c.session.clone().unwrap_or_default();
        let mut cost = 0.0;
        let mut main: Option<(&str, f64)> = None;
        for (model, n) in &c.models {
            cost += if claude { n.cost } else { 0.0 };
            if main.is_none_or(|(_, out)| n.output > out) {
                main = Some((model, n.output));
            }
            t.run_event(
                &run.id,
                row(serde_json::json!({
                    "ts": ts, "event": "run_usage", "kind": kind, "runtime": c.runtime, "model": model,
                    "session_id": session, "input_tokens": js_num(n.input), "output_tokens": js_num(n.output),
                    "cache_read_tokens": js_num(n.cache_read), "cache_write_tokens": js_num(n.cache_write),
                    "reasoning_tokens": js_num(n.reasoning),
                    // Codex's aren't known: token_usage has none either.
                    "cost_usd": js_num(if claude { n.cost } else { 0.0 }), "estimated": c.estimated,
                })),
            );
        }
        let exit = read_object(&dir.join("exit")).unwrap_or_default();
        let status = if result_error.is_some() {
            "error"
        } else if saw_result != 0 {
            "success"
        } else {
            "no_result"
        };
        let signal = match exit.get("signal") {
            Some(v @ Value::Number(_)) => v.clone(),
            _ => Value::String(String::new()),
        };
        t.run_event(
            &run.id,
            row(serde_json::json!({
                "ts": ts, "event": "run_end", "kind": kind, "runtime": c.runtime,
                "model": main.map(|(m, _)| m).unwrap_or_default(), "session_id": session, "status": status,
                "outcome": attention.unwrap_or_default(),
                "exit_code": match exit.get("code") { Some(v @ Value::Number(_)) => v.clone(), _ => Value::from(-1) },
                "duration_ms": elapsed_ms(&created_at, &ts), "cost_usd": js_num(cost), "estimated": c.estimated,
                "error": result_error.unwrap_or_else(|| exit.get("error").and_then(Value::as_str).unwrap_or_default().to_string()),
                "attrs": {"signal": signal, "stopped": stop, "finished": finished},
            })),
        );
    }

    fn expand(&self, path: &str) -> PathBuf {
        if path == "~" {
            self.home.clone()
        } else if let Some(rest) = path.strip_prefix("~/") {
            self.home.join(rest)
        } else {
            PathBuf::from(path)
        }
    }

    /// The model in Codex's rollout file for `thread` (`sessions/YYYY/MM/DD/rollout-…-<thread>.jsonl`), looked for in
    /// the days around the run's start, in local time as the old server's.
    fn rollout_model_of(&self, config_dir: &Path, thread: &str, at: &str) -> Option<String> {
        let start = DateTime::parse_from_rfc3339(at).ok()?.with_timezone(&Utc);
        let suffix = format!("-{thread}.jsonl");
        for days in [0, -1, 1] {
            let day = (start + Duration::days(days)).with_timezone(&Local);
            let folder = config_dir.join(format!(
                "sessions/{}/{:02}/{:02}",
                day.year(),
                day.month(),
                day.day()
            ));
            let Ok(names) = std::fs::read_dir(&folder) else {
                continue;
            };
            let mut names: Vec<String> = names
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            let Some(file) = names.iter().find(|n| n.ends_with(&suffix)) else {
                continue;
            };
            let lines = lines_of(&folder.join(file), |l| l.contains("\"turn_context\""));
            return count::rollout_model(lines.iter().map(String::as_str));
        }
        None
    }

    /// The model a Codex run's thread was started with, before its output says.
    fn codex_model(&self, run: &PendingRun, dir: &Path) -> Result<String, Fail> {
        let spec = read_object(&dir.join("codex.json"));
        if let Some(Value::String(m)) = spec.as_ref().and_then(|s| s.get("model"))
            && !m.is_empty()
        {
            return Ok(m.clone());
        }
        let launch = read_object(&dir.join("spec.json"));
        let thread = match spec.as_ref().and_then(|s| s.get("thread_id")) {
            Some(Value::String(t)) => Some(t.clone()),
            _ => count::started_thread(
                lines_of(&dir.join("out.jsonl"), |l| l.contains("thread/started"))
                    .iter()
                    .map(String::as_str),
            ),
        };
        let config_dir = match launch.as_ref().and_then(|l| l.get("config_dir")) {
            Some(Value::String(d)) => d.clone(),
            _ => "~/.codex".into(),
        };
        if let Some(thread) = thread
            && let Some(m) =
                self.rollout_model_of(&self.expand(&config_dir), &thread, &run.created_at)
        {
            return Ok(m);
        }
        Ok(self
            .task(&run.task_id)?
            .and_then(|t| t.model)
            .unwrap_or_else(|| "codex".into()))
    }

    /// The model an ACP agent's run asked for: its `acp.json`'s, else its task's.
    fn acp_model(&self, run: &PendingRun, dir: &Path) -> Result<String, Fail> {
        if let Some(Value::String(m)) =
            read_object(&dir.join("acp.json")).and_then(|s| s.get("model").cloned())
            && !m.is_empty()
        {
            return Ok(m);
        }
        Ok(self
            .task(&run.task_id)?
            .and_then(|t| t.model)
            .unwrap_or_else(|| "acp".into()))
    }

    /// A run whose output is gone: what it cost, on the model its turns or its task say.
    fn estimate(&self, run: &PendingRun) -> Result<Counted, Fail> {
        let mut out = Counted::new("claude");
        out.estimated = true;
        let task = self.task(&run.task_id)?;
        // The task's config, as a run of it would pick it: its own, else (with no session started elsewhere) its
        // project's or profile's first.
        let mut config = task.as_ref().and_then(|t| t.claude_config_id.clone());
        if let Some(t) = &task
            && config.is_none()
            && t.session_id.is_none()
        {
            config = self.db.read(|c| -> Result<Option<String>, Fail> {
                let project = match &t.project_id {
                    Some(p) => huntaway_board::tasks::repo::project(c, p)?,
                    None => None,
                };
                Ok(
                    huntaway_board::tasks::repo::configs(c, &t.profile_id, project.as_ref())?
                        .into_iter()
                        .next(),
                )
            })?;
        }
        let agent = match &config {
            Some(id) => self.db.read(|c| repo::config_agent(c, id))?,
            None => None,
        };
        if let Some(a) = agent.filter(|a| a == "codex" || a == "acp") {
            out.runtime = a;
        }
        if run.cost_usd <= 0.0 {
            return Ok(out);
        }
        let model = self
            .db
            .read(|c| repo::run_model(c, &run.id))?
            .or_else(|| task.and_then(|t| t.model))
            .unwrap_or_else(|| "unknown".into());
        out.models.insert(
            model,
            Counts {
                cost: run.cost_usd,
                ..Counts::default()
            },
        );
        Ok(out)
    }
}

/// A Claude run's count from its output, read a line at a time; from no lines if it can't be read.
fn claude_count(path: &Path, earlier: Earlier) -> Counted {
    let mut counter = ClaudeCounter::new(earlier);
    let Ok(f) = File::open(path) else {
        return counter.done();
    };
    for b in BufReader::new(f).split(b'\n') {
        let Ok(b) = b else { break };
        let line = String::from_utf8_lossy(&b);
        let line = line.strip_suffix('\r').unwrap_or(&line);
        if claude_line_counts(line) {
            counter.line(line);
        }
    }
    counter.done()
}

/// Why a run couldn't be counted (logged).
#[derive(Debug)]
struct Fail(String);

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail(e.to_string())
    }
}

impl From<huntaway_store::Error> for Fail {
    fn from(e: huntaway_store::Error) -> Self {
        Fail(e.to_string())
    }
}

impl From<huntaway_board::Fail> for Fail {
    fn from(e: huntaway_board::Fail) -> Self {
        Fail(format!("{e:?}"))
    }
}
