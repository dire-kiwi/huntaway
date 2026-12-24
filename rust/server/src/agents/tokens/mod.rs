//! The tokens each run used, and the board's own calls of a model (docs/plan/06-agents.md).

pub mod count;
pub mod counts;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::LazyLock;

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use self::count::{Before, Counted};
use self::counts::{ByModel, Counts, Spent};
use crate::app::{App, Inner};
use crate::contract::types::Agent;
use crate::error::Res;
use crate::platform::db::Tx;
use crate::platform::json;
use crate::platform::row::Rows;
use crate::platform::text::uuid;
use crate::platform::time;
use crate::tasks::repo;
use crate::{telemetry, warn};

#[derive(serde::Deserialize)]
struct Pending {
    id: String,
    task_id: String,
    seq: i64,
    cost_usd: f64,
    created_at: String,
}
/// A run before, with the conversation's sums as it left them.
#[derive(serde::Deserialize)]
struct Saved {
    usage_session: Option<String>,
    usage_snapshot: String,
    usage_tail: Option<String>,
}

/// A file's lines, one at a time: an output may be long.
fn lines(path: &Path) -> impl Iterator<Item = String> + use<> {
    std::fs::File::open(path).ok().into_iter().flat_map(|f| BufReader::new(f).lines().map_while(Result::ok))
}
fn json_of(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| json::from_str(&t).ok()).unwrap_or_default()
}

/// The model a Codex thread's own files say it had.
fn rollout_model(config_dir: &str, thread: &str, at: &str) -> Option<String> {
    let start = jiff::Timestamp::from_millisecond(time::parse(at)?).ok()?.to_zoned(jiff::tz::TimeZone::system());
    for days in [0, -1, 1] {
        let day = start.checked_add(jiff::Span::new().days(days)).ok()?;
        let folder = format!("{config_dir}/sessions/{}", day.strftime("%Y/%m/%d"));
        let named = |e: &std::fs::DirEntry| e.file_name().to_string_lossy().ends_with(&format!("-{thread}.jsonl"));
        let Some(file) = std::fs::read_dir(folder).into_iter().flatten().flatten().find(named) else { continue };
        let found = lines(&file.path()).filter(|l| l.contains("\"turn_context\"")).filter_map(|l| json::from_str::<Value>(&l).ok());
        return found.into_iter().find_map(|v| v["payload"]["model"].as_str().map(str::to_owned));
    }
    None
}
fn codex_model(app: &Inner, run: &Pending, dir: &Path) -> Option<String> {
    let spec = json_of(&dir.join("codex.json"));
    if let Some(model) = spec["model"].as_str().filter(|m| !m.is_empty()) {
        return Some(model.to_owned());
    }
    let started = || {
        let mut told = lines(&dir.join("out.jsonl")).filter(|l| l.contains("thread/started")).filter_map(|l| json::from_str::<Value>(&l).ok());
        told.find_map(|v| v["params"]["thread"]["id"].as_str().map(str::to_owned))
    };
    let thread = spec["thread_id"].as_str().map(str::to_owned).or_else(started)?;
    let launch = json_of(&dir.join("spec.json"));
    rollout_model(&app.config.expand(launch["config_dir"].as_str().unwrap_or("~/.codex")), &thread, &run.created_at)
}

/// Counts a run whose output is gone, from what it cost.
fn estimate(c: &Connection, run: &Pending) -> Res<Counted> {
    let task = repo::get(c, &run.task_id)?;
    let config = task.as_ref().map_or(Ok(None), |t| crate::runs::launch::config_of(c, t))?;
    let mut out = Counted { agent: config.map_or(Agent::Claude, |c| c.agent), estimated: true, ..Counted::default() };
    if run.cost_usd > 0.0 {
        let said: Option<String> = c.one("SELECT model FROM context_stats WHERE run_id = ? AND model IS NOT NULL ORDER BY id DESC LIMIT 1", [&run.id])?;
        let model = said.or_else(|| task?.model).unwrap_or_else(|| "unknown".into());
        out.models.insert(model, Counts { cost: run.cost_usd, ..Counts::default() });
    }
    Ok(out)
}

fn by_model(text: &str) -> Option<ByModel> {
    json::from_str(text).ok()
}
fn count(app: &Inner, run: &Pending) -> Res<Counted> {
    let dir = app.dir.run(&run.id);
    let out = dir.join("out.jsonl");
    let (saved, model) = app.read(|t| {
        let saved: Vec<Saved> = t.rows(
            "SELECT usage_session, usage_snapshot, usage_tail FROM runs WHERE task_id = ? AND seq < ? AND usage_snapshot IS NOT NULL ORDER BY seq DESC",
            params![run.task_id, run.seq],
        )?;
        Ok((saved, repo::get(t, &run.task_id)?.and_then(|t| t.model)))
    })?;
    if !out.exists() {
        return app.read(|t| estimate(t, run));
    }
    let earlier = |key: &str| {
        let is_of = |s: &&Saved| s.usage_session.as_deref().map_or_else(|| s.usage_snapshot.contains(&format!("\"{key}\"")), |own| own == key);
        let own = saved.iter().find(is_of)?;
        Some(Before { totals: by_model(&own.usage_snapshot)?, tail: own.usage_tail.as_deref().and_then(by_model).unwrap_or_default() })
    };
    if dir.join("codex.json").exists() {
        let model = codex_model(app, run, &dir).or(model).unwrap_or_else(|| "codex".into());
        return Ok(count::codex(lines(&out), &model, &earlier));
    }
    if dir.join("acp.json").exists() {
        let given = json_of(&dir.join("acp.json"))["model"].as_str().filter(|m| !m.is_empty()).map(str::to_owned);
        let model = given.or(model).unwrap_or_else(|| "acp".into());
        return Ok(Counted { agent: Agent::Acp, ..count::codex(lines(&out), &model, &|_| None) });
    }
    let mut claude = count::Claude::new(&earlier);
    lines(&out).for_each(|l| claude.line(&l));
    let mut counted = claude.done();
    let cost: f64 = counted.models.values().map(|c| c.cost).sum();
    if run.cost_usd > 0.0 && cost > run.cost_usd * 1.05 + 0.01 {
        counted.models.values_mut().for_each(|c| c.scale(run.cost_usd / cost));
        counted.estimated = true;
    }
    Ok(counted)
}

fn columns(agent: Agent, n: &Counts) -> (Option<f64>, Option<i64>, Option<i64>) {
    let split = n.split().filter(|_| agent == Agent::Claude);
    ((agent == Agent::Claude).then_some(n.cost), split.map(|s| s.0), split.map(|s| s.1))
}
/// Keeps a run's count: whether it hadn't been counted.
fn save(c: &Connection, run: &str, counted: &Counted) -> Res<bool> {
    if c.count("SELECT COUNT(*) FROM runs WHERE id = ? AND usage_at IS NULL", [run])? == 0 {
        return Ok(false);
    }
    for (model, n) in &counted.models {
        let (cost, hour, minutes) = columns(counted.agent, n);
        c.run(
            "INSERT OR REPLACE INTO token_usage (run_id, model, runtime, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                 reasoning_tokens, cost_usd, estimated, cache_write_1h_tokens, cache_write_5m_tokens) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![run, model, counted.agent.as_str(), n.input, n.output, n.cache_read, n.cache_write, n.reasoning, cost, counted.estimated, hour, minutes],
        )?;
    }
    let kept = |all: &ByModel| (!all.is_empty()).then(|| json!(all).to_string());
    c.run(
        "UPDATE runs SET usage_at = ?, usage_session = ?, usage_snapshot = ?, usage_tail = ? WHERE id = ?",
        params![time::now(), counted.session, kept(&counted.snapshot), kept(&counted.tail), run],
    )
    .map(|_| true)
}

fn tokens_of(agent: Agent, model: &str, n: &Counts) -> Value {
    json!({
        "runtime": agent, "model": model, "input_tokens": n.input, "output_tokens": n.output, "cache_read_tokens": n.cache_read,
        "cache_write_tokens": n.cache_write, "reasoning_tokens": n.reasoning, "cost_usd": if agent == Agent::Claude { n.cost } else { 0.0 },
    })
}
/// Tells telemetry what a run used, and how it ended.
fn tell(t: &Tx<'_>, run: &Pending, c: &Counted, exit: &Value) -> Res<()> {
    #[derive(serde::Deserialize)]
    struct Facts {
        kind: String,
        ended_at: Option<String>,
        result_error: Option<String>,
        saw_result: bool,
        attention: Option<String>,
        stop: String,
        finished: bool,
    }
    let sql = "SELECT kind, ended_at, result_error, saw_result, attention, stop, finished FROM runs WHERE id = ?";
    let Some(r) = t.row::<Facts>(sql, [&run.id])? else { return Ok(()) };
    let ts = r.ended_at.unwrap_or_else(time::now);
    let about = json!({"ts": ts, "run_id": run.id, "kind": r.kind, "session_id": c.session.as_deref().unwrap_or_default(), "estimated": c.estimated});
    let (mut cost, mut main) = (0.0, None::<(&str, i64)>);
    for (model, n) in &c.models {
        cost += if c.agent == Agent::Claude { n.cost } else { 0.0 };
        if main.is_none_or(|(_, most)| n.output > most) {
            main = Some((model, n.output));
        }
        let row = telemetry::joined(about.clone(), tokens_of(c.agent, model, n));
        telemetry::of_task(t, &run.task_id, telemetry::joined(row, json!({"event": "run_usage"})));
    }
    let status = if r.result_error.is_some() {
        "error"
    } else if r.saw_result {
        "success"
    } else {
        "no_result"
    };
    let row = json!({
        "event": "run_end", "runtime": c.agent, "model": main.map_or("", |m| m.0), "status": status, "outcome": r.attention.unwrap_or_default(),
        "exit_code": exit["code"].as_i64().unwrap_or(-1), "duration_ms": telemetry::since(&run.created_at, &ts), "cost_usd": cost,
        "error": r.result_error.unwrap_or_else(|| exit["error"].as_str().unwrap_or_default().to_owned()),
        "attrs": {"signal": exit["signal"].as_i64(), "stopped": r.stop, "finished": r.finished},
    });
    telemetry::of_task(t, &run.task_id, telemetry::joined(about, row));
    Ok(())
}

/// One task's runs are counted at a time, in order: each goes by the ones before.
static ONE: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

/// Counts the runs that ended and haven't been counted: a task's, or all.
pub async fn count_pending(app: &App, task: Option<&str>) -> Res<()> {
    let _one = ONE.lock().await;
    let pending: Vec<Pending> = app.read(|t| {
        t.rows(
            "SELECT id, task_id, seq, cost_usd, created_at FROM runs WHERE status = 'exited' AND usage_at IS NULL AND (?1 IS NULL OR task_id = ?1)
             ORDER BY task_id, seq",
            [task],
        )
    })?;
    for run in pending {
        let (own, id) = (app.clone(), run.id.clone());
        let done = tokio::task::spawn_blocking(move || {
            count(&own, &run).and_then(|counted| {
                let exit = json_of(&own.dir.run(&run.id).join("exit"));
                own.tx(|t| if save(t, &run.id, &counted)? { tell(t, &run, &counted, &exit) } else { Ok(()) })
            })
        });
        let why = match done.await {
            Ok(Ok(())) => continue,
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        warn!("tokens", "run={id} counting the run's tokens: {why}");
        app.tx(|t| t.run("UPDATE runs SET usage_at = ? WHERE id = ?", [&time::now(), &id]))?;
    }
    Ok(())
}
pub fn run_ended(app: &App, task: &str) {
    let (app, task) = (app.clone(), task.to_owned());
    crate::app::spawn("tokens", async move { count_pending(&app, Some(&task)).await });
}

/// Keeps what a call of the board's own used: for a title, or to start a config's 5-hour window.
pub fn record_call(app: &Inner, purpose: &str, task: Option<&str>, config: Option<&str>, spent: &Spent) {
    let (at, call) = (time::now(), uuid());
    let done = app.tx(|t| {
        for (model, n) in spent.models.iter().filter(|(_, n)| n.is_any()) {
            let (cost, hour, minutes) = columns(spent.agent, n);
            t.run(
                "INSERT INTO call_usage (at, purpose, task_id, config_id, model, runtime, input_tokens, output_tokens, cache_read_tokens,
                     cache_write_tokens, reasoning_tokens, cost_usd, call_id, cache_write_1h_tokens, cache_write_5m_tokens)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15 WHERE ?3 IS NULL OR EXISTS (SELECT 1 FROM tasks WHERE id = ?3)",
                params![
                    at,
                    purpose,
                    task,
                    config,
                    model,
                    spent.agent.as_str(),
                    n.input,
                    n.output,
                    n.cache_read,
                    n.cache_write,
                    n.reasoning,
                    cost,
                    call,
                    hour,
                    minutes
                ],
            )?;
            let row = telemetry::joined(tokens_of(spent.agent, model, n), json!({"ts": at, "event": "side_call", "kind": purpose}));
            match (task, config) {
                (Some(task), _) => telemetry::of_task(t, task, row),
                (None, Some(config)) => telemetry::of_config(t, config, row),
                (None, None) => {}
            }
        }
        Ok(())
    });
    if let Err(e) = done {
        warn!("tokens", "purpose={purpose} keeping a model call's tokens: {e}");
    }
}
