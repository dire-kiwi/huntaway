//! The merge queue on a board with a real repository. Agents don't start here: a run is ended by hand.

use serde_json::json;

use super::{gate, landed, reconcile, targets, task_changed};
use crate::contract::types::*;
use crate::git::tests::{Repo, branch, commit, repo, sh, wt};
use crate::permissions::questions;
use crate::platform::row::Rows;
use crate::runs::finish::APPROVAL;
use crate::threads::readers;

fn set(r: &Repo, sql: &str) {
    r.board.tx(|t| t.run(sql, [])).unwrap();
}
fn asked(r: &Repo, thread: &str) -> String {
    r.board.read(|t| readers::last_user_message(t, thread)).unwrap().map(|m| m.text).unwrap_or_default()
}
async fn worked(r: &Repo, more: serde_json::Value) -> Task {
    let t = r.ready(more).await;
    commit(wt(&t), &format!("{}.txt", t.number), "work\n");
    r.now(&t)
}

#[tokio::test]
async fn tasks_merge_one_at_a_time_and_with_approval_when_it_is_asked_for() {
    let r = repo().await;
    let (a, b) = (worked(&r, json!({})).await, worked(&r, json!({})).await);
    for t in [&a, &b] {
        r.update(t, json!({"status": "ready_for_merge"})).await;
    }
    reconcile(&r.board, &r.project.id).await.unwrap();
    assert!(r.now(&a).running && !r.now(&b).running);
    assert!(asked(&r, &a.id).contains("Merge branch `ia/rep-1-a-task` into `main`"), "{}", asked(&r, &a.id));

    // It was merged; now the project wants approvals.
    set(&r, "UPDATE projects SET merge_approval = 1");
    r.board.end_run(&a.id);
    let (before, after) = (r.now(&a), r.update(&a, json!({"status": "done"})).await);
    task_changed(&r.board, Some(&before), Some(&after)).await.unwrap();
    let waits = r.now(&b);
    assert_eq!((waits.merge_approval, waits.running), (Some(AssistantTaskMergeApproval::Pending), true));
    assert!(asked(&r, &b.id).contains("Summarize what will be merged"));
    assert!(r.board.read(|t| gate::blocked(t, &b.id)).unwrap().unwrap().contains("hasn't approved this merge yet"));

    r.board.end_run(&b.id);
    set(&r, &format!("UPDATE tasks SET status = 'needs_attention', attention_reason = '{APPROVAL}' WHERE id = '{}'", b.id));
    task_changed(&r.board, Some(&waits), Some(&r.now(&b))).await.unwrap();
    let card = r.board.read(|t| readers::open_questions(t, &b.id)).unwrap().pop().unwrap().1;
    let before = r.now(&b);
    let approved = questions::answer(&r.board, &b.id, card["id"].as_str().unwrap(), &["Approve".into()], None).await.unwrap();
    assert_eq!((approved.status, approved.merge_approval), (Status::ReadyForMerge, Some(AssistantTaskMergeApproval::Approved)));
    task_changed(&r.board, Some(&before), Some(&approved)).await.unwrap();
    assert!(r.now(&b).running && asked(&r, &b.id).contains("The user approved the merge."));
    assert_eq!(r.board.read(|t| gate::blocked(t, &b.id)).unwrap(), None);
}

#[tokio::test]
async fn what_merged_into_a_closed_task_goes_where_the_user_says() {
    let r = repo().await;
    let target = worked(&r, json!({})).await;
    let into = |r: &Repo| json!({"merges_into": target.id, "title": format!("Into {}", r.project.key)});
    let (a, b) = (worked(&r, into(&r)).await, worked(&r, into(&r)).await);
    assert!(targets::set_target(&r.board, &a.id, "onward").await.unwrap_err().text().contains("nothing to choose"));
    let before = r.now(&target);
    let closed = r.update(&target, json!({"status": "done", "resolution": "not_done"})).await;
    targets::task_changed(&r.board, Some(&before), &closed).await.unwrap();
    let held = r.now(&a);
    assert_eq!(held.status, Status::NeedsAttention);
    assert!(held.attention_reason.unwrap().starts_with("REP-1, which this task merges into, was closed"));

    let moved = targets::set_target(&r.board, &a.id, &a.id).await.unwrap();
    assert_eq!(moved.len(), 2);
    let (a, b) = (r.now(&a), r.now(&b));
    assert_eq!((a.merges_into.as_deref(), a.status), (None, Status::InReview));
    assert_eq!((b.merges_into.as_deref(), b.base_branch.as_deref()), (Some(a.id.as_str()), a.branch.as_deref()));
    assert_eq!(a.carries.unwrap().key.as_deref(), Some("REP-1"));
    assert!(r.notices(&b).iter().any(|n| n == "Merges into REP-2 now, instead of REP-1"));
}

#[tokio::test]
async fn a_whole_stack_merges_as_one() {
    let r = repo().await;
    let a = worked(&r, json!({"title": "Low"})).await;
    let b = worked(&r, json!({"title": "High", "start_from": {"type": "task", "task_id": a.id}})).await;
    let refused = targets::merge_stack(&r.board, &a.id).await.unwrap_err();
    assert!(refused.text().contains("\"Low\" isn't started; \"High\" isn't started"), "{}", refused.text());
    set(&r, "UPDATE tasks SET status = 'in_review'");
    let levels = targets::merge_stack(&r.board, &b.id).await.unwrap();
    assert!(levels.iter().all(|t| t.merging && t.stack_run.is_some() && t.stack_run == levels[0].stack_run));
    reconcile(&r.board, &r.project.id).await.unwrap();
    assert!(r.now(&a).running && !r.now(&b).running);
    assert!(asked(&r, &a.id).contains("The user is merging this task's whole stack at once"));
}

#[tokio::test]
async fn a_pull_request_merged_on_github_is_the_end_of_its_task() {
    let r = repo().await;
    let (a, b) = (worked(&r, json!({})).await, worked(&r, json!({})).await);
    set(&r, "UPDATE projects SET done_when_merged = 1");
    set(&r, "UPDATE tasks SET status = 'in_review', pr_url = 'https://github.com/o/r/pull/' || number");
    sh(&r.dir, &["merge", "-q", branch(&a)]);
    sh(&r.dir, &["push", "-q", "origin", "main"]);
    let of = |state: &str| json!({"pullRequest": {"state": state, "headRefOid": "abc"}});
    let mut failing = std::collections::HashMap::new();
    r.board.fake_gh(&json!({"data": {"pr0": of("MERGED"), "pr1": null}, "errors": [{"message": "gone"}]}));
    landed::check(&r.board, &mut failing).await.unwrap();
    let done = r.now(&a);
    assert_eq!((done.status, done.resolution, done.worktree_path), (Status::Done, Some(Resolution::Done), None));
    assert_eq!(r.now(&b).status, Status::InReview);

    r.board.fake_gh(&json!({"data": {"pr0": of("CLOSED")}}));
    landed::check(&r.board, &mut failing).await.unwrap();
    let flagged = r.now(&b);
    assert_eq!(flagged.attention_reason.as_deref(), Some("PR #2 was closed on GitHub without being merged"));
    let said = r.notices(&b).len();
    landed::check(&r.board, &mut failing).await.unwrap();
    assert_eq!(r.notices(&b).len(), said, "it is said once");
}
