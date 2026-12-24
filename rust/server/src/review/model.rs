//! What a review and a summary of a task's changes say, from what their agents did. Plain functions.

use serde_json::json;

use crate::contract::types::*;
use crate::error::{Error, conflict, invalid};
use crate::permissions::prompts::{DENIED, DONT_ASK};
use crate::platform::changes::ReviewOutcome;
use crate::platform::shell::command_changes_code;
use crate::platform::text::some;
use crate::prompts::review_fixes::{review_found, review_issues};
use crate::threads::readers::ToolUse;

pub fn refused(why: impl Into<String>) -> Error {
    conflict(ConflictReason::ChangedMeanwhile, why)
}
pub fn unfit(why: impl Into<String>) -> Error {
    invalid("id", why)
}

/// Text unless it is blank, as it was written.
pub fn filled(s: Option<&String>) -> Option<String> {
    s.filter(|s| !s.trim().is_empty()).cloned()
}
pub fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or_default()
}

/// Whether a tool call changed code, or may have.
pub fn changes_code(call: &ToolUse) -> bool {
    let failed = call.result.as_ref().is_some_and(|(_, error)| *error);
    match call.name.as_str() {
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "ApplyPatch" => call.result.is_some() && !failed,
        "Bash" => {
            let denials = ["The command was declined.", DENIED, DONT_ASK];
            let denied = failed && call.result.as_ref().is_some_and(|(said, _)| denials.iter().any(|d| said.contains(d)));
            !denied && command_changes_code(call.input["command"].as_str().unwrap_or_default())
        }
        _ => false,
    }
}

pub fn label(config: Option<&str>, model: Option<&str>, effort: Option<&str>) -> String {
    [Some(config.unwrap_or("Claude")), model, effort].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The project's own, else its profile's, else one as the task's agent is.
pub fn chosen(project: &[Reviewer], profile: Option<&[Reviewer]>) -> Vec<Reviewer> {
    if !project.is_empty() {
        return project.to_vec();
    }
    profile.filter(|r| !r.is_empty()).map_or_else(|| vec![Reviewer::default()], <[Reviewer]>::to_vec)
}

/// A review from before there could be several reviewers, with its one as a part.
pub fn with_parts(r: &Review) -> Review {
    let mut r = r.clone();
    if r.reviewers.is_empty() && !r.thread_id.is_empty() {
        r.reviewers = vec![ReviewerRun {
            thread_id: r.thread_id.clone(),
            state: r.state,
            summary: r.summary.clone(),
            issues: r.issues.clone(),
            verdict: r.verdict.take(),
            ..ReviewerRun::default()
        }];
    }
    r
}

/// The review a thread still has a part in.
pub fn in_progress(review: Option<&Review>, thread: &str) -> Option<Review> {
    let r = with_parts(review.filter(|r| r.state == ReviewState::Running)?);
    r.reviewers.iter().any(|p| p.thread_id == thread && p.state == ReviewState::Running).then_some(r)
}
pub fn part<'a>(review: &'a Review, thread: &str) -> Option<&'a ReviewerRun> {
    review.reviewers.iter().find(|p| p.thread_id == thread)
}

/// What a review found once each reviewer has ended.
pub fn combine(mut r: Review) -> Review {
    if r.reviewers.iter().any(|p| p.state == ReviewState::Running) {
        r.state = ReviewState::Running;
        return r;
    }
    let several = r.reviewers.len() > 1;
    let all = |state| r.reviewers.iter().all(|p| p.state == state);
    let said = |p: &ReviewerRun, i: &String| if several { format!("({}) {i}", p.label) } else { i.clone() };
    let issues: Vec<String> = r.reviewers.iter().flat_map(|p| p.issues.iter().map(move |i| said(p, i))).collect();
    let state = if !issues.is_empty() {
        ReviewState::Issues
    } else if all(ReviewState::Passed) {
        ReviewState::Passed
    } else if all(ReviewState::Stopped) {
        ReviewState::Stopped
    } else {
        ReviewState::Failed
    };
    let each: Vec<String> = r.reviewers.iter().filter_map(|p| Some(format!("**{}:** {}", p.label, p.summary.as_ref()?))).collect();
    r.summary = if several { Some(each.join("\n\n")).filter(|_| !each.is_empty()) } else { r.reviewers.first().and_then(|p| p.summary.clone()) };
    (r.state, r.issues, r.verdict) = (state, issues, None);
    if state == ReviewState::Passed {
        (r.fixes, r.extra_rounds) = (0, 0);
    }
    r
}

/// The review with a reviewer's part ended.
pub fn end_part(review: Option<&Review>, thread: &str, end: impl Fn(&ReviewerRun) -> (ReviewState, Option<String>), at: &str) -> Option<Review> {
    let mut r = in_progress(review, thread)?;
    for p in r.reviewers.iter_mut().filter(|p| p.thread_id == thread) {
        (p.state, p.summary) = end(p);
        p.verdict = None;
        if p.state != ReviewState::Issues {
            p.issues.clear();
        }
    }
    r = combine(r);
    at.clone_into(&mut r.updated_at);
    Some(r)
}

/// How a reviewer's part ends when its run does.
pub fn reviewer_end(outcome: &ReviewOutcome, attention: Option<&str>, part: &ReviewerRun) -> (ReviewState, Option<String>) {
    let failed = |why: String| (ReviewState::Failed, Some(why));
    match (outcome, attention, part.verdict.as_deref()) {
        (ReviewOutcome::Cancelled, ..) => (ReviewState::Stopped, Some("The review was stopped.".into())),
        (ReviewOutcome::Failed(why), ..) => failed(format!("The review failed: {}", first_line(why))),
        (_, Some(asked), _) => failed(format!("The reviewer asked: {asked}")),
        (.., None) => failed("The reviewer finished without submitting a verdict.".into()),
        (.., Some("pass")) => (ReviewState::Passed, part.summary.clone()),
        _ => (ReviewState::Issues, part.summary.clone()),
    }
}

/// What a reviewer says it found, as it is given to `submit_review`.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Submitted {
    /// `pass` or `needs_fixes`.
    pub verdict: String,
    pub summary: Option<String>,
    pub serious_issues: Vec<String>,
    pub minor_issues: Option<Vec<String>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Submission {
    pub summary: Option<String>,
    /// `pass` or `issues`.
    pub verdict: &'static str,
    pub issues: Vec<String>,
    pub minor: Option<Vec<String>>,
}
pub fn submission(given: &Submitted) -> Submission {
    let trimmed = |l: &Vec<String>| l.iter().filter_map(|i| some(i)).collect::<Vec<_>>();
    let summary = given.summary.as_deref().and_then(some);
    let mut issues = trimmed(&given.serious_issues);
    if given.verdict == "needs_fixes" && issues.is_empty() {
        let unsaid = || "The reviewer asked for fixes without saying what they are; see the review thread.".to_owned();
        issues.push(summary.clone().unwrap_or_else(unsaid));
    }
    let verdict = if issues.is_empty() { "pass" } else { "issues" };
    Submission { summary, verdict, issues, minor: given.minor_issues.as_ref().map(trimmed) }
}
pub fn submitted(mut review: Review, thread: &str, s: &Submission, at: &str) -> Review {
    for p in review.reviewers.iter_mut().filter(|p| p.thread_id == thread) {
        (p.summary, p.verdict, p.issues) = (s.summary.clone(), Some(s.verdict.into()), s.issues.clone());
    }
    at.clone_into(&mut review.updated_at);
    review
}

/// The review stopped, and the threads that were at it.
pub fn stop_review(review: Option<&Review>, why: &str, at: &str) -> Option<(Review, Vec<String>)> {
    let mut r = with_parts(review.filter(|r| r.state == ReviewState::Running)?);
    let mut running = vec![];
    for p in r.reviewers.iter_mut().filter(|p| p.state == ReviewState::Running) {
        running.push(p.thread_id.clone());
        (p.state, p.summary, p.verdict) = (ReviewState::Stopped, Some(why.into()), None);
    }
    (r.state, r.summary, r.verdict) = (ReviewState::Stopped, Some(why.into()), None);
    r.issues.clear();
    at.clone_into(&mut r.updated_at);
    Some((r, running))
}

#[allow(clippy::cast_possible_wrap)] // There are a handful of each.
pub fn found(r: &Review) -> String {
    review_found(r.issues.len() as i64, r.reviewers.len() as i64)
}
pub fn listed(r: &Review) -> String {
    review_issues(&r.issues)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Issues {
    /// The user or the agent went on with the task meanwhile.
    MovedOn,
    OutOfRounds(String),
    SendFixes(Box<Review>),
}
pub fn decide_issues(status: Status, running: bool, review: &Review, rounds: i64) -> Issues {
    if status != Status::InProgress || running {
        return Issues::MovedOn;
    }
    if review.fixes < rounds + review.extra_rounds {
        return Issues::SendFixes(Box::new(Review { fixes: review.fixes + 1, ..review.clone() }));
    }
    let what = found(review);
    Issues::OutOfRounds(match review.fixes {
        0 => what,
        1 => format!("{what} after a round of fixes"),
        n => format!("{what} after {n} rounds of fixes"),
    })
}

/// The review with more rounds of fixes, and how many more.
pub fn decide_extend(task: &Task, running: bool, rounds: i64) -> Result<(Review, i64), &'static str> {
    let Some(r) = task.review.as_ref().filter(|r| r.state == ReviewState::Issues && !r.issues.is_empty()) else {
        return Err("the task's latest review didn't find issues to fix");
    };
    if r.fixes < rounds + r.extra_rounds {
        return Err("the task hasn't used up its rounds of fixes");
    }
    if running {
        return Err("the agent is working on the task; wait for it to finish or stop it");
    }
    if task.status == Status::Done || task.merging {
        return Err("the task is done or merging; move it to another column first");
    }
    let more = rounds.max(1);
    Ok((Review { extra_rounds: r.extra_rounds + more, fixes: r.fixes + 1, ..r.clone() }, more))
}

/// Whether a summary speaks of minor issues, without saying there are none.
pub fn mentions_minor(summary: &str) -> bool {
    const MINOR: [&str; 7] = ["minor", "nit", "nits", "nitpick", "nitpicks", "suggestion", "suggestions"];
    const DENIAL: [&str; 5] = ["no", "without", "nor", "any", "zero"];
    summary.to_lowercase().split(['.', ',', ';', ':', '!', '?', '\n']).any(|clause| {
        let words: Vec<&str> = clause.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let denied = |i: usize| words[i.saturating_sub(4)..i].iter().any(|w| DENIAL.contains(w));
        words.iter().enumerate().any(|(i, w)| MINOR.contains(w) && !denied(i))
    })
}

/// What tells one summarizer's thread from another's with the same agent.
pub fn variant_key(spec: &Reviewer) -> String {
    let word = |s: &Option<String>| s.as_deref().unwrap_or_default().trim().to_owned();
    let (name, prompt, skills) = (word(&spec.name), word(&spec.prompt), spec.skills.clone().unwrap_or_default());
    if name.is_empty() && prompt.is_empty() && skills.is_empty() {
        return String::new();
    }
    json!({"name": name, "prompt": prompt, "skills": skills}).to_string()
}

pub fn summary_end(outcome: &ReviewOutcome, attention: Option<&str>, written: Option<&str>) -> (ChangeSummaryState, String) {
    let failed = |why: String| (ChangeSummaryState::Failed, why);
    match (outcome, attention, written.and_then(some)) {
        (ReviewOutcome::Cancelled, ..) => (ChangeSummaryState::Stopped, "The summary was stopped.".into()),
        (ReviewOutcome::Failed(why), ..) => failed(format!("The summary failed: {}", first_line(why))),
        (_, Some(asked), _) => failed(format!("The summarizer asked: {asked}")),
        (.., Some(written)) => (ChangeSummaryState::Done, written),
        _ => failed("The summarizer finished without writing a summary.".into()),
    }
}
pub fn stop_summaries(all: &[ChangeSummary], why: &str, at: &str) -> Option<(Vec<ChangeSummary>, Vec<String>)> {
    let mut all = all.to_vec();
    let mut running = vec![];
    for s in all.iter_mut().filter(|s| s.state == ChangeSummaryState::Running) {
        running.push(s.thread_id.clone());
        (s.state, s.text, s.updated_at) = (ChangeSummaryState::Stopped, Some(why.into()), at.into());
    }
    (!running.is_empty()).then_some((all, running))
}
