//! A task's automatic review and what was written of its changes (apps/web/src/components/task/Review.tsx).

use super::badges::plural;
use super::details::Facts;
use crate::model::{ChangeSummary, Project, Review, ReviewerRun, Status, Task};

/// Each reviewer's part; one for a review by one alone.
pub fn parts(r: &Review) -> Vec<ReviewerRun> {
    if !r.reviewers.is_empty() {
        return r.reviewers.clone();
    }
    let (thread_id, state, summary) = (r.thread_id.clone(), r.state.clone(), r.summary.clone());
    vec![ReviewerRun { thread_id, state, summary, issues: r.issues.clone(), ..ReviewerRun::default() }]
}

/// Whether the task has a tab for its review.
pub fn has_tab(t: &Task, project: Option<&Project>) -> bool {
    let f = Facts::of(t);
    let code = t.kind == "task" && f.code && !f.lasting && t.project_id.is_some();
    code && (!project.is_some_and(|p| p.use_workflows) || t.review.as_ref().is_some_and(|r| r.state == "running"))
}

/// Whether what an agent wrote of the changes is shown over the thread.
pub fn has_summary(t: &Task, project: Option<&Project>) -> bool {
    has_tab(t, project) && (!t.summaries.is_empty() || t.review.as_ref().is_some_and(|r| r.state == "passed"))
}

/// The review's issues were sent back as often as the project lets them: what one more go of it is called, and how many
/// rounds there are then.
pub fn more_rounds(t: &Task, project: Option<&Project>) -> Option<(String, u32)> {
    let r = t.review.as_ref()?;
    let rounds = project?.review_rounds?;
    let out = r.state == "issues" && !r.issues.is_empty() && r.fixes >= rounds + r.extra_rounds;
    if !out || t.kind != "task" || t.running || t.status == Status::Done || t.merging {
        return None;
    }
    let more = rounds.max(1);
    let label = if more == 1 { "Another round of fixes".into() } else { format!("{more} more rounds of fixes") };
    Some((label, rounds + r.extra_rounds + more))
}

/// Which round of fixes the issues were sent for, if they were.
pub fn sent_said(r: &Review, project: Option<&Project>) -> Option<String> {
    (r.state == "issues" && r.fixes > 0).then(|| {
        let of = project.and_then(|p| p.review_rounds).map_or_else(String::new, |n| format!(" of {}", n + r.extra_rounds));
        format!("Sent to the agent to fix (round {}{of}).", r.fixes)
    })
}

/// The changes went on after `s` was written.
pub fn is_stale(t: &Task, s: &ChangeSummary) -> bool {
    let reviewed = t.review.as_ref().and_then(|r| r.head.as_ref());
    s.head.as_ref().zip(reviewed).is_some_and(|(a, b)| a != b)
}

/// The bar over a thread: what it says, whether that is out of date, and the first line of what was written.
pub fn summary_said(t: &Task) -> (String, bool, String) {
    let all = &t.summaries;
    let of = |state: &str| all.iter().find(|s| s.state == state);
    if of("running").is_some() {
        return ("Summarising the changes…".into(), false, String::new());
    }
    let done = all.iter().find(|s| s.state == "done" && s.text.as_ref().is_some_and(|t| !t.is_empty()));
    let label = match done {
        Some(_) if all.len() > 1 => format!("{} of the changes", plural(all.len(), "summary").replace("summarys", "summaries")),
        Some(_) => "Summary of the changes".into(),
        None if of("failed").is_some() => "Summary failed".into(),
        None if !all.is_empty() => "Summary stopped".into(),
        None => "No summary yet".into(),
    };
    (label, done.is_some_and(|s| is_stale(t, s)), done.and_then(|s| s.text.as_deref()).map_or_else(String::new, first_line))
}

/// The first line with words in it, without what Markdown puts around them.
pub fn first_line(text: &str) -> String {
    let bare = |l: &str| {
        let mut l = l.trim_start();
        let numbered = l.trim_start_matches(|c: char| c.is_ascii_digit());
        if numbered.len() < l.len() && numbered.starts_with('.') {
            l = &numbered[1..];
        } else if l.starts_with('#') {
            l = l.trim_start_matches('#');
        } else {
            l = l.strip_prefix(['-', '*', '>']).unwrap_or(l);
        }
        l.replace(['*', '_', '`'], "").trim().to_owned()
    };
    text.lines().map(bare).find(|l| !l.is_empty()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn task(v: serde_json::Value) -> Task {
        let mut all = json!({ "id": "a", "kind": "task", "project_id": "p", "status": "in_review" });
        all.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        serde_json::from_value(all).unwrap()
    }

    #[test]
    fn more_rounds_are_offered_once_all_were_used() {
        let with = |fixes: u32, extra: u32| task(json!({ "review": { "state": "issues", "issues": ["x"], "fixes": fixes, "extra_rounds": extra } }));
        let project = |rounds| Project { review_rounds: Some(rounds), ..Project::default() };
        assert_eq!(more_rounds(&with(1, 0), Some(&project(2))), None);
        assert_eq!(more_rounds(&with(2, 0), Some(&project(2))), Some(("2 more rounds of fixes".into(), 4)));
        assert_eq!(more_rounds(&with(0, 0), Some(&project(0))), Some(("Another round of fixes".into(), 1)));
        assert_eq!(more_rounds(&with(2, 2), Some(&project(2))), None);
        assert_eq!(sent_said(with(3, 2).review.as_ref().unwrap(), Some(&project(2))).unwrap(), "Sent to the agent to fix (round 3 of 4).");
    }

    #[test]
    fn a_summary_is_told_by_its_first_words() {
        let t = task(
            json!({ "review": { "state": "passed", "head": "b" }, "summaries": [{ "state": "done", "head": "a", "text": "\n## **What** changed\nMore" }] }),
        );
        assert_eq!(summary_said(&t), ("Summary of the changes".into(), true, "What changed".into()));
        assert_eq!([first_line("1. One"), first_line("- `two`"), first_line("2026 was")], ["One", "two", "2026 was"]);
    }

    #[test]
    fn a_project_with_workflows_has_no_review_tab_of_its_own() {
        let flows = Project { use_workflows: true, ..Project::default() };
        assert!(has_tab(&task(json!({})), None) && !has_tab(&task(json!({})), Some(&flows)));
        assert!(has_tab(&task(json!({ "review": { "state": "running" } })), Some(&flows)));
        assert!(!has_tab(&task(json!({ "task_type": "scratch" })), None));
    }
}
