//! The analytics page, the guide, and what is left of the logins' plans in the sidebar.

use std::sync::Arc;

use huntaway_client::logic::board::iso;
use huntaway_client::model::{Config, Profile, Usage};
use serde_json::{Value, json};

use super::{LAPTOP, NOW, STUDIO, ago, board};
use crate::analytics::{Tab, asked, visit};
use crate::state::State;

const MIN: i64 = 60_000;
const DAY: i64 = 24 * 60 * MIN;
/// The tasks that are worked on: of a host, and with which project.
const TASKS: [(&str, &str, &str, i64, &str); 7] = [
    (STUDIO, "t-177", "p-he", 177, "Port the UI to Rune and create an Android app"),
    (STUDIO, "t-170", "p-he", 170, "Desktop build into the release workflow"),
    (STUDIO, "t-165", "p-he", 165, "Keep a thread's place when it is opened again"),
    (STUDIO, "t-9", "p-api", 9, "Refund a payment that was taken twice"),
    (LAPTOP, "t-12", "p-notes", 12, "Lists of a hundred thousand rows"),
    (STUDIO, "t-30", "p-site", 30, "New photos on the front page"),
    (STUDIO, "t-loose", "", 3, "What does a sheepdog eat?"),
];

/// Numbers that look like chance and are the same each time.
fn chance(seed: i64) -> f64 {
    let x = (seed.wrapping_mul(2_654_435_761) ^ 0x5bd1_e995).rem_euclid(1_000_003);
    (x * 7919 % 1_000_003) as f64 / 1_000_003.0
}

fn rows(host: &str, profile: &str) -> (Vec<(usize, &'static str)>, Value, Value) {
    let of = |p: &str| if p == "p-site" { "home" } else { "work" };
    let mine: Vec<_> = TASKS.iter().enumerate().filter(|(_, t)| t.0 == host && of(t.2) == profile).collect();
    let tasks = mine.iter().map(|(_, t)| json!({ "id": t.1, "project_id": (!t.2.is_empty()).then_some(t.2), "kind": if t.2.is_empty() { "scratch" } else { "task" }, "number": t.3, "title": t.4, "status": "in_progress", "model": "claude-opus-5-6" }));
    let names = [("p-he", "Huntaway", "HE"), ("p-api", "Payments API", "PAY"), ("p-notes", "Rune notes", "RN"), ("p-site", "Website", "WEB")];
    let projects = names.iter().filter(|(id, ..)| mine.iter().any(|(_, t)| t.2 == *id)).map(|(id, name, key)| json!({ "id": id, "name": name, "key": key }));
    (mine.iter().map(|(i, t)| (*i, t.1)).collect(), tasks.collect(), projects.collect())
}

/// When a task was prompted, over so many days until now.
fn prompts(nth: usize, days: i64) -> Vec<i64> {
    let mut all = Vec::new();
    for day in 0..days {
        let seed = nth as i64 * 97 + day * 13;
        let begin = NOW - day * DAY - (chance(seed) * 420.0) as i64 * MIN + 120 * MIN;
        let count = if chance(seed + 1) < 0.35 { 0 } else { 1 + (chance(seed + 2) * 6.0) as i64 };
        all.extend((0..count).map(|i| begin + i * (6 + (chance(seed + i) * 22.0) as i64) * MIN));
    }
    all.retain(|at| *at <= NOW);
    all
}

fn report(host: &str, profile: &str, days: i64) -> Value {
    let (mine, tasks, projects) = rows(host, profile);
    let said = ["Go on", "Now the tests", "It overlaps on a narrow window, look at the picture", "Why is it slow?\nIt took a minute yesterday", "Merge it"];
    let (mut events, mut runs) = (Vec::new(), Vec::new());
    for (nth, id) in mine {
        for (i, at) in prompts(nth, days).into_iter().enumerate() {
            let kind = if i % 9 == 8 { "merge" } else { "prompt" };
            events.push(json!({ "at": iso(at), "task_id": id, "kind": kind, "text": said[(nth + i) % said.len()] }));
            let took = (3 + (chance(at / MIN) * 14.0) as i64) * MIN;
            let ended = (at + took < NOW).then(|| iso(at + took));
            runs.push(json!({ "task_id": id, "kind": "agent", "started_at": iso(at), "ended_at": ended }));
        }
    }
    json!({ "events": events, "runs": runs, "tasks": tasks, "projects": projects })
}

fn contexts(host: &str, profile: &str, days: i64) -> Value {
    let (mine, tasks, projects) = rows(host, profile);
    let mut stats = Vec::new();
    for (nth, id) in mine {
        for (i, at) in prompts(nth, days).into_iter().enumerate() {
            let tokens = 18_000.0 + chance(at / MIN) * 230_000.0;
            stats.push(json!({ "at": iso(at), "task_id": id, "kind": "turn", "tokens": tokens, "start_tokens": tokens * 0.8, "cost_usd": tokens / 400_000.0 }));
            if i % 7 == 6 {
                let source = ["idle", "user", "auto"][i % 3];
                stats.push(json!({ "at": iso(at), "task_id": id, "kind": "compact", "source": source, "tokens": tokens, "post_tokens": 14_000, "duration_ms": 48_000 }));
            }
        }
    }
    json!({ "stats": stats, "tasks": tasks, "projects": projects })
}

fn tokens(host: &str, profile: &str, days: i64) -> Value {
    let (mine, tasks, projects) = rows(host, profile);
    let mut tasks: Vec<Value> = tasks.as_array().cloned().unwrap_or_default();
    let (mut usage, mut reviews, mut rounds) = (Vec::new(), Vec::new(), Vec::new());
    for (nth, id) in mine {
        tasks.push(json!({ "id": format!("{id}-review"), "project_id": null, "kind": "review", "number": 0, "title": "Review", "status": "done", "parent_id": id, "task_type": "review" }));
        for (i, at) in prompts(nth, days).into_iter().enumerate() {
            let review = i % 4 == 3;
            let (task, model, runtime) = if review {
                (format!("{id}-review"), "gpt-5.6-codex", "codex")
            } else {
                (id.to_owned(), if i % 5 == 0 { "claude-haiku-5-5" } else { "claude-opus-5-6" }, "claude")
            };
            let n = 400_000.0 + chance(at / MIN) * 2_600_000.0;
            usage.push(json!({
                "run_id": format!("{id}-{i}"), "task_id": task, "kind": "agent", "at": iso(at), "model": model, "runtime": runtime, "input_tokens": n * 0.02, "output_tokens": n * 0.012,
                "cache_read_tokens": n * if nth == 1 { 0.6 } else { 0.93 }, "cache_write_tokens": n * 0.05, "cache_write_1h_tokens": n * 0.04, "cache_write_5m_tokens": n * 0.01, "cost_usd": (!review).then_some(n / 900_000.0), "estimated": i % 11 == 10,
            }));
            if review {
                let round = i / 4 + 1;
                let verdict = if round.is_multiple_of(2) { "pass" } else { "issues" };
                let minor = i % 3;
                reviews.push(json!({ "task_id": id, "thread_id": task, "at": iso(at), "verdict": verdict, "serious": if verdict == "pass" { 0 } else { 2 }, "minor": minor, "minor_noted": minor > 0, "label": "Codex", "model": model, "round": round, "effort": "high", "task_model": "claude-opus-5-6" }));
                rounds.push(json!({ "task_id": id, "round": round, "verdict": verdict }));
            }
        }
    }
    json!({ "usage": usage, "reviews": reviews, "rounds": rounds, "follow_ups": [{ "task_id": "t-178", "created_by": "t-177", "at": ago(3000) }], "tasks": tasks, "projects": projects, "pending": 2 })
}

fn disk(host: &str, profile: &str) -> Value {
    let gb = |n: f64| json!({ "bytes": n * 1024.0_f64.powi(3), "files": (n * 9000.0) as i64 });
    let tree = |task: Option<&str>, number: i64, title: &str, status: &str, size: f64| {
        let path = format!("/home/me/.local/share/huntaway/worktrees/{number}-{}", title.to_lowercase().replace(' ', "-"));
        json!({ "task_id": task, "number": task.map(|_| number), "title": task.map(|_| title), "status": task.map(|_| status), "path": path, "size": gb(size) })
    };
    let one = |id: &str, name: &str, key: &str, repo: f64, worktrees: Value| json!({ "id": id, "name": name, "key": key, "repo_path": format!("/home/me/code/{}", name.to_lowercase()), "repo": gb(repo), "git": gb(repo * 0.3), "worktrees": worktrees, "other": gb(0.2), "runs": gb(0.6) });
    let projects = match (host, profile) {
        (STUDIO, "work") => vec![
            one(
                "p-he",
                "Huntaway",
                "HE",
                3.2,
                json!([
                    tree(Some("t-177"), 177, "Port the UI to Rune", "in_progress", 7.4),
                    tree(Some("t-150"), 150, "Pair a phone with a PIN", "done", 2.1),
                    tree(None, 90, "Old try", "", 0.8)
                ]),
            ),
            one("p-api", "Payments API", "PAY", 1.1, json!([tree(Some("t-9"), 9, "Refund a payment", "in_review", 0.9)])),
            one("p-mail", "Mailer", "MAIL", 0.3, json!([])),
        ],
        (LAPTOP, _) => vec![one("p-notes", "Rune notes", "RN", 0.8, json!([tree(Some("t-12"), 12, "Many rows", "needs_attention", 1.6)]))],
        _ => vec![one("p-site", "Website", "WEB", 0.6, json!([]))],
    };
    json!({ "projects": projects, "scratch": gb(0.1), "runs": gb(0.3), "runs_kept_days": 14, "database": 210_000_000, "backups": gb(0.4), "filesystem": { "total": 1_000_000_000_000_u64, "free": 212_000_000_000_u64 }, "elapsed_ms": 1480 })
}

fn answered(s: &mut State) {
    for (host, profile, method, payload) in asked(s) {
        let value = match method {
            "analytics.report" => report(&host, &profile, 32),
            "analytics.contextStats" => contexts(&host, &profile, 7),
            "analytics.tokenStats" => tokens(&host, &profile, 7),
            _ => disk(&host, &profile),
        };
        s.reads.put(&host, method, payload, value);
    }
}

fn page(s: &mut State, tab: Tab) {
    board(s);
    s.prefs.analytics.tab = tab;
    visit(s, None);
    answered(s);
}

pub(super) fn reported(s: &mut State) {
    page(s, Tab::Report);
}

pub(super) fn narrowed(s: &mut State) {
    reported(s);
    visit(s, Some("Personal".into()));
    s.analytics.log = true;
}

pub(super) fn month(s: &mut State) {
    page(s, Tab::Calendar);
}

pub(super) fn week(s: &mut State) {
    board(s);
    s.prefs.analytics.week = true;
    page(s, Tab::Calendar);
}

pub(super) fn sizes(s: &mut State) {
    page(s, Tab::Context);
}

pub(super) fn used(s: &mut State) {
    page(s, Tab::Tokens);
}

pub(super) fn on_disk(s: &mut State) {
    page(s, Tab::Disk);
}

pub(super) fn guide(s: &mut State) {
    board(s);
    crate::guide::visit(s, "workflows", None);
}

/// Three logins: one that runs low, a proxy's, and one that couldn't be asked.
pub(super) fn usage(s: &mut State) {
    board(s);
    let b = Arc::make_mut(&mut s.board);
    let after = |minutes: i64| iso(NOW + minutes * MIN);
    let limit = |id: &str, label: &str, percent: f64, minutes: i64| json!({ "id": id, "label": label, "percent": percent, "resets_at": after(minutes) });
    let all = [
        (
            "c-claude",
            "Claude Max",
            json!({ "limits": [limit("session", "Session", 84.0, 95), limit("weekly", "Weekly", 41.0, 4000), limit("opus", "Weekly · Opus", 93.0, 4000)], "plan": "max", "updated_at": ago(2) }),
        ),
        (
            "c-proxy",
            "Shared proxy",
            json!({ "limits": [limit("session", "Session", 12.0, 200)], "updated_at": ago(2), "accounts": [
            { "name": "one@example.com", "limits": [limit("session", "Session", 100.0, 40), limit("weekly", "Weekly", 72.0, 3000)], "error": null },
            { "name": "two@example.com", "limits": [limit("session", "Session", 12.0, 200), limit("weekly", "Weekly", 30.0, 3000)], "error": null },
            { "name": "three@example.com", "limits": [], "error": "Its sign-in expired" },
        ] }),
        ),
        ("c-codex", "Codex", json!({ "limits": [], "updated_at": null, "error": "The login has to be signed in to again" })),
    ];
    b.configs.clear();
    b.usage.clear();
    for (id, name, mut of) in all {
        let config = json!({ "host_id": STUDIO, "id": id, "name": name, "agent": "claude", "show_usage": true });
        b.configs.extend(serde_json::from_value::<Config>(config));
        if let Some(of) = of.as_object_mut() {
            of.extend([("host_id".to_owned(), json!(STUDIO)), ("config_id".to_owned(), json!(id))]);
        }
        b.usage.extend(serde_json::from_value::<Usage>(of));
    }
    let ids = ["c-claude", "c-proxy", "c-codex"].map(str::to_owned).to_vec();
    let mine = |p: &&mut Profile| p.host_id == STUDIO && p.id == "work";
    b.profiles.iter_mut().filter(mine).for_each(|p| p.claude_config_ids.clone_from(&ids));
}
