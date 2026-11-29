//! The rules of automatic review and summaries (apps/server/src/review/model.ts; docs/plan/inventory/04-git-review.md
//! 2.12, 2.13, 2.19), as plain functions of the rows `Reviews` and `Summaries` read: who reviews, a reviewer's part
//! ending, combining the parts, what `submit_review` records, what a finished review does with its issues, stopping,
//! extending, and the summaries' threads.

use huntaway_protocol::contracts::{
    ChangeSummary, Review, ReviewState, ReviewerRun, Status, SummaryState, Task, TaskKind,
    TaskType,
};
use huntaway_store::rows::json::Reviewer;
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::project::ProjectRow;
use huntaway_runs::finish::outcome_of;
use huntaway_runs::{Outcome, Run};
use huntaway_platform::changes::RunExitStatus;
use huntaway_prompts::js;
use huntaway_prompts::texts::review::{review_found, review_issues};

/// Most reviewers a project can have.
pub const MAX_REVIEWERS: usize = 6;

/// The task type of a summary thread.
pub const SUMMARY: &str = "summary";

/// One reviewer (or summarizer) with the task's config and the defaults.
pub fn default_reviewer() -> Reviewer {
    Reviewer {
        claude_config_id: None,
        model: None,
        effort: None,
        name: None,
        skills: None,
        prompt: None,
        extra: Default::default(),
    }
}

/// A non-blank string, else None.
pub fn non_blank(s: Option<&str>) -> Option<String> {
    s.filter(|s| !js::trim(s).is_empty()).map(str::to_owned)
}

/// Two optional strings as the old code compared them.
pub fn same(a: Option<&str>, b: Option<&str>) -> bool {
    a == b
}

/// Rust's `str::lines`, which the TypeScript copies: the first line of `s`.
pub fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_owned()
}

/// How a run whose end the reactor never handled ended (Recovery: the server stopped in between), from its row: a stop
/// cancelled it, a failed last turn failed it, a turn ended is fine, else it failed.
pub fn recovered_outcome(run: &Run) -> Outcome {
    outcome_of(
        run,
        &RunExitStatus {
            code: if run.saw_result { Some(0) } else { None },
            signal: None,
            error: Some("the server stopped before the run's end was handled".into()),
        },
        "",
        false,
    )
}

/// How a reviewer reads on the board: its config, model and effort ("Claude" with no config).
pub fn label(config_name: Option<&str>, model: Option<&str>, effort: Option<&str>) -> String {
    [Some(config_name.unwrap_or("Claude")), model, effort]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Who reviews `project`'s tasks: its own reviewers, else its profile's, else one with the task's config.
pub fn reviewers_for(project: &ProjectRow, profile: Option<&ProfileRow>) -> Vec<Reviewer> {
    first_of(
        project.reviewers.as_ref(),
        profile.and_then(|p| p.reviewers.as_ref()),
    )
}

fn first_of(own: Option<&Vec<Reviewer>>, profile: Option<&Vec<Reviewer>>) -> Vec<Reviewer> {
    match (own, profile) {
        (Some(r), _) if !r.is_empty() => r.clone(),
        (_, Some(r)) if !r.is_empty() => r.clone(),
        _ => vec![default_reviewer()],
    }
}

/// Who summarises `project`'s tasks: its own summarizers, else its profile's, else one with the task's config.
pub fn summarizers_for(project: &ProjectRow, profile: Option<&ProfileRow>) -> Vec<Reviewer> {
    first_of(
        project.summarizers.as_ref(),
        profile.and_then(|p| p.summarizers.as_ref()),
    )
}

/// Whether `thread` is a summary thread.
pub fn is_summary(thread: &Task) -> bool {
    thread.kind == TaskKind::Review && thread.task_type == Some(TaskType::Summary)
}

/// Whether `thread` is one of its task's reviewers' threads (not a summary's or a workflow step's).
pub fn is_reviewer(thread: &Task) -> bool {
    thread.kind == TaskKind::Review && thread.task_type.is_none()
}

// ---- a review's parts -------------------------------------------------------------------------------------------

/// A review with each reviewer's part: one from before there could be several has just its one, from its own fields.
pub fn with_parts(r: &Review) -> Review {
    if !r.reviewers.is_empty() || r.thread_id.is_empty() {
        return r.clone();
    }
    let part = ReviewerRun {
        thread_id: r.thread_id.clone(),
        label: String::new(),
        state: r.state,
        summary: r.summary.clone(),
        issues: r.issues.clone(),
        verdict: r.verdict.clone(),
        after_run: None,
    };
    Review {
        verdict: None,
        reviewers: vec![part],
        ..r.clone()
    }
}

/// The review if `thread`'s part in it is in progress (the review running, the part running).
pub fn in_progress(review: Option<&Review>, thread: &str) -> Option<Review> {
    let review = review?;
    if review.state != ReviewState::Running {
        return None;
    }
    let r = with_parts(review);
    r.reviewers
        .iter()
        .any(|p| p.thread_id == thread && p.state == ReviewState::Running)
        .then_some(r)
}

/// The parts combined once none is running: the issues they all found (each with who found it, when there are
/// several), and `issues` if there are any, `passed` if they all passed, else `failed` (or `stopped` if they all were).
/// A pass resets the rounds of fixes, so the next review that finds issues starts a cycle of the project's rounds.
pub fn combine(r: &Review) -> Review {
    if r.reviewers.iter().any(|p| p.state == ReviewState::Running) {
        return Review {
            state: ReviewState::Running,
            ..r.clone()
        };
    }
    let several = r.reviewers.len() > 1;
    let issues: Vec<String> = r
        .reviewers
        .iter()
        .flat_map(|p| {
            p.issues.iter().map(move |i| {
                if several {
                    format!("({}) {i}", p.label)
                } else {
                    i.clone()
                }
            })
        })
        .collect();
    let all = |st: ReviewState| r.reviewers.iter().all(|p| p.state == st);
    let state = if !issues.is_empty() {
        ReviewState::Issues
    } else if all(ReviewState::Passed) {
        ReviewState::Passed
    } else if all(ReviewState::Stopped) {
        ReviewState::Stopped
    } else {
        ReviewState::Failed
    };
    let summary = if r.reviewers.len() == 1 {
        r.reviewers[0].summary.clone()
    } else {
        let each: Vec<String> = r
            .reviewers
            .iter()
            .filter_map(|p| p.summary.as_ref().map(|s| format!("**{}:** {s}", p.label)))
            .collect();
        (!each.is_empty()).then(|| each.join("\n\n"))
    };
    let mut out = Review {
        verdict: None,
        state,
        issues,
        summary,
        ..r.clone()
    };
    if state == ReviewState::Passed {
        out.fixes = 0;
        out.extra_rounds = 0;
    }
    out
}

/// A part's end: its state and summary.
#[derive(Debug, Clone, PartialEq)]
pub struct PartEnd {
    pub state: ReviewState,
    pub summary: Option<String>,
}

/// `thread`'s part ended with `end` (which sets its state and summary): its verdict goes, its issues unless it found
/// some, and the review is combined. None when the part isn't in progress.
pub fn end_part(
    review: Option<&Review>,
    thread: &str,
    end: &dyn Fn(&ReviewerRun) -> PartEnd,
    at: &str,
) -> Option<Review> {
    let r = in_progress(review, thread)?;
    let reviewers = r
        .reviewers
        .iter()
        .map(|p| {
            if p.thread_id != thread {
                return p.clone();
            }
            let ended = end(p);
            ReviewerRun {
                state: ended.state,
                summary: ended.summary,
                issues: if ended.state == ReviewState::Issues {
                    p.issues.clone()
                } else {
                    vec![]
                },
                verdict: None,
                ..p.clone()
            }
        })
        .collect();
    let mut out = combine(&Review { reviewers, ..r });
    out.updated_at = at.to_owned();
    Some(out)
}

/// How a reviewer's run ended, as its part: stopped, failed, asked something, no verdict, passed or found issues.
pub fn reviewer_end(outcome: &Outcome, attention: Option<&str>, part: &ReviewerRun) -> PartEnd {
    let end = |state, summary: Option<String>| PartEnd { state, summary };
    match outcome {
        Outcome::Cancelled => end(
            ReviewState::Stopped,
            Some("The review was stopped.".into()),
        ),
        Outcome::Failed { reason } => end(
            ReviewState::Failed,
            Some(format!("The review failed: {}", first_line(reason))),
        ),
        Outcome::Ok => {
            if let Some(a) = attention {
                return end(
                    ReviewState::Failed,
                    Some(format!("The reviewer asked: {a}")),
                );
            }
            match part.verdict.as_deref() {
                None => end(
                    ReviewState::Failed,
                    Some("The reviewer finished without submitting a verdict.".into()),
                ),
                Some("pass") => end(ReviewState::Passed, part.summary.clone()),
                Some(_) => end(ReviewState::Issues, part.summary.clone()),
            }
        }
    }
}

/// What `submit_review` was given, as the old tool took it (a lone string for a list is a list of one).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Submitted {
    /// `pass` or `needs_fixes`.
    pub verdict: String,
    pub summary: Option<String>,
    pub serious_issues: Vec<String>,
    pub minor_issues: Option<Vec<String>>,
}

/// What a submission records on its part: its summary, its verdict and its serious issues; and the minor ones listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Submission {
    pub summary: Option<String>,
    /// `issues` or `pass`.
    pub verdict: &'static str,
    pub issues: Vec<String>,
    pub minor: Option<Vec<String>>,
}

fn trimmed(list: &[String]) -> Vec<String> {
    list.iter()
        .map(|i| js::trim(i).to_owned())
        .filter(|i| !i.is_empty())
        .collect()
}

pub fn submission(args: &Submitted) -> Submission {
    let summary = non_blank(args.summary.as_deref()).map(|s| js::trim(&s).to_owned());
    let mut issues = trimmed(&args.serious_issues);
    // A reviewer that wants fixes but didn't list them separately described them in its summary.
    if args.verdict == "needs_fixes" && issues.is_empty() {
        issues.push(summary.clone().unwrap_or_else(|| {
            "The reviewer asked for fixes without saying what they are; see the review thread."
                .into()
        }));
    }
    let minor = args.minor_issues.as_deref().map(trimmed);
    Submission {
        summary,
        verdict: if issues.is_empty() { "pass" } else { "issues" },
        issues,
        minor,
    }
}

/// The review with `thread`'s submission recorded on its part.
pub fn submitted(review: &Review, thread: &str, s: &Submission, at: &str) -> Review {
    Review {
        reviewers: review
            .reviewers
            .iter()
            .map(|p| {
                if p.thread_id == thread {
                    ReviewerRun {
                        summary: s.summary.clone(),
                        verdict: Some(s.verdict.to_owned()),
                        issues: s.issues.clone(),
                        ..p.clone()
                    }
                } else {
                    p.clone()
                }
            })
            .collect(),
        updated_at: at.to_owned(),
        ..review.clone()
    }
}

/// The review stopped, saying `why`: every part still running stopped with it, and their threads. None when none is
/// running.
pub fn stop_review(review: Option<&Review>, why: &str, at: &str) -> Option<(Review, Vec<String>)> {
    let review = review?;
    if review.state != ReviewState::Running {
        return None;
    }
    let r = with_parts(review);
    let running: Vec<String> = r
        .reviewers
        .iter()
        .filter(|p| p.state == ReviewState::Running)
        .map(|p| p.thread_id.clone())
        .collect();
    let reviewers = r
        .reviewers
        .iter()
        .map(|p| {
            if p.state != ReviewState::Running {
                return p.clone();
            }
            ReviewerRun {
                state: ReviewState::Stopped,
                summary: Some(why.to_owned()),
                verdict: None,
                ..p.clone()
            }
        })
        .collect();
    Some((
        Review {
            verdict: None,
            reviewers,
            state: ReviewState::Stopped,
            issues: vec![],
            summary: Some(why.to_owned()),
            updated_at: at.to_owned(),
            ..r
        },
        running,
    ))
}

// ---- what a finished review does --------------------------------------------------------------------------------

/// How many serious issues a review found, e.g. "The 2 reviewers found 3 serious issues".
pub fn found(review: &Review) -> String {
    review_found(review.issues.len(), review.reviewers.len() as i64)
}

/// A review's serious issues as a numbered list.
pub fn listed(review: &Review) -> String {
    review_issues(&review.issues)
}

/// What a review that found issues does (the old `send_issues`).
#[derive(Debug, Clone, PartialEq)]
pub enum IssuesDecision {
    /// The user (or the agent) has moved on: the findings are left as an event.
    MovedOn,
    /// Out of rounds of fixes: left for the user, the task needing attention with `reason`.
    OutOfRounds { reason: String },
    /// Another round of fixes: its issues go to the task's agent, the review with `fixes` counted.
    SendFixes { review: Review },
}

/// Send the issues back if the task still waits in In progress (where it's reviewed, HE-66), idle, with rounds of fixes
/// left.
pub fn decide_issues(status: Status, running: bool, review: &Review, rounds: i64) -> IssuesDecision {
    if status != Status::InProgress || running {
        return IssuesDecision::MovedOn;
    }
    if review.fixes >= rounds + review.extra_rounds {
        let what = found(review);
        let reason = match review.fixes {
            0 => what,
            1 => format!("{what} after a round of fixes"),
            n => format!("{what} after {n} rounds of fixes"),
        };
        return IssuesDecision::OutOfRounds { reason };
    }
    IssuesDecision::SendFixes {
        review: Review {
            fixes: review.fixes + 1,
            ..review.clone()
        },
    }
}

/// Why a task's review can't be given more rounds of fixes (`extend`), or the review with them and how many.
pub fn decide_extend(task: &Task, running: bool, rounds: i64) -> Result<(Review, i64), String> {
    let Some(previous) = task
        .review
        .as_ref()
        .filter(|r| r.state == ReviewState::Issues && !r.issues.is_empty())
    else {
        return Err("the task's latest review didn't find issues to fix".into());
    };
    if previous.fixes < rounds + previous.extra_rounds {
        return Err("the task hasn't used up its rounds of fixes".into());
    }
    if running {
        return Err(
            "the agent is working on the task; wait for it to finish or stop it".into(),
        );
    }
    if task.status == Status::Done || task.merging {
        return Err("the task is done or merging; move it to another column first".into());
    }
    let more = rounds.max(1);
    Ok((
        Review {
            extra_rounds: previous.extra_rounds + more,
            fixes: previous.fixes + 1,
            ..previous.clone()
        },
        more,
    ))
}

// ---- statistics -------------------------------------------------------------------------------------------------

const MINOR: [&str; 7] = [
    "minor",
    "nit",
    "nits",
    "nitpick",
    "nitpicks",
    "suggestion",
    "suggestions",
];
const DENIAL: [&str; 5] = ["no", "without", "nor", "any", "zero"];

/// Whether a review's summary says it found minor issues: "minor", "nit" or "nitpick", or "suggestion", as words,
/// unless only to say there are none ("no minor issues"): a "no", "any" and the like a few words before it in the same
/// clause.
pub fn mentions_minor(summary: &str) -> bool {
    summary
        .to_lowercase()
        .split(['.', ',', ';', ':', '!', '?', '\n'])
        .any(|clause| {
            let words: Vec<&str> = clause
                .split(|c: char| !(c.is_alphabetic() || c.is_numeric()))
                .filter(|w| !w.is_empty())
                .collect();
            words.iter().enumerate().any(|(i, w)| {
                MINOR.contains(w)
                    && !words[i.saturating_sub(4)..i]
                        .iter()
                        .any(|p| DENIAL.contains(p))
            })
        })
}

/// Whether a submission noted minor issues: it listed some, or its summary mentions them.
pub fn minor_noted(minor: Option<i64>, summary: Option<&str>) -> bool {
    minor.is_some_and(|m| m > 0) || summary.is_some_and(mentions_minor)
}

// ---- summaries --------------------------------------------------------------------------------------------------

/// What, besides its agent, tells a summarizer's thread from another's: its name, skills and prompt as text (empty if
/// it has none), the keys sorted as serde_json wrote them.
pub fn variant_key(spec: &Reviewer) -> String {
    let name = spec.name.as_deref().map(js::trim).unwrap_or("");
    let prompt = spec.prompt.as_deref().map(js::trim).unwrap_or("");
    let skills = spec.skills.clone().unwrap_or_default();
    if name.is_empty() && prompt.is_empty() && skills.is_empty() {
        return String::new();
    }
    serde_json::to_string(&serde_json::json!({ "name": name, "prompt": prompt, "skills": skills }))
        .unwrap_or_default()
}

/// A summary's end: its state and text.
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryEnd {
    pub state: SummaryState,
    pub text: String,
}

/// How a summarizer's run ended, as its summary: stopped, failed, asked something, or what it wrote since it was asked.
pub fn summary_end(outcome: &Outcome, attention: Option<&str>, written: Option<&str>) -> SummaryEnd {
    let end = |state, text: String| SummaryEnd { state, text };
    match outcome {
        Outcome::Cancelled => end(SummaryState::Stopped, "The summary was stopped.".into()),
        Outcome::Failed { reason } => end(
            SummaryState::Failed,
            format!("The summary failed: {}", first_line(reason)),
        ),
        Outcome::Ok => {
            if let Some(a) = attention {
                return end(SummaryState::Failed, format!("The summarizer asked: {a}"));
            }
            let w = written.map(js::trim).unwrap_or("");
            if w.is_empty() {
                end(
                    SummaryState::Failed,
                    "The summarizer finished without writing a summary.".into(),
                )
            } else {
                end(SummaryState::Done, w.to_owned())
            }
        }
    }
}

/// The summaries with those running stopped, saying `why`, and their threads; None when none is.
pub fn stop_summaries(
    all: &[ChangeSummary],
    why: &str,
    at: &str,
) -> Option<(Vec<ChangeSummary>, Vec<String>)> {
    let running: Vec<String> = all
        .iter()
        .filter(|s| s.state == SummaryState::Running)
        .map(|s| s.thread_id.clone())
        .collect();
    if running.is_empty() {
        return None;
    }
    Some((
        all.iter()
            .map(|s| {
                if s.state == SummaryState::Running {
                    ChangeSummary {
                        state: SummaryState::Stopped,
                        text: Some(why.to_owned()),
                        updated_at: at.to_owned(),
                        ..s.clone()
                    }
                } else {
                    s.clone()
                }
            })
            .collect(),
        running,
    ))
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
