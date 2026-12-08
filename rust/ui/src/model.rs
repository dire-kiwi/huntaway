//! What the board's views show, worked out from huntaway-client's merged [`Board`] (pure, tested here): the task
//! predicates of packages/client's `logic/tasks.ts`, a board's tasks by column (`useBoardTasks`), its filters, sort and
//! search (`boardQuery.ts`), where a dropped card goes (`taskOrder.ts`), and the sidebar's lists and counts
//! (`projectGroups.ts`, `useSidebarStats`, `useProjectLists`, `ui/reminders.ts`).

use std::collections::{HashMap, HashSet};

use huntaway_client::board::merge::compare_names;
use huntaway_client::board::{Board, HostItem};
use huntaway_protocol::domain::{
    AgentWait, BackgroundWork, DocumentLabel, Project, ReviewState, Status, Task, TaskKind,
    TaskMergeApproval, TaskType,
};
use serde::{Deserialize, Serialize};

use crate::stacks::entries::BoardStacks;

pub type HTask = HostItem<Task>;
pub type HProject = HostItem<Project>;

// ---- time ----------------------------------------------------------------------------------------------------------

/// Milliseconds since the epoch of an ISO 8601 time in UTC as the server writes them (`2026-11-29T09:30:16.190Z`).
pub fn parse_time(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        std::str::from_utf8(b.get(from..from + len)?)
            .ok()?
            .parse()
            .ok()
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, s) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let ms = if b.get(19) == Some(&b'.') {
        let digits = b[20..].iter().take_while(|c| c.is_ascii_digit()).count();
        let frac: i64 = num(20, digits.min(3))?;
        frac * 10_i64.pow(3 - digits.min(3) as u32)
    } else {
        0
    };
    // Days from 1970-01-01 to y-mo-d (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + s * 1000 + ms)
}

/// `isoOf`: milliseconds as the server writes times.
pub fn iso_of(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    // civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

/// How long ago `at` was (`timeAgo`): "just now", "5m ago", "3h ago", "2d ago".
pub fn time_ago(at: &str, now_ms: i64) -> String {
    huntaway_widgets::time::time_ago(parse_time(at).unwrap_or(now_ms), now_ms)
}

/// "45s", "3m 12s", "1h 04m", "2d 3h" (`duration`).
pub fn duration(ms: i64) -> String {
    huntaway_widgets::time::duration(ms)
}

/// `cost`: "$1.23", "<$0.01", or nothing for none.
pub fn cost(usd: f64) -> Option<String> {
    if usd == 0. {
        None
    } else if usd < 0.01 {
        Some("<$0.01".into())
    } else {
        Some(format!("${usd:.2}"))
    }
}

// ---- tasks (packages/client/src/logic/tasks.ts) --------------------------------------------------------------------

/// The board's columns in its order (parked work first) with their names; Ready for merge is a label in the kanban
/// board's header.
pub const STATUSES: [(Status, &str); 7] = [
    (Status::Backlog, "Backlog"),
    (Status::Todo, "To do"),
    (Status::InProgress, "In progress"),
    (Status::NeedsAttention, "Needs attention"),
    (Status::InReview, "In review"),
    (Status::ReadyForMerge, "Ready for merge"),
    (Status::Done, "Done"),
];

pub fn status_label(s: Status) -> &'static str {
    STATUSES
        .iter()
        .find(|(x, _)| *x == s)
        .map_or("", |(_, l)| l)
}

/// huntaway-widgets' copy of the status, which draws its icon and colour.
pub fn ws(s: Status) -> huntaway_widgets::Status {
    use huntaway_widgets::Status as W;
    match s {
        Status::Backlog => W::Backlog,
        Status::Todo => W::Todo,
        Status::InProgress => W::InProgress,
        Status::NeedsAttention => W::NeedsAttention,
        Status::InReview => W::InReview,
        Status::ReadyForMerge => W::ReadyForMerge,
        Status::Done => W::Done,
    }
}

fn is_type(t: &Task, ty: TaskType) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(ty)
}

pub fn is_assistant(t: &Task) -> bool {
    is_type(t, TaskType::Assistant)
}
pub fn is_assistants(t: &Task) -> bool {
    is_type(t, TaskType::Assistant) || is_type(t, TaskType::Routine)
}
pub fn is_pen_threads(t: &Task) -> bool {
    is_type(t, TaskType::Pens) || is_type(t, TaskType::Pen)
}
pub fn is_learning_thread(t: &Task) -> bool {
    is_type(t, TaskType::Learning)
}
pub fn is_scratch(t: &Task) -> bool {
    is_type(t, TaskType::Scratch)
}
pub fn is_group_task(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.project_id.is_none() && t.group_name.is_some()
}

/// What goes before a task's number (`keyPrefix`).
pub fn key_prefix(t: &Task, project: Option<&Project>) -> String {
    if let Some(p) = project {
        return p.key.clone();
    }
    if t.project_id.is_some() {
        "T"
    } else if t.group_name.is_some() {
        "G"
    } else if is_scratch(t) || is_pen_threads(t) || is_learning_thread(t) {
        "S"
    } else if is_assistants(t) {
        "A"
    } else {
        "T"
    }
    .into()
}

/// How long a task stays in Done before it's archived.
pub const ARCHIVE_AFTER_MS: i64 = 2 * 24 * 3_600_000;

/// Done for two days by `now`: off the kanban board, in the list view's Archived section.
pub fn is_archived(t: &Task, now: i64) -> bool {
    t.status == Status::Done
        && t.done_at
            .as_deref()
            .and_then(parse_time)
            .is_some_and(|at| at <= now - ARCHIVE_AFTER_MS)
}

/// In review with nothing left to run, its review passed or none: the sidebar's purple count.
pub fn ready_to_check(t: &Task) -> bool {
    t.status == Status::InReview
        && !t.running
        && t.review
            .as_ref()
            .is_none_or(|r| r.state == ReviewState::Passed)
}

pub fn unread_in_review(t: &Task) -> bool {
    t.status == Status::InReview && t.review_unread == Some(true)
}

pub fn agent_waiting(t: &Task) -> Option<&AgentWait> {
    if t.running {
        t.agent_wait.as_ref()
    } else {
        None
    }
}

pub fn background_idle(t: &Task) -> Option<&BackgroundWork> {
    if t.running {
        t.background_work.as_ref().filter(|b| b.idle)
    } else {
        None
    }
}

pub fn merge_awaits_approval(t: &Task) -> bool {
    t.merging && t.merge_approval == Some(TaskMergeApproval::Pending)
}

pub fn merge_queued(t: &Task) -> bool {
    t.merging && t.status == Status::ReadyForMerge && !t.running && !merge_awaits_approval(t)
}

pub fn rejoins_merge(t: &Task) -> bool {
    t.remerge && matches!(t.status, Status::InProgress | Status::NeedsAttention)
}

pub fn limit_queued(t: &Task) -> bool {
    t.waiting && t.status == Status::InProgress && !t.running && t.limit_reset_at.is_some()
}

/// A task's labels, in the order a task shows them (none for a review thread).
pub fn task_labels(t: &Task) -> Vec<DocumentLabel> {
    if t.kind != TaskKind::Task {
        return vec![];
    }
    [
        DocumentLabel::Plan,
        DocumentLabel::Artifact,
        DocumentLabel::Diagram,
    ]
    .into_iter()
    .filter(|l| t.labels.contains(l))
    .collect()
}

pub fn documents_only(t: &Task) -> bool {
    t.kind == TaskKind::Task
        && !matches!(t.task_type, Some(TaskType::Scratch | TaskType::Assistant))
        && t.work_dir.is_some()
}

pub fn shows_preview(t: &Task) -> bool {
    t.status == Status::InReview && t.preview_url.is_some()
}

/// Off the board's columns: the assistant and its routines, the pens' threads, a learning subject's, and a task under
/// another (a routine's run, a stack's thread). `useBoardTasks` picks the rest.
pub fn on_board(t: &Task) -> bool {
    t.kind == TaskKind::Task
        && t.parent_id.is_none()
        && !is_assistants(t)
        && !is_pen_threads(t)
        && !is_learning_thread(t)
}

// ---- reminders (ui/reminders.ts) ------------------------------------------------------------------------------------

pub fn reminder_tasks<'a>(tasks: impl Iterator<Item = &'a HTask>) -> Vec<HTask> {
    let mut list: Vec<HTask> = tasks
        .filter(|t| t.remind_at.is_some() && t.kind != TaskKind::Review)
        .cloned()
        .collect();
    list.sort_by_key(|t| t.remind_at.as_deref().and_then(parse_time).unwrap_or(0));
    list
}

pub fn is_due(t: &Task, now: i64) -> bool {
    t.remind_at
        .as_deref()
        .and_then(parse_time)
        .is_some_and(|at| at <= now)
}

/// The tasks in the sidebar's Starred section: by project in the sidebar's order, then by number.
pub fn starred_tasks<'a>(
    tasks: impl Iterator<Item = &'a HTask>,
    project_ids: &[&str],
) -> Vec<HTask> {
    let order = |t: &Task| {
        project_ids
            .iter()
            .position(|p| Some(*p) == t.project_id.as_deref())
            .unwrap_or(project_ids.len())
    };
    let mut list: Vec<HTask> = tasks
        .filter(|t| t.starred && t.kind != TaskKind::Review)
        .cloned()
        .collect();
    list.sort_by(|a, b| order(a).cmp(&order(b)).then(a.number.cmp(&b.number)));
    list
}

/// When a reminder is, briefly (`reminderLabel`): "in 12m", "in 5h", "Tue 09:00", "12 Nov", or "due", in this page's
/// time zone.
pub fn reminder_label(iso: &str, now: i64) -> String {
    reminder_label_in(&chrono::Local, iso, now)
}

fn reminder_label_in<Z: chrono::TimeZone<Offset: std::fmt::Display>>(
    zone: &Z,
    iso: &str,
    now: i64,
) -> String {
    let Some(at) = parse_time(iso) else {
        return String::new();
    };
    let ms = at - now;
    if ms <= 0 {
        return "due".into();
    }
    let mins = (ms as f64 / 60_000.).round() as i64;
    if mins < 60 {
        return format!("in {}m", mins.max(1));
    }
    if ms < 12 * 3_600_000 {
        return format!("in {}h", (ms as f64 / 3_600_000.).round() as i64);
    }
    let form = if ms < 6 * 86_400_000 {
        "%a %H:%M"
    } else {
        "%-d %b"
    };
    zone.timestamp_millis_opt(at)
        .single()
        .map_or_else(String::new, |t| t.format(form).to_string())
}

// ---- the board's query (board/boardQuery.ts) ------------------------------------------------------------------------

/// What a task is, or a label it has, for the Type filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Code,
    Group,
    Plan,
    Artifact,
    Diagram,
    Scratch,
}

pub const KINDS: [(Kind, &str); 6] = [
    (Kind::Code, "Code task"),
    (Kind::Group, "Group task"),
    (Kind::Plan, "Plan"),
    (Kind::Artifact, "Artifact"),
    (Kind::Diagram, "Diagram"),
    (Kind::Scratch, "Scratch"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flag {
    Running,
    Starred,
    Pr,
    Reminder,
}

pub const FLAGS: [(Flag, &str); 4] = [
    (Flag::Running, "Agent running"),
    (Flag::Starred, "Starred"),
    (Flag::Pr, "Has a pull request"),
    (Flag::Reminder, "Has a reminder"),
];

impl Flag {
    fn test(self, t: &Task) -> bool {
        match self {
            Flag::Running => t.running,
            Flag::Starred => t.starred,
            Flag::Pr => t.pr_url.is_some(),
            Flag::Reminder => t.remind_at.is_some(),
        }
    }
}

fn label_kind(l: DocumentLabel) -> Kind {
    match l {
        DocumentLabel::Plan => Kind::Plan,
        DocumentLabel::Artifact => Kind::Artifact,
        DocumentLabel::Diagram => Kind::Diagram,
    }
}

/// What a task is (`taskKind`).
pub fn task_kind(t: &Task) -> Kind {
    if t.project_id.is_none() && t.group_name.is_some() {
        Kind::Group
    } else if t.task_type == Some(TaskType::Scratch) {
        Kind::Scratch
    } else if documents_only(t) {
        task_labels(t)
            .first()
            .map_or(Kind::Code, |l| label_kind(*l))
    } else {
        Kind::Code
    }
}

/// What the Type filter finds a task as: what it is, and its labels.
pub fn task_kinds(t: &Task) -> Vec<Kind> {
    let mut out = vec![task_kind(t)];
    for l in task_labels(t) {
        let k = label_kind(l);
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// A board's filters (kept by board in the tab's session storage as `ia.board.query.<board>`). Filters of one kind
/// match any of their values; kinds together all have to match. The search doesn't filter.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardQuery {
    #[serde(default)]
    pub statuses: Vec<Status>,
    #[serde(default)]
    pub kinds: Vec<Kind>,
    /// `<host>:<project id>`, or "" for tasks in no project.
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default)]
    pub flags: Vec<Flag>,
}

impl BoardQuery {
    pub fn is_filtering(&self) -> bool {
        self.count() > 0
    }

    pub fn count(&self) -> usize {
        self.statuses.len() + self.kinds.len() + self.projects.len() + self.flags.len()
    }

    pub fn shows_status(&self, s: Status) -> bool {
        self.statuses.is_empty() || self.statuses.contains(&s)
    }

    /// Whether the filters keep `t`, except by status (the board leaves out a status's column instead).
    pub fn keeps(&self, t: &HTask) -> bool {
        if !self.kinds.is_empty() && !task_kinds(t).iter().any(|k| self.kinds.contains(k)) {
            return false;
        }
        if !self.projects.is_empty() {
            let key = t
                .project_id
                .as_ref()
                .map_or(String::new(), |p| format!("{}:{p}", t.host_id));
            if !self.projects.contains(&key) {
                return false;
            }
        }
        self.flags.iter().all(|f| f.test(t))
    }

    /// A query kept from JSON, keeping only what it knows (`loadQuery`).
    pub fn parse(json: &str) -> BoardQuery {
        let Ok(v) = huntaway_protocol::json_text::from_str::<serde_json::Value>(json) else {
            return BoardQuery::default();
        };
        let strings = |k: &str| -> Vec<String> {
            v.get(k)
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        fn parse<T: serde::de::DeserializeOwned>(s: &str) -> Option<T> {
            serde_json::from_value(serde_json::Value::String(s.to_owned())).ok()
        }
        BoardQuery {
            statuses: strings("statuses")
                .iter()
                .filter_map(|s| parse(s.as_str()))
                .collect(),
            kinds: strings("kinds")
                .iter()
                .filter_map(|s| parse(s.as_str()))
                .collect(),
            projects: strings("projects"),
            flags: strings("flags")
                .iter()
                .filter_map(|s| parse(s.as_str()))
                .collect(),
        }
    }
}

/// `value` added to the list, or taken out if it's there.
pub fn toggled<T: PartialEq + Clone>(list: &[T], value: T) -> Vec<T> {
    if list.contains(&value) {
        list.iter().filter(|v| **v != value).cloned().collect()
    } else {
        let mut l = list.to_vec();
        l.push(value);
        l
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortKey {
    Manual,
    Activity,
    Newest,
    Oldest,
    Title,
    Cost,
}

pub const SORTS: [(SortKey, &str, &str); 6] = [
    (SortKey::Manual, "manual", "Manual (drag to order)"),
    (SortKey::Activity, "activity", "Latest activity"),
    (SortKey::Newest, "newest", "Newest first"),
    (SortKey::Oldest, "oldest", "Oldest first"),
    (SortKey::Title, "title", "Title"),
    (SortKey::Cost, "cost", "Cost"),
];

impl SortKey {
    pub fn parse(s: Option<&str>) -> SortKey {
        SORTS
            .iter()
            .find(|(_, id, _)| Some(*id) == s)
            .map_or(SortKey::Manual, |(k, _, _)| *k)
    }
    pub fn id(self) -> &'static str {
        SORTS
            .iter()
            .find(|(k, _, _)| *k == self)
            .map_or("manual", |s| s.1)
    }
    pub fn label(self) -> &'static str {
        SORTS
            .iter()
            .find(|(k, _, _)| *k == self)
            .map_or("", |s| s.2)
    }
    /// How two tasks sort; Manual leaves them as they are.
    pub fn compare(self, a: &Task, b: &Task) -> std::cmp::Ordering {
        match self {
            SortKey::Manual => std::cmp::Ordering::Equal,
            SortKey::Activity => b.last_activity_at.cmp(&a.last_activity_at),
            SortKey::Newest => b.created_at.cmp(&a.created_at),
            SortKey::Oldest => a.created_at.cmp(&b.created_at),
            SortKey::Title => by_name(&a.title, &b.title),
            SortKey::Cost => b.cost_usd.total_cmp(&a.cost_usd),
        }
    }
}

/// `localeCompare` with `sensitivity: "base", numeric: true`.
pub fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    compare_names(a, b)
}

/// `tasks` in the order of `sort`; ties, and Manual, keep the order they're in.
pub fn sort_tasks(tasks: &mut [HTask], sort: SortKey) {
    tasks.sort_by(|a, b| sort.compare(a, b));
}

/// The words of a search, in lower case.
pub fn search_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub task: HTask,
    pub key: String,
    pub project: Option<String>,
    pub archived: bool,
}

/// The tasks with each word of `text` in their key, title, description, branch or project name, best first
/// (`searchTasks`).
pub fn search_tasks(
    tasks: &[HTask],
    text: &str,
    key: impl Fn(&HTask) -> String,
    project_name: impl Fn(&HTask) -> Option<String>,
    archived: impl Fn(&HTask) -> bool,
) -> Vec<SearchHit> {
    let words = search_words(text);
    if words.is_empty() {
        return vec![];
    }
    let whole = words.join(" ");
    let mut ranked: Vec<(SearchHit, [u8; 3])> = vec![];
    for t in tasks {
        let hit = SearchHit {
            task: t.clone(),
            key: key(t),
            project: project_name(t),
            archived: archived(t),
        };
        let named = format!("{}\n{}", hit.key, t.title).to_lowercase();
        let all = [
            named.as_str(),
            &t.description.to_lowercase(),
            &t.branch.as_deref().unwrap_or("").to_lowercase(),
            &hit.project.as_deref().unwrap_or("").to_lowercase(),
        ]
        .join("\n");
        if !words.iter().all(|w| all.contains(w.as_str())) {
            continue;
        }
        let exact = hit.key.to_lowercase() == whole;
        let rank = [
            u8::from(!exact),
            if hit.archived {
                2
            } else {
                u8::from(t.status == Status::Done)
            },
            u8::from(!words.iter().all(|w| named.contains(w.as_str()))),
        ];
        ranked.push((hit, rank));
    }
    ranked.sort_by(|(a, ra), (b, rb)| {
        ra.cmp(rb)
            .then_with(|| b.task.last_activity_at.cmp(&a.task.last_activity_at))
            .then_with(|| b.task.created_at.cmp(&a.task.created_at))
            .then_with(|| b.task.number.cmp(&a.task.number))
    });
    ranked.into_iter().map(|(h, _)| h).collect()
}

/// `text` in runs, those that are one of `words` (in any case) marked (`highlighted`).
pub fn highlighted(text: &str, words: &[String]) -> Vec<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let mut marked = vec![false; chars.len()];
    // Lower-casing can change a string's length: mark by chars only where it doesn't.
    if lower.len() == chars.len() {
        for w in words {
            let w: Vec<char> = w.chars().collect();
            if w.is_empty() || w.len() > lower.len() {
                continue;
            }
            for i in 0..=lower.len() - w.len() {
                if lower[i..i + w.len()] == w[..] {
                    marked[i..i + w.len()].iter_mut().for_each(|m| *m = true);
                }
            }
        }
    }
    let mut runs: Vec<(String, bool)> = vec![];
    for (c, m) in chars.into_iter().zip(marked) {
        match runs.last_mut() {
            Some((s, was)) if *was == m => s.push(c),
            _ => runs.push((c.to_string(), m)),
        }
    }
    runs
}

/// Where in `text` the first of `words` is, with some of what's around it on one line (`snippet`).
pub fn snippet(text: &str, words: &[String], width: usize) -> Option<String> {
    let lower = text.to_lowercase();
    let at = words.iter().filter_map(|w| lower.find(w.as_str())).min()?;
    // In chars, as the TS slices UTF-16 units (the same for the board's text).
    let chars: Vec<char> = text.chars().collect();
    // Lower-casing can make a text longer ("İ"): never past its end.
    let at = lower[..at].chars().count().min(chars.len());
    let start = at.saturating_sub(30);
    let end = (start + width).min(chars.len());
    let line: String = chars[start..end].iter().collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!(
        "{}{line}{}",
        if start > 0 { "…" } else { "" },
        if start + width < chars.len() {
            "…"
        } else {
            ""
        }
    ))
}

// ---- where a dropped card goes (board/taskOrder.ts) -----------------------------------------------------------------

/// Where a task dropped at index `at` of a column (`column`, without the task, as `(id, position)`) goes, and the
/// column's other tasks whose positions change (numbered again when no position fits between its neighbours).
pub fn drop_position(column: &[(String, f64)], at: usize) -> (f64, Vec<(String, f64)>) {
    let prev = at.checked_sub(1).and_then(|i| column.get(i));
    let next = column.get(at);
    let position = match (prev, next) {
        (None, None) => 1.,
        (Some(p), None) => p.1 + 1.,
        (None, Some(n)) => n.1 - 1.,
        (Some(p), Some(n)) => (p.1 + n.1) / 2.,
    };
    if prev.is_none_or(|p| p.1 < position) && next.is_none_or(|n| position < n.1) {
        return (position, vec![]);
    }
    let moves = column
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id.clone(), if i < at { i + 1 } else { i + 2 } as f64))
        .zip(column)
        .filter(|((_, p), (_, was))| p != was)
        .map(|(m, _)| m)
        .collect();
    (at as f64 + 1., moves)
}

// ---- a board's tasks (taskBoard/useBoardTasks.ts) -------------------------------------------------------------------

/// Which board: a profile's (its profile on each host, as `<host>:<profile id>`), a project's or a group's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardKind {
    Profile { name: String, ids: HashSet<String> },
    Project { host_id: String, project_id: String },
    Group { host_id: String, name: String },
}

/// `<host>:<project id>` of each of `projects`.
fn in_projects(projects: &[HProject]) -> HashSet<String> {
    projects
        .iter()
        .map(|p| format!("{}:{}", p.host_id, p.id))
        .collect()
}

impl BoardKind {
    /// The board's projects.
    pub fn projects(&self, board: &Board) -> Vec<HProject> {
        match self {
            BoardKind::Profile { ids, .. } => board
                .projects
                .iter()
                .filter(|p| ids.contains(&format!("{}:{}", p.host_id, p.profile_id)))
                .cloned()
                .collect(),
            BoardKind::Project {
                host_id,
                project_id,
            } => board
                .projects
                .iter()
                .filter(|p| &*p.host_id == host_id && &p.id == project_id)
                .cloned()
                .collect(),
            BoardKind::Group { host_id, name } => board
                .projects
                .iter()
                .filter(|p| &*p.host_id == host_id && p.group_name.as_deref() == Some(name))
                .cloned()
                .collect(),
        }
    }

    /// Whether the board's columns take task `t` (`useBoardTasks`' pick).
    pub fn holds(&self, board: &Board, t: &HTask) -> bool {
        self.holds_in(&in_projects(&self.projects(board)), t)
    }

    /// [`Self::holds`], with the board's projects as `<host>:<project id>`.
    fn holds_in(&self, in_project: &HashSet<String>, t: &HTask) -> bool {
        let mine = t.project_id.as_ref().is_some_and(|p| {
            in_project.contains(&format!("{}:{p}", t.host_id))
                && t.kind == TaskKind::Task
                && t.parent_id.is_none()
                && !is_learning_thread(t)
        });
        let group = match self {
            BoardKind::Group { host_id, name } => {
                &*t.host_id == host_id && is_group_task(t) && t.group_name.as_deref() == Some(name)
            }
            _ => false,
        };
        let profile = match self {
            BoardKind::Profile { ids, .. } => {
                t.project_id.is_none()
                    && t.kind == TaskKind::Task
                    && !is_assistants(t)
                    && !is_pen_threads(t)
                    && !is_learning_thread(t)
                    && ids.contains(&format!("{}:{}", t.host_id, t.profile_id))
            }
            _ => false,
        };
        mine || group || profile
    }

    /// The key a board's search and filters are kept by (`boardKey`).
    pub fn key(&self) -> String {
        match self {
            BoardKind::Profile { name, .. } => format!("profile:{name}"),
            BoardKind::Project {
                host_id,
                project_id,
            } => format!("project:{host_id}:{project_id}"),
            BoardKind::Group { host_id, name } => format!("group:{host_id}:{name}"),
        }
    }

    pub fn profile(board: &Board, name: &str) -> BoardKind {
        BoardKind::Profile {
            name: name.into(),
            ids: board
                .profiles
                .iter()
                .filter(|p| p.name == name)
                .map(|p| format!("{}:{}", p.host_id, p.id))
                .collect(),
        }
    }
}

/// How many of the tasks a group task or plan created are done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Each group task's and plan's progress, by its id (`createdProgress`).
pub fn created_progress(board: &Board) -> HashMap<String, Progress> {
    let mut by: HashMap<String, Progress> = HashMap::new();
    for t in board.tasks.values() {
        let Some(creator_id) = t.created_by.as_deref() else {
            continue;
        };
        if t.kind != TaskKind::Task {
            continue;
        }
        let Some(creator) = board.tasks.get(creator_id) else {
            continue;
        };
        let counts = if is_group_task(creator) {
            t.project_id.as_deref().is_some_and(|pid| {
                board.projects.iter().any(|p| {
                    p.id == pid
                        && *p.host_id == *creator.host_id
                        && p.group_name.is_some()
                        && p.group_name == creator.group_name
                })
            })
        } else {
            task_labels(creator).contains(&DocumentLabel::Plan)
        };
        if !counts {
            continue;
        }
        let p = by.entry(creator_id.to_owned()).or_default();
        p.total += 1;
        if t.status == Status::Done {
            p.done += 1;
        }
    }
    by
}

/// What a board shows of the merged board: its tasks by column, archived, what its filters and sort leave, its
/// reminders, and the filter menu's choices.
#[derive(Clone, Debug, Default)]
pub struct BoardTasks {
    /// The board's projects.
    pub projects: Vec<HProject>,
    /// Every task on it, archived ones too.
    pub tasks: Vec<HTask>,
    pub columns: HashMap<Status, Vec<HTask>>,
    /// The latest done first.
    pub archived: Vec<HTask>,
    pub shown: HashMap<Status, Vec<HTask>>,
    pub shown_archived: Vec<HTask>,
    pub shown_statuses: Vec<Status>,
    /// The tasks with a reminder the filters keep, soonest first.
    pub reminders: Vec<HTask>,
    pub total: usize,
    pub shown_count: usize,
    /// The filter menu's choices.
    pub kinds: Vec<Kind>,
    pub project_options: Vec<(String, String)>,
    /// On the kanban board (not in rows of pens): its stacks, and its columns' cards with those gathered.
    pub stacks: Option<BoardStacks>,
}

impl BoardTasks {
    pub fn new(
        board: &Board,
        kind: &BoardKind,
        query: &BoardQuery,
        sort: SortKey,
        now: i64,
        snooze: bool,
    ) -> BoardTasks {
        Self::only(board, kind, query, sort, now, snooze, |_| true)
    }

    /// The board with only the tasks `only` keeps (a pen's tab's).
    pub fn only(
        board: &Board,
        kind: &BoardKind,
        query: &BoardQuery,
        sort: SortKey,
        now: i64,
        snooze: bool,
        only: impl Fn(&HTask) -> bool,
    ) -> BoardTasks {
        let projects = kind.projects(board);
        let in_project = in_projects(&projects);
        let tasks: Vec<HTask> = board
            .tasks
            .values()
            .filter(|t| kind.holds_in(&in_project, t) && only(t))
            .cloned()
            .collect();

        let mut columns: HashMap<Status, Vec<HTask>> =
            STATUSES.iter().map(|(s, _)| (*s, vec![])).collect();
        let mut archived = vec![];
        for t in &tasks {
            if is_archived(t, now) {
                archived.push(t.clone());
            } else {
                columns.entry(t.status).or_default().push(t.clone());
            }
        }
        for list in columns.values_mut() {
            list.sort_by(|a, b| {
                a.position
                    .total_cmp(&b.position)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
        }
        let done_at = |t: &HTask| t.done_at.clone().unwrap_or_else(|| t.updated_at.clone());
        archived.sort_by_key(|t| std::cmp::Reverse(done_at(t)));

        let shown_statuses: Vec<Status> = STATUSES
            .iter()
            .map(|(s, _)| *s)
            .filter(|s| query.shows_status(*s))
            .collect();
        let reminders: Vec<HTask> = reminder_tasks(tasks.iter())
            .into_iter()
            .filter(|t| query.keeps(t))
            .collect();
        let snoozed: HashSet<String> = if snooze {
            reminders
                .iter()
                .filter(|t| !is_due(t, now))
                .map(|t| t.id.clone())
                .collect()
        } else {
            HashSet::new()
        };
        let show = |t: &&HTask| query.keeps(t) && !snoozed.contains(&t.id);
        let shown: HashMap<Status, Vec<HTask>> = columns
            .iter()
            .map(|(s, list)| {
                let mut l: Vec<HTask> = list.iter().filter(show).cloned().collect();
                sort_tasks(&mut l, sort);
                (*s, l)
            })
            .collect();
        let mut shown_archived: Vec<HTask> = archived.iter().filter(show).cloned().collect();
        sort_tasks(&mut shown_archived, sort);
        let total = columns.values().map(Vec::len).sum::<usize>() + archived.len();
        let shown_count = shown_statuses
            .iter()
            .map(|s| shown.get(s).map_or(0, Vec::len))
            .sum::<usize>()
            + if query.shows_status(Status::Done) {
                shown_archived.len()
            } else {
                0
            };
        let mut kinds: Vec<Kind> = query.kinds.clone();
        for t in columns.values().flatten().chain(&archived) {
            for k in task_kinds(t) {
                if !kinds.contains(&k) {
                    kinds.push(k);
                }
            }
        }
        let many_hosts = board.hosts.len() > 1 && !matches!(kind, BoardKind::Project { .. });
        let mut project_options: Vec<(String, String)> = projects
            .iter()
            .map(|p| {
                let label = if many_hosts {
                    let host = board
                        .hosts
                        .iter()
                        .find(|h| *h.id == *p.host_id)
                        .map_or("?".to_string(), |h| h.name.clone());
                    format!("{} ({host})", p.name)
                } else {
                    p.name.clone()
                };
                (format!("{}:{}", p.host_id, p.id), label)
            })
            .collect();
        match kind {
            BoardKind::Group { .. } => project_options.push((String::new(), "Group tasks".into())),
            BoardKind::Profile { .. } => project_options.push((String::new(), "No project".into())),
            BoardKind::Project { .. } => {}
        }
        BoardTasks {
            projects,
            tasks,
            columns,
            archived,
            shown,
            shown_archived,
            shown_statuses,
            reminders,
            total,
            shown_count,
            kinds,
            project_options,
            stacks: None,
        }
    }

    /// The tasks whose cards column `s` shows, in order: a gathered stack's card is its anchor's.
    pub fn cards(&self, s: Status) -> Vec<&HTask> {
        match &self.stacks {
            Some(st) => st
                .entries
                .get(&s)
                .map_or(vec![], |l| l.iter().map(|e| &e.task).collect()),
            None => self.shown(s).iter().collect(),
        }
    }

    /// How many cards column `s` shows: a gathered stack is one (`columnCount`).
    pub fn count(&self, s: Status) -> usize {
        match &self.stacks {
            Some(st) => st.entries.get(&s).map_or(0, Vec::len),
            None => self.shown(s).len(),
        }
    }

    pub fn project_of(&self, t: &Task, host: &str) -> Option<&HProject> {
        let id = t.project_id.as_deref()?;
        self.projects
            .iter()
            .find(|p| p.id == id && &*p.host_id == host)
    }

    /// The task's key as the search finds it.
    pub fn key_of(&self, t: &HTask) -> String {
        format!(
            "{}-{}",
            key_prefix(t, self.project_of(t, &t.host_id).map(|p| &*p.item)),
            t.number
        )
    }

    pub fn project_name(&self, t: &HTask) -> Option<String> {
        self.project_of(t, &t.host_id)
            .map(|p| p.name.clone())
            .or_else(|| t.group_name.clone())
    }

    pub fn shown(&self, s: Status) -> &[HTask] {
        self.shown.get(&s).map_or(&[], Vec::as_slice)
    }

    pub fn column(&self, s: Status) -> &[HTask] {
        self.columns.get(&s).map_or(&[], Vec::as_slice)
    }

    /// Every task shown, in the order of the statuses (the graph view's).
    pub fn shown_tasks(&self, query: &BoardQuery) -> Vec<HTask> {
        let mut out: Vec<HTask> = self
            .shown_statuses
            .iter()
            .flat_map(|s| self.shown(*s).iter().cloned())
            .collect();
        if query.shows_status(Status::Done) {
            out.extend(self.shown_archived.iter().cloned());
        }
        out
    }
}

// ---- kanban columns (taskBoard/model.ts) ----------------------------------------------------------------------------

/// Columns that get a New task button: new work starts in To do or Backlog.
pub fn can_add(s: Status) -> bool {
    matches!(s, Status::Todo | Status::Backlog)
}

/// Whether the kanban board draws column `s`, with `count` tasks shown in it, as a strip (`asStrip`).
pub fn as_strip(s: Status, count: usize, backlog_open: bool) -> bool {
    (s == Status::Backlog && !backlog_open)
        || (count == 0 && matches!(s, Status::Todo | Status::Backlog | Status::NeedsAttention))
}

/// What clicking a strip does (`stripAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripAction {
    OpenBacklog,
    NewTask,
    Nothing,
}

pub fn strip_action(s: Status, count: usize, can_add_tasks: bool) -> (StripAction, String) {
    let label = status_label(s);
    if count > 0 {
        (
            StripAction::OpenBacklog,
            format!("Show the backlog ({count})"),
        )
    } else if can_add_tasks && can_add(s) {
        (
            StripAction::NewTask,
            format!("{label} is empty. New task in {label}"),
        )
    } else {
        (StripAction::Nothing, format!("{label}: nothing here"))
    }
}

/// How wide a board has to be for every view's name in the view switch, and for its search, filter and sort to go
/// in its header (`WIDE_VIEWS`, `WIDE_BOARD`).
pub const WIDE_VIEWS: f32 = 1500.;
pub const WIDE_BOARD: f32 = 1180.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    Board,
    List,
    Triage,
    Graph,
}

pub const VIEWS: [(View, &str, &str, &str); 4] = [
    (
        View::Board,
        "board",
        "Board",
        "Board view: a column for each status",
    ),
    (
        View::List,
        "list",
        "List",
        "List view: a section for each status",
    ),
    (
        View::Triage,
        "triage",
        "Triage",
        "Triage view: what needs you, most pressing first",
    ),
    (
        View::Graph,
        "graph",
        "Graph",
        "Graph view: which tasks led to which, and what waits on what",
    ),
];

impl View {
    pub fn parse(s: Option<&str>) -> View {
        VIEWS
            .iter()
            .find(|v| Some(v.1) == s)
            .map_or(View::Board, |v| v.0)
    }
    pub fn id(self) -> &'static str {
        VIEWS.iter().find(|v| v.0 == self).map_or("board", |v| v.1)
    }
}

// ---- the sidebar (projectGroups.ts, useSidebarStats, useProjectLists) -----------------------------------------------

/// The name of the profile a project or task is in (profiles are merged across hosts by name).
pub fn profile_of(board: &Board, host_id: &str, profile_id: &str) -> Option<String> {
    board
        .profiles
        .iter()
        .find(|p| *p.host_id == *host_id && p.id == profile_id)
        .map(|p| p.name.clone())
}

/// What a project or group has waiting or running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub attention: usize,
    pub running: usize,
    pub ready: usize,
}

impl std::ops::Add for Stats {
    type Output = Stats;
    fn add(self, o: Stats) -> Stats {
        Stats {
            attention: self.attention + o.attention,
            running: self.running + o.running,
            ready: self.ready + o.ready,
        }
    }
}

pub fn group_key(host_id: &str, name: &str) -> String {
    format!("{host_id}:{name}")
}

/// How a project is named in the hidden, pinned and favourite sets: by host.
pub fn hidden_key(p: &HProject) -> String {
    format!("{}:{}", p.host_id, p.id)
}

/// Each project's and group's stats (by project id, and `g:<groupKey>`), and each profile's tasks by column.
#[derive(Clone, Debug, Default)]
pub struct SidebarStats {
    pub by: HashMap<String, Stats>,
    pub by_profile: HashMap<String, HashMap<Status, usize>>,
}

impl SidebarStats {
    pub fn new(board: &Board) -> SidebarStats {
        let mut s = SidebarStats::default();
        for t in board.tasks.values() {
            if t.kind != TaskKind::Task
                || is_assistants(t)
                || is_pen_threads(t)
                || is_learning_thread(t)
            {
                continue;
            }
            if let Some(name) = profile_of(board, &t.host_id, &t.profile_id) {
                *s.by_profile
                    .entry(name)
                    .or_default()
                    .entry(t.status)
                    .or_default() += 1;
            }
            let id = match (&t.project_id, &t.group_name) {
                (Some(p), _) => p.clone(),
                (None, Some(g)) => format!("g:{}", group_key(&t.host_id, g)),
                _ => continue,
            };
            let st = s.by.entry(id).or_default();
            if t.status == Status::NeedsAttention {
                st.attention += 1;
            }
            if ready_to_check(t) {
                st.ready += 1;
            }
            if t.running {
                st.running += 1;
            }
        }
        s
    }

    pub fn of(&self, id: &str) -> Stats {
        self.by.get(id).copied().unwrap_or_default()
    }
}

/// A row of a host's projects in the sidebar: a project, or a group of them.
#[derive(Clone, Debug)]
pub enum Entry {
    Project(HProject),
    Group {
        name: String,
        host_id: String,
        projects: Vec<HProject>,
    },
}

impl Entry {
    fn name(&self) -> &str {
        match self {
            Entry::Project(p) => &p.name,
            Entry::Group { name, .. } => name,
        }
    }
}

/// A host's (sorted) projects as rows, alphabetically: each group where its name is, its projects in it.
pub fn sidebar_entries(projects: &[HProject]) -> Vec<Entry> {
    let mut entries: Vec<Entry> = vec![];
    for p in projects {
        let Some(g) = &p.group_name else {
            entries.push(Entry::Project(p.clone()));
            continue;
        };
        let found = entries.iter_mut().find_map(|e| match e {
            Entry::Group {
                name,
                host_id,
                projects,
            } if name == g && **host_id == *p.host_id => Some(projects),
            _ => None,
        });
        match found {
            Some(list) => list.push(p.clone()),
            None => entries.push(Entry::Group {
                name: g.clone(),
                host_id: p.host_id.to_string(),
                projects: vec![p.clone()],
            }),
        }
    }
    entries.sort_by(|a, b| by_name(a.name(), b.name()));
    entries
}

/// The rows that aren't hidden or favourites; a group keeps its other projects, and stays with none while it has
/// group tasks (`visibleEntries`).
pub fn visible_entries(
    entries: Vec<Entry>,
    hidden: &HashSet<String>,
    favorites: &HashSet<String>,
    with_tasks: &HashSet<String>,
) -> Vec<Entry> {
    let shown = |p: &HProject| !hidden.contains(&hidden_key(p));
    let listed = |p: &HProject| shown(p) && !favorites.contains(&hidden_key(p));
    entries
        .into_iter()
        .filter_map(|e| match e {
            Entry::Project(p) => listed(&p).then_some(Entry::Project(p)),
            Entry::Group {
                name,
                host_id,
                projects,
            } => {
                let kept: Vec<HProject> = projects.iter().filter(|p| listed(p)).cloned().collect();
                (!kept.is_empty()
                    || (projects.iter().any(shown)
                        && with_tasks.contains(&group_key(&host_id, &name))))
                .then_some(Entry::Group {
                    name,
                    host_id,
                    projects: kept,
                })
            }
        })
        .collect()
}

/// The groups with group tasks, by group key.
pub fn groups_with_tasks(board: &Board) -> HashSet<String> {
    board
        .tasks
        .values()
        .filter(|t| is_group_task(t))
        .filter_map(|t| t.group_name.as_ref().map(|g| group_key(&t.host_id, g)))
        .collect()
}

/// Groups on a host with only group tasks left (`orphanGroupNames`).
pub fn orphan_group_names(tasks: &[&HTask], projects: &[HProject], host_id: &str) -> Vec<String> {
    let live: HashSet<&str> = projects
        .iter()
        .filter(|p| &*p.host_id == host_id)
        .filter_map(|p| p.group_name.as_deref())
        .collect();
    let mut names: Vec<String> = vec![];
    for t in tasks {
        if &*t.host_id == host_id
            && is_group_task(t)
            && let Some(g) = &t.group_name
            && !live.contains(g.as_str())
            && !names.contains(g)
        {
            names.push(g.clone());
        }
    }
    names.sort();
    names
}

/// The marks this browser keeps on projects (`state/prefs.ts`): hidden, pinned to every profile, favourites.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    pub hidden: HashSet<String>,
    pub pinned: HashSet<String>,
    pub favorites: HashSet<String>,
}

impl Marks {
    pub fn is_pinned(&self, p: &HProject) -> bool {
        self.pinned.contains(&hidden_key(p))
    }
    pub fn is_favorite(&self, p: &HProject) -> bool {
        let k = hidden_key(p);
        self.favorites.contains(&k) && !self.hidden.contains(&k)
    }
}

/// A host's part of the project list.
#[derive(Clone, Debug)]
pub struct HostGroup {
    pub host: std::sync::Arc<huntaway_protocol::host::Host>,
    pub projects: Vec<HProject>,
    pub entries: Vec<Entry>,
    pub orphans: Vec<String>,
}

/// What the sidebar lists while profile `active` is: its projects and the pinned ones, the favourites among them, and
/// the rest by host (`useProjectLists`).
pub struct ProjectLists {
    pub shown: Vec<HProject>,
    pub favorites: Vec<HProject>,
    pub groups: Vec<HostGroup>,
    pub grouped: bool,
}

impl ProjectLists {
    pub fn new(board: &Board, active: Option<&str>, marks: &Marks) -> ProjectLists {
        let shown: Vec<HProject> = board
            .projects
            .iter()
            .filter(|p| {
                profile_of(board, &p.host_id, &p.profile_id).as_deref() == active
                    || marks.is_pinned(p)
            })
            .cloned()
            .collect();
        let favorites = shown
            .iter()
            .filter(|p| marks.is_favorite(p))
            .cloned()
            .collect();
        let profile_tasks: Vec<&HTask> = board
            .tasks
            .values()
            .filter(|t| profile_of(board, &t.host_id, &t.profile_id).as_deref() == active)
            .collect();
        let with_tasks = groups_with_tasks(board);
        let groups = board
            .hosts
            .iter()
            .map(|h| {
                let here: Vec<HProject> = shown
                    .iter()
                    .filter(|p| *p.host_id == *h.id)
                    .cloned()
                    .collect();
                HostGroup {
                    host: h.clone(),
                    entries: visible_entries(
                        sidebar_entries(&here),
                        &marks.hidden,
                        &marks.favorites,
                        &with_tasks,
                    ),
                    orphans: orphan_group_names(&profile_tasks, &shown, &h.id),
                    projects: here,
                }
            })
            .filter(|g| {
                !g.entries.is_empty()
                    || g.projects
                        .iter()
                        .any(|p| marks.hidden.contains(&hidden_key(p)))
                    || !g.orphans.is_empty()
                    || !g.host.connected
            })
            .collect();
        ProjectLists {
            shown,
            favorites,
            groups,
            grouped: board.hosts.len() > 1,
        }
    }
}

// ---- the lasso (lasso.ts) ------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

pub fn point_in_polygon(p: Pt, poly: &[Pt]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n == 0 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn in_rect(p: Pt, r: Rect) -> bool {
    p.x >= r.left && p.x <= r.right && p.y >= r.top && p.y <= r.bottom
}

fn cross(o: Pt, a: Pt, b: Pt) -> f32 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

fn crosses(a: Pt, b: Pt, c: Pt, d: Pt) -> bool {
    cross(c, d, a) * cross(c, d, b) < 0. && cross(a, b, c) * cross(a, b, d) < 0.
}

/// Whether a lasso drawn as `poly` takes in a card at `rect`: it encloses its centre, or the path goes through it.
pub fn polygon_hits_rect(poly: &[Pt], rect: Rect) -> bool {
    if poly.is_empty() {
        return false;
    }
    if poly.len() < 3 {
        return poly.iter().any(|p| in_rect(*p, rect));
    }
    let centre = Pt {
        x: (rect.left + rect.right) / 2.,
        y: (rect.top + rect.bottom) / 2.,
    };
    if point_in_polygon(centre, poly) {
        return true;
    }
    let corners = [
        Pt {
            x: rect.left,
            y: rect.top,
        },
        Pt {
            x: rect.right,
            y: rect.top,
        },
        Pt {
            x: rect.right,
            y: rect.bottom,
        },
        Pt {
            x: rect.left,
            y: rect.bottom,
        },
    ];
    poly.windows(2).any(|w| {
        let (a, b) = (w[0], w[1]);
        in_rect(a, rect)
            || in_rect(b, rect)
            || (0..4).any(|k| crosses(a, b, corners[k], corners[(k + 1) % 4]))
    })
}

/// How far a path strays from its start.
pub fn reach(path: &[Pt]) -> f32 {
    let Some(first) = path.first() else {
        return 0.;
    };
    path.iter()
        .map(|p| (p.x - first.x).hypot(p.y - first.y))
        .fold(0., f32::max)
}

// ---- the agent's state in words (ui/status.tsx, @huntaway/client's logic/tasks.ts) -----------------------------------

/// "Waiting for CI · until 3:26 PM · or until P-2 moves on…": what a waiting agent waits for (`waitTitle`).
pub fn wait_title(w: &huntaway_protocol::domain::AgentWait) -> String {
    use huntaway_protocol::contracts::task::WaitPrEventsItem as E;
    let until = parse_time(&w.until)
        .and_then(|ms| chrono::TimeZone::timestamp_millis_opt(&chrono::Local, ms).single())
        .map(|t| t.format("%-I:%M %p").to_string())
        .unwrap_or_default();
    let mut parts = vec![
        w.reason
            .clone()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "Waiting".into()),
        format!("until {until}"),
    ];
    if !w.tasks.is_empty() {
        let keys: Vec<&str> = w.tasks.iter().map(|t| t.key.as_str()).collect();
        parts.push(format!(
            "or until {} {} on",
            keys.join(", "),
            if keys.len() == 1 { "moves" } else { "move" }
        ));
    }
    if let Some(c) = &w.command {
        parts.push(format!("or until `{c}` exits"));
    }
    if let Some(pr) = &w.pull_request {
        let news: Vec<&str> = pr
            .events
            .iter()
            .map(|e| match e {
                E::ChecksFailed => "failed checks",
                E::ChecksPassed => "passing checks",
                E::Comments => "new comments or reviews",
                E::Conflicts => "a conflict",
            })
            .collect();
        let news = if news.is_empty() {
            "is merged or closed".to_string()
        } else {
            format!("has {}, or is merged or closed", news.join(", "))
        };
        parts.push(format!("or until {}#{} {news}", pr.repo, pr.number));
    }
    parts.join(" · ")
}

/// What a background task of the agent's is called (`backgroundLabel`).
pub fn background_label(b: &huntaway_protocol::domain::BackgroundItem) -> String {
    use huntaway_protocol::contracts::task::BackgroundItemKind as K;
    [&b.description, &b.command]
        .into_iter()
        .flatten()
        .find(|t| !t.is_empty())
        .cloned()
        .unwrap_or_else(|| match b.kind {
            K::Subagent => "a subagent".into(),
            _ => "a background command".into(),
        })
}

/// "Idle: the agent has ended its turn, and its background work goes on: npm run dev" (`idleTitle`).
pub fn idle_title(w: &huntaway_protocol::domain::BackgroundWork) -> String {
    use huntaway_protocol::contracts::task::BackgroundItemKind as K;
    let shown: Vec<String> = w
        .tasks
        .iter()
        .filter(|b| b.kind != K::Subagent)
        .map(background_label)
        .collect();
    format!(
        "Idle: the agent has ended its turn, and its background work goes on{}",
        if shown.is_empty() {
            String::new()
        } else {
            format!(": {}", shown.join(", "))
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_client::board::{HostBoard, HostPart, apply_board_event, merge_boards};
    use huntaway_client::session::{SessionState, SessionView};
    use serde_json::{Value, json};

    pub(crate) fn demo() -> Board {
        let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        crate::data::board_of(&demo["snapshot"], "h")
    }

    fn board_with(tasks: Vec<Value>) -> Board {
        let mut snap: Value =
            serde_json::from_str::<Value>(crate::DEMO_FIXTURE).unwrap()["snapshot"].clone();
        let base = snap["tasks"][1].clone();
        snap["tasks"] = Value::Array(
            tasks
                .into_iter()
                .map(|patch| {
                    let mut t = base.clone();
                    for (k, v) in patch.as_object().unwrap() {
                        t[k] = v.clone();
                    }
                    t
                })
                .collect(),
        );
        let mut host = HostBoard::empty("h");
        for m in [
            json!({"type": "hello", "host_id": "h", "boot": "b", "seq": 0}),
            snap,
        ] {
            if let Some(next) = apply_board_event(&host, &m).unwrap() {
                host = next;
            }
        }
        let part = HostPart {
            host_id: "h".into(),
            session: SessionView {
                state: SessionState::Live,
                info: None,
            },
            board: Some(host),
            entry: None,
        };
        merge_boards(&Board::default(), &[part], Some("h"), true)
    }

    #[test]
    fn parses_and_prints_times() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_time("2026-11-29T09:30:16.190Z"),
            Some(1_795_944_616_190)
        );
        assert_eq!(iso_of(1_795_944_616_190), "2026-11-29T09:30:16.190Z");
        assert_eq!(iso_of(951_868_801_500), "2000-03-01T00:00:01.500Z");
        assert_eq!(parse_time("nonsense"), None);
        assert_eq!(cost(0.), None);
        assert_eq!(cost(0.004).as_deref(), Some("<$0.01"));
        assert_eq!(cost(1.234).as_deref(), Some("$1.23"));
    }

    #[test]
    fn the_demo_boards_columns_as_the_web_ui_has_them() {
        let board = demo();
        let kind = BoardKind::profile(&board, "Default");
        let now = parse_time("2026-11-29T09:31:00Z").unwrap();
        let b = BoardTasks::new(
            &board,
            &kind,
            &BoardQuery::default(),
            SortKey::Manual,
            now,
            true,
        );
        let keys = |s: Status| b.shown(s).iter().map(|t| t.key.clone()).collect::<Vec<_>>();
        // By position, then by when made: S-1 and DEMO-1 both at 1.
        assert_eq!(keys(Status::Todo), ["DEMO-1", "S-1", "DEMO-2"]);
        assert_eq!(
            keys(Status::InReview),
            ["DEMO-5", "DEMO-9", "DEMO-10", "DEMO-11"]
        );
        assert_eq!(keys(Status::Done), ["DEMO-6"]);
        assert_eq!(b.archived.len(), 1);
        assert_eq!(b.total, 12);
        assert_eq!(b.project_options.last().unwrap().1, "No project");

        // Filtered to In review and the diagram label.
        let q = BoardQuery {
            statuses: vec![Status::InReview],
            kinds: vec![Kind::Diagram],
            ..Default::default()
        };
        let f = BoardTasks::new(&board, &kind, &q, SortKey::Manual, now, true);
        assert_eq!(f.shown_statuses, [Status::InReview]);
        assert_eq!(f.shown(Status::InReview).len(), 1);
        assert_eq!(f.shown_count, 1);
        // Sorted by title.
        let s = BoardTasks::new(
            &board,
            &kind,
            &BoardQuery::default(),
            SortKey::Title,
            now,
            true,
        );
        assert_eq!(
            s.shown(Status::InReview)
                .iter()
                .map(|t| t.key.as_str())
                .collect::<Vec<_>>(),
            ["DEMO-11", "DEMO-5", "DEMO-9", "DEMO-10"]
        );
    }

    #[test]
    fn the_query_parses_what_the_react_app_keeps() {
        let q = BoardQuery::parse(
            r#"{"statuses":["todo","nope"],"kinds":["plan"],"projects":["h:p"],"flags":["starred","x"]}"#,
        );
        assert_eq!(q.statuses, [Status::Todo]);
        assert_eq!(q.kinds, [Kind::Plan]);
        assert_eq!(q.flags, [Flag::Starred]);
        assert_eq!(q.count(), 4);
        assert_eq!(
            serde_json::to_string(&BoardQuery {
                statuses: vec![Status::InReview],
                ..Default::default()
            })
            .unwrap(),
            r#"{"statuses":["in_review"],"kinds":[],"projects":[],"flags":[]}"#
        );
        assert_eq!(BoardQuery::parse("garbage"), BoardQuery::default());
        assert_eq!(toggled(&[1, 2], 2), [1]);
        assert_eq!(toggled(&[1], 2), [1, 2]);
    }

    #[test]
    fn searches_as_the_board_does() {
        let board = board_with(vec![
            json!({"id": "a", "key": "DEMO-1", "number": 1, "title": "Fix the login", "description": "", "last_activity_at": "2026-11-29T10:00:00.000Z"}),
            json!({"id": "b", "key": "DEMO-2", "number": 2, "title": "Other", "description": "about the login page", "last_activity_at": "2026-11-29T11:00:00.000Z"}),
            json!({"id": "c", "key": "DEMO-12", "number": 12, "title": "Done login", "status": "done", "done_at": "2026-11-29T11:00:00.000Z"}),
        ]);
        let tasks: Vec<HTask> = board.tasks.values().cloned().collect();
        let keys = |text: &str| {
            search_tasks(&tasks, text, |t| t.key.clone(), |_| None, |_| false)
                .into_iter()
                .map(|h| h.key)
                .collect::<Vec<_>>()
        };
        // Not done first; those with the words in their name before those with them in their description.
        assert_eq!(keys("login"), ["DEMO-1", "DEMO-2", "DEMO-12"]);
        // A key typed in full first.
        assert_eq!(keys("demo-12"), ["DEMO-12"]);
        assert_eq!(keys("  "), Vec::<String>::new());
        let words = search_words("Log in");
        assert_eq!(
            highlighted("Login form", &words),
            [
                ("Log".to_string(), true),
                ("in".into(), true),
                (" form".into(), false)
            ]
            .into_iter()
            .fold(vec![], |mut acc: Vec<(String, bool)>, (s, m)| {
                match acc.last_mut() {
                    Some((t, was)) if *was == m => t.push_str(&s),
                    _ => acc.push((s, m)),
                }
                acc
            })
        );
        let long = format!("{}needle and more", "x ".repeat(40));
        let s = snippet(&long, &search_words("needle"), 90).unwrap();
        assert!(s.starts_with('…') && s.contains("needle"), "{s}");
        assert_eq!(snippet("nothing", &search_words("zz"), 90), None);
        // A text that's longer in lower case.
        let dotted = format!("{}needle", "İ".repeat(60));
        assert!(snippet(&dotted, &search_words("needle"), 90).is_some());
    }

    #[test]
    fn drop_positions_as_task_order_has_them() {
        let col = |ps: &[f64]| {
            ps.iter()
                .enumerate()
                .map(|(i, p)| (format!("t{i}"), *p))
                .collect::<Vec<_>>()
        };
        assert_eq!(drop_position(&[], 0), (1., vec![]));
        assert_eq!(drop_position(&col(&[1., 2.]), 2), (3., vec![]));
        assert_eq!(drop_position(&col(&[1., 2.]), 0), (0., vec![]));
        assert_eq!(drop_position(&col(&[1., 2.]), 1), (1.5, vec![]));
        // Two the same: no position fits, so the column is numbered again.
        assert_eq!(
            drop_position(&col(&[1., 1., 1.]), 1),
            (2., vec![("t1".to_string(), 3.), ("t2".to_string(), 4.)])
        );
    }

    #[test]
    fn strips_and_columns() {
        assert!(as_strip(Status::Backlog, 3, false));
        assert!(!as_strip(Status::Backlog, 3, true));
        assert!(as_strip(Status::NeedsAttention, 0, true));
        assert!(!as_strip(Status::InReview, 0, true));
        assert_eq!(
            strip_action(Status::Backlog, 2, true).0,
            StripAction::OpenBacklog
        );
        assert_eq!(strip_action(Status::Todo, 0, true).0, StripAction::NewTask);
        assert_eq!(
            strip_action(Status::NeedsAttention, 0, true).0,
            StripAction::Nothing
        );
    }

    #[test]
    fn the_sidebars_lists_and_counts() {
        let board = demo();
        let stats = SidebarStats::new(&board);
        let demo_project = &board.projects[0];
        assert_eq!(
            stats.of(&demo_project.id),
            Stats {
                attention: 1,
                running: 0,
                ready: 4
            }
        );
        let by = &stats.by_profile["Default"];
        assert_eq!(by[&Status::InReview], 4);
        let lists = ProjectLists::new(&board, Some("Default"), &Marks::default());
        assert_eq!(lists.shown.len(), 1);
        assert_eq!(lists.groups.len(), 1);
        assert!(!lists.grouped);
        // A favourite leaves the list for its own section; hidden, it's under the host's hidden row.
        let mut marks = Marks::default();
        marks.favorites.insert(hidden_key(demo_project));
        let lists = ProjectLists::new(&board, Some("Default"), &marks);
        assert_eq!(lists.favorites.len(), 1);
        assert!(lists.groups.is_empty() || lists.groups[0].entries.is_empty());
    }

    #[test]
    fn groups_sit_where_their_names_do() {
        let board = demo();
        let mk = |name: &str, group: Option<&str>| {
            let mut p = (*board.projects[0].item).clone();
            p.id = name.into();
            p.name = name.into();
            p.group_name = group.map(str::to_owned);
            HostItem {
                host_id: board.projects[0].host_id.clone(),
                item: std::sync::Arc::new(p),
            }
        };
        let entries = sidebar_entries(&[
            mk("b", None),
            mk("x", Some("Apps")),
            mk("a", None),
            mk("y", Some("Apps")),
        ]);
        let names: Vec<&str> = entries.iter().map(Entry::name).collect();
        assert_eq!(names, ["a", "Apps", "b"]);
        let Entry::Group { projects, .. } = &entries[1] else {
            panic!()
        };
        assert_eq!(projects.len(), 2);
        let hidden: HashSet<String> = [
            hidden_key(&mk("x", Some("Apps"))),
            hidden_key(&mk("y", Some("Apps"))),
        ]
        .into();
        let kept = visible_entries(entries, &hidden, &HashSet::new(), &HashSet::new());
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn the_lasso_takes_what_it_goes_round_or_over() {
        let r = Rect {
            left: 10.,
            top: 10.,
            right: 20.,
            bottom: 20.,
        };
        let round = [
            Pt { x: 0., y: 0. },
            Pt { x: 30., y: 0. },
            Pt { x: 30., y: 30. },
            Pt { x: 0., y: 30. },
        ];
        assert!(polygon_hits_rect(&round, r));
        let over = [
            Pt { x: 0., y: 15. },
            Pt { x: 30., y: 15. },
            Pt { x: 30., y: 16. },
        ];
        assert!(polygon_hits_rect(&over, r));
        let away = [
            Pt { x: 40., y: 40. },
            Pt { x: 50., y: 40. },
            Pt { x: 50., y: 50. },
        ];
        assert!(!polygon_hits_rect(&away, r));
        assert_eq!(reach(&[Pt { x: 0., y: 0. }, Pt { x: 3., y: 4. }]), 5.);
    }

    #[test]
    fn reminders_and_task_states() {
        let now = parse_time("2026-11-30T09:00:00Z").unwrap();
        let label = |iso: &str| reminder_label_in(&chrono::Utc, iso, now);
        assert_eq!(label("2026-11-30T08:00:00Z"), "due");
        assert_eq!(label("2026-11-30T09:12:00Z"), "in 12m");
        assert_eq!(label("2026-11-30T14:00:00Z"), "in 5h");
        // 2026-12-01 is a Tuesday.
        assert_eq!(label("2026-12-01T10:30:00Z"), "Tue 10:30");
        assert_eq!(label("2026-12-12T10:30:00Z"), "12 Dec");
        // 13 hours east, the evening is the next morning.
        let east = chrono::FixedOffset::east_opt(13 * 3600).unwrap();
        let there = |iso: &str| reminder_label_in(&east, iso, now);
        assert_eq!(there("2026-12-01T20:00:00Z"), "Wed 09:00");
        assert_eq!(there("2026-12-12T20:00:00Z"), "13 Dec");
        let board = board_with(vec![
            json!({"id": "a", "status": "done", "done_at": "2026-11-20T00:00:00.000Z"}),
            json!({"id": "b", "status": "in_review", "review_unread": true}),
            json!({"id": "c", "project_id": null, "group_name": "Apps"}),
        ]);
        let t = |id: &str| board.tasks[id].clone();
        assert!(is_archived(&t("a"), now));
        assert!(unread_in_review(&t("b")));
        assert!(ready_to_check(&t("b")));
        assert!(is_group_task(&t("c")));
        assert_eq!(key_prefix(&t("c"), None), "G");
        assert_eq!(task_kind(&t("c")), Kind::Group);
    }
}
