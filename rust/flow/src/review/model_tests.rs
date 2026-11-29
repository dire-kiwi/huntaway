//! model.test.ts: the cases of huntaway's review/tests.test.ts, review/summary.test.ts and review/stats.test.ts that
//! need no board, and git/changes/tests.test.ts's two tool-call cases (`changes_code`). The prompts' cases are
//! huntaway-prompts' (its golden fixtures hold every prompt to the TypeScript's text).

use super::*;
use crate::review::reviews::changes_code;
use serde_json::json;

const AT: &str = "2026-11-12T00:00:00.000Z";
const LATER: &str = "2026-11-12T00:01:00.000Z";

fn t(n: usize) -> String {
    format!("r{n}")
}

fn part(i: usize) -> ReviewerRun {
    ReviewerRun {
        thread_id: t(i),
        label: format!("r{i}"),
        state: ReviewState::Running,
        summary: None,
        issues: vec![],
        verdict: None,
        after_run: None,
    }
}

/// A review in progress by `n` reviewers, labelled r0, r1….
fn reviewing(n: usize) -> Review {
    Review {
        thread_id: t(0),
        state: ReviewState::Running,
        head: Some("abc".into()),
        summary: None,
        issues: vec![],
        verdict: None,
        fixes: 0,
        extra_rounds: 0,
        updated_at: AT.into(),
        started_at: None,
        reviewers: (0..n).map(part).collect(),
    }
}

fn parts(first: ReviewState, second: ReviewState) -> Vec<ReviewerRun> {
    reviewing(2)
        .reviewers
        .into_iter()
        .enumerate()
        .map(|(i, p)| ReviewerRun {
            state: if i == 0 { first } else { second },
            ..p
        })
        .collect()
}

fn args(verdict: &str, summary: Option<&str>, serious: &[&str]) -> Submitted {
    Submitted {
        verdict: verdict.into(),
        summary: summary.map(str::to_owned),
        serious_issues: serious.iter().map(|s| s.to_string()).collect(),
        minor_issues: None,
    }
}

/// `thread` submits `args`, then its run ends with `outcome`.
fn submit_and_end(
    r: &Review,
    thread: &str,
    a: Option<Submitted>,
    outcome: Outcome,
    attention: Option<&str>,
) -> Option<Review> {
    let s = match a {
        None => r.clone(),
        Some(a) => submitted(r, thread, &submission(&a), AT),
    };
    end_part(
        Some(&s),
        thread,
        &|p| reviewer_end(&outcome, attention, p),
        LATER,
    )
}

#[test]
fn the_review_waits_for_every_reviewer_and_combines_their_issues() {
    let r = submit_and_end(
        &reviewing(3),
        &t(0),
        Some(args("pass", Some("Looks good."), &[])),
        Outcome::Ok,
        None,
    )
    .unwrap();
    assert_eq!(
        (r.state, r.reviewers[0].state),
        (ReviewState::Running, ReviewState::Passed)
    );
    let r = submit_and_end(
        &r,
        &t(1),
        Some(args("needs_fixes", Some("One bug."), &["the bug"])),
        Outcome::Ok,
        None,
    )
    .unwrap();
    assert_eq!(r.state, ReviewState::Running);
    // The last one fails: the issues the others found still count.
    let r = submit_and_end(
        &r,
        &t(2),
        None,
        Outcome::Failed {
            reason: "boom\nmore".into(),
        },
        None,
    )
    .unwrap();
    assert_eq!(r.state, ReviewState::Issues);
    assert_eq!(r.issues, vec!["(r1) the bug".to_owned()]);
    assert_eq!(
        r.reviewers.iter().map(|p| p.state).collect::<Vec<_>>(),
        vec![
            ReviewState::Passed,
            ReviewState::Issues,
            ReviewState::Failed
        ]
    );
    assert_eq!(
        r.reviewers[2].summary.as_deref(),
        Some("The review failed: boom")
    );
    let summary = r.summary.clone().unwrap_or_default();
    assert!(
        summary.contains("**r0:** Looks good.") && summary.contains("**r1:** One bug."),
        "{summary}"
    );
    assert_eq!(r.updated_at, LATER);
    // A reviewer that has finished has no part in progress.
    assert!(
        end_part(
            Some(&r),
            &t(0),
            &|p| reviewer_end(&Outcome::Ok, None, p),
            LATER
        )
        .is_none()
    );
}

#[test]
fn a_review_passes_when_every_reviewer_passes_and_a_pass_ends_the_rounds() {
    let mut r = Review {
        fixes: 3,
        extra_rounds: 2,
        ..reviewing(2)
    };
    for i in [0, 1] {
        r = submit_and_end(
            &r,
            &t(i),
            Some(args("pass", Some(""), &[])),
            Outcome::Ok,
            None,
        )
        .unwrap();
    }
    assert_eq!(
        (r.state, r.issues.len(), r.fixes, r.extra_rounds),
        (ReviewState::Passed, 0, 0, 0)
    );
    assert_eq!(r.summary, None);
}

#[test]
fn a_part_ends_as_its_run_did() {
    let p = ReviewerRun {
        thread_id: t(0),
        label: String::new(),
        state: ReviewState::Running,
        summary: Some("s".into()),
        issues: vec![],
        verdict: Some("pass".into()),
        after_run: None,
    };
    let end = |state, summary: &str| PartEnd {
        state,
        summary: Some(summary.into()),
    };
    assert_eq!(
        reviewer_end(&Outcome::Cancelled, None, &p),
        end(ReviewState::Stopped, "The review was stopped.")
    );
    assert_eq!(
        reviewer_end(&Outcome::Ok, Some("Which one?"), &p),
        end(ReviewState::Failed, "The reviewer asked: Which one?")
    );
    let none = ReviewerRun {
        verdict: None,
        ..p.clone()
    };
    assert_eq!(
        reviewer_end(&Outcome::Ok, None, &none),
        end(
            ReviewState::Failed,
            "The reviewer finished without submitting a verdict."
        )
    );
    let issues = ReviewerRun {
        verdict: Some("issues".into()),
        ..p.clone()
    };
    assert_eq!(
        reviewer_end(&Outcome::Ok, None, &issues),
        end(ReviewState::Issues, "s")
    );
    // All stopped is stopped; some failed is failed.
    let with = |a, b| Review {
        reviewers: parts(a, b),
        ..reviewing(2)
    };
    assert_eq!(
        combine(&with(ReviewState::Stopped, ReviewState::Stopped)).state,
        ReviewState::Stopped
    );
    assert_eq!(
        combine(&with(ReviewState::Stopped, ReviewState::Failed)).state,
        ReviewState::Failed
    );
}

#[test]
fn a_review_from_before_several_reviewers_still_finishes() {
    let old = Review {
        thread_id: t(7),
        verdict: Some("pass".into()),
        summary: Some("Fine.".into()),
        ..reviewing(0)
    };
    let split = with_parts(&old);
    assert_eq!(
        split.reviewers,
        vec![ReviewerRun {
            thread_id: t(7),
            label: String::new(),
            state: ReviewState::Running,
            summary: Some("Fine.".into()),
            issues: vec![],
            verdict: Some("pass".into()),
            after_run: None,
        }]
    );
    let r = end_part(
        Some(&old),
        &t(7),
        &|p| reviewer_end(&Outcome::Ok, None, p),
        LATER,
    )
    .unwrap();
    assert_eq!(
        (r.state, r.summary.as_deref()),
        (ReviewState::Passed, Some("Fine."))
    );
}

#[test]
fn superseding_stops_every_reviewer_still_running() {
    let r = submit_and_end(
        &reviewing(2),
        &t(0),
        Some(args("pass", Some(""), &[])),
        Outcome::Ok,
        None,
    )
    .unwrap();
    let (review, running) = stop_review(Some(&r), "Stopped by the user.", LATER).unwrap();
    assert_eq!(running, vec![t(1)]);
    assert_eq!(
        (review.state, review.summary.as_deref()),
        (ReviewState::Stopped, Some("Stopped by the user."))
    );
    assert_eq!(
        review.reviewers.iter().map(|p| p.state).collect::<Vec<_>>(),
        vec![ReviewState::Passed, ReviewState::Stopped]
    );
    // The stopped run ending doesn't change it, and there's nothing left to stop.
    assert!(
        end_part(
            Some(&review),
            &t(1),
            &|p| reviewer_end(&Outcome::Cancelled, None, p),
            LATER
        )
        .is_none()
    );
    assert!(stop_review(Some(&review), "again", LATER).is_none());
}

#[test]
fn reviewers_are_labelled_by_config_model_and_effort() {
    assert_eq!(
        label(Some("Codex"), Some("gpt-5"), Some("high")),
        "Codex · gpt-5 · high"
    );
    assert_eq!(label(None, None, None), "Claude");
}

#[test]
fn counts_issues_as_submit_does() {
    assert!(submission(&args("pass", None, &[])).issues.is_empty());
    assert_eq!(
        submission(&args("needs_fixes", None, &["a", " ", "b "])).issues,
        vec!["a".to_owned(), "b".to_owned()]
    );
    // A reviewer that wants fixes but didn't list them described them in its summary.
    assert_eq!(
        submission(&args("needs_fixes", Some(" A bug. "), &[])),
        Submission {
            summary: Some("A bug.".into()),
            verdict: "issues",
            issues: vec!["A bug.".into()],
            minor: None,
        }
    );
    assert_eq!(
        submission(&args("needs_fixes", None, &[])).issues,
        vec![
            "The reviewer asked for fixes without saying what they are; see the review thread."
                .to_owned()
        ]
    );
    let minor = Submitted {
        minor_issues: Some(vec!["x".into(), "".into()]),
        ..args("pass", None, &[])
    };
    assert_eq!(submission(&minor).minor, Some(vec!["x".to_owned()]));
}

#[test]
fn tells_summaries_that_mention_minor_issues() {
    assert!(mentions_minor("One minor issue: the label is cut off."));
    assert!(mentions_minor("Nits: rename `x`."));
    assert!(mentions_minor("A few suggestions, none blocking."));
    assert!(!mentions_minor("No minor issues either."));
    assert!(!mentions_minor(
        "I didn't find any minor problems or nits worth raising, nor any suggestions."
    ));
    assert!(!mentions_minor("Everything checks out; tests pass."));
    assert!(!mentions_minor("Dominoes fell"));
}

/// A review that found an issue after `fixes` rounds, with two extra.
fn found_after(fixes: i64) -> Review {
    Review {
        state: ReviewState::Issues,
        issues: vec!["still".into()],
        fixes,
        extra_rounds: 2,
        ..reviewing(1)
    }
}

#[test]
fn the_extra_rounds_of_fixes_count_until_they_are_used_up() {
    let ip = Status::InProgress;
    match decide_issues(ip, false, &found_after(3), 2) {
        IssuesDecision::SendFixes { review } => assert_eq!(review.fixes, 4),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        decide_issues(ip, false, &found_after(4), 2),
        IssuesDecision::OutOfRounds {
            reason: "The review found 1 serious issue after 4 rounds of fixes".into()
        }
    );
    let one = Review {
        extra_rounds: 0,
        ..found_after(1)
    };
    assert_eq!(
        decide_issues(ip, false, &one, 1),
        IssuesDecision::OutOfRounds {
            reason: "The review found 1 serious issue after a round of fixes".into()
        }
    );
    // The user (or the agent) has moved on.
    for (status, running) in [(Status::InReview, false), (Status::Done, false), (ip, true)] {
        assert_eq!(
            decide_issues(status, running, &found_after(0), 2),
            IssuesDecision::MovedOn
        );
    }
}

#[test]
fn only_a_review_with_issues_left_after_its_rounds_can_be_extended() {
    let task = |review: Option<Review>, merging: bool| {
        crate::merge::stack_threads::test_rows::row("a", |t| {
            t.status = Status::NeedsAttention;
            t.merging = merging;
            t.review = review;
        })
    };
    let out = Review {
        extra_rounds: 0,
        ..found_after(2)
    };
    let (r, more) = decide_extend(&task(Some(out.clone()), false), false, 2).unwrap();
    assert_eq!((r.fixes, r.extra_rounds, more), (3, 2, 2));
    let none = Review {
        extra_rounds: 0,
        ..found_after(0)
    };
    let (r, _) = decide_extend(&task(Some(none), false), false, 0).unwrap();
    assert_eq!((r.fixes, r.extra_rounds), (1, 1));
    let reason = |review: Option<Review>, running: bool, merging: bool| {
        decide_extend(&task(review, merging), running, 2).unwrap_err()
    };
    let with_fixes = Review {
        fixes: 1,
        ..out.clone()
    };
    assert_eq!(
        reason(Some(with_fixes), false, false),
        "the task hasn't used up its rounds of fixes"
    );
    let passed = Review {
        state: ReviewState::Passed,
        ..out.clone()
    };
    assert_eq!(
        reason(Some(passed), false, false),
        "the task's latest review didn't find issues to fix"
    );
    assert_eq!(
        reason(None, false, false),
        "the task's latest review didn't find issues to fix"
    );
    assert_eq!(
        reason(Some(out.clone()), true, false),
        "the agent is working on the task; wait for it to finish or stop it"
    );
    assert_eq!(
        reason(Some(out), false, true),
        "the task is done or merging; move it to another column first"
    );
}

#[test]
fn a_summary_ends_with_what_its_summarizer_wrote_since_it_was_asked() {
    let end = |state, text: &str| SummaryEnd {
        state,
        text: text.into(),
    };
    assert_eq!(
        summary_end(&Outcome::Ok, None, Some("  ## What changed\n\nA fix.  ")),
        end(SummaryState::Done, "## What changed\n\nA fix.")
    );
    // A run that says nothing new doesn't pass off the last summary as its own.
    assert_eq!(
        summary_end(&Outcome::Ok, None, None).state,
        SummaryState::Failed
    );
    assert_eq!(
        summary_end(&Outcome::Cancelled, None, Some("x")),
        end(SummaryState::Stopped, "The summary was stopped.")
    );
    let failed = Outcome::Failed {
        reason: "boom".into(),
    };
    assert_eq!(
        summary_end(&failed, None, Some("x")),
        end(SummaryState::Failed, "The summary failed: boom")
    );
    assert_eq!(
        summary_end(&Outcome::Ok, Some("Which?"), Some("x")),
        end(SummaryState::Failed, "The summarizer asked: Which?")
    );
}

#[test]
fn only_the_summaries_being_written_are_stopped() {
    let s = |id: usize, state| ChangeSummary {
        thread_id: t(id),
        label: String::new(),
        name: None,
        skills: None,
        custom_prompt: None,
        state,
        head: Some("abc".into()),
        text: None,
        after_run: None,
        updated_at: AT.into(),
    };
    let (summaries, running) = stop_summaries(
        &[s(0, SummaryState::Done), s(1, SummaryState::Running)],
        "Stopped by the user.",
        LATER,
    )
    .unwrap();
    assert_eq!(
        summaries
            .iter()
            .map(|x| (x.state, x.text.clone()))
            .collect::<Vec<_>>(),
        vec![
            (SummaryState::Done, None),
            (SummaryState::Stopped, Some("Stopped by the user.".into()))
        ]
    );
    assert_eq!(running, vec![t(1)]);
    assert!(stop_summaries(&summaries, "again", LATER).is_none());
}

#[test]
fn a_summarizers_thread_is_told_apart_by_its_name_prompt_and_skills() {
    let plain = Reviewer {
        model: Some("haiku".into()),
        ..default_reviewer()
    };
    assert_eq!(variant_key(&plain), "");
    let skilled = Reviewer {
        name: Some(" Skilled ".into()),
        skills: Some(vec!["tldr".into()]),
        prompt: Some("Be brief.".into()),
        ..default_reviewer()
    };
    assert_eq!(
        variant_key(&skilled),
        r#"{"name":"Skilled","prompt":"Be brief.","skills":["tldr"]}"#
    );
}

fn call(name: &str, command: &str) -> serde_json::Value {
    json!({ "name": name, "input": { "command": command } })
}

fn ok() -> serde_json::Value {
    json!({ "type": "tool_result", "tool_use_id": "t", "content": "", "is_error": false })
}

fn failed(content: &str) -> serde_json::Value {
    json!({ "type": "tool_result", "tool_use_id": "t", "content": content, "is_error": true })
}

#[test]
fn edits_change_code_and_reads_dont() {
    assert!(changes_code(&call("Edit", ""), Some(&ok())));
    assert!(changes_code(&call("ApplyPatch", ""), Some(&ok())));
    assert!(!changes_code(
        &json!({ "name": "Read", "input": { "file_path": "a" } }),
        Some(&ok())
    ));
}

#[test]
fn failed_edits_dont_change_code_but_failed_shell_writes_may_have() {
    assert!(!changes_code(
        &call("ApplyPatch", ""),
        Some(&failed("The change was declined."))
    ));
    assert!(!changes_code(
        &call("Edit", ""),
        Some(&failed("String to replace not found"))
    ));
    assert!(!changes_code(&call("Write", ""), None));
    let write = call(
        "Bash",
        "sed -i 's/old/new/' /src/deploy/src/main.rs && false",
    );
    assert!(changes_code(&write, Some(&failed("(exit code 1)"))));
    assert!(changes_code(&write, None));
    assert!(!changes_code(
        &write,
        Some(&failed("The command was declined."))
    ));
    assert!(!changes_code(
        &write,
        Some(&failed("The user denied this action."))
    ));
    assert!(!changes_code(
        &call("Bash", "git log -3 > /tmp/log"),
        Some(&ok())
    ));
    assert!(changes_code(
        &call("Bash", "git -C '../deploy repo' commit -am x"),
        Some(&ok())
    ));
}
