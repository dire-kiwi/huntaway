//! What the lists show and in what order. Ported from apps/mobile/src/logic/board.ts, the parts of
//! packages/client/src/logic.ts it uses, and the profile rules of apps/mobile/src/state/board.ts.

use std::sync::Arc;

use crate::model::{AgentWait, Profile, Project, Prompt, Status, Task};

/// The order the Tasks tab lists statuses in.
pub const STATUS_ORDER: [Status; 7] =
    [Status::NeedsAttention, Status::InProgress, Status::InReview, Status::ReadyForMerge, Status::Todo, Status::Backlog, Status::Done];
/// The order "Move to" lists them in (`STATUSES` in packages/client/src/logic.ts).
pub const STATUSES: [Status; 7] =
    [Status::Todo, Status::InProgress, Status::NeedsAttention, Status::InReview, Status::ReadyForMerge, Status::Done, Status::Backlog];
pub const DONE_SHOWN: usize = 20;
pub const FOLDED: [Status; 2] = [Status::Backlog, Status::Done];
pub const QUESTION_TOOLS: [&str; 2] = ["AskUserQuestion", "request_user_input"];

pub fn status_label(status: Status) -> &'static str {
    match status {
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
        Status::Backlog => "Backlog",
    }
}

pub fn unread_in_review(t: &Task) -> bool {
    t.status == Status::InReview && t.review_unread
}

/// What a running agent waits for, if it does.
pub fn agent_waiting(t: &Task) -> Option<&AgentWait> {
    t.agent_wait.as_ref().filter(|_| t.running)
}

/// The agent has ended its turn and only its background work goes on.
pub fn background_idle(t: &Task) -> bool {
    t.running && t.background_work.as_ref().is_some_and(|w| w.idle)
}

pub fn agent_working(t: &Task) -> bool {
    t.running && agent_waiting(t).is_none() && !background_idle(t)
}

#[derive(Clone, Debug, PartialEq)]
pub enum InboxKind {
    Prompt(Prompt),
    Attention,
    Review,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InboxItem {
    pub key: String,
    pub host_id: String,
    pub task_id: String,
    pub kind: InboxKind,
    /// None only for a prompt whose task the board doesn't have.
    pub task: Option<Arc<Task>>,
    pub at: String,
}

impl InboxItem {
    pub fn needs_answer(&self) -> bool {
        self.kind != InboxKind::Review
    }
}

pub fn inbox_items<'a>(tasks: impl Iterator<Item = &'a Arc<Task>>, prompts: &[Prompt]) -> Vec<InboxItem> {
    let shown: Vec<&Arc<Task>> = tasks.collect();
    let of = |t: &Task, p: &Prompt| t.host_id == p.host_id && t.id == p.task_id;
    let mut items: Vec<InboxItem> = prompts
        .iter()
        .map(|p| InboxItem {
            key: format!("{}/p/{}", p.host_id, p.id),
            host_id: p.host_id.clone(),
            task_id: p.task_id.clone(),
            kind: InboxKind::Prompt(p.clone()),
            task: shown.iter().find(|t| of(t, p)).map(|t| Arc::clone(t)),
            at: p.created_at.clone(),
        })
        .collect();
    for t in shown {
        let (kind, mark) = match t.status {
            Status::NeedsAttention if !prompts.iter().any(|p| of(t, p)) => (InboxKind::Attention, 't'),
            _ if unread_in_review(t) => (InboxKind::Review, 'r'),
            _ => continue,
        };
        items.push(InboxItem {
            key: format!("{}/{mark}/{}", t.host_id, t.id),
            host_id: t.host_id.clone(),
            task_id: t.id.clone(),
            kind,
            task: Some(t.clone()),
            at: t.updated_at.clone(),
        });
    }
    items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    items
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskGroup {
    pub status: Status,
    pub tasks: Vec<Arc<Task>>,
}

pub fn group_tasks(tasks: &[Arc<Task>]) -> Vec<TaskGroup> {
    let listed = |t: &&Arc<Task>| t.kind == "task" && !matches!(t.task_type.as_deref(), Some("assistant" | "routine"));
    STATUS_ORDER
        .into_iter()
        .filter_map(|status| {
            let mut of: Vec<Arc<Task>> = tasks.iter().filter(listed).filter(|t| t.status == status).cloned().collect();
            if status == Status::Done {
                of.sort_by(|a, b| b.done_at.cmp(&a.done_at).then_with(|| a.id.cmp(&b.id)));
                of.truncate(DONE_SHOWN);
            } else {
                of.sort_by(|a, b| a.position.total_cmp(&b.position).then_with(|| a.id.cmp(&b.id)));
            }
            (!of.is_empty()).then_some(TaskGroup { status, tasks: of })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    Working,
    Waiting,
    Idle,
    Queued,
}

pub fn agent_note(t: &Task) -> Option<(AgentState, String)> {
    if !t.running {
        return t.waiting.then(|| (AgentState::Queued, "Waiting to start".into()));
    }
    if t.status == Status::NeedsAttention {
        return None;
    }
    Some(if let Some(wait) = agent_waiting(t) {
        let label = wait.reason.as_deref().filter(|r| !r.is_empty()).map_or_else(|| "Waiting".into(), |r| format!("Waiting: {r}"));
        (AgentState::Waiting, label)
    } else if background_idle(t) {
        (AgentState::Idle, "Idle, background work goes on".into())
    } else {
        (AgentState::Working, "Working".into())
    })
}

/// The tasks whose key and title have every word of `text`.
pub fn search_tasks(tasks: Vec<Arc<Task>>, text: &str) -> Vec<Arc<Task>> {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return tasks;
    }
    tasks
        .into_iter()
        .filter(|t| {
            let said = format!("{} {}", t.key, t.title).to_lowercase();
            words.iter().all(|w| said.contains(w))
        })
        .collect()
}

/// How long ago `iso` was, as a card says it.
pub fn ago(iso: &str, now: i64) -> String {
    let Some(at) = epoch_ms(iso) else { return String::new() };
    let m = (now - at).max(0) / 60_000;
    let (h, d) = (m / 60, m / 1440);
    match () {
        () if m < 1 => "now".into(),
        () if m < 60 => format!("{m}m"),
        () if h < 24 => format!("{h}h"),
        () if d < 14 => format!("{d}d"),
        () if d < 365 => format!("{}w", d / 7),
        () => format!("{}y", d / 365),
    }
}

/// The milliseconds since 1970 of an ISO 8601 instant such as the board's `2026-11-15T10:00:00.000Z`.
pub fn epoch_ms(iso: &str) -> Option<i64> {
    let (date, time) = iso.trim().split_once('T')?;
    let mut ymd = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, mo, d) = (ymd.next()??, ymd.next()??, ymd.next()??);
    let (time, offset) = match time.find(['Z', '+', '-']) {
        Some(at) if time.as_bytes()[at] == b'Z' => (&time[..at], 0),
        Some(at) => {
            let (h, m) = time[at + 1..].split_once(':')?;
            let minutes = h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?;
            (&time[..at], if time.as_bytes()[at] == b'-' { -minutes } else { minutes })
        }
        None => (time, 0),
    };
    let mut hms = time.splitn(3, ':');
    let (h, mi) = (hms.next()?.parse::<i64>().ok()?, hms.next()?.parse::<i64>().ok()?);
    let s = hms.next().map_or(Some(0.0), |s| s.parse::<f64>().ok())?;
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || !(0..=24).contains(&h) || !(0..60).contains(&mi) {
        return None;
    }
    // Howard Hinnant's days_from_civil: years begin in March, so the leap day is a year's last.
    let y = if mo <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some((days * 1440 + h * 60 + mi - offset) * 60_000 + (s * 1000.0).round() as i64)
}

/// The other way: what the board would write for `ms`.
pub fn iso(ms: i64) -> String {
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, mo) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(mo <= 2);
    let (s, ms) = (rest / 1000, rest % 1000);
    format!("{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z", s / 3600, s / 60 % 60, s % 60)
}

/// The profiles' names, each once: one profile can be on several hosts.
pub fn profile_names(profiles: &[Profile]) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for p in profiles {
        if !names.contains(&p.name.as_str()) {
            names.push(&p.name);
        }
    }
    names
}

/// The profile shown: the picked one while the board has it, else its first.
pub fn shown_profile<'a>(profiles: &'a [Profile], picked: Option<&str>) -> Option<&'a str> {
    profiles.iter().find(|p| Some(p.name.as_str()) == picked).or(profiles.first()).map(|p| p.name.as_str())
}

/// `<host id>/<project id>`.
pub fn project_key(p: &Project) -> String {
    format!("{}/{}", p.host_id, p.id)
}

/// The projects of the profile called `name`, on every host.
pub fn projects_of<'a>(profiles: &[Profile], projects: &'a [Project], name: Option<&str>) -> Vec<&'a Project> {
    let has = |p: &Project| profiles.iter().any(|o| Some(o.name.as_str()) == name && o.host_id == p.host_id && o.id == p.profile_id);
    projects.iter().filter(|p| has(p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BackgroundWork;

    fn at(n: u32) -> String {
        format!("2026-11-15T10:00:{n:02}.000Z")
    }

    fn task(id: &str, status: Status, n: u32) -> Task {
        Task { host_id: "a".into(), id: id.into(), kind: "task".into(), status, position: n.into(), updated_at: at(n), ..Task::default() }
    }

    fn arcs(tasks: impl IntoIterator<Item = Task>) -> Vec<Arc<Task>> {
        tasks.into_iter().map(Arc::new).collect()
    }

    #[test]
    fn groups_by_priority_sorts_by_position_filters_non_tasks_and_caps_done() {
        let groups = group_tasks(&arcs([
            task("a", Status::Todo, 2),
            task("b", Status::Todo, 1),
            task("c", Status::NeedsAttention, 5),
            task("d", Status::InProgress, 3),
            Task { kind: "review".into(), ..task("r", Status::Todo, 0) },
            Task { task_type: Some("assistant".into()), ..task("s", Status::Todo, 0) },
        ]));
        let ids: Vec<(Status, Vec<&str>)> = groups.iter().map(|g| (g.status, g.tasks.iter().map(|t| t.id.as_str()).collect())).collect();
        assert_eq!(ids, [(Status::NeedsAttention, vec!["c"]), (Status::InProgress, vec!["d"]), (Status::Todo, vec!["b", "a"])]);
        assert_eq!(status_label(groups[0].status), "Needs attention");

        let done = (0..DONE_SHOWN as u32 + 5).map(|i| Task { done_at: Some(at(i)), ..task(&format!("d{i}"), Status::Done, i) });
        let groups = group_tasks(&arcs(done));
        assert_eq!((groups[0].tasks.len(), groups[0].tasks[0].id.as_str()), (DONE_SHOWN, "d24"));
    }

    #[test]
    fn lists_what_waits_newest_first() {
        let prompt = Prompt { host_id: "a".into(), id: "p1".into(), task_id: "t1".into(), created_at: at(2), ..Prompt::default() };
        let tasks = arcs([task("t1", Status::NeedsAttention, 1), task("t2", Status::NeedsAttention, 3), task("t3", Status::InProgress, 9)]);
        let items = inbox_items(tasks.iter(), &[prompt]);
        assert_eq!(items.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["a/t/t2", "a/p/p1"]);
        assert_eq!(items[1].task.as_ref().map(|t| t.id.as_str()), Some("t1"));

        let fresh = Task { review_unread: true, ..task("t2", Status::InReview, 3) };
        let tasks = arcs([task("t1", Status::NeedsAttention, 1), fresh, task("t3", Status::InReview, 4)]);
        let items = inbox_items(tasks.iter(), &[]);
        assert_eq!(items.iter().map(|i| (i.key.as_str(), i.needs_answer())).collect::<Vec<_>>(), [("a/r/t2", false), ("a/t/t1", true)]);
    }

    #[test]
    fn says_what_the_agent_does() {
        let idle = task("t", Status::InProgress, 0);
        let running = Task { running: true, ..idle.clone() };
        assert_eq!(agent_note(&idle), None);
        assert_eq!(agent_note(&Task { waiting: true, ..idle }), Some((AgentState::Queued, "Waiting to start".into())));
        assert_eq!(agent_note(&running), Some((AgentState::Working, "Working".into())));
        assert_eq!(agent_note(&Task { status: Status::NeedsAttention, ..running.clone() }), None);
        let wait = Some(AgentWait { reason: Some("CI".into()), ..AgentWait::default() });
        assert_eq!(agent_note(&Task { agent_wait: wait, ..running.clone() }), Some((AgentState::Waiting, "Waiting: CI".into())));
        let background_work = Some(BackgroundWork { idle: true, ..BackgroundWork::default() });
        assert_eq!(agent_note(&Task { background_work, ..running }), Some((AgentState::Idle, "Idle, background work goes on".into())));
    }

    #[test]
    fn searches_keys_and_titles() {
        let named = |key: &str, title: &str| Task { key: key.into(), title: title.into(), ..Task::default() };
        let found = |text: &str| -> Vec<String> {
            let tasks = arcs([named("HE-12", "Redesign the phone app"), named("HE-13", "Phone push")]);
            search_tasks(tasks, text).iter().map(|t| t.key.clone()).collect()
        };
        assert_eq!(found(""), ["HE-12", "HE-13"]);
        assert_eq!(found("PHONE app"), ["HE-12"]);
        assert_eq!(found("he-13"), ["HE-13"]);
        assert!(found("nothing").is_empty());
    }

    #[test]
    fn tells_how_long_ago() {
        let now = 1_795_000_000_000;
        let said = [20_000, 5 * 60_000, 3 * 3_600_000, 2 * 86_400_000, 30 * 86_400_000].map(|ms| ago(&iso(now - ms), now));
        assert_eq!(said, ["now", "5m", "3h", "2d", "4w"]);
        assert_eq!((ago("not a time", now), ago("", now)), (String::new(), String::new()));
        assert_eq!(epoch_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch_ms("2024-02-29T12:30:15.250Z"), Some(1_709_209_815_250));
        assert_eq!(epoch_ms("2024-02-29T14:30:15.250+02:00"), Some(1_709_209_815_250));
        assert_eq!(iso(1_709_209_815_250), "2024-02-29T12:30:15.250Z");
    }

    #[test]
    fn shows_one_profile_across_hosts() {
        let profile = |host: &str, id: &str, name: &str| Profile { host_id: host.into(), id: id.into(), name: name.into(), ..Profile::default() };
        let project = |host: &str, id: &str, of: &str| Project { host_id: host.into(), id: id.into(), profile_id: of.into(), ..Project::default() };
        let profiles = [profile("a", "p1", "Work"), profile("b", "p2", "Work"), profile("a", "p3", "Home")];
        let projects = [project("a", "x", "p1"), project("b", "y", "p2"), project("a", "z", "p3"), project("b", "w", "p1")];
        assert_eq!(profile_names(&profiles), ["Work", "Home"]);
        assert_eq!(shown_profile(&profiles, Some("Home")), Some("Home"));
        assert_eq!(shown_profile(&profiles, Some("Gone")), Some("Work"));
        assert_eq!(shown_profile(&[], None), None);
        let keys: Vec<String> = projects_of(&profiles, &projects, Some("Work")).into_iter().map(project_key).collect();
        assert_eq!(keys, ["a/x", "b/y"]);
    }
}
