//! Reviews, summaries and picks on a board with a real repository. Agents don't start here: a run is ended by hand.

use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};

use super::model::{Submitted, combine, mentions_minor, submission, variant_key};
use super::{fanout, reviews, summaries, watching};
use crate::contract::types::*;
use crate::git::tests::{Repo, branch, commit, repo, sh, wt};
use crate::platform::changes::{Actor, ReviewOutcome};
use crate::platform::row::Rows;
use crate::platform::time;
use crate::runs::run;
use crate::tasks::repo::{self as rows, Edit, put};
use crate::tasks;
use crate::threads::readers;

fn threads_of(r: &Repo, task: &Task) -> Vec<Task> {
    r.board.read(|t| rows::review_threads(t, &task.id)).unwrap()
}
fn asked(r: &Repo, thread: &str) -> String {
    r.board.read(|t| readers::last_user_message(t, thread)).unwrap().map(|m| m.text).unwrap_or_default()
}
/// Ends a thread's run and says so, as its agent's end does.
async fn ends(r: &Repo, thread: &str, outcome: ReviewOutcome) {
    let run = r.board.read(|t| run::latest(t, thread)).unwrap().expect("a run");
    let idle = |t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.running = false);
        Some(edit)
    };
    r.board.tx(|t| run::end(t, &run.id, &time::now())).unwrap();
    tasks::change(&r.board, thread, Actor::Board, idle).await.unwrap();
    reviews::finished(&r.board, thread, &run.id, &outcome, None).await.unwrap();
}
async fn submit(r: &Repo, thread: &Task, given: Value) {
    let run = r.board.read(|t| run::latest(t, &thread.id)).unwrap().expect("a run");
    reviews::submit(&r.board, thread, &run.id, &serde_json::from_value(given).unwrap()).await.unwrap();
}
fn set(r: &Repo, sql: &str) {
    r.board.tx(|t| t.run(sql, [])).unwrap();
}
async fn at(r: &Repo, t: &Task, status: Status) {
    let to = |t: &Task| {
        let mut edit = Edit::of(t);
        put!(edit.status = status);
        Some(edit)
    };
    tasks::change(&r.board, &t.id, Actor::Board, to).await.unwrap();
}

#[tokio::test]
async fn a_review_waits_for_every_reviewer_and_sends_what_they_found_back() {
    let r = repo().await;
    set(&r, r#"UPDATE projects SET reviewers = '[{"model": "opus", "prompt": "Look at the locks."}, {"model": "haiku", "skills": ["careful"]}]', review_rounds = 1, auto_summary = 1"#);
    let t = r.ready(json!({"description": "Do it."})).await;
    commit(wt(&t), "b.txt", "two\n");
    at(&r, &t, Status::InReview).await;

    let started = reviews::start(&r.board, &t.id, true).await.unwrap().unwrap();
    assert_eq!(started.status, Status::InProgress, "it is being reviewed");
    let [first, second] = &threads_of(&r, &t)[..] else { panic!("two reviewers") };
    assert_eq!(first.title, "Review of REP-1 (Claude · opus)");
    assert!(asked(&r, &first.id).contains("Look at the locks.") && !asked(&r, &second.id).contains("Look at the locks."));
    assert!(asked(&r, &second.id).contains("careful"));
    let again = reviews::start(&r.board, &t.id, true).await.unwrap_err();
    assert!(again.text().contains("a review is already running"), "{}", again.text());

    submit(&r, first, json!({"verdict": "needs_fixes", "summary": "No.", "serious_issues": ["It leaks"]})).await;
    ends(&r, &first.id, ReviewOutcome::Ok).await;
    assert_eq!(r.now(&t).review.unwrap().state, ReviewState::Running);
    submit(&r, second, json!({"verdict": "pass", "summary": "Fine, two nits.", "serious_issues": []})).await;
    ends(&r, &second.id, ReviewOutcome::Ok).await;

    let now = r.now(&t);
    let review = now.review.clone().unwrap();
    assert_eq!((review.state, review.fixes, review.issues.as_slice()), (ReviewState::Issues, 1, ["(Claude · opus) It leaks".to_owned()].as_slice()));
    assert!(now.running && asked(&r, &t.id).contains("It leaks"), "the agent was sent it");
    let noted: Vec<i64> = r.board.read(|c| c.list("SELECT minor_noted FROM review_stats ORDER BY serious", [])).unwrap();
    assert_eq!(noted, [1, 0]);

    // The agent went on with nothing changed; the next review of the same agents is in the same threads.
    let own = r.board.read(|c| run::latest(c, &t.id)).unwrap().unwrap();
    r.board.tx(|c| run::end(c, &own.id, &time::now())).unwrap();
    set(&r, "UPDATE tasks SET running = 0");
    assert!(reviews::start(&r.board, &t.id, false).await.unwrap().is_none(), "that commit was reviewed");
    commit(wt(&t), "b.txt", "three\n");
    set(&r, "UPDATE projects SET auto_review = 1");
    reviews::held(&r.board, &t.id).await.unwrap();
    assert_eq!(threads_of(&r, &t).len(), 2);
    assert!(asked(&r, &first.id).contains("- (Claude · opus) It leaks"), "they check that it is fixed");
    for thread in [first, second] {
        submit(&r, thread, json!({"verdict": "needs_fixes", "serious_issues": []})).await;
        ends(&r, &thread.id, ReviewOutcome::Ok).await;
    }
    let now = r.now(&t);
    assert_eq!(now.attention_reason.as_deref(), Some("The 2 reviewers found 2 serious issues after a round of fixes"));

    let more = reviews::extend(&r.board, &t.id).await.unwrap();
    assert_eq!(more.review.map(|r| (r.fixes, r.extra_rounds)), Some((2, 1)));
    assert!(more.running);
}

#[tokio::test]
async fn a_passed_review_is_summarised_and_the_agent_working_again_stops_both() {
    let r = repo().await;
    set(&r, r#"UPDATE projects SET auto_review = 1, auto_summary = 1, summarizers = '[{"name": "Short", "prompt": "One line."}]'"#);
    let t = r.ready(json!({})).await;
    at(&r, &t, Status::InProgress).await;
    reviews::held(&r.board, &t.id).await.unwrap();
    assert_eq!(r.now(&t).status, Status::InReview, "nothing was changed, so nothing is reviewed");
    assert!(r.notices(&t).contains(&"Not reviewed: no code changes".into()));

    commit(wt(&t), "b.txt", "two\n");
    at(&r, &t, Status::InProgress).await;
    reviews::held(&r.board, &t.id).await.unwrap();
    let reviewer = threads_of(&r, &t).remove(0);
    submit(&r, &reviewer, json!({"verdict": "pass", "serious_issues": []})).await;
    ends(&r, &reviewer.id, ReviewOutcome::Ok).await;
    let now = r.now(&t);
    assert_eq!((now.status, now.review.unwrap().state), (Status::InReview, ReviewState::Passed));
    let summary = threads_of(&r, &t).pop().unwrap();
    assert_eq!((summary.title.as_str(), summary.task_type), ("Summary of REP-1 · Short", Some(TaskType::Summary)));
    assert!(asked(&r, &summary.id).contains("One line."));

    reviews::supersede(&r.board, &t.id).await.unwrap();
    let states = |t: &Task| r.now(t).summaries.iter().map(|s| s.state).collect::<Vec<_>>();
    assert_eq!(states(&t), [ChangeSummaryState::Stopped]);
    ends(&r, &summary.id, ReviewOutcome::Ok).await;
    assert_eq!(states(&t), [ChangeSummaryState::Stopped], "a run that was stopped changes nothing");
    summaries::start(&r.board, &t.id, true).await.unwrap().unwrap();
    ends(&r, &summary.id, ReviewOutcome::Failed("no credit\nat all".into())).await;
    let now = r.now(&t);
    assert_eq!(now.summaries[0].text.as_deref(), Some("The summary failed: no credit"));
}

#[tokio::test]
async fn what_the_server_stopped_during_is_settled() {
    let r = repo().await;
    let t = r.ready(json!({})).await;
    commit(wt(&t), "b.txt", "two\n");
    reviews::start(&r.board, &t.id, true).await.unwrap();
    let reviewer = threads_of(&r, &t).remove(0);
    super::recover(&r.board).await.unwrap();
    assert_eq!(r.now(&t).review.unwrap().state, ReviewState::Running, "its reviewer still runs");
    set(&r, "DELETE FROM runs");
    super::recover(&r.board).await.unwrap();
    let review = r.now(&t).review.unwrap();
    assert_eq!((review.state, review.summary.as_deref()), (ReviewState::Failed, Some("Couldn't start the review: the server stopped first")));
    let late = reviews::submit(&r.board, &reviewer, "gone", &Submitted::default()).await.unwrap_err();
    assert!(late.text().contains("no review is in progress"));
}

/// A `gh` that answers a query with what is in a file, and a job's log with a line.
fn fake_gh(r: &Repo, pull: &Value) {
    let home = &r.board.config.home;
    std::fs::write(format!("{home}/pull.json"), json!({"data": {"viewer": {"login": "me"}, "repository": {"pullRequest": pull}}}).to_string()).unwrap();
    let script = format!("#!/bin/sh\ncase \"$1\" in\n  api) cat {home}/pull.json ;;\n  run) printf 'test\\tRun tests\\t2026-11-01T01:02:05.0000000Z FAILED a::b\\n' ;;\n  pr) echo \"$@\" >> {home}/calls ;;\nesac\n");
    std::fs::write(&r.board.config.gh_bin, script).unwrap();
    std::fs::set_permissions(&r.board.config.gh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
}
fn pull(conclusion: &str, comments: &Value) -> Value {
    let suite = json!({"databaseId": 1, "status": "COMPLETED", "workflowRun": {"workflow": {"name": "CI"}}});
    let check = json!({"__typename": "CheckRun", "databaseId": 42, "name": "test", "status": "COMPLETED", "conclusion": conclusion, "checkSuite": suite});
    json!({"url": "https://github.com/o/r/pull/7", "number": 7, "title": "A", "state": "OPEN", "baseRefName": "main", "headRefOid": "abc", "mergeable": "MERGEABLE",
        "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": [check]}}}}]}, "comments": {"nodes": comments}})
}

#[tokio::test]
async fn news_of_a_pull_request_wakes_the_agent_of_a_task_in_review() {
    let r = repo().await;
    let t = r.ready(json!({})).await;
    set(&r, "UPDATE projects SET watch_pull_requests = 'all'");
    set(&r, "UPDATE tasks SET status = 'in_review', session_id = 's', pr_url = 'https://github.com/o/r/pull/7'");
    fake_gh(&r, &pull("SUCCESS", &json!([])));
    let mut seen = watching::Seen::new();
    // It is read first a while after it is seen, and each while after that.
    for at in [0, 119_000, 120_000] {
        watching::sweep(&r.board, &mut seen, at).await.unwrap();
        assert!(!r.now(&t).running);
    }
    let refused = watching::fix_checks(&r.board, &t.id).await.unwrap_err();
    assert!(refused.text().contains("no checks have failed on o/r#7"), "{}", refused.text());

    let comment = |id: &str, of: &str| json!({"id": id, "author": {"__typename": "User", "login": "ann"}, "authorAssociation": of, "body": "Rename it", "createdAt": id});
    fake_gh(&r, &pull("SUCCESS", &json!([comment("1", "NONE")])));
    watching::sweep(&r.board, &mut seen, 240_000).await.unwrap();
    assert!(!r.now(&t).running, "anyone can comment");
    fake_gh(&r, &pull("FAILURE", &json!([comment("1", "NONE"), comment("2", "MEMBER")])));
    watching::sweep(&r.board, &mut seen, 360_000).await.unwrap();
    let woken = asked(&r, &t.id);
    assert!(r.now(&t).running && woken.contains("FAILED a::b") && woken.contains("ann's comment") && woken.contains("Rename it"), "{woken}");

    let own = r.board.read(|c| run::latest(c, &t.id)).unwrap().unwrap();
    r.board.tx(|c| run::end(c, &own.id, &time::now())).unwrap();
    set(&r, "UPDATE tasks SET running = 0, status = 'in_review'");
    watching::sweep(&r.board, &mut seen, 480_000).await.unwrap();
    assert!(!r.now(&t).running, "it was told that");
    watching::fix_checks(&r.board, &t.id).await.unwrap();
    assert!(asked(&r, &t.id).contains("Checks failed on pull request #7"));
}

#[tokio::test]
async fn picking_a_task_completes_the_others_and_removes_what_was_asked() {
    let r = repo().await;
    let (a, b, c) = (r.ready(json!({})).await, r.ready(json!({})).await, r.ready(json!({})).await);
    assert!(fanout::facts(&r.board, &a.id).await.is_err());
    set(&r, "UPDATE tasks SET fanout_id = 'f'");
    sh(wt(&b), &["push", "-q", "-u", "origin", branch(&b)]);
    set(&r, &format!("UPDATE tasks SET pr_url = 'https://github.com/o/r/pull/7' WHERE id = '{}'", b.id));
    std::fs::write(format!("{}/draft", wt(&c)), "x").unwrap();
    let facts = fanout::facts(&r.board, &a.id).await.unwrap();
    assert_eq!((facts[1].pushed.clone(), facts[2].uncommitted.clone()), (Some(format!("origin/{}", branch(&b))), vec!["?? draft".to_owned()]));

    fake_gh(&r, &json!({}));
    let ask = |ask: Value| serde_json::from_value::<PickFanout>(ask).unwrap();
    let outcome = |v: &Value, i: usize| serde_json::from_value::<PickOutcome>(v["results"][i].clone()).unwrap();
    let done = fanout::pick(&r.board, &a.id, &ask(json!({"delete_branches": true}))).await.unwrap();
    let (of_b, of_c) = (outcome(&done, 0), outcome(&done, 1));
    assert_eq!((of_b.completed, of_b.worktree, of_b.branch), (true, PickOutcomeWorktree::Removed, PickOutcomeBranch::Kept));
    assert!(of_b.notes[0].contains("its pull request is still open"), "{:?}", of_b.notes);
    assert_eq!((of_c.worktree, of_c.branch), (PickOutcomeWorktree::Kept, PickOutcomeBranch::Kept));
    assert!(of_c.notes[0].contains("uncommitted"), "{:?}", of_c.notes);
    assert_eq!((r.now(&b).status, r.now(&b).resolution), (Status::Done, Some(Resolution::NotDone)));
    assert!(fanout::pick(&r.board, &b.id, &ask(json!({}))).await.unwrap_err().text().contains("not done"));

    let done = fanout::pick(&r.board, &a.id, &ask(json!({"delete_branches": true, "close_prs": true, "discard_uncommitted": true}))).await.unwrap();
    let (of_b, of_c) = (outcome(&done, 0), outcome(&done, 1));
    assert_eq!((of_b.pr, of_b.branch, of_b.pushed_branch), (PickOutcomePr::Closed, PickOutcomeBranch::Deleted, PickOutcomeBranch::Deleted));
    assert_eq!((of_c.worktree, of_c.branch, of_c.notes.len()), (PickOutcomeWorktree::Removed, PickOutcomeBranch::Deleted, 0));
    assert_eq!(std::fs::read_to_string(format!("{}/calls", r.board.config.home)).unwrap(), "pr close https://github.com/o/r/pull/7\n");
    assert_eq!(sh(&r.origin, &["branch", "--list", branch(&b)]), "");
    assert_eq!((r.now(&c).branch, r.now(&a).branch.as_deref()), (None, Some(branch(&a))));
}

#[test]
fn a_verdict_is_taken_as_it_is_meant() {
    let of = |v: Value| submission(&serde_json::from_value(v).unwrap());
    let unsaid = of(json!({"verdict": "needs_fixes", "summary": " It breaks. ", "serious_issues": [" "]}));
    assert_eq!((unsaid.verdict, unsaid.issues), ("issues", vec!["It breaks.".to_owned()]));
    assert_eq!(of(json!({"verdict": "pass", "serious_issues": ["Bad"]})).verdict, "issues");
    let minor = |s| mentions_minor(s);
    assert!(minor("Two minor issues: a name.") && minor("Fine. A nit: rename it"));
    assert!(!minor("No serious or minor issues.") && !minor("It passes without any nits") && !minor("Administration"));

    let named = Reviewer { name: Some(" A ".into()), skills: Some(vec!["s".into()]), ..Reviewer::default() };
    assert_eq!((variant_key(&Reviewer::default()).as_str(), variant_key(&named).as_str()), ("", r#"{"name":"A","prompt":"","skills":["s"]}"#));

    let part = |state, summary: &str| ReviewerRun { label: "L".into(), state, summary: Some(summary.into()), ..ReviewerRun::default() };
    let of = |parts: Vec<ReviewerRun>| combine(Review { fixes: 2, extra_rounds: 1, reviewers: parts, ..Review::default() });
    let passed = of(vec![part(ReviewState::Passed, "ok")]);
    assert_eq!((passed.state, passed.summary.as_deref(), passed.fixes, passed.extra_rounds), (ReviewState::Passed, Some("ok"), 0, 0));
    let mixed = of(vec![part(ReviewState::Passed, "ok"), part(ReviewState::Stopped, "no")]);
    assert_eq!((mixed.state, mixed.summary.as_deref(), mixed.fixes), (ReviewState::Failed, Some("**L:** ok\n\n**L:** no"), 2));
}
