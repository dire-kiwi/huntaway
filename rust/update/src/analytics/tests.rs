//! Analytics.test.ts' cases, on the board's own schema: rows are written as the areas write them (thread items, runs,
//! `token_usage`, `call_usage`, `review_stats`, `context_stats`).

use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::errors::RpcError;

use super::*;

const AT: &str = "2026-09-01T00:00:00.000Z";

fn db(statements: &[String]) -> Analytics {
    let db = Arc::new(Db::memory(Arc::new(Events::new())));
    db.tx(|tx| -> rusqlite::Result<()> {
        for s in statements {
            tx.execute_batch(s)?;
        }
        Ok(())
    })
    .expect("the seed's statements run");
    Analytics::new(db)
}

fn profile(id: &str, configs: &[&str]) -> String {
    let configs: Vec<String> = configs.iter().map(|c| format!("\"{c}\"")).collect();
    format!(
        "INSERT INTO profiles (id, name, claude_config_ids, created_at) VALUES ('{id}', '{id}', '[{}]', '{AT}')",
        configs.join(",")
    )
}

#[derive(Default)]
struct Extra<'a> {
    kind: Option<&'a str>,
    parent: Option<&'a str>,
    project: Option<&'a str>,
    number: Option<i64>,
    created_by: Option<&'a str>,
    task_type: Option<&'a str>,
}

fn opt(v: Option<&str>) -> String {
    v.map_or("NULL".into(), |v| format!("'{v}'"))
}

fn task(id: &str, profile: &str, e: Extra<'_>) -> String {
    format!(
        "INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, parent_id, created_by, task_type, last_activity_at, created_at, updated_at)
         VALUES ('{id}', '{profile}', {}, '{}', {}, 'Task {id}', 'in_review', {}, {}, {}, '{AT}', '{AT}', '{AT}')",
        opt(e.project),
        e.kind.unwrap_or("task"),
        e.number.unwrap_or(1),
        opt(e.parent),
        opt(e.created_by),
        opt(e.task_type),
    )
}

fn user_message(task: &str, pos: i64, text: &str, at: &str, meta: Option<&str>) -> String {
    format!(
        "INSERT INTO thread_items (task_id, id, pos, type, data, meta, created_at, updated_at) VALUES ('{task}', 'u{pos}', {pos}, 'user_message',
         '{{\"id\":\"u{pos}\",\"type\":\"user_message\",\"text\":\"{text}\"}}', {}, '{at}', '{at}')",
        opt(meta)
    )
}

fn run_row(
    id: &str,
    task: &str,
    kind: &str,
    created: &str,
    ended: Option<&str>,
    counted: Option<&str>,
) -> String {
    format!(
        "INSERT INTO runs (id, task_id, kind, status, created_at, ended_at, usage_at) VALUES ('{id}', '{task}', '{kind}', 'exited', '{created}', {}, {})",
        opt(ended),
        opt(counted)
    )
}

/// A run counted when it was made, as `runRow`'s default.
fn counted_run(id: &str, task: &str, kind: &str, created: &str, ended: Option<&str>) -> String {
    run_row(id, task, kind, created, ended, Some(created))
}

fn usage(run: &str, model: &str, output: i64) -> String {
    format!(
        "INSERT INTO token_usage (run_id, model, runtime, output_tokens, cost_usd) VALUES ('{run}', '{model}', 'claude', {output}, 0.5)"
    )
}

// The row's columns, as the TypeScript's `review` takes them.
#[allow(clippy::too_many_arguments)]
fn review(
    task: &str,
    thread: &str,
    round: &str,
    at: &str,
    verdict: &str,
    serious: i64,
    label: &str,
    run: Option<&str>,
) -> String {
    format!(
        "INSERT INTO review_stats (task_id, thread_id, round, run_id, at, verdict, serious, minor, label)
         VALUES ('{task}', '{thread}', '{round}', {}, '{at}', '{verdict}', {serious}, 0, '{label}')",
        opt(run)
    )
}

fn cache_row(id: &str, runtime: &str, split: &str) -> String {
    format!(
        "INSERT INTO token_usage (run_id, model, runtime, input_tokens, cache_read_tokens, cache_write_tokens, cache_write_1h_tokens, cache_write_5m_tokens)
         VALUES ('{id}', 'm', '{runtime}', 10, 80, 10, {split})"
    )
}

fn at(h: i64) -> String {
    format!("2026-10-01T{h:02}:00:00.000Z")
}

fn msg(text: &str, auto: bool, from_agent: bool, start: bool) -> UserMessage {
    UserMessage {
        text: text.into(),
        auto,
        from_agent,
        start,
    }
}

fn tag(f: Fail) -> String {
    match f {
        Fail::Error(RpcError::Invalid { .. }) => "Invalid".into(),
        Fail::Error(RpcError::NotFound { .. }) => "NotFound".into(),
        other => format!("{other:?}"),
    }
}

#[test]
fn classifies_user_messages_and_clips_long_prompts() {
    assert_eq!(
        classify(&msg("fix the bug", false, false, false)),
        Some("prompt")
    );
    assert_eq!(
        classify(&msg(START_TEXT, true, false, false)),
        Some("start")
    );
    assert_eq!(
        classify(&msg("Plan first.", true, false, true)),
        Some("start")
    );
    let merge = format!("{MERGE_PREFIX}. Merge branch `x`");
    assert_eq!(classify(&msg(&merge, true, false, false)), Some("merge"));
    assert_eq!(
        classify(&msg("Address the review", true, false, false)),
        None
    );
    assert_eq!(classify(&msg("please rebase", false, true, false)), None);
    assert_eq!(clip("short"), "short");
    assert_eq!(
        clip(&"é".repeat(TEXT_LIMIT + 5)).chars().count(),
        TEXT_LIMIT + 1
    );
    assert_eq!(
        clip(&format!("{} tail", "a".repeat(TEXT_LIMIT - 1))),
        format!("{}…", "a".repeat(TEXT_LIMIT - 1))
    );
    assert_eq!(
        parse_ts("2026-10-01T10:00:00+02:00").as_deref(),
        Some("2026-10-01T08:00:00.000Z")
    );
    assert_eq!(
        parse_ts("2026-10-01 10:00:00.123456z").as_deref(),
        Some("2026-10-01T10:00:00.123Z")
    );
    assert_eq!(parse_ts("yesterday"), None);
}

#[test]
fn reads_a_user_messages_item_and_metadata() {
    let m = UserMessage::of(
        r#"{"id":"u1","type":"user_message","text":"hi"}"#,
        Some(r#"{"auto":true,"start":true}"#),
    );
    assert_eq!(m, msg("hi", true, false, true));
    assert_eq!(
        UserMessage::of(r#"{"type":"notice","text":"x"}"#, None),
        msg("", false, false, false)
    );
}

#[test]
fn reports_a_profiles_activity_in_range_a_review_threads_for_the_task_it_reviews() {
    let a = db(&[
        profile("me", &[]),
        profile("other", &[]),
        "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('p1', 'me', 'Proj', 'PRJ', '/x', '/x', '/x', '2026-01-01T00:00:00.000Z')".into(),
        task("t1", "me", Extra { project: Some("p1"), ..Extra::default() }),
        task(
            "r1",
            "me",
            Extra { kind: Some("review"), parent: Some("t1"), project: Some("p1"), number: Some(0), ..Extra::default() },
        ),
        task("x1", "other", Extra::default()),
        user_message("t1", 0, "Start working on this task.", "2026-10-01T09:00:00.000Z", Some(r#"{"auto":true}"#)),
        user_message("t1", 1, "looks good", "2026-10-01T10:00:00.000Z", None),
        user_message("r1", 0, "why?", "2026-10-01T11:00:00.000Z", None),
        user_message("t1", 3, "too late", "2026-10-02T00:00:00.000Z", None),
        user_message("x1", 0, "someone else", "2026-10-01T10:00:00.000Z", None),
        counted_run("a", "t1", "prompt", "2026-09-30T23:50:00.000Z", Some("2026-10-01T00:10:00.000Z")),
        counted_run("b", "r1", "review", "2026-10-01T12:00:00.000Z", None),
        counted_run("c", "t1", "prompt", "2026-09-30T20:00:00.000Z", Some("2026-09-30T21:00:00.000Z")),
    ]);
    let r = a
        .report("me", "2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z")
        .unwrap();
    let events: Vec<(&str, &str, &str)> = r
        .events
        .iter()
        .map(|e| (e.kind.as_str(), e.task_id.as_str(), e.text.as_str()))
        .collect();
    assert_eq!(
        events,
        [
            ("start", "t1", ""),
            ("prompt", "t1", "looks good"),
            ("prompt", "t1", "why?")
        ]
    );
    let runs: Vec<(&str, &str)> = r
        .runs
        .iter()
        .map(|x| (x.task_id.as_str(), x.kind.as_str()))
        .collect();
    assert_eq!(runs, [("t1", "prompt"), ("t1", "review")]);
    assert_eq!(r.tasks.len(), 1);
    assert_eq!(r.projects.len(), 1);
    let bad = a
        .report("me", "now", "2026-10-02T00:00:00.000Z")
        .unwrap_err();
    assert_eq!(tag(bad), "Invalid");
    let gone = a
        .report("nobody", "2026-10-01T00:00:00Z", "2026-10-02T00:00:00Z")
        .unwrap_err();
    assert_eq!(tag(gone), "NotFound");
}

#[test]
fn reports_tokens_reviews_and_follow_ups() {
    let a = db(&[
        profile("p", &[]),
        profile("o", &[]),
        task("child", "p", Extra::default()),
        task(
            "thread",
            "p",
            Extra {
                kind: Some("review"),
                parent: Some("child"),
                number: Some(0),
                ..Extra::default()
            },
        ),
        task(
            "follow",
            "p",
            Extra {
                created_by: Some("child"),
                number: Some(2),
                ..Extra::default()
            },
        ),
        task("theirs", "o", Extra::default()),
        counted_run("r1", "child", "prompt", "2026-10-01T01:00:00.000Z", None),
        usage("r1", "opus", 100),
        counted_run("r2", "child", "prompt", "2026-10-01T02:00:00.000Z", None),
        usage("r2", "haiku", 300),
        counted_run("r3", "child", "prompt", "2026-10-01T03:00:00.000Z", None),
        usage("r3", "opus", 250),
        counted_run("rv", "thread", "review", "2026-10-01T04:00:00.000Z", None),
        usage("rv", "gpt", 50),
        counted_run("r4", "child", "prompt", "2026-09-01T00:00:00.000Z", None),
        usage("r4", "opus", 1),
        counted_run("r5", "theirs", "prompt", "2026-10-01T01:00:00.000Z", None),
        usage("r5", "opus", 1),
        // Ended, not counted yet.
        run_row(
            "r0",
            "child",
            "prompt",
            "2026-10-01T05:00:00.000Z",
            None,
            None,
        ),
        review(
            "child",
            "thread",
            "2026-10-01T04:00:00.000Z",
            "2026-10-01T04:30:00.000Z",
            "issues",
            2,
            "Codex · gpt",
            Some("rv"),
        ),
    ]);
    let r = a
        .token_stats("p", "2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z")
        .unwrap();
    assert_eq!(r.usage.len(), 4);
    assert_eq!(r.pending, 1);
    let reviews: Vec<_> = r
        .reviews
        .iter()
        .map(|v| {
            (
                v.serious,
                v.minor,
                v.model.clone(),
                v.task_model.clone(),
                v.round,
            )
        })
        .collect();
    assert_eq!(
        reviews,
        [(2, Some(0), Some("gpt".into()), Some("opus".into()), 1)]
    );
    let ids: Vec<&str> = r.tasks.iter().map(|t| t.id.as_str()).collect();
    for t in ["child", "thread", "follow"] {
        assert!(ids.contains(&t), "{t} in {ids:?}");
    }
    assert!(!ids.contains(&"theirs"));
    let follow: Vec<(&str, &str)> = r
        .follow_ups
        .iter()
        .map(|f| (f.task_id.as_str(), f.created_by.as_str()))
        .collect();
    assert_eq!(follow, [("follow", "child")]);
    // The model it used most, its earlier runs' included.
    let of = |id: &str| r.tasks.iter().find(|t| t.id == id).unwrap();
    assert_eq!(of("child").model.as_deref(), Some("opus"));
    assert_eq!(of("thread").parent_id.as_deref(), Some("child"));
}

#[test]
fn review_rounds_are_numbered_from_the_tasks_first_whatever_the_range() {
    let a = db(&[
        profile("p", &[]),
        task("t", "p", Extra::default()),
        // Round 1, the day before: A found issues, B passed.
        review(
            "t",
            "A",
            "2026-10-01T10:00:00.000Z",
            "2026-10-01T10:05:00.000Z",
            "issues",
            2,
            "A",
            None,
        ),
        review(
            "t",
            "B",
            "2026-10-01T10:00:00.000Z",
            "2026-10-01T10:06:00.000Z",
            "pass",
            0,
            "B",
            None,
        ),
        // Round 2.
        review(
            "t",
            "A",
            "2026-10-02T09:00:00.000Z",
            "2026-10-02T09:05:00.000Z",
            "pass",
            0,
            "A",
            None,
        ),
        review(
            "t",
            "B",
            "2026-10-02T09:00:00.000Z",
            "2026-10-02T09:06:00.000Z",
            "issues",
            1,
            "B",
            None,
        ),
        // Round 3: a reviewer added since (another thread); A didn't submit.
        review(
            "t",
            "C",
            "2026-10-02T12:00:00.000Z",
            "2026-10-02T12:05:00.000Z",
            "issues",
            1,
            "C",
            None,
        ),
        // Round 4, a minute after: rounds are kept apart however close they started.
        review(
            "t",
            "B",
            "2026-10-02T12:01:00.000Z",
            "2026-10-02T12:03:00.000Z",
            "issues",
            1,
            "B",
            None,
        ),
    ]);
    let r = a
        .token_stats("p", "2026-10-02T00:00:00.000Z", "2026-10-03T00:00:00.000Z")
        .unwrap();
    let reviews: Vec<(String, i64)> = r
        .reviews
        .iter()
        .map(|v| (v.label.clone().unwrap(), v.round))
        .collect();
    assert_eq!(
        reviews,
        [
            ("A".into(), 2),
            ("B".into(), 2),
            ("B".into(), 4),
            ("C".into(), 3)
        ]
    );
    let rounds: Vec<(i64, &str, i64, i64)> = r
        .rounds
        .iter()
        .map(|x| (x.round, x.verdict.as_str(), x.serious, x.reviewers))
        .collect();
    assert_eq!(
        rounds,
        [
            (1, "issues", 2, 2),
            (2, "issues", 1, 2),
            (3, "issues", 1, 1),
            (4, "issues", 1, 1)
        ]
    );
}

#[test]
fn the_token_report_has_which_cache_writes_went_to_where_its_known() {
    let a = db(&[
        profile("p", &[]),
        task("t", "p", Extra::default()),
        counted_run("a", "t", "prompt", "2026-10-01T01:00:00.000Z", None),
        cache_row("a", "claude", "7, 3"),
        // From before the split was kept, and Codex's: not known.
        counted_run("b", "t", "prompt", "2026-10-01T02:00:00.000Z", None),
        cache_row("b", "claude", "NULL, NULL"),
        counted_run("c", "t", "prompt", "2026-10-01T03:00:00.000Z", None),
        cache_row("c", "codex", "NULL, NULL"),
        "INSERT INTO call_usage (at, purpose, task_id, model, runtime, cache_write_tokens, cache_write_1h_tokens, cache_write_5m_tokens)
         VALUES ('2026-10-01T04:00:00.000Z', 'title', 't', 'haiku', 'claude', 5, 0, 5)".into(),
    ]);
    let r = a
        .token_stats("p", "2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z")
        .unwrap();
    let got: Vec<_> = r
        .usage
        .iter()
        .map(|u| {
            (
                u.runtime.as_str(),
                u.cache_read_tokens,
                u.cache_write_tokens,
                u.cache_write_1h_tokens,
                u.cache_write_5m_tokens,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("claude", 80, 10, Some(7), Some(3)),
            ("claude", 80, 10, None, None),
            ("codex", 80, 10, None, None),
            ("claude", 0, 5, Some(0), Some(5)),
        ]
    );
}

/// HA-328: the Analytics page's All tab merges each profile's reports, so they must split the board's data between
/// them, leaving nothing out and nothing counted twice: assistant threads, reviews, titles and window restarts too.
#[test]
fn each_profiles_reports_split_the_boards_data_so_all_is_their_sum() {
    let (from, to) = ("2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z");
    let mut statements = vec![profile("personal", &["cfg-a"]), profile("work", &["cfg-b"])];
    let mut h = 0;
    for p in ["personal", "work"] {
        let (t, rv, asst) = (
            format!("{p}-task"),
            format!("{p}-review"),
            format!("{p}-assistant"),
        );
        statements.push(task(&t, p, Extra::default()));
        statements.push(task(
            &rv,
            p,
            Extra {
                kind: Some("review"),
                parent: Some(&t),
                number: Some(0),
                ..Extra::default()
            },
        ));
        statements.push(task(
            &asst,
            p,
            Extra {
                task_type: Some("assistant"),
                ..Extra::default()
            },
        ));
        for id in [&t, &rv, &asst] {
            h += 1;
            let when = at(h);
            statements.push(user_message(id, 0, "go", &when, None));
            let kind = if id.ends_with("review") {
                "review"
            } else {
                "prompt"
            };
            statements.push(counted_run(
                &format!("{id}-run"),
                id,
                kind,
                &when,
                Some(&when),
            ));
            statements.push(usage(&format!("{id}-run"), "m", 10));
            statements.push(format!(
                "INSERT INTO context_stats (task_id, run_id, kind, at, tokens) VALUES ('{id}', '{id}-run', 'turn', '{when}', 100)"
            ));
        }
        h += 1;
        statements.push(format!(
            "INSERT INTO call_usage (at, purpose, task_id, model, runtime) VALUES ('{}', 'title', '{t}', 'haiku', 'claude')",
            at(h)
        ));
        h += 1;
        let cfg = if p == "personal" { "cfg-a" } else { "cfg-b" };
        statements.push(format!(
            "INSERT INTO call_usage (at, purpose, config_id, model, runtime) VALUES ('{}', 'window', '{cfg}', 'haiku', 'claude')",
            at(h)
        ));
    }
    // A window of a config no profile uses goes to the first profile's.
    h += 1;
    statements.push(format!(
        "INSERT INTO call_usage (at, purpose, config_id, model, runtime) VALUES ('{}', 'window', 'gone', 'haiku', 'claude')",
        at(h)
    ));
    let a = db(&statements);
    let of = |p: &str| {
        (
            a.report(p, from, to).unwrap(),
            a.context_stats(p, from, to).unwrap(),
            a.token_stats(p, from, to).unwrap(),
        )
    };
    let (mine, theirs) = (of("personal"), of("work"));
    let count = |q: &str| -> i64 {
        a.db.read(|c| c.query_row(q, [from, to], |r| r.get::<_, i64>(0)))
            .unwrap()
    };
    type R = (AnalyticsReport, ContextReport, TokenReport);
    type Rows = Box<dyn Fn(&R) -> Vec<String>>;
    let checks: Vec<(&str, Rows, i64)> = vec![
        (
            "usage",
            Box::new(|r: &R| {
                r.2.usage
                    .iter()
                    .map(|u| {
                        format!(
                            "{}@{}",
                            u.run_id
                                .clone()
                                .or(u.call_id.clone())
                                .unwrap_or(u.kind.clone()),
                            u.at
                        )
                    })
                    .collect()
            }),
            count(
                "SELECT (SELECT COUNT(*) FROM token_usage) + (SELECT COUNT(*) FROM call_usage WHERE at >= ?1 AND at < ?2) AS n",
            ),
        ),
        (
            "events",
            Box::new(|r: &R| {
                r.0.events
                    .iter()
                    .map(|e| format!("{}@{}", e.task_id, e.at))
                    .collect()
            }),
            count(
                "SELECT COUNT(*) AS n FROM thread_items WHERE created_at >= ? AND created_at < ?",
            ),
        ),
        (
            "runs",
            Box::new(|r: &R| {
                r.0.runs
                    .iter()
                    .map(|x| format!("{}@{}", x.task_id, x.started_at))
                    .collect()
            }),
            count("SELECT COUNT(*) AS n FROM runs WHERE created_at >= ? AND created_at < ?"),
        ),
        (
            "turns",
            Box::new(|r: &R| {
                r.1.stats
                    .iter()
                    .map(|x| format!("{}@{}", x.task_id, x.at))
                    .collect()
            }),
            count("SELECT COUNT(*) AS n FROM context_stats WHERE at >= ? AND at < ?"),
        ),
    ];
    for (what, rows, all) in &checks {
        let (x, y) = (rows(&mine), rows(&theirs));
        assert_eq!(
            (x.len() + y.len()) as i64,
            *all,
            "{what}: every row is in a profile's report"
        );
        assert!(
            !x.is_empty() && !y.is_empty(),
            "{what}: both profiles have some"
        );
        assert!(
            x.iter().all(|v| !y.contains(v)),
            "{what}: no row is in both"
        );
    }
    // The window of the unused config is the first profile's.
    assert_eq!(
        mine.2.usage.iter().filter(|u| u.kind == "window").count(),
        2
    );
    // Each report refers only to its own profile's tasks.
    for (r, p) in [(&mine, "personal"), (&theirs, "work")] {
        let ids =
            r.0.tasks
                .iter()
                .map(|t| &t.id)
                .chain(r.1.tasks.iter().map(|t| &t.id))
                .chain(r.2.tasks.iter().map(|t| &t.id));
        for id in ids {
            assert!(id.starts_with(p), "{id} is {p}'s");
        }
    }
}

#[test]
fn the_first_profile_is_the_first_added_even_when_profiles_were_made_in_the_same_millisecond() {
    // The first added has the id that sorts last, so neither `id` nor table order alone gives it.
    let a = db(&[
        profile("zz-first", &["cfg-a"]),
        profile("aa-second", &["cfg-a"]),
        "INSERT INTO call_usage (at, purpose, config_id, model, runtime) VALUES ('2026-10-01T00:00:00.000Z', 'window', 'cfg-a', 'haiku', 'claude')".into(),
        "INSERT INTO call_usage (at, purpose, config_id, model, runtime) VALUES ('2026-10-01T01:00:00.000Z', 'window', 'gone', 'haiku', 'claude')".into(),
    ]);
    let windows = |id: &str| {
        a.token_stats(id, "2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z")
            .unwrap()
            .usage
            .iter()
            .filter(|u| u.kind == "window")
            .count()
    };
    // A config both use, and one neither uses, are the first's.
    assert_eq!(windows("zz-first"), 2);
    assert_eq!(windows("aa-second"), 0);
}
