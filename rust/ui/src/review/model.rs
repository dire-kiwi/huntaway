//! What the review, the summaries, the rewind and the context work out with nothing drawn (task/Review.tsx,
//! Rewind.tsx, rewindCommand.ts, turns.ts and Context.tsx), each with the TypeScript's cases.

use huntaway_protocol::domain::{
    ChangeSummary, Context, Review, ReviewState, ReviewerRun, Status, SummaryState, Task, TaskKind,
};
use huntaway_protocol::rpc::checkpoints::{Turn, TurnRewind};

/// Each reviewer's part: a review from before there could be several has just its own (`reviewParts`).
pub fn review_parts(r: &Review) -> Vec<ReviewerRun> {
    if !r.reviewers.is_empty() {
        return r.reviewers.clone();
    }
    vec![ReviewerRun {
        thread_id: r.thread_id.clone(),
        label: String::new(),
        state: r.state,
        summary: r.summary.clone(),
        issues: r.issues.clone(),
        verdict: None,
        after_run: None,
    }]
}

/// `n what`, with an `s` but for one.
pub fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// How a review reads: what it's doing or what it found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Running,
    Ok,
    Warn,
    Muted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Described {
    /// On a card.
    pub label: String,
    /// In the task's review tab.
    pub headline: String,
    pub title: String,
    pub tone: Tone,
}

/// A running reviewer's thread that waits for the user: why (`running && attention_reason`).
pub fn waiting(thread: Option<&Task>) -> Option<&str> {
    thread
        .filter(|t| t.running)
        .and_then(|t| t.attention_reason.as_deref())
}

/// How a review (or one reviewer's part) reads (`describe`): `waiting` is why the first of the running reviewers that
/// waits for the user does, `done` how many of `of` reviewers have finished.
pub fn describe(
    state: ReviewState,
    summary: Option<&str>,
    issues: usize,
    waiting: Option<&str>,
    done: usize,
    of: usize,
) -> Described {
    let d = |label: String, headline: String, title: String, tone| Described {
        label,
        headline,
        title,
        tone,
    };
    match state {
        ReviewState::Running => {
            let progress = if of > 1 {
                format!(" {done}/{of}")
            } else {
                String::new()
            };
            match waiting {
                Some(why) => d(
                    "review waiting".into(),
                    "The reviewer is waiting for you".into(),
                    format!("The reviewer is waiting: {why}"),
                    Tone::Warn,
                ),
                None => d(
                    format!("reviewing{progress}"),
                    format!("Reviewing…{progress}"),
                    if of > 1 {
                        format!("{of} reviewers are checking this task's changes")
                    } else {
                        "A reviewer is checking this task's changes".into()
                    },
                    Tone::Running,
                ),
            }
        }
        ReviewState::Passed => d(
            "reviewed".into(),
            "No serious issues".into(),
            summary
                .unwrap_or("The review found no serious issues")
                .into(),
            Tone::Ok,
        ),
        ReviewState::Issues => d(
            plural(issues, "issue"),
            format!("Found {}", plural(issues, "serious issue")),
            summary.unwrap_or("The review found serious issues").into(),
            Tone::Warn,
        ),
        ReviewState::Failed => d(
            "review failed".into(),
            "Review failed".into(),
            summary.unwrap_or("The review didn't finish").into(),
            Tone::Muted,
        ),
        ReviewState::Stopped => d(
            "review stopped".into(),
            "Review stopped".into(),
            summary.unwrap_or("The review was stopped").into(),
            Tone::Muted,
        ),
    }
}

/// A part described on its own, with its thread (`describe(part, [thread])`).
pub fn describe_part(p: &ReviewerRun, thread: Option<&Task>) -> Described {
    describe(
        p.state,
        p.summary.as_deref(),
        p.issues.len(),
        waiting(thread),
        0,
        1,
    )
}

/// The whole review, `threads` its parts' threads in order (`describeReview`).
pub fn describe_review(r: &Review, threads: &[Option<&Task>]) -> Described {
    let parts = review_parts(r);
    let why = parts
        .iter()
        .zip(threads.iter().chain(std::iter::repeat(&None)))
        .filter(|(p, _)| p.state == ReviewState::Running)
        .find_map(|(_, t)| waiting(*t));
    let done = parts
        .iter()
        .filter(|p| p.state != ReviewState::Running)
        .count();
    describe(
        r.state,
        r.summary.as_deref(),
        r.issues.len(),
        why,
        done,
        parts.len(),
    )
}

/// The thread a card's review opens: the first reviewer that found issues, else one still at it (`threadToOpen`).
pub fn thread_to_open(r: &Review) -> String {
    let parts = review_parts(r);
    parts
        .iter()
        .find(|p| p.state == ReviewState::Issues)
        .or_else(|| parts.iter().find(|p| p.state == ReviewState::Running))
        .or(parts.first())
        .map_or_else(|| r.thread_id.clone(), |p| p.thread_id.clone())
}

/// Whether a card shows its review: always while it runs, and its outcome until the agent works again (`showsReview`).
pub fn shows_review(t: &Task) -> bool {
    t.review.as_ref().is_some_and(|r| {
        r.state == ReviewState::Running || (!t.running && t.status != Status::Done)
    })
}

/// The review tab's dot (`ReviewDot`): pulsing while it runs, the attention colour when it found something to look at.
pub fn review_dot(t: &Task, threads: &[Option<&Task>]) -> Option<(Tone, String)> {
    if !shows_review(t) {
        return None;
    }
    let d = describe_review(t.review.as_ref()?, threads);
    matches!(d.tone, Tone::Running | Tone::Warn).then_some((d.tone, d.title))
}

/// Rounds of fixes a task's review gets: the project's, and any added (`roundsOf`).
pub fn rounds_of(r: &Review, rounds: i64) -> i64 {
    rounds + r.extra_rounds
}

/// A task whose review still found serious issues after its rounds of fixes (`MoreFixRounds`): how many more rounds
/// its button gives (at least one), and its title. None when it doesn't show.
pub fn more_fix_rounds(t: &Task, rounds: Option<i64>) -> Option<(i64, String)> {
    let r = t.review.as_ref()?;
    let rounds = rounds?;
    let out =
        r.state == ReviewState::Issues && !r.issues.is_empty() && r.fixes >= rounds_of(r, rounds);
    if !out || t.kind != TaskKind::Task || t.running || t.status == Status::Done || t.merging {
        return None;
    }
    let more = rounds.max(1);
    Some((
        more,
        format!(
            "Send the review's {} to the agent to fix, and review its changes again after each round, up to {} rounds in all",
            plural(r.issues.len(), "issue"),
            rounds_of(r, rounds) + more
        ),
    ))
}

/// The button's words: "Another round of fixes", "2 more rounds of fixes".
pub fn more_rounds_label(more: i64) -> String {
    if more == 1 {
        "Another round of fixes".into()
    } else {
        format!("{more} more rounds of fixes")
    }
}

/// A summary's first line of text, as plain words, to read on the folded bar (`firstLine`).
pub fn first_line(text: Option<&str>) -> String {
    text.unwrap_or("")
        .split('\n')
        .map(|l| {
            let t = l.trim_start();
            // `^\s*(#+|[-*>]|\d+\.)\s*`
            let rest = if t.starts_with('#') {
                Some(t.trim_start_matches('#'))
            } else if t.starts_with(['-', '*', '>']) {
                Some(&t[1..])
            } else {
                let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                (digits > 0 && t[digits..].starts_with('.')).then(|| &t[digits + 1..])
            };
            let t = rest.map_or(t, str::trim_start);
            t.chars()
                .filter(|c| !matches!(c, '*' | '_' | '`'))
                .collect::<String>()
                .trim()
                .to_string()
        })
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

/// What the summary bar over the composer says (`SummaryBar`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryLine {
    pub label: String,
    pub running: bool,
    /// One written (done, with its text).
    pub done: bool,
    /// Of an earlier commit than the one reviewed last.
    pub stale: bool,
    /// The start of the first one written, when none runs.
    pub preview: String,
}

pub fn summary_line(t: &Task) -> SummaryLine {
    let all = &t.summaries;
    let running = all.iter().any(|s| s.state == SummaryState::Running);
    let done = all.iter().find(|s| {
        s.state == SummaryState::Done && s.text.as_deref().is_some_and(|x| !x.is_empty())
    });
    let stale = done.is_some_and(|s| stale_summary(t, s));
    let label = if running {
        "Summarising the changes…"
    } else if done.is_some() {
        if all.len() > 1 {
            return SummaryLine {
                label: format!("{} summaries of the changes", all.len()),
                running,
                done: true,
                stale,
                preview: first_line(done.and_then(|s| s.text.as_deref())),
            };
        }
        "Summary of the changes"
    } else if all.iter().any(|s| s.state == SummaryState::Failed) {
        "Summary failed"
    } else if !all.is_empty() {
        "Summary stopped"
    } else {
        "No summary yet"
    };
    SummaryLine {
        label: label.into(),
        running,
        done: done.is_some(),
        stale,
        preview: if running {
            String::new()
        } else {
            first_line(done.and_then(|s| s.text.as_deref()))
        },
    }
}

/// A summary of an earlier commit than the one reviewed last (the agent has worked on it since).
pub fn stale_summary(t: &Task, s: &ChangeSummary) -> bool {
    match (&s.head, t.review.as_ref().and_then(|r| r.head.as_ref())) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    }
}

/// A summary's heading (`SummaryBlock`): `waiting` when its running summarizer waits for the user.
pub fn summary_heading(s: &ChangeSummary, waiting: bool) -> &'static str {
    match s.state {
        SummaryState::Running if waiting => "The summarizer is waiting for you",
        SummaryState::Running => "Summarising the changes…",
        SummaryState::Done => "Summary of the changes",
        SummaryState::Failed => "Summary failed",
        SummaryState::Stopped => "Summary stopped",
    }
}

/// The summarise button's words.
pub fn summarise_label(count: usize) -> &'static str {
    match count {
        0 => "Summarise now",
        1 => "Summarise again",
        _ => "Summarise all again",
    }
}

/// A round of fixes a review sent back: the turns of the run it started (Review.tsx's `Round`).
#[derive(Clone, Debug, PartialEq)]
pub struct Round {
    pub round: i64,
    pub first: Turn,
    pub last: Turn,
    pub turns: usize,
}

/// What each round of fixes changed, newest first (`FixRounds`).
pub fn fix_rounds(turns: &[Turn]) -> Vec<Round> {
    let mut out: Vec<Round> = vec![];
    for t in turns {
        if let Some(round) = t.review_round.filter(|r| *r != 0) {
            out.push(Round {
                round,
                first: t.clone(),
                last: t.clone(),
                turns: 1,
            });
        } else if let Some(last) = out.last_mut()
            && t.run_id.is_some()
            && t.run_id == last.first.run_id
        {
            last.last = t.clone();
            last.turns += 1;
        }
    }
    out.reverse();
    out
}

/// A turn's changes, short: `3 files +12 −4` (`turnStat`).
pub fn turn_stat(t: &Turn) -> String {
    let Some(s) = &t.stats else {
        return if t.before_n.is_none() {
            "no checkpoint before it".into()
        } else {
            String::new()
        };
    };
    if s.files == 0 {
        return "no changes".into();
    }
    format!(
        "{} file{} +{} −{}",
        s.files,
        if s.files == 1 { "" } else { "s" },
        s.additions,
        s.deletions
    )
}

/// Whether a task keeps checkpoints of its turns: a task with a worktree of its own (`hasTurns`).
pub fn has_turns(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.use_worktree
}

/// Whether a message is `/rewind`, which the composer runs itself (`isRewindCommand`).
pub fn is_rewind_command(text: &str) -> bool {
    text.trim() == "/rewind"
}

/// The messages `/rewind` offers, newest first: each message's first turn, leaving out the turns a rewind has already
/// gone back past and those the agent started by itself (`rewindChoices`).
pub fn rewind_choices(turns: &[Turn]) -> Vec<Turn> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for t in turns {
        let Some(m) = t.message_id else { continue };
        if !seen.insert(m) {
            continue;
        }
        if !t.stale {
            out.push(t.clone());
        }
    }
    out.reverse();
    out
}

/// Each message's first turn, by the message (its write number): what the thread's rewind marks read (Thread.tsx's
/// `byMessage`).
pub fn turns_by_message(turns: &[Turn]) -> std::collections::HashMap<i64, Turn> {
    let mut out = std::collections::HashMap::new();
    for t in turns {
        if let Some(m) = t.message_id {
            out.entry(m).or_insert_with(|| t.clone());
        }
    }
    out
}

/// Whether the turn can be rewound to, and why not.
pub fn rewind_reason(t: &Turn) -> Option<&str> {
    match &t.rewind {
        TurnRewind::Ok(_) => None,
        TurnRewind::NotOk(n) => Some(&n.reason),
    }
}

// ---- the context ---------------------------------------------------------------------------------------------------

/// JavaScript's `toFixed(digits)` of a non-negative number: the nearest, the larger on a tie of its exact value.
pub fn to_fixed(x: f64, digits: usize) -> String {
    let exact = format!("{:.*}", digits + 30, x);
    let (int, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut kept: Vec<u8> = format!("{int}{}", &frac[..digits]).into_bytes();
    let rest = &frac[digits..];
    if rest.as_bytes().first().is_some_and(|d| *d >= b'5') {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let s = String::from_utf8(kept).unwrap_or_default();
    if digits == 0 {
        return s;
    }
    let (a, b) = s.split_at(s.len() - digits);
    format!("{a}.{b}")
}

/// A number as JavaScript prints it (`+"1.0"` is `1`).
fn js_number(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// "830", "84.2k", "1M" (Context.tsx's `tokens`).
pub fn tokens(n: i64) -> String {
    let x = n as f64;
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!(
            "{}k",
            js_number(&to_fixed(x / 1000., if n < 10_000 { 1 } else { 0 }))
        )
    } else {
        format!("{}M", js_number(&to_fixed(x / 1_000_000., 1)))
    }
}

/// JavaScript's `Math.round`: halves up.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// "42%", "<1%".
pub fn percent(n: i64, of: i64) -> String {
    let p = n as f64 / of as f64 * 100.;
    if p > 0. && p < 1. {
        "<1%".into()
    } else {
        format!("{}%", js_round(p))
    }
}

/// A part of the context's bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub id: &'static str,
    pub name: &'static str,
    pub tokens: i64,
    pub fill: Fill,
    pub note: Option<&'static str>,
}

/// How a segment is filled: used (`#3987e5`), free (`white/7%`), the compact buffer (stripes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    Used,
    Free,
    Buffer,
}

/// The bar's segments: used, then free, then the compact buffer (`segments`).
pub fn segments(ctx: &Context) -> Vec<Segment> {
    let mut bar = vec![Segment {
        id: "used",
        name: "Used",
        tokens: ctx.tokens,
        fill: Fill::Used,
        note: None,
    }];
    if let Some(max) = ctx.max_tokens.filter(|m| *m != 0) {
        let buffer = ctx
            .compact_at
            .filter(|c| *c != 0)
            .map_or(0, |c| (max - c).max(0));
        bar.push(Segment {
            id: "free_space",
            name: "Free space",
            tokens: (max - ctx.tokens - buffer).max(0),
            fill: Fill::Free,
            note: None,
        });
        if buffer != 0 {
            bar.push(Segment {
                id: "autocompact_buffer",
                name: "Autocompact buffer",
                tokens: buffer,
                fill: Fill::Buffer,
                note: Some("Kept free: the session compacts when it fills up to here"),
            });
        }
    }
    bar
}

/// Whether the agent is close to compacting (or to the end of its window) (`nearlyFull`).
pub fn nearly_full(ctx: &Context) -> bool {
    let limit = ctx
        .compact_at
        .filter(|c| *c != 0)
        .or(ctx.max_tokens)
        .unwrap_or(0);
    limit != 0 && ctx.tokens as f64 >= limit as f64 * 0.85
}

/// How full the window is, 0 to 100, when its size is known.
pub fn fill(ctx: &Context) -> Option<f64> {
    ctx.max_tokens
        .filter(|m| *m != 0)
        .map(|m| (ctx.tokens as f64 / m as f64 * 100.).min(100.))
}

/// The pill's number: the share of the window, or the tokens.
pub fn pill_text(ctx: &Context) -> String {
    match ctx.max_tokens.filter(|m| *m != 0) {
        Some(m) => percent(ctx.tokens, m),
        None => tokens(ctx.tokens),
    }
}

/// The pill's title (`summaryTitle`), `ago` the time since it was updated as the board says it.
pub fn summary_title(ctx: &Context, ago: &str) -> String {
    let mut lines = vec![match ctx.max_tokens.filter(|m| *m != 0) {
        Some(m) => format!(
            "Context: {} of {} tokens ({})",
            tokens(ctx.tokens),
            tokens(m),
            percent(ctx.tokens, m)
        ),
        None => format!("Context: {} tokens", tokens(ctx.tokens)),
    }];
    if let Some(c) = ctx.compact_at.filter(|c| *c != 0) {
        lines.push(format!("Compacts at {}", tokens(c)));
    }
    lines.push(format!("Updated {ago}"));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn review(v: serde_json::Value) -> Review {
        let mut base = json!({
            "thread_id": "r1", "state": "passed", "head": "abc1234567", "summary": null, "issues": [],
            "fixes": 0, "extra_rounds": 0, "updated_at": "2026-01-01T00:00:00Z", "reviewers": []
        });
        for (k, val) in v.as_object().unwrap() {
            base[k] = val.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    fn task(v: serde_json::Value) -> Task {
        let demo: serde_json::Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        let mut t = demo["snapshot"]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["key"] == "DEMO-2")
            .unwrap()
            .clone();
        t["running"] = json!(false);
        for (k, val) in v.as_object().unwrap() {
            t[k] = val.clone();
        }
        serde_json::from_value(t).unwrap()
    }

    fn turn(v: serde_json::Value) -> Turn {
        let mut base = json!({
            "turn": 1, "n": 1, "before_n": 0, "run_id": "run-1", "message_id": 1, "text": "hi", "auto": false,
            "review_round": null, "status": "done", "stale": false, "at": "2026-01-01T00:00:00Z", "head": null,
            "before_head": null, "stats": null, "diff": true,
            "rewind": {"ok": true, "conversation": {"ok": true, "fresh": false}}
        });
        for (k, val) in v.as_object().unwrap() {
            base[k] = val.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn a_review_reads_as_its_state_and_its_reviewers_say() {
        let r = review(json!({"state": "issues", "issues": ["a", "b"], "summary": "two"}));
        let d = describe_review(&r, &[]);
        assert_eq!(d.label, "2 issues");
        assert_eq!(d.headline, "Found 2 serious issues");
        assert_eq!(d.title, "two");
        assert_eq!(d.tone, Tone::Warn);
        // A review from before there were several reviewers is one part, its own.
        assert_eq!(review_parts(&r).len(), 1);
        assert_eq!(review_parts(&r)[0].thread_id, "r1");
        let running = review(json!({"state": "running", "reviewers": [
            {"thread_id": "a", "label": "Claude", "state": "passed", "summary": null, "issues": []},
            {"thread_id": "b", "label": "Codex", "state": "running", "summary": null, "issues": []},
        ]}));
        let d = describe_review(&running, &[None, None]);
        assert_eq!(
            (d.label.as_str(), d.headline.as_str()),
            ("reviewing 1/2", "Reviewing… 1/2")
        );
        assert_eq!(d.title, "2 reviewers are checking this task's changes");
        // A running reviewer waiting for the user.
        let waiting = task(json!({"running": true, "attention_reason": "Allow Bash?"}));
        let d = describe_review(&running, &[None, Some(&waiting)]);
        assert_eq!(d.headline, "The reviewer is waiting for you");
        assert_eq!(d.title, "The reviewer is waiting: Allow Bash?");
        assert_eq!(thread_to_open(&running), "b");
        assert_eq!(
            describe_review(&review(json!({"state": "stopped"})), &[]).headline,
            "Review stopped"
        );
    }

    #[test]
    fn the_tabs_dot_shows_while_it_runs_or_found_something() {
        let t = task(
            json!({"status": "in_review", "review": review(json!({"state": "issues", "issues": ["x"]}))}),
        );
        assert_eq!(review_dot(&t, &[]).map(|d| d.0), Some(Tone::Warn));
        let t = task(json!({"status": "in_review", "review": review(json!({}))}));
        assert_eq!(review_dot(&t, &[]), None);
        // Its outcome shows until the agent works again; a done task's not at all.
        let t = task(
            json!({"status": "done", "review": review(json!({"state": "issues", "issues": ["x"]}))}),
        );
        assert_eq!(review_dot(&t, &[]), None);
    }

    #[test]
    fn more_rounds_once_the_rounds_are_used_up() {
        let r = review(json!({"state": "issues", "issues": ["x"], "fixes": 2}));
        let t = task(json!({"status": "needs_attention", "review": r}));
        let (more, title) = more_fix_rounds(&t, Some(2)).unwrap();
        assert_eq!(more, 2);
        assert_eq!(
            title,
            "Send the review's 1 issue to the agent to fix, and review its changes again after each round, up to 4 rounds in all"
        );
        assert_eq!(more_rounds_label(more), "2 more rounds of fixes");
        assert_eq!(more_fix_rounds(&t, Some(3)), None);
        assert_eq!(more_fix_rounds(&t, None), None);
        let t = task(
            json!({"status": "needs_attention", "review": review(json!({"state": "issues", "issues": ["x"], "fixes": 0}))}),
        );
        assert_eq!(
            more_fix_rounds(&t, Some(0)).map(|m| more_rounds_label(m.0)),
            Some("Another round of fixes".into())
        );
    }

    #[test]
    fn a_summarys_first_line_in_plain_words() {
        assert_eq!(first_line(Some("\n## The *changes*\nmore")), "The changes");
        assert_eq!(first_line(Some("- `one` thing")), "one thing");
        assert_eq!(first_line(Some("12. Twelfth")), "Twelfth");
        assert_eq!(first_line(Some("> quoted")), "quoted");
        assert_eq!(first_line(Some("#\n\nplain")), "plain");
        assert_eq!(first_line(None), "");
    }

    #[test]
    fn the_summary_bar_says_how_they_are_going() {
        let s = |state: &str, text: Option<&str>, head: &str| json!({"thread_id": "s", "label": "x", "state": state, "head": head, "text": text, "updated_at": "2026-01-01T00:00:00Z"});
        let t = task(json!({"summaries": []}));
        assert_eq!(summary_line(&t).label, "No summary yet");
        let t = task(
            json!({"summaries": [s("done", Some("# Done\nok"), "abc1234567")], "review": review(json!({}))}),
        );
        let l = summary_line(&t);
        assert_eq!(
            (l.label.as_str(), l.preview.as_str(), l.stale),
            ("Summary of the changes", "Done", false)
        );
        let t = task(
            json!({"summaries": [s("done", Some("x"), "old"), s("running", None, "abc1234567")], "review": review(json!({}))}),
        );
        let l = summary_line(&t);
        assert_eq!(
            (l.label.as_str(), l.preview.as_str(), l.stale),
            ("Summarising the changes…", "", true)
        );
        let t = task(json!({"summaries": [s("failed", None, "a")]}));
        assert_eq!(summary_line(&t).label, "Summary failed");
        let t = task(json!({"summaries": [s("stopped", None, "a")]}));
        assert_eq!(summary_line(&t).label, "Summary stopped");
    }

    #[test]
    fn rounds_of_fixes_are_the_turns_of_the_run_each_started() {
        let turns = vec![
            turn(json!({"turn": 1, "n": 1, "run_id": "a"})),
            turn(json!({"turn": 2, "n": 2, "run_id": "b", "review_round": 1, "message_id": 2})),
            turn(json!({"turn": 3, "n": 3, "run_id": "b", "message_id": null})),
            turn(json!({"turn": 4, "n": 4, "run_id": "c", "review_round": 2, "message_id": 3})),
            turn(json!({"turn": 5, "n": 5, "run_id": "d", "message_id": 4})),
        ];
        let rounds = fix_rounds(&turns);
        assert_eq!(
            rounds
                .iter()
                .map(|r| (r.round, r.first.n, r.last.n, r.turns))
                .collect::<Vec<_>>(),
            vec![(2, 4, 4, 1), (1, 2, 3, 2)]
        );
    }

    #[test]
    fn a_turns_stat() {
        assert_eq!(turn_stat(&turn(json!({}))), "");
        assert_eq!(
            turn_stat(&turn(json!({"before_n": null}))),
            "no checkpoint before it"
        );
        let stats = |f: i64| json!({"files": f, "additions": 12, "deletions": 4, "excluded": [], "excluded_count": 0});
        assert_eq!(turn_stat(&turn(json!({"stats": stats(0)}))), "no changes");
        assert_eq!(
            turn_stat(&turn(json!({"stats": stats(1)}))),
            "1 file +12 −4"
        );
        assert_eq!(
            turn_stat(&turn(json!({"stats": stats(3)}))),
            "3 files +12 −4"
        );
    }

    #[test]
    fn rewind_offers_each_messages_first_turn_newest_first() {
        assert!(is_rewind_command("  /rewind \n"));
        assert!(!is_rewind_command("/rewind now"));
        let turns = vec![
            turn(json!({"turn": 1, "n": 1, "message_id": 1})),
            turn(json!({"turn": 2, "n": 2, "message_id": 1})),
            turn(json!({"turn": 3, "n": 3, "message_id": null})),
            turn(json!({"turn": 4, "n": 4, "message_id": 5, "stale": true})),
            turn(json!({"turn": 5, "n": 5, "message_id": 7})),
        ];
        assert_eq!(
            rewind_choices(&turns)
                .iter()
                .map(|t| t.turn)
                .collect::<Vec<_>>(),
            vec![5, 1]
        );
        let by = turns_by_message(&turns);
        assert_eq!(by[&1].turn, 1);
        assert!(by[&5].stale);
    }

    #[test]
    fn the_contexts_numbers_as_javascript_prints_them() {
        assert_eq!(tokens(830), "830");
        assert_eq!(tokens(1250), "1.3k");
        assert_eq!(tokens(1000), "1k");
        assert_eq!(tokens(84_200), "84k");
        assert_eq!(tokens(84_500), "85k");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(tokens(1_250_000), "1.3M");
        assert_eq!(percent(1, 200_000), "<1%");
        assert_eq!(percent(0, 200_000), "0%");
        assert_eq!(percent(101_000, 200_000), "51%");
        assert_eq!(to_fixed(0.05, 1), "0.1");
        assert_eq!(to_fixed(9.96, 1), "10.0");
    }

    #[test]
    fn the_context_bar_is_used_free_and_the_compact_buffer() {
        let ctx: Context = serde_json::from_value(json!({
            "tokens": 150_000, "max_tokens": 200_000, "compact_at": 180_000, "model": null,
            "updated_at": "2026-01-01T00:00:00Z", "detail_at": null
        }))
        .unwrap();
        let bar = segments(&ctx);
        assert_eq!(
            bar.iter().map(|s| (s.id, s.tokens)).collect::<Vec<_>>(),
            vec![
                ("used", 150_000),
                ("free_space", 30_000),
                ("autocompact_buffer", 20_000)
            ]
        );
        assert!(!nearly_full(&ctx));
        assert_eq!(pill_text(&ctx), "75%");
        assert_eq!(
            summary_title(&ctx, "just now"),
            "Context: 150k of 200k tokens (75%)\nCompacts at 180k\nUpdated just now"
        );
        let full: Context = serde_json::from_value(json!({
            "tokens": 160_000, "max_tokens": 200_000, "compact_at": 180_000, "model": null,
            "updated_at": "2026-01-01T00:00:00Z", "detail_at": null
        }))
        .unwrap();
        assert!(nearly_full(&full));
        let bare: Context = serde_json::from_value(json!({
            "tokens": 1, "max_tokens": null, "compact_at": null, "model": null,
            "updated_at": "2026-01-01T00:00:00Z", "detail_at": null
        }))
        .unwrap();
        assert_eq!(segments(&bare).len(), 1);
        assert_eq!(pill_text(&bare), "1");
        assert_eq!(fill(&bare), None);
    }
}
