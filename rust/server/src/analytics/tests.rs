use serde_json::json;

use super::*;
use crate::testing::{Board, board};

const AT: &str = "2026-09-01T00:00:00.000Z";
const DAYS: [&str; 3] = ["2026-10-01T00:00:00.000Z", "2026-10-02T00:00:00.000Z", "2026-10-03T00:00:00.000Z"];

fn at(hour: u32) -> String {
    format!("2026-10-01T{hour:02}:00:00.000Z")
}
fn q(v: Option<&str>) -> String {
    v.map_or_else(|| "NULL".into(), |v| format!("'{v}'"))
}
fn profile(id: &str, configs: &str) -> String {
    format!("INSERT INTO profiles (id, name, claude_config_ids, created_at) VALUES ('{id}', '{id}', '[{configs}]', '{AT}')")
}
#[derive(Default)]
struct More<'a> {
    kind: Option<&'a str>,
    parent: Option<&'a str>,
    project: Option<&'a str>,
    by: Option<&'a str>,
    task_type: Option<&'a str>,
    number: i64,
}
fn task(id: &str, profile: &str, m: &More) -> String {
    let (kind, number) = (m.kind.unwrap_or("task"), m.number);
    let [project, parent, by, task_type] = [m.project, m.parent, m.by, m.task_type].map(q);
    format!(
        "INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, parent_id, created_by, task_type, last_activity_at, created_at, updated_at)
         VALUES ('{id}', '{profile}', {project}, '{kind}', {number}, 'Task {id}', 'in_review', {parent}, {by}, {task_type}, '{AT}', '{AT}', '{AT}')"
    )
}
fn review_of(parent: &str) -> More<'_> {
    More { kind: Some("review"), parent: Some(parent), ..More::default() }
}
fn said(task: &str, pos: i64, text: &str, at: &str, meta: Option<&str>) -> String {
    let data = json!({"id": format!("u{pos}"), "type": "user_message", "text": text});
    let meta = q(meta);
    format!(
        "INSERT INTO thread_items (task_id, id, pos, type, data, meta, created_at, updated_at)
         VALUES ('{task}', 'u{pos}', {pos}, 'user_message', '{data}', {meta}, '{at}', '{at}')"
    )
}
fn run(id: &str, task: &str, kind: &str, from: &str, to: Option<&str>, counted: Option<&str>) -> String {
    let [to, counted] = [to, counted].map(q);
    format!(
        "INSERT INTO runs (id, task_id, kind, status, created_at, ended_at, usage_at) VALUES ('{id}', '{task}', '{kind}', 'exited', '{from}', {to}, {counted})"
    )
}
fn used(run: &str, model: &str, output: i64) -> String {
    format!("INSERT INTO token_usage (run_id, model, runtime, output_tokens, cost_usd) VALUES ('{run}', '{model}', 'claude', {output}, 0.5)")
}
fn reviewed(task: &str, thread: &str, round: &str, at: &str, verdict: &str, serious: i64, run: Option<&str>) -> String {
    let run = q(run);
    format!(
        "INSERT INTO review_stats (task_id, thread_id, round, run_id, at, verdict, serious, minor, label)
         VALUES ('{task}', '{thread}', '{round}', {run}, '{at}', '{verdict}', {serious}, 0, '{thread}')"
    )
}
fn called(at: &str, purpose: &str, col: &str, val: &str) -> String {
    format!("INSERT INTO call_usage (at, purpose, {col}, model, runtime) VALUES ('{at}', '{purpose}', '{val}', 'haiku', 'claude')")
}
async fn seeded(statements: &[String]) -> Board {
    let board = board().await;
    board
        .tx(|t| {
            t.run("DELETE FROM profiles", [])?;
            statements.iter().try_for_each(|s| t.run(s, []).map(drop))
        })
        .unwrap();
    board
}
fn range(profile: &str, from: &str, to: &str) -> AnalyticsContextStatsPayload {
    AnalyticsContextStatsPayload { profile_id: profile.into(), from: from.into(), to: to.into() }
}
fn first_day(profile: &str) -> AnalyticsContextStatsPayload {
    range(profile, DAYS[0], DAYS[1])
}

#[test]
fn whose_message_it_is() {
    let of = |text: &str, meta: Value| classify(&json!({"text": text}), &meta);
    assert_eq!(of("fix the bug", Value::Null), Some("prompt"));
    assert_eq!(of(DEFAULT_START, json!({"auto": true})), Some("start"));
    assert_eq!(of("Plan first.", json!({"auto": true, "start": true})), Some("start"));
    assert_eq!(of(&format!("{MERGE_PREFIX}. Merge branch `x`"), json!({"auto": true})), Some("merge"));
    assert_eq!(of("Address the review", json!({"auto": true})), None);
    assert_eq!(of("please rebase", json!({"from_agent": true})), None);
}

#[tokio::test]
async fn a_profiles_activity_in_a_time() {
    let in_project = |m| More { project: Some("p1"), ..m };
    let board = seeded(&[
        profile("me", ""),
        profile("other", ""),
        "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('p1', 'me', 'Proj', 'PRJ', '/x', '/x', '/x', '2026-01-01T00:00:00.000Z')".into(),
        task("t1", "me", &in_project(More::default())),
        task("r1", "me", &in_project(review_of("t1"))),
        task("x1", "other", &More::default()),
        said("t1", 0, "Start working on this task.", &at(9), Some("{\"auto\":true}")),
        said("t1", 1, "looks good", &at(10), None),
        said("r1", 0, "why?", &at(11), None),
        said("t1", 3, "too late", DAYS[1], None),
        said("x1", 0, "someone else", &at(10), None),
        run("a", "t1", "prompt", "2026-09-30T23:50:00.000Z", Some("2026-10-01T00:10:00.000Z"), None),
        run("b", "r1", "review", &at(12), None, None),
        run("c", "t1", "prompt", "2026-09-30T20:00:00.000Z", Some("2026-09-30T21:00:00.000Z"), None),
    ])
    .await;
    let r = report(&board, &range("me", "2026-10-01T02:00:00+02:00", "2026-10-02 00:00:00.000123z")).unwrap();
    let events: Vec<_> = r.events.iter().map(|e| format!("{}:{}:{}", e.kind, e.task_id, e.text)).collect();
    assert_eq!(events, ["start:t1:", "prompt:t1:looks good", "prompt:t1:why?"]);
    let runs: Vec<_> = r.runs.iter().map(|r| format!("{}:{}", r.task_id, r.kind)).collect();
    assert_eq!((runs, r.tasks.len(), r.projects.len()), (vec!["t1:prompt".into(), "t1:review".into()], 1, 1));
    assert_eq!(report(&board, &range("me", "now", DAYS[1])).unwrap_err().text(), "from must be an RFC 3339 time");
    assert!(report(&board, &range("nobody", DAYS[0], DAYS[1])).unwrap_err().text().contains("nobody"));
}

#[tokio::test]
async fn tokens_reviews_and_follow_ups() {
    let mut all = vec![
        profile("p", ""),
        profile("o", ""),
        task("child", "p", &More::default()),
        task("thread", "p", &review_of("child")),
        task("follow", "p", &More { by: Some("child"), number: 2, ..More::default() }),
        task("theirs", "o", &More::default()),
    ];
    for (id, task, kind, at, model, output) in [
        ("r1", "child", "prompt", at(1).as_str(), "opus", 100),
        ("r2", "child", "prompt", &at(2), "haiku", 300),
        ("r3", "child", "prompt", &at(3), "opus", 250),
        ("rv", "thread", "review", &at(4), "gpt", 50),
        ("r4", "child", "prompt", AT, "opus", 1),
        ("r5", "theirs", "prompt", &at(1), "opus", 1),
    ] {
        all.extend([run(id, task, kind, at, None, Some(at)), used(id, model, output)]);
    }
    all.push(run("r0", "child", "prompt", &at(5), None, None));
    all.push(reviewed("child", "thread", &at(4), "2026-10-01T04:30:00.000Z", "issues", 2, Some("rv")));
    let board = seeded(&all).await;
    let r = tokens(&board, &first_day("p")).unwrap();
    assert_eq!((r.usage.len(), r.pending), (4, 1));
    let v = &r.reviews[0];
    assert_eq!((v.serious, v.minor, v.model.as_deref(), v.task_model.as_deref(), v.round), (2, Some(0), Some("gpt"), Some("opus"), 1));
    assert_eq!((r.follow_ups[0].task_id.as_str(), r.follow_ups.len()), ("follow", 1));
    let tasks: Vec<_> = r.tasks.iter().map(|t| (t.id.as_str(), t.model.as_deref(), t.parent_id.as_deref())).collect();
    assert_eq!(tasks, [("child", Some("opus"), None), ("follow", None, None), ("thread", Some("gpt"), Some("child"))]);
}

#[tokio::test]
async fn rounds_are_numbered_from_the_tasks_first() {
    let (first, second, third) = (at(10), "2026-10-02T09:00:00.000Z", "2026-10-02T12:00:00.000Z");
    let board = seeded(&[
        profile("p", ""),
        task("t", "p", &More::default()),
        reviewed("t", "A", &first, "2026-10-01T10:05:00.000Z", "issues", 2, None),
        reviewed("t", "B", &first, "2026-10-01T10:06:00.000Z", "pass", 0, None),
        reviewed("t", "A", second, "2026-10-02T09:05:00.000Z", "pass", 0, None),
        reviewed("t", "B", second, "2026-10-02T09:06:00.000Z", "issues", 1, None),
        reviewed("t", "C", third, "2026-10-02T12:05:00.000Z", "issues", 1, None),
        reviewed("t", "B", "2026-10-02T12:01:00.000Z", "2026-10-02T12:03:00.000Z", "issues", 1, None),
    ])
    .await;
    let r = tokens(&board, &range("p", DAYS[1], DAYS[2])).unwrap();
    let reviews: Vec<_> = r.reviews.iter().map(|v| format!("{}:{}", v.label.as_deref().unwrap(), v.round)).collect();
    assert_eq!(reviews, ["A:2", "B:2", "B:4", "C:3"]);
    let rounds: Vec<_> = r.rounds.iter().map(|x| format!("{}:{}:{}:{}", x.round, x.verdict, x.serious, x.reviewers)).collect();
    assert_eq!(rounds, ["1:issues:2:2", "2:issues:1:2", "3:issues:1:1", "4:issues:1:1"]);
}

/// What is of no task is one profile's, so that all profiles' reports have each thing once.
#[tokio::test]
async fn each_call_is_one_profiles() {
    let mut all = vec![profile("personal", "\"a\""), profile("work", "\"b\", \"a\"")];
    for (n, p) in (0..).zip(["personal", "work"]) {
        let (id, when) = (format!("{p}-task"), at(n * 4 + 1));
        all.extend([
            task(&id, p, &More::default()),
            run(&format!("{id}-run"), &id, "prompt", &when, Some(&when), None),
            used(&format!("{id}-run"), "m", 10),
            called(&at(n * 4 + 2), "title", "task_id", &id),
            called(&at(n * 4 + 3), "window", "config_id", if n == 0 { "a" } else { "b" }),
            format!("INSERT INTO context_stats (task_id, run_id, kind, at, tokens) VALUES ('{id}', '{id}-run', 'turn', '{when}', 100)"),
        ]);
    }
    all.push(called(&at(20), "window", "config_id", "gone"));
    let board = seeded(&all).await;
    let of = |p: &str| tokens(&board, &first_day(p)).unwrap().usage.iter().map(|u| u.kind.clone()).collect::<Vec<_>>();
    assert_eq!(
        (of("personal"), of("work")),
        (vec!["prompt".to_owned(), "title".into(), "window".into(), "window".into()], vec!["prompt".to_owned(), "title".into(), "window".into()])
    );
    let stats = context(&board, &first_day("work")).unwrap();
    assert_eq!((stats.stats.len(), stats.stats[0].tokens, stats.tasks[0].id.as_str()), (1, Some(100), "work-task"));
}

mod disks {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::analytics::disk;

    fn write(path: &str, bytes: usize) {
        fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }
    fn worktree(repo: &str, dir: &str, bytes: usize) {
        let admin = format!("{repo}/.git/worktrees/{}", dir.rsplit('/').next().unwrap());
        write(&format!("{admin}/commondir"), 0);
        fs::write(format!("{admin}/commondir"), "../..\n").unwrap();
        write(&format!("{dir}/file"), bytes);
        fs::write(format!("{dir}/.git"), format!("gitdir: {admin}\n")).unwrap();
    }
    fn project(id: &str, repo: &str, scratch: &str, worktrees: &str) -> String {
        format!(
            "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
             VALUES ('{id}', 'p', '{id}', '{id}', '{repo}', '{scratch}', '{worktrees}', '{AT}')"
        )
    }

    #[tokio::test]
    async fn what_a_project_takes_on_disk() {
        let board = board().await;
        let (home, data) = (board.config.home.clone(), board.dir.text());
        let (repo, own) = (format!("{home}/repo"), format!("{data}/projects/p1"));
        let trees = format!("{own}/worktrees");
        for (path, bytes) in [
            (format!("{repo}/src/main.rs"), 8_000),
            (format!("{repo}/.git/objects/pack"), 40_000),
            (format!("{trees}/1-one/big"), 100_000),
            (format!("{trees}/notes/todo"), 1_000),
            (format!("{own}/scratch/notes"), 4_000),
            (format!("{data}/runs/r1/out.jsonl"), 30_000),
            (format!("{data}/runs/r2/out.jsonl"), 1_000),
            (format!("{data}/runs/r2/err.log"), 1_000),
            (format!("{data}/runs/r3/out.jsonl"), 5_000),
        ] {
            write(&path, bytes);
        }
        // Another name of a file takes nothing more.
        fs::hard_link(format!("{trees}/1-one/big"), format!("{trees}/1-one/same")).unwrap();
        worktree(&repo, &format!("{trees}/old"), 20_000);
        // Another repository's, in the same folder.
        worktree(&format!("{home}/other"), &format!("{trees}/theirs"), 1_000);
        let in_project = More { project: Some("p1"), number: 1, ..More::default() };
        let statements = [
            project("p1", &repo, &format!("{own}/scratch"), &trees),
            task("t1", "p", &in_project),
            task("t2", "p", &in_project),
            task("t3", "p", &More::default()),
            format!("UPDATE tasks SET worktree_path = '{trees}/1-one' WHERE id = 't1'"),
            format!("UPDATE tasks SET worktree_path = '{trees}/2-gone', number = 2 WHERE id = 't2'"),
            run("r1", "t1", "prompt", AT, None, None),
            run("r2", "t1", "prompt", AT, None, None),
            run("r3", "t3", "prompt", AT, None, None),
            run("r4", "t2", "prompt", AT, None, None),
        ];
        board.tx(|t| statements.iter().try_for_each(|s| t.run(s, []).map(drop))).unwrap();
        let r = disk::report(&board, "p").await.unwrap();
        let p = &r.projects[0];
        let files = |size: &Option<DiskSize>| size.as_ref().unwrap().files;
        assert_eq!((files(&p.repo), files(&p.git), p.other.files, p.runs.files, r.runs.files), (3, 2, 1, 3, 1));
        let trees: Vec<_> = p.worktrees.iter().map(|w| (w.task_id.as_deref(), w.size.files)).collect();
        assert_eq!(trees, [(Some("t1"), 1), (None, 2)]);
        assert!(p.git.as_ref().unwrap().bytes >= 40_000.0 && p.worktrees[0].size.bytes >= 100_000.0 && p.worktrees[0].size.bytes < 200_000.0);
        assert!(r.database.unwrap() > 0.0 && r.filesystem.unwrap().total > 0.0);
        assert!(disk::report(&board, "nobody").await.is_err());
    }
}
