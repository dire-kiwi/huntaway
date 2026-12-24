//! What a board is narrowed to and how its cards are sorted, ported from apps/web/src/components/board/boardQuery.ts, and
//! the rules of packages/client/src/logic.ts that a card's badges go by.

use std::cmp::Ordering;
use std::sync::Arc;

use super::board::epoch_ms;
use crate::model::{PrChecks, Status, Task};

/// What a task is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Code,
    Group,
    Plan,
    Artifact,
    Diagram,
    Scratch,
}

impl Kind {
    pub const ALL: [Self; 6] = [Self::Code, Self::Group, Self::Plan, Self::Artifact, Self::Diagram, Self::Scratch];

    pub fn label(self) -> &'static str {
        match self {
            Self::Code => "Code task",
            Self::Group => "Group task",
            Self::Plan => "Plan",
            Self::Artifact => "Artifact",
            Self::Diagram => "Diagram",
            Self::Scratch => "Scratch",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flag {
    Running,
    Starred,
    Pr,
    Reminder,
}

impl Flag {
    pub const ALL: [Self; 4] = [Self::Running, Self::Starred, Self::Pr, Self::Reminder];

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Agent running",
            Self::Starred => "Starred",
            Self::Pr => "Has a pull request",
            Self::Reminder => "Has a reminder",
        }
    }

    fn is_on(self, t: &Task) -> bool {
        match self {
            Self::Running => t.running,
            Self::Starred => t.starred,
            Self::Pr => some(t.pr_url.as_ref()),
            Self::Reminder => some(t.remind_at.as_ref()),
        }
    }
}

fn some(text: Option<&String>) -> bool {
    text.is_some_and(|t| !t.is_empty())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    #[default]
    Manual,
    Activity,
    Newest,
    Oldest,
    Title,
    Cost,
}

impl Sort {
    pub const ALL: [Self; 6] = [Self::Manual, Self::Activity, Self::Newest, Self::Oldest, Self::Title, Self::Cost];

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual (drag to order)",
            Self::Activity => "Latest activity",
            Self::Newest => "Newest first",
            Self::Oldest => "Oldest first",
            Self::Title => "Title",
            Self::Cost => "Cost",
        }
    }

    /// Its name where the choice is kept; the web board's.
    pub fn id(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Activity => "activity",
            Self::Newest => "newest",
            Self::Oldest => "oldest",
            Self::Title => "title",
            Self::Cost => "cost",
        }
    }

    pub fn of(id: &str) -> Self {
        Self::ALL.into_iter().find(|s| s.id() == id).unwrap_or_default()
    }

    /// Leaves cards that are alike in the order they have.
    pub fn apply(self, tasks: &mut [Arc<Task>]) {
        match self {
            Self::Manual => {}
            Self::Activity => tasks.sort_by(|a, b| b.last_activity_at.cmp(&a.last_activity_at)),
            Self::Newest => tasks.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
            Self::Oldest => tasks.sort_by(|a, b| a.created_at.cmp(&b.created_at)),
            Self::Title => tasks.sort_by(|a, b| by_name(&a.title, &b.title)),
            Self::Cost => tasks.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd)),
        }
    }
}

/// Without regard to case, and numbers by their value: "alpha 9" before "Alpha 10".
pub fn by_name(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut a, mut b) = (a.as_str(), b.as_str());
    loop {
        let ((x, rest_a), (y, rest_b)) = (chunk(a), chunk(b));
        let order = match (x.parse::<u128>(), y.parse::<u128>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if order != Ordering::Equal || x.is_empty() {
            return order;
        }
        (a, b) = (rest_a, rest_b);
    }
}

/// The run of digits `text` starts with, else its first character.
fn chunk(text: &str) -> (&str, &str) {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    text.split_at(if digits > 0 { digits } else { text.chars().next().map_or(0, char::len_utf8) })
}

/// What a board is narrowed to: any of each list that isn't empty, and every flag.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Query {
    pub statuses: Vec<Status>,
    pub kinds: Vec<Kind>,
    /// By `(host id, project id)`; `None` for the tasks of no project.
    pub projects: Vec<Option<(String, String)>>,
    pub flags: Vec<Flag>,
}

/// Takes `value` out of `list`, or puts it in.
pub fn toggle<T: PartialEq>(list: &mut Vec<T>, value: T) {
    match list.iter().position(|v| *v == value) {
        Some(at) => drop(list.remove(at)),
        None => list.push(value),
    }
}

impl Query {
    pub fn count(&self) -> usize {
        self.statuses.len() + self.kinds.len() + self.projects.len() + self.flags.len()
    }

    pub fn is_on(&self) -> bool {
        self.count() > 0
    }

    pub fn shows_status(&self, status: Status) -> bool {
        self.statuses.is_empty() || self.statuses.contains(&status)
    }

    /// It is asked for by name.
    pub fn shows_only(&self, status: Status) -> bool {
        self.statuses.contains(&status)
    }

    /// Whether `t` stays, whatever its status is: a status that isn't shown has no column.
    pub fn keeps(&self, t: &Task) -> bool {
        let project = t.project_id.as_ref().map(|p| (t.host_id.clone(), p.clone()));
        (self.kinds.is_empty() || kinds(t).iter().any(|k| self.kinds.contains(k)))
            && (self.projects.is_empty() || self.projects.contains(&project))
            && self.flags.iter().all(|f| f.is_on(t))
    }
}

/// `plan`, `artifact` and `diagram`, in that order, as far as the task has them.
pub fn labels(t: &Task) -> Vec<Kind> {
    let has = |l: &str| t.kind == "task" && t.labels.iter().any(|x| x == l);
    [("plan", Kind::Plan), ("artifact", Kind::Artifact), ("diagram", Kind::Diagram)].into_iter().filter(|(l, _)| has(l)).map(|(_, k)| k).collect()
}

/// It has a folder for its documents and no code.
pub fn documents_only(t: &Task) -> bool {
    t.kind == "task" && !matches!(t.task_type.as_deref(), Some("scratch" | "assistant")) && some(t.work_dir.as_ref())
}

pub fn is_group_task(t: &Task) -> bool {
    t.kind == "task" && t.project_id.is_none() && some(t.group_name.as_ref())
}

pub fn kinds(t: &Task) -> Vec<Kind> {
    let labels = labels(t);
    let first = if t.project_id.is_none() && some(t.group_name.as_ref()) {
        Kind::Group
    } else if t.task_type.as_deref() == Some("scratch") {
        Kind::Scratch
    } else if documents_only(t) {
        labels.first().copied().unwrap_or(Kind::Code)
    } else {
        Kind::Code
    };
    let mut all = vec![first];
    all.extend(labels.into_iter().filter(|l| *l != first));
    all
}

/// It is ready for merge, and its merge waits for a person to say yes.
pub fn merge_awaits_approval(t: &Task) -> bool {
    t.merging && t.merge_approval.as_deref() == Some("pending")
}

pub fn merge_queued(t: &Task) -> bool {
    t.merging && t.status == Status::ReadyForMerge && !t.running && !merge_awaits_approval(t)
}

pub fn rejoins_merge(t: &Task) -> bool {
    t.remerge && matches!(t.status, Status::InProgress | Status::NeedsAttention)
}

fn held(t: &Task) -> bool {
    t.waiting && t.status == Status::InProgress && !t.running
}

/// Its agent starts once the tasks it depends on are merged.
pub fn dependency_queued(t: &Task) -> bool {
    held(t) && !some(t.limit_reset_at.as_ref())
}

/// Its agent carries on once its config's usage limit is over.
pub fn limit_queued(t: &Task) -> bool {
    held(t) && some(t.limit_reset_at.as_ref())
}

pub fn is_merged(t: &Task) -> bool {
    t.status == Status::Done && t.resolution.as_deref().unwrap_or("done") == "done"
}

/// `github.com/owner/name#12` of a pull request's address.
fn pr_key(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?.to_lowercase();
    let mut parts = rest.strip_prefix("www.").unwrap_or(&rest).split('/');
    let (host, owner, name) = (parts.next()?, parts.next()?, parts.next()?);
    let (pull, number) = (parts.next()?, parts.next()?);
    let digits: String = number.chars().take_while(char::is_ascii_digit).collect();
    let whole = ![host, owner, name, &digits].iter().any(|p| p.is_empty());
    (pull == "pull" && whole).then(|| format!("{host}/{owner}/{name}#{digits}"))
}

/// The checks of the task's pull request, unless they are still those of one it had before.
pub fn pr_checks(t: &Task) -> Option<&PrChecks> {
    let checks = t.pr_checks.as_ref()?;
    let of = pr_key(t.pr_url.as_deref()?)?;
    (pr_key(&checks.url)? == of).then_some(checks)
}

pub fn failed_checks(t: &Task) -> Option<&PrChecks> {
    pr_checks(t).filter(|c| c.outcome == "failed" && t.status != Status::Done)
}

/// How long until `iso`, in minutes rounded up: `now`, `12m`, `3h 5m`. None from a day on, when the day itself says more.
pub fn resets_in(iso: &str, now: i64) -> Option<String> {
    let ms = epoch_ms(iso)? - now;
    if ms <= 0 {
        return Some("now".into());
    }
    let minutes = (ms + 59_999) / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, m) => Some(format!("{m}m")),
        (h, _) if h >= 24 => None,
        (h, 0) => Some(format!("{h}h")),
        (h, m) => Some(format!("{h}h {m}m")),
    }
}

/// `text` cut where the words of a search start and end, each piece with whether it is one of them.
pub fn highlighted(text: &str, words: &[String]) -> Vec<(String, bool)> {
    let lower: Vec<char> = text.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect();
    let mut marked = vec![false; lower.len()];
    for word in words {
        let word: Vec<char> = word.chars().collect();
        if word.is_empty() {
            continue;
        }
        for at in 0..(lower.len() + 1).saturating_sub(word.len()) {
            if lower[at..at + word.len()] == word[..] {
                marked[at..at + word.len()].fill(true);
            }
        }
    }
    let mut runs: Vec<(String, bool)> = Vec::new();
    for (c, on) in text.chars().zip(marked) {
        match runs.last_mut() {
            Some((run, was)) if *was == on => run.push(c),
            _ => runs.push((c.into(), on)),
        }
    }
    runs
}

/// The words of a search, as [`highlighted`] and [`snippet`] take them.
pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split_whitespace().map(str::to_owned).collect()
}

/// The part of `text` around the first of `words` in it, on one line.
pub fn snippet(text: &str, words: &[String]) -> Option<String> {
    const WIDTH: usize = 90;
    let chars: Vec<char> = text.chars().collect();
    let lower: String = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let at = words.iter().filter_map(|w| lower.find(w.as_str())).min()?;
    let start = lower[..at].chars().count().saturating_sub(30);
    let end = (start + WIDTH).min(chars.len());
    let part = chars[start..end].iter().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!("{}{part}{}", if start > 0 { "…" } else { "" }, if end < chars.len() { "…" } else { "" }))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::logic::board::iso;

    fn task(more: Value) -> Task {
        let mut v = json!({ "id": "t", "host_id": "h", "project_id": "x", "kind": "task", "status": "todo" });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_task_is_of_its_kind_and_of_each_label() {
        assert_eq!(kinds(&task(json!({}))), [Kind::Code]);
        assert_eq!(kinds(&task(json!({ "labels": ["diagram", "plan"] }))), [Kind::Code, Kind::Plan, Kind::Diagram]);
        assert_eq!(kinds(&task(json!({ "labels": ["artifact"], "work_dir": "docs" }))), [Kind::Artifact]);
        assert_eq!(kinds(&task(json!({ "project_id": null, "group_name": "Apps", "labels": ["plan"] }))), [Kind::Group, Kind::Plan]);
        assert_eq!(kinds(&task(json!({ "task_type": "scratch", "work_dir": "x" }))), [Kind::Scratch]);
        assert!(labels(&task(json!({ "kind": "review", "labels": ["plan"] }))).is_empty());
    }

    #[test]
    fn a_query_keeps_any_of_each_list_and_every_flag() {
        let plain = task(json!({}));
        let mut q = Query::default();
        assert!(!q.is_on() && q.keeps(&plain) && q.shows_status(Status::Done));
        toggle(&mut q.kinds, Kind::Plan);
        toggle(&mut q.kinds, Kind::Scratch);
        assert!(!q.keeps(&plain) && q.keeps(&task(json!({ "labels": ["plan"] }))) && q.keeps(&task(json!({ "task_type": "scratch" }))));
        toggle(&mut q.kinds, Kind::Plan);
        assert_eq!(q.kinds, [Kind::Scratch]);

        let q = Query { projects: vec![Some(("h".into(), "x".into()))], ..Query::default() };
        assert!(q.keeps(&plain) && !q.keeps(&task(json!({ "host_id": "g" }))) && !q.keeps(&task(json!({ "project_id": null }))));
        assert!(Query { projects: vec![None], ..Query::default() }.keeps(&task(json!({ "project_id": null }))));

        let q = Query { flags: vec![Flag::Running, Flag::Pr], statuses: vec![Status::Todo], ..Query::default() };
        assert!(q.keeps(&task(json!({ "running": true, "pr_url": "u" }))) && !q.keeps(&task(json!({ "running": true }))));
        assert_eq!((q.count(), q.shows_status(Status::Todo), q.shows_status(Status::Done)), (3, true, false));
    }

    #[test]
    fn sorts_as_the_web_board_does() {
        let t = |id: &str, title: &str, at: &str, cost: f64| {
            Arc::new(task(json!({ "id": id, "title": title, "created_at": at, "last_activity_at": at, "cost_usd": cost })))
        };
        let all = [t("a", "Step 10", "2026-01-02", 1.0), t("b", "step 9", "2026-01-03", 5.0), t("c", "Alpha", "2026-01-01", 1.0)];
        let by = |sort: Sort| {
            let mut tasks = all.to_vec();
            sort.apply(&mut tasks);
            tasks.iter().map(|t| t.id.clone()).collect::<String>()
        };
        assert_eq!(Sort::ALL.map(by), ["abc", "bac", "bac", "cab", "cba", "bac"]);
        assert!(Sort::ALL.into_iter().all(|s| Sort::of(s.id()) == s) && Sort::of("?") == Sort::Manual);
    }

    #[test]
    fn says_what_a_merge_and_a_start_wait_for() {
        let merging = |more: Value| {
            let mut v = json!({ "status": "ready_for_merge", "merging": true });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            task(v)
        };
        assert!(merge_queued(&merging(json!({}))) && !merge_queued(&merging(json!({ "running": true }))));
        let asks = merging(json!({ "merge_approval": "pending" }));
        assert!(merge_awaits_approval(&asks) && !merge_queued(&asks));
        assert!(rejoins_merge(&task(json!({ "remerge": true, "status": "in_progress" }))) && !rejoins_merge(&task(json!({ "remerge": true }))));
        let waits = json!({ "waiting": true, "status": "in_progress" });
        assert!(dependency_queued(&task(waits)) && !limit_queued(&task(json!({ "waiting": true }))));
        let limited = task(json!({ "waiting": true, "status": "in_progress", "limit_reset_at": "2026-01-01T00:00:00Z" }));
        assert!(limit_queued(&limited) && !dependency_queued(&limited));
        assert!(is_merged(&task(json!({ "status": "done" }))) && !is_merged(&task(json!({ "status": "done", "resolution": "wont_fix" }))));
    }

    #[test]
    fn checks_are_those_of_the_pull_request_it_has_now() {
        let with = |url: &str, status: &str| {
            task(json!({ "status": status, "pr_url": url, "pr_checks": { "url": "https://github.com/A/b/pull/12", "outcome": "failed" } }))
        };
        assert!(failed_checks(&with("https://www.github.com/a/B/pull/12/files", "in_review")).is_some());
        assert!(pr_checks(&with("https://github.com/a/b/pull/13", "in_review")).is_none());
        let done = with("https://github.com/a/b/pull/12", "done");
        assert!(pr_checks(&done).is_some() && failed_checks(&done).is_none());
        assert!(pr_checks(&with("https://example.com/12", "todo")).is_none());
    }

    #[test]
    fn marks_and_quotes_what_a_search_found() {
        let on = |text: &str, find: &str| highlighted(text, &words(find)).into_iter().map(|(t, m)| if m { format!("[{t}]") } else { t }).collect::<String>();
        assert_eq!(on("Fix the Login page", "log PAGE"), "Fix the [Log]in [page]");
        assert_eq!(on("İstanbul é", "é"), "İstanbul [é]");
        assert_eq!((on("aaa", "aa"), on("a", "abc"), on("", "a")), ("[aaa]".into(), "a".into(), String::new()));
        let long = format!("{}needle\n  in it {}", "x".repeat(50), "y".repeat(100));
        let said = snippet(&long, &words("needle")).unwrap();
        assert!(said.starts_with(&format!("…{}needle in it y", "x".repeat(30))) && said.ends_with("y…"), "{said}");
        assert_eq!((snippet("short one", &words("one")).as_deref(), snippet("short", &words("one"))), (Some("short one"), None));
    }

    #[test]
    fn says_when_a_limit_is_over() {
        let now = 1_795_000_000_000;
        let said = [0, 5, 600, 7201, 7200, 90_000].map(|s| resets_in(&iso(now + s * 1000), now));
        assert_eq!(said.each_ref().map(Option::as_deref), [Some("now"), Some("1m"), Some("10m"), Some("2h 1m"), Some("2h"), None]);
        assert_eq!(resets_in("soon", now), None);
    }
}
