//! What a card says of its task beside the title: the badges of apps/web/src/components/board/TaskCard.tsx, in their
//! order, with what each says when the pointer rests on it. The app gives each [`Mark`] its icon.

use std::sync::Arc;

use super::board::{agent_waiting, background_idle, status_label};
use super::query::{self, Kind, dependency_queued, is_merged, limit_queued, merge_awaits_approval, merge_queued, rejoins_merge};
use super::relations::{self, Fate, Level, Progress, Relations, below_id, fate_label};
use super::time::{Zone, is_due};
use crate::Board;
use crate::model::{AgentWait, BackgroundWork, ModelFallback, Review, Status, Task};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    Group,
    Scratch,
    Plan,
    Artifact,
    Diagram,
    SetWaits,
    Queued,
    Approval,
    MergesInto,
    MergesHere,
    Limit,
    Fallback,
    DependsOn,
    LandsAfter,
    StackedOn,
    LandHere,
    StackedHere,
    Fanout,
    Lead,
    InSet,
    Reviewing,
    Reviewed,
    Issues,
    ReviewEnded,
    Star,
    Reminder,
    ReminderDue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    #[default]
    Muted,
    Faint,
    Accent,
    Attention,
    Amber,
    Good,
    Review,
}

/// What a click on a badge opens.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Goes {
    /// It isn't something to click: the card is.
    #[default]
    Nowhere,
    Task(String),
    Compare,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Badge {
    pub mark: Mark,
    /// What it says where there is room.
    pub words: String,
    /// What it says on a narrow card; nothing but its icon when it is empty.
    pub short: String,
    pub tone: Tone,
    pub title: String,
    pub goes: Goes,
}

impl Badge {
    fn new(mark: Mark, words: impl Into<String>, title: impl Into<String>) -> Self {
        Self { mark, words: words.into(), short: String::new(), tone: Tone::Muted, title: title.into(), goes: Goes::Nowhere }
    }

    fn short(mut self, short: impl Into<String>) -> Self {
        self.short = short.into();
        self
    }

    fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    fn opens(mut self, t: Option<&Arc<Task>>) -> Self {
        self.goes = t.map_or(Goes::Nowhere, |t| Goes::Task(t.id.clone()));
        self
    }
}

/// The model that answers in place of the picked one, and why.
pub fn fallback(f: &ModelFallback, zone: &Zone) -> (String, String) {
    let (from, to) = (model_name(&f.from), model_name(&f.to));
    let why = if f.reason == "refusal" { format!("{from}'s safeguards flagged this session") } else { format!("{from} failed") };
    let title = format!("{why} ({}), so {to} answers it instead of {from}.", zone.date_time(&f.at));
    (to, title)
}

/// `1 commit`, `2 commits`.
pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `claude-opus-5-6` as `Opus 5.6`; an id of another kind as it is.
pub fn model_name(id: &str) -> String {
    let named = || {
        let mut parts: Vec<&str> = id.strip_prefix("claude-")?.split('-').collect();
        let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        parts.pop_if(|p| p.len() == 8 && digits(p));
        let family = parts[0];
        let mut chars = family.chars();
        let first = chars.next().filter(|_| family.bytes().all(|b| b.is_ascii_lowercase()))?.to_ascii_uppercase();
        match parts[1..] {
            [major] if digits(major) => Some(format!("{first}{} {major}", chars.as_str())),
            [major, minor] if digits(major) && digits(minor) && minor.len() < 3 => Some(format!("{first}{} {major}.{minor}", chars.as_str())),
            _ => None,
        }
    };
    named().unwrap_or_else(|| id.to_owned())
}

/// What a waiting agent waits for, all of it.
pub fn wait_title(w: &AgentWait, zone: &Zone) -> String {
    let mut said = vec![w.reason.clone().filter(|r| !r.is_empty()).unwrap_or_else(|| "Waiting".into()), format!("until {}", zone.time(&w.until))];
    if !w.tasks.is_empty() {
        let keys: Vec<&str> = w.tasks.iter().map(|t| t.key.as_str()).collect();
        said.push(format!("or until {} {} on", keys.join(", "), if keys.len() == 1 { "moves" } else { "move" }));
    }
    said.extend(w.command.as_ref().map(|c| format!("or until `{c}` exits")));
    said.extend(w.pull_request.as_ref().map(|pr| {
        let news = pr.events.iter().filter_map(|e| match e.as_str() {
            "checks_failed" => Some("failed checks"),
            "checks_passed" => Some("passing checks"),
            "comments" => Some("new comments or reviews"),
            "conflicts" => Some("a conflict"),
            _ => None,
        });
        let news = news.collect::<Vec<_>>().join(", ");
        let has = if news.is_empty() { String::new() } else { format!("has {news}, or ") };
        format!("or until {}#{} {has}is merged or closed", pr.repo, pr.number)
    }));
    said.join(" · ")
}

pub fn idle_title(w: &BackgroundWork) -> String {
    let label = |b: &crate::model::BackgroundItem| {
        let said = [&b.description, &b.command].into_iter().flatten().find(|s| !s.is_empty()).cloned();
        said.unwrap_or_else(|| "a background command".into())
    };
    let shown: Vec<String> = w.tasks.iter().filter(|b| b.kind != "subagent").map(label).collect();
    let shown = if shown.is_empty() { String::new() } else { format!(": {}", shown.join(", ")) };
    format!("Idle: the agent has ended its turn, and its background work goes on{shown}")
}

/// What its agent is doing, in full, for the mark in a card's corner.
pub fn state_title(t: &Task, zone: &Zone) -> String {
    let doing = if merge_awaits_approval(t) {
        "Summarizing the merge"
    } else if t.merging {
        "Merging"
    } else {
        "Working"
    };
    let working = t.run_started_at.as_ref().map_or_else(|| doing.to_owned(), |at| format!("{doing} since {}", zone.date_time(at)));
    let last = zone.date_time(&t.last_activity_at);
    if t.status == Status::NeedsAttention {
        return format!("Needs your input · {}", if t.running { working.to_lowercase() } else { last });
    }
    if let Some(wait) = agent_waiting(t) {
        return wait_title(wait, zone);
    }
    if let Some(work) = t.background_work.as_ref().filter(|_| background_idle(t)) {
        return idle_title(work);
    }
    if t.running {
        return working;
    }
    match t.resolution.as_deref().filter(|_| t.status == Status::Done) {
        Some(how) => format!("Resolution: {} · {last}", resolution_label(how)),
        None => last,
    }
}

pub fn resolution_label(resolution: &str) -> &'static str {
    match resolution {
        "not_done" => "Not done",
        "wont_fix" => "Won't fix",
        _ => "Done",
    }
}

/// How the tasks of a fan-out differ: by the model each runs, and by its agent when they don't share one.
pub fn harness_labels(board: &Board, tasks: &[Arc<Task>]) -> Vec<String> {
    let config = |t: &Task| board.configs.iter().find(|c| c.host_id == t.host_id && Some(&c.id) == t.claude_config_id.as_ref());
    let first = tasks.first().and_then(|t| config(t));
    let mixed = tasks.iter().any(|t| config(t).map(|c| &c.id) != first.map(|c| &c.id));
    let label = |t: &Arc<Task>| {
        let c = config(t);
        let model = t.model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| {
            match c.map(|c| c.agent.as_str()) {
                Some("codex") => "Codex's default",
                Some("acp") => "the agent's default",
                _ => "default model",
            }
            .into()
        });
        c.filter(|_| mixed).map_or(model.clone(), |c| format!("{model} · {}", c.name))
    };
    tasks.iter().map(label).collect()
}

/// The badges of `t`, in the order a card has them.
pub fn badges(board: &Board, relations: &Relations, t: &Task, now: i64, zone: &Zone) -> Vec<Badge> {
    let mut all = Vec::new();
    kinds(relations.progress(t), t, &mut all);
    merging(board, relations, t, &mut all);
    if let Some(at) = t.limit_reset_at.as_ref().filter(|_| limit_queued(t)) {
        let left = query::resets_in(at, now).unwrap_or_else(|| zone.day_time(at));
        let title = format!("Waiting for its config's usage limit to reset ({}); its agent carries on then", zone.day_time(at));
        all.push(Badge::new(Mark::Limit, format!("usage resets {left}"), title).short(left));
    }
    if let Some(f) = &t.model_fallback {
        let (to, title) = fallback(f, zone);
        all.push(Badge::new(Mark::Fallback, to.clone(), title).short(to).tone(Tone::Amber));
    }
    all.extend(depends(board, t));
    all.extend(merges_into(board, t));
    all.extend(incoming(relations, t));
    all.extend(lands_after(board, t));
    all.extend(land_here(relations, t));
    all.extend(fanout(board, relations, t));
    all.extend(set(board, relations, t));
    all.extend(t.review.as_ref().filter(|_| shows_review(t)).map(|r| review(board, t, r)));
    if t.starred {
        all.push(Badge::new(Mark::Star, "", "Starred").tone(Tone::Amber));
    }
    if let Some(at) = &t.remind_at {
        let due = is_due(Some(at), now);
        let left = zone.reminder(at, now);
        let what = t.reminder.as_ref().filter(|r| !r.is_empty()).map_or_else(String::new, |r| format!(" · {r}"));
        let title = format!("Reminder: {left}, {}{what}", zone.date_time(at));
        let (mark, tone) = if due { (Mark::ReminderDue, Tone::Amber) } else { (Mark::Reminder, Tone::Muted) };
        all.push(Badge::new(mark, left, title).tone(tone));
    }
    all
}

fn kinds(progress: Option<Progress>, t: &Task, all: &mut Vec<Badge>) {
    let count = |badge: Badge, p: Option<Progress>| {
        match p.filter(|p| p.total > 0) {
            Some(p) => Badge { words: format!("{}/{} done", p.done, p.total), short: format!("{}/{}", p.done, p.total), ..badge },
            None => badge,
        }
        .tone(Tone::Accent)
    };
    if query::is_group_task(t) {
        let of = progress.filter(|p| p.total > 0).map_or_else(String::new, |p| format!(" ({} of {} done)", p.done, p.total));
        let title = format!("Group task: plans the work of the group's projects and creates their tasks{of}");
        all.push(count(Badge::new(Mark::Group, "group task", title), progress));
    }
    if t.kind == "task" && t.task_type.as_deref() == Some("scratch") {
        let title = "Scratch: Its agent works in its own folder, with no worktree, on whatever you ask: in a project it reads the repository, in no project it has none";
        all.push(Badge::new(Mark::Scratch, "scratch", title).tone(Tone::Accent));
    }
    for label in query::labels(t) {
        let (mark, hint) = match label {
            Kind::Plan => (Mark::Plan, "A plan its agent publishes with docs, and you iterate on together"),
            Kind::Artifact => (Mark::Artifact, "A designed page published with docs: a document, explainer, dashboard or prototype"),
            _ => (Mark::Diagram, "A diagram published with docs"),
        };
        let made = progress.filter(|p| p.total > 0 && label == Kind::Plan && !query::is_group_task(t));
        let title = match made {
            Some(p) => format!("Plan: {} of the {} tasks it created are done", p.done, p.total),
            None => format!("{}: {hint}", label.label()),
        };
        all.push(count(Badge::new(mark, label.label().to_lowercase(), title), made));
    }
}

fn merging(board: &Board, relations: &Relations, t: &Task, all: &mut Vec<Badge>) {
    let waits = relations.set_waits(board, t);
    if !waits.is_empty() {
        let at = |t: &Task| if t.status == Status::ReadyForMerge { "waiting for approval" } else { status_label(t.status) };
        let said: Vec<String> = waits.iter().map(|t| format!("{} ({})", t.key, at(t))).collect();
        let title = format!(
            "Waits for the rest of its set: {}. Once every open task of the set is in Ready for merge, each merges in its own project's queue.",
            said.join(", ")
        );
        all.push(Badge::new(Mark::SetWaits, "waits for its set", title));
    } else if merge_queued(t) && stack_wait(board, t).is_none() {
        all.push(Badge::new(Mark::Queued, "queued to merge", "Queued to merge: waits for the merge in progress in this project"));
    }
    if merge_awaits_approval(t) {
        let title = "The merge waits for your approval: its agent summarizes what will be merged, then you approve or deny it in its thread";
        all.push(Badge::new(Mark::Approval, "merge needs approval", title));
    }
    if rejoins_merge(t) {
        let title = "Stepped out of the merge queue to make changes: rejoins it when its agent is done";
        all.push(Badge::new(Mark::MergesInto, "rejoins merge queue", title));
    }
}

pub fn on_github(t: &Task) -> bool {
    t.github_stack.is_some()
}

pub fn restacker(t: &Task) -> &'static str {
    if on_github(t) { "GitHub" } else { "the board" }
}

/// Why a task that is ready for merge waits for the one below it.
pub fn stack_wait(board: &Board, t: &Task) -> Option<String> {
    let (level, below) = relations::level(board, t).filter(|_| t.status == Status::ReadyForMerge)?;
    let key = below.map_or("the task below", |b| &b.key);
    let by = restacker(t);
    match level {
        Level::On(Fate::Open) => {
            let on = if on_github(t) { "is stacked on (on GitHub)" } else { "lands after" };
            Some(format!("Waits for {key}, which it {on}, to be merged. Then {by} restacks it onto where that went, and it merges there."))
        }
        Level::Restacking => Some(format!("{key} is merged: it waits for {by} to restack it onto where that went, then merges there.")),
        Level::Conflict => Some(format!("{key} is merged, but the board couldn't restack it onto where that went: it waits for its agent to.")),
        Level::On(_) => None,
    }
}

fn number(t: &Task) -> String {
    t.number.to_string()
}

fn depends(board: &Board, t: &Task) -> Option<Badge> {
    let unmet = relations::unmet(board, t);
    let keys: Vec<&str> = unmet.iter().map(|d| d.key.as_str()).collect();
    if dependency_queued(t) {
        let which = if keys.is_empty() { "the tasks it depends on".to_owned() } else { keys.join(", ") };
        let title = format!("Queued: its agent starts once {which} {} merged", if keys.len() == 1 { "is" } else { "are" });
        return Some(Badge::new(Mark::Queued, "queued", title));
    }
    if unmet.is_empty() || t.status == Status::Done {
        return None;
    }
    let named: Vec<String> = unmet.iter().map(|d| format!("{} ({})", d.key, d.title)).collect();
    let (words, short) = match unmet[..] {
        [only] => (only.key.clone(), number(only)),
        _ => (format!("{} deps", unmet.len()), unmet.len().to_string()),
    };
    Some(Badge::new(Mark::DependsOn, words, format!("Depends on {} being merged", named.join(", "))).short(short).tone(Tone::Faint))
}

fn merges_into(board: &Board, t: &Task) -> Option<Badge> {
    let (fate, gone) = relations::target(board, t)?;
    let target = relations::find(board, t, t.merges_into.as_deref()?);
    let merged = is_merged(t);
    if t.status == Status::Done && !merged {
        return None;
    }
    let key = target.map(|t| t.key.as_str());
    let of = |x: &Arc<Task>| format!("{} ({})", x.key, x.title);
    let badge = if merged {
        let title = format!("Merged into {}", target.map_or_else(|| "a task that's since been deleted".into(), of));
        let short = target.map_or_else(|| "a deleted task".into(), |t| number(t));
        Badge::new(Mark::MergesInto, format!("merged into {}", key.unwrap_or("a deleted task")), title).short(short).tone(Tone::Good)
    } else if fate == Fate::Deleted {
        let title = "The task this one merges into was deleted: its merge waits until you choose where it goes now (in its details)";
        Badge::new(Mark::MergesInto, "target deleted", title).short("target deleted").tone(Tone::Attention)
    } else if fate == Fate::Closed {
        let by_way = target.filter(|t| gone.is_some_and(|g| g.id != t.id)).map_or_else(String::new, |t| format!(" by way of {}", t.key));
        let title = format!(
            "{}, which this merges into{by_way}, was closed without being merged: its merge waits until you choose where it goes now (in its details)",
            gone.map_or_else(String::new, of)
        );
        let closed = gone.map_or("", |g| &g.key);
        Badge::new(Mark::MergesInto, format!("{closed} closed"), title)
            .short(format!("{} closed", gone.map_or_else(String::new, |g| number(g))))
            .tone(Tone::Attention)
    } else {
        let named = target.map_or_else(String::new, of);
        let title = if fate == Fate::Merged {
            format!("Merges into {named}, which is merged: it goes where that went")
        } else {
            let key = key.unwrap_or("");
            format!("Merges into {key}'s branch ({}) rather than the base branch", target.map_or("", |t| &t.title))
        };
        Badge::new(Mark::MergesInto, format!("→ {}", key.unwrap_or("")), title).short(format!("→ {}", target.map_or_else(String::new, |t| number(t))))
    };
    Some(badge.opens(target))
}

fn incoming(relations: &Relations, t: &Task) -> Option<Badge> {
    let all = relations.incoming(t);
    let done = all.iter().filter(|t| is_merged(t)).count();
    let lines: Vec<String> = all.iter().map(|t| format!("{} {} ({})", t.key, t.title, fate_label(t))).collect();
    let title = format!("Merging into this task's branch:\n{}", lines.join("\n"));
    let badge = Badge::new(Mark::MergesHere, format!("{done}/{} merged", all.len()), title).short(format!("{done}/{}", all.len()));
    (!all.is_empty()).then(|| badge.tone(if done == all.len() { Tone::Good } else { Tone::Muted }))
}

fn lands_after(board: &Board, t: &Task) -> Option<Badge> {
    let (level, below) = relations::level(board, t).filter(|(level, _)| t.status != Status::Done && *level != Level::On(Fate::Merged))?;
    let key = below.map_or("The task below", |b| &b.key);
    let title = below.map_or("", |b| &b.title);
    let near = below.map_or_else(String::new, |b| number(b));
    let by = restacker(t);
    let waits = level == Level::On(Fate::Open) && t.status == Status::ReadyForMerge;
    let also = if waits { ", which it waits for" } else { "" };
    let (before, after, said) = match level {
        Level::Restacking => ("restacking", "", format!("{key} is merged: {by} is restacking this onto where it went")),
        Level::Conflict => ("restack conflict", "", format!("{key} is merged, but the board couldn't restack this onto where it went: its agent is asked to")),
        Level::On(Fate::Deleted) => {
            ("below deleted", "", "The task this landed after was deleted: its merge waits until you choose where it goes now (in its details)".into())
        }
        Level::On(Fate::Closed) => (
            "",
            " closed",
            format!(
                "{key} ({title}), which this lands after, was closed without being merged: its merge waits until you choose where it goes now (in its details)"
            ),
        ),
        Level::On(_) if on_github(t) => (
            if waits { "waits for " } else { "stacked on " },
            "",
            format!(
                "Stacked on {key} ({title}) on GitHub: its pull request is in a GitHub stack with {key}'s, and it merges after it{also}. Once {key} is merged, GitHub restacks it."
            ),
        ),
        Level::On(_) => (
            if waits { "waits for " } else { "after " },
            "",
            format!(
                "Lands after {key} ({title}): its pull request targets that branch, and it merges after {key}{also}. It's an ordinary pull request, not in a stack on GitHub: the board restacks it once {key} is merged."
            ),
        ),
    };
    let names = !matches!(level, Level::Restacking | Level::Conflict | Level::On(Fate::Deleted));
    let with = |which: &str| if names { format!("{before}{which}{after}") } else { before.to_owned() };
    let held = level == Level::Conflict || matches!(level, Level::On(fate) if fate.holds());
    let mark = if on_github(t) { Mark::StackedOn } else { Mark::LandsAfter };
    let badge = Badge::new(mark, with(below.map_or("", |b| &b.key)), said).short(with(&near));
    Some(badge.tone(if held { Tone::Attention } else { Tone::Muted }).opens(below))
}

fn land_here(relations: &Relations, t: &Task) -> Option<Badge> {
    let levels = relations.open_levels(t);
    if levels.is_empty() || t.status == Status::Done {
        return None;
    }
    let stacked = levels.iter().all(|t| on_github(t));
    let line = |t: &&Arc<Task>| format!("{} {} ({}{})", t.key, t.title, fate_label(t), if on_github(t) { ", stacked on it on GitHub" } else { "" });
    let title = format!("Landing after this task:\n{}", levels.iter().map(line).collect::<Vec<_>>().join("\n"));
    let (mark, word) = if stacked { (Mark::StackedHere, "stacked") } else { (Mark::LandHere, "after") };
    Some(Badge::new(mark, format!("{} {word}", levels.len()), title).short(levels.len().to_string()))
}

fn fanout(board: &Board, relations: &Relations, t: &Task) -> Option<Badge> {
    let all = relations.fanout(t);
    if all.len() < 2 {
        return None;
    }
    let labels = harness_labels(board, all);
    let own = all.iter().position(|x| x.id == t.id).map_or_else(String::new, |i| labels[i].clone());
    let others: Vec<String> = all.iter().zip(&labels).filter(|(x, _)| x.id != t.id).map(|(x, l)| format!("{} ({l})", x.key)).collect();
    let title = format!("Made from the same prompt as {}\n\nClick to compare them.", others.join(", "));
    Some(Badge { goes: Goes::Compare, ..Badge::new(Mark::Fanout, own.clone(), title).short(own) })
}

fn set(board: &Board, relations: &Relations, t: &Task) -> Option<Badge> {
    let all = relations.set(board, t);
    if all.len() < 2 {
        return None;
    }
    let lead = t.lead_id.is_none();
    let name = |t: &Task| board.projects.iter().find(|p| p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref()).map(|p| p.name.clone());
    let others: Vec<String> = all
        .iter()
        .map(|t| {
            let project = name(t).map_or_else(String::new, |n| format!(" ({n})"));
            format!("{}{project}{}", t.key, if t.lead_id.is_none() { ", the lead" } else { "" })
        })
        .collect();
    let place = format!("{} of {}", all.iter().position(|x| x.id == t.id).map_or(0, |i| i + 1), all.len());
    let title = format!("{} of tasks across repositories, on one branch: {}", if lead { "The lead of a set" } else { "In a set" }, others.join(", "));
    let (mark, tone) = if lead { (Mark::Lead, Tone::Accent) } else { (Mark::InSet, Tone::Muted) };
    Some(Badge::new(mark, if lead { format!("{place} lead") } else { place.clone() }, title).short(place).tone(tone))
}

pub fn shows_review(t: &Task) -> bool {
    t.review.as_ref().is_some_and(|r| r.state == "running" || (!t.running && t.status != Status::Done))
}

/// A review in a word and a line: what its badge, its bar and its section say.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub mark: Mark,
    pub label: String,
    pub headline: String,
    pub title: String,
    pub tone: Tone,
}

/// One reviewer's part, or the whole of a review: `threads` are those of its reviewers that are still at it.
pub fn describe_review(state: &str, summary: Option<&str>, issues: usize, threads: &[&Arc<Task>], done: usize, of: usize) -> Said {
    let say = |mark, label: &str, headline: &str, title: &str, tone| Said {
        mark,
        label: label.into(),
        headline: headline.into(),
        title: summary.filter(|s| !s.is_empty()).unwrap_or(title).into(),
        tone,
    };
    match state {
        "running" => match threads.iter().find_map(|t| t.attention_reason.as_ref().filter(|_| t.running)) {
            Some(why) => Said {
                title: format!("The reviewer is waiting: {why}"),
                ..say(Mark::Issues, "review waiting", "The reviewer is waiting for you", "", Tone::Attention)
            },
            None => {
                let progress = if of > 1 { format!(" {done}/{of}") } else { String::new() };
                let title =
                    if of > 1 { format!("{of} reviewers are checking this task's changes") } else { "A reviewer is checking this task's changes".into() };
                Said { title, ..say(Mark::Reviewing, &format!("reviewing{progress}"), &format!("Reviewing…{progress}"), "", Tone::Review) }
            }
        },
        "passed" => say(Mark::Reviewed, "reviewed", "No serious issues", "The review found no serious issues", Tone::Good),
        "issues" => {
            let found = format!("Found {}", plural(issues, "serious issue"));
            say(Mark::Issues, &plural(issues, "issue"), &found, "The review found serious issues", Tone::Attention)
        }
        "failed" => say(Mark::ReviewEnded, "review failed", "Review failed", "The review didn't finish", Tone::Faint),
        _ => say(Mark::ReviewEnded, "review stopped", "Review stopped", "The review was stopped", Tone::Faint),
    }
}

/// The whole of a task's review.
pub fn review_said(board: &Board, t: &Task, r: &Review) -> Said {
    let at_it: Vec<&str> = match r.reviewers[..] {
        [] => vec![r.thread_id.as_str()].into_iter().filter(|_| r.state == "running").collect(),
        _ => r.reviewers.iter().filter(|p| p.state == "running").map(|p| p.thread_id.as_str()).collect(),
    };
    let of = r.reviewers.len().max(1);
    let threads: Vec<&Arc<Task>> = at_it.iter().filter_map(|id| relations::find(board, t, id)).collect();
    describe_review(&r.state, r.summary.as_deref(), r.issues.len(), &threads, of - at_it.len().min(of), of)
}

/// The reviewer's thread that says most: one with issues, else one that is still at it.
pub fn review_thread(r: &Review) -> &str {
    let of = |state: &str| r.reviewers.iter().find(|p| p.state == state);
    of("issues").or_else(|| of("running")).or(r.reviewers.first()).map_or(&r.thread_id, |p| &p.thread_id)
}

fn review(board: &Board, t: &Task, r: &Review) -> Badge {
    let said = review_said(board, t, r);
    let short = if r.state == "issues" { r.issues.len().to_string() } else { String::new() };
    let title = format!("Review: {}\n{}\n\nClick to open the review thread.", said.label, said.title);
    Badge { goes: Goes::Task(review_thread(r).to_owned()), ..Badge::new(said.mark, said.label, title).short(short).tone(said.tone) }
}

/// The address of the stack on GitHub that `t`'s pull request is in.
pub fn github_stack_url(t: &Task) -> Option<String> {
    let (stack, url) = (t.github_stack.as_ref()?, t.pr_url.as_ref()?);
    let (repo, number) = url.split_once("/pull/")?;
    number.starts_with(|c: char| c.is_ascii_digit()).then(|| format!("{repo}/stack/{stack}"))
}

/// Whether `t` lands after another task at all.
pub fn is_level(t: &Task) -> bool {
    below_id(t).is_some()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::logic::board::iso;
    use crate::model::Project;

    const NOW: i64 = 1_795_000_000_000;

    fn task(id: &str, number: u64, more: Value) -> Arc<Task> {
        let mut v = json!({ "id": id, "host_id": "h", "project_id": "x", "kind": "task", "status": "todo", "number": number, "key": format!("X-{number}"), "title": id });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(serde_json::from_value(v).unwrap())
    }

    /// What the badges of the first task say, wide and narrow.
    fn said(tasks: &[Arc<Task>]) -> Vec<(String, String)> {
        of(tasks).into_iter().map(|b| (b.words, b.short)).collect()
    }

    fn of(tasks: &[Arc<Task>]) -> Vec<Badge> {
        let project = Project { host_id: "h".into(), id: "x".into(), name: "Site".into(), ..Project::default() };
        let b = Board { projects: vec![project], tasks: tasks.iter().map(|t| ((t.host_id.clone(), t.id.clone()), t.clone())).collect(), ..Board::default() };
        badges(&b, &Relations::new(&b), &tasks[0], NOW, &Zone::default())
    }

    fn pair(words: &str, short: &str) -> Vec<(String, String)> {
        vec![(words.into(), short.into())]
    }

    #[test]
    fn a_model_is_called_what_people_call_it() {
        let names = ["claude-opus-5-6", "claude-sonnet-4-20250514", "claude-fable-5", "gpt-6-codex", "claude-3-5-sonnet", "claude-"];
        assert_eq!(names.map(model_name), ["Opus 5.6", "Sonnet 4", "Fable 5", "gpt-6-codex", "claude-3-5-sonnet", "claude-"]);
    }

    #[test]
    fn an_ordinary_task_has_no_badges() {
        assert!(of(&[task("a", 1, json!({}))]).is_empty());
    }

    #[test]
    fn a_plan_counts_the_tasks_it_made() {
        let plan = task("a", 1, json!({ "labels": ["plan"] }));
        assert_eq!(said(std::slice::from_ref(&plan)), pair("plan", ""));
        let made = |id: &str, status: &str| task(id, 2, json!({ "created_by": "a", "status": status }));
        let all = of(&[plan, made("b", "done"), made("c", "todo")]);
        assert_eq!((all[0].words.as_str(), all[0].short.as_str()), ("1/2 done", "1/2"));
        assert_eq!(all[0].title, "Plan: 1 of the 2 tasks it created are done");
    }

    #[test]
    fn what_is_not_merged_yet_is_named_or_counted() {
        let on = |ids: Value| task("a", 1, json!({ "depends_on": ids }));
        let (b, c) = (task("b", 2, json!({})), task("c", 3, json!({ "status": "done" })));
        assert_eq!(said(&[on(json!(["b", "c"])), b.clone(), c]), pair("X-2", "2"));
        assert_eq!(said(&[on(json!(["b", "d"])), b.clone(), task("d", 4, json!({}))]), pair("2 deps", "2"));
        let queued = task("a", 1, json!({ "depends_on": ["b"], "waiting": true, "status": "in_progress" }));
        assert_eq!(of(&[queued, b])[0].title, "Queued: its agent starts once X-2 is merged");
    }

    #[test]
    fn a_merge_target_says_what_became_of_it() {
        let into = |status: &str| task("a", 1, json!({ "merges_into": "b", "status": status }));
        let b = |more: Value| task("b", 2, more);
        let open = of(&[into("todo"), b(json!({}))]);
        assert_eq!((open[0].words.as_str(), &open[0].goes), ("→ X-2", &Goes::Task("b".into())));
        assert_eq!(said(&[into("done"), b(json!({}))]), pair("merged into X-2", "2"));
        let closed = of(&[into("todo"), b(json!({ "status": "done", "resolution": "wont_fix" }))]);
        assert_eq!((closed[0].words.as_str(), closed[0].tone), ("X-2 closed", Tone::Attention));
        assert_eq!(said(&[into("todo")]), pair("target deleted", "target deleted"));
        assert_eq!(said(&[b(json!({})), into("done")]), pair("1/1 merged", "1/1"));
    }

    #[test]
    fn a_level_says_which_it_lands_after_and_why_it_waits() {
        let up = |more: Value| {
            let mut v = json!({ "start_from": { "type": "task", "task_id": "b" } });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            task("a", 1, v)
        };
        let b = task("b", 2, json!({}));
        assert_eq!(said(&[up(json!({})), b.clone()]), pair("after X-2", "after 2"));
        assert_eq!(said(&[up(json!({ "github_stack": 7 })), b.clone()]), pair("stacked on X-2", "stacked on 2"));
        let ready = of(&[up(json!({ "status": "ready_for_merge", "merging": true })), b.clone()]);
        assert_eq!(ready.iter().map(|b| b.words.as_str()).collect::<Vec<_>>(), ["waits for X-2"], "it isn't said to be queued too");
        assert_eq!(said(&[up(json!({ "restack": "conflict" })), b.clone()]), pair("restack conflict", "restack conflict"));
        assert_eq!(said(&[b, up(json!({}))]), pair("1 after", "1"));
    }

    #[test]
    fn a_set_says_its_place_and_who_leads() {
        let (lead, other) = (task("a", 1, json!({})), task("b", 2, json!({ "lead_id": "a" })));
        assert_eq!(said(&[lead.clone(), other.clone()]), pair("1 of 2 lead", "1 of 2"));
        let of = of(&[other, lead]);
        assert_eq!(of[0].title, "In a set of tasks across repositories, on one branch: X-1 (Site), the lead, X-2 (Site)");
    }

    #[test]
    fn a_review_says_how_far_it_is_and_opens_the_thread_that_matters() {
        let with = |review: Value, status: &str| task("a", 1, json!({ "review": review, "status": status }));
        let two =
            json!({ "thread_id": "r", "state": "running", "reviewers": [{ "thread_id": "r", "state": "passed" }, { "thread_id": "q", "state": "running" }] });
        let running = of(&[with(two.clone(), "in_review")]);
        assert_eq!((running[0].words.as_str(), &running[0].goes), ("reviewing 1/2", &Goes::Task("q".into())));
        let asks = task("q", 9, json!({ "kind": "review", "running": true, "attention_reason": "May I?" }));
        assert_eq!(said(&[with(two, "in_review"), asks]), pair("review waiting", ""));
        let issues = json!({ "thread_id": "r", "state": "issues", "issues": ["x"] });
        assert_eq!(said(&[with(issues.clone(), "in_review")]), pair("1 issue", "1"));
        assert!(said(&[with(issues, "done")]).is_empty());
    }

    #[test]
    fn stars_and_reminders_come_last() {
        let t = |after: i64| task("a", 1, json!({ "starred": true, "remind_at": iso(NOW + after), "reminder": "Ask" }));
        assert_eq!(said(&[t(3_600_000)]), [("".into(), "".into()), ("in 1h".into(), "".into())]);
        let due = of(&[t(-1)]);
        assert_eq!((due[1].mark, due[1].words.as_str()), (Mark::ReminderDue, "due"));
        assert!(due[1].title.ends_with("· Ask"));
    }

    #[test]
    fn a_wait_says_all_that_ends_it() {
        let w: AgentWait = serde_json::from_value(json!({
            "reason": "CI", "until": iso(NOW), "tasks": [{ "id": "b", "key": "X-2" }], "command": "make",
            "pull_request": { "repo": "a/b", "number": 5, "events": ["checks_failed", "comments"] }
        }))
        .unwrap();
        let until = Zone::default().time(&iso(NOW));
        let all = format!(
            "CI · until {until} · or until X-2 moves on · or until `make` exits · or until a/b#5 has failed checks, new comments or reviews, or is merged or closed"
        );
        assert_eq!(wait_title(&w, &Zone::default()), all);
        assert_eq!(idle_title(&BackgroundWork::default()), "Idle: the agent has ended its turn, and its background work goes on");
    }
}
