//! The field checks a task's create and update share (apps/server/src/tasks/checks.ts): pure functions over the
//! request and the tasks the decision was given. A refusal is the contract's `Invalid`.
//!
//! Text is measured as the TypeScript measures it: "characters" are code points (`Array.from`), "bytes" UTF-8 bytes.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use huntaway_protocol::contracts::{
    DocumentLabel, ExternalLink, Resolution, StartFrom, StartFromInput, Status, Task, TaskKind,
    TaskType, Todo, TodoStatus,
};
use huntaway_protocol::errors::RpcError;

use super::columns::TaskColumns;
pub use super::facts::ProjectFacts;

/// A refusal of `field`.
pub fn invalid(field: &str, reason: impl Into<String>) -> RpcError {
    RpcError::invalid(field, reason)
}

fn bad_start(m: impl std::fmt::Display) -> RpcError {
    invalid("start_from", format!("start_from: {m}"))
}
fn bad_target(m: impl std::fmt::Display) -> RpcError {
    invalid("merges_into", format!("merges_into: {m}"))
}
fn bad_deps(m: impl Into<String>) -> RpcError {
    invalid("depends_on", m)
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// Rust's `eq_ignore_ascii_case`, as the TypeScript's `sameKey`.
pub fn same_key(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

// ---- what a task is ---------------------------------------------------------------------------------------------

pub fn is_scratch(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Scratch)
}

pub fn is_assistants(t: &Task) -> bool {
    t.kind == TaskKind::Task && matches!(t.task_type, Some(TaskType::Assistant | TaskType::Routine))
}

/// A task that makes only documents, in its own folder.
pub fn documents_only(t: &Task) -> bool {
    t.kind == TaskKind::Task && !is_scratch(t) && !is_assistants(t) && t.work_dir.is_some()
}

/// Whether a task counts as merged for the tasks that depend on it or merge into it.
pub fn is_merged(status: Status, resolution: Option<Resolution>) -> bool {
    status == Status::Done && matches!(resolution, None | Some(Resolution::Done))
}

/// [`is_merged`] of a task.
pub fn merged(t: &Task) -> bool {
    is_merged(t.status, t.resolution)
}

/// A task with a branch of its own (made, or to be made in its worktree), which others can start from or merge into.
fn has_own_branch(t: &Task) -> bool {
    !is_scratch(t) && !documents_only(t) && (t.use_worktree || t.branch.is_some())
}

// ---- text -------------------------------------------------------------------------------------------------------

/// The heading of a message that lists attached files.
const ATTACHED: &str = "Attached files:";

/// The title a task described but not titled gets until a generated one arrives: the description's first line,
/// shortened, or for a task that's only attached files, their names.
pub fn placeholder_title(description: &str) -> String {
    let lines: Vec<&str> = description
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.first() == Some(&ATTACHED) {
        let names: Vec<&str> = lines[1..]
            .iter()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p))
            .collect();
        return match names.len() {
            0 => "New task".into(),
            1 => format!("Attached {}", names[0]),
            n => format!("Attached {} and {} more", names[0], n - 1),
        };
    }
    let first = lines.first().copied().unwrap_or("New task");
    let line = first.trim_start_matches('#').trim();
    if chars(line) <= 60 {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(60).collect();
    if let Some(space) = cut.rfind(' ')
        && space > 20
    {
        cut.truncate(space);
    }
    format!("{}…", cut.trim_end())
}

/// A branch name git takes (`git check-ref-format --branch`), checked without git.
pub fn valid_branch_name(name: &str) -> bool {
    if name.is_empty()
        || name == "@"
        || name.starts_with('-')
        || name.ends_with('.')
        || name.ends_with('/')
    {
        return false;
    }
    if name.contains("..") || name.contains("@{") {
        return false;
    }
    if name
        .chars()
        .any(|c| (c as u32) < 0x20 || c as u32 == 0x7f || " ~^:?*[\\".contains(c))
    {
        return false;
    }
    name.split('/')
        .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A time in milliseconds since the epoch as the board keeps times (`DateTime.formatIso`).
pub fn iso_millis(t: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(t)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

/// An RFC 3339 time in any offset as the board keeps times (UTC, milliseconds), or None if it isn't one.
pub fn rfc3339_utc(s: &str) -> Option<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            // JavaScript's `\d`: ASCII's digits only.
            r"^([0-9]{4})-([0-9]{2})-([0-9]{2})[Tt ]([0-9]{2}):([0-9]{2}):([0-9]{2})(\.[0-9]+)?([Zz]|[+-][0-9]{2}:[0-9]{2})$",
        )
        .expect("a regex")
    });
    let m = RE.captures(s)?;
    let n = |i: usize| m[i].parse::<i64>().unwrap_or(0);
    let (y, mo, d, h, mi, se) = (n(1), n(2), n(3), n(4), n(5), n(6));
    if !(1..=12).contains(&mo) || d < 1 || h > 23 || mi > 59 || se > 60 || d > days_in_month(y, mo)
    {
        return None;
    }
    let ms = match m.get(7) {
        None => 0,
        Some(f) => {
            (format!("0{}", f.as_str()).parse::<f64>().unwrap_or(0.0) * 1000.0).floor() as i64
        }
    };
    let mut t = (((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60 + se.min(59)) * 1000 + ms;
    let offset = m.get(8).map_or("Z", |o| o.as_str());
    if offset != "Z" && offset != "z" {
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        let oh: i64 = offset[1..3].parse().unwrap_or(0);
        let om: i64 = offset[4..6].parse().unwrap_or(0);
        if oh > 23 || om > 59 {
            return None;
        }
        t -= sign * (oh * 60 + om) * 60_000;
    }
    iso_millis(t)
}

// ---- fields -----------------------------------------------------------------------------------------------------

/// Most external links a task can have.
pub const MAX_LINKS: usize = 20;

/// A task's external links as they're stored: trimmed, each task elsewhere once, at most [`MAX_LINKS`]; None is none.
pub fn check_external_links(given: Option<&[ExternalLink]>) -> Result<Vec<ExternalLink>, RpcError> {
    let mut out: Vec<ExternalLink> = vec![];
    for l in given.unwrap_or(&[]) {
        let link = ExternalLink {
            provider: l.provider,
            id: l.id.trim().to_owned(),
            url: l.url.trim().to_owned(),
            title: l.title.trim().chars().take(500).collect(),
        };
        if link.id.is_empty() || link.id.len() > 100 {
            return Err(invalid("external_links", "external_links need an id"));
        }
        if !(link.url.starts_with("https://") || link.url.starts_with("http://")) {
            return Err(invalid(
                "external_links",
                "external_links need an http(s) url",
            ));
        }
        if !out
            .iter()
            .any(|o| o.provider == link.provider && o.id == link.id)
        {
            out.push(link);
        }
    }
    if out.len() > MAX_LINKS {
        return Err(invalid(
            "external_links",
            format!("external_links can have at most {MAX_LINKS}"),
        ));
    }
    Ok(out)
}

/// A fan-out id (blank for none): up to 64 letters, digits, `-` and `_`.
pub fn check_fanout(given: Option<&str>) -> Result<Option<String>, RpcError> {
    let f = given.map(str::trim).unwrap_or("");
    if f.is_empty() {
        return Ok(None);
    }
    if f.len() > 64
        || !f
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(invalid(
            "fanout_id",
            "fanout_id must be up to 64 letters, digits, - or _",
        ));
    }
    Ok(Some(f.to_owned()))
}

/// Labels in the board's order (plan, artifact, diagram), each once.
pub fn order_labels(given: &[DocumentLabel]) -> Vec<DocumentLabel> {
    DocumentLabel::ALL
        .iter()
        .copied()
        .filter(|l| given.contains(l))
        .collect()
}

/// `preview_url` or `pr_url`: None or blank clears it, otherwise an http(s) URL.
pub fn check_url(field: &str, given: Option<&str>) -> Result<Option<String>, RpcError> {
    let url = given.map(str::trim).unwrap_or("");
    if url.is_empty() {
        return Ok(None);
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(invalid(
            field,
            format!("{field} must be null or an http(s) URL"),
        ));
    }
    Ok(Some(url.to_owned()))
}

/// `base_branch`: None or blank for none, otherwise a valid branch name.
pub fn check_base_branch(given: Option<&str>) -> Result<Option<String>, RpcError> {
    let name = given.map(str::trim).unwrap_or("");
    if name.is_empty() {
        return Ok(None);
    }
    if !valid_branch_name(name) {
        return Err(invalid(
            "base_branch",
            format!("base_branch \"{name}\" isn't a valid branch name"),
        ));
    }
    Ok(Some(name.to_owned()))
}

/// Longest a reminder's note can be.
pub const MAX_REMINDER: usize = 500;

/// `starred`, `remind_at` and `reminder` as a request gives them (checks.ts `Marks`): None for one it leaves,
/// `Some(None)` for null.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Marks<'a> {
    pub starred: Option<bool>,
    pub remind_at: Option<Option<&'a str>>,
    pub reminder: Option<Option<&'a str>>,
}

impl<'a> Marks<'a> {
    /// A patch's marks.
    pub fn of(patch: &'a huntaway_protocol::contracts::TaskPatch) -> Marks<'a> {
        Marks {
            starred: patch.starred,
            remind_at: patch.remind_at.as_ref().map(|v| v.as_deref()),
            reminder: patch.reminder.as_ref().map(|v| v.as_deref()),
        }
    }
}

/// `starred`, `remind_at` and `reminder` of a task (`before`, None for a new one), as the columns to write, with the
/// time in UTC. Clearing the time clears the note too; a note needs a time.
pub fn check_marks(before: Option<&Task>, given: Marks<'_>) -> Result<TaskColumns, RpcError> {
    let mut out = TaskColumns::default();
    if let Some(s) = given.starred {
        out.starred = Some(s);
    }
    if let Some(at) = given.remind_at {
        let v = at.map(str::trim).unwrap_or("");
        if v.is_empty() {
            out.remind_at = Some(None);
        } else {
            let Some(at) = rfc3339_utc(v) else {
                return Err(invalid(
                    "remind_at",
                    "remind_at must be null or a time like 2026-05-01T09:00:00Z",
                ));
            };
            out.remind_at = Some(Some(at));
        }
    }
    let timed = match &out.remind_at {
        Some(at) => at.is_some(),
        None => before.is_some_and(|b| b.remind_at.is_some()),
    };
    if let Some(note) = given.reminder {
        let note = note.map(str::trim).unwrap_or("");
        if chars(note) > MAX_REMINDER {
            return Err(invalid(
                "reminder",
                format!("reminder must be at most {MAX_REMINDER} characters"),
            ));
        }
        if !note.is_empty() && !timed {
            return Err(invalid(
                "reminder",
                "a reminder needs remind_at, the time to remind you",
            ));
        }
        out.reminder = Some((!note.is_empty()).then(|| note.to_owned()));
    } else if !timed && before.is_some_and(|b| b.reminder.is_some()) {
        out.reminder = Some(None);
    }
    Ok(out)
}

// ---- the agent's todo list (HA-330) ---------------------------------------------------------------------------

/// The items of a task's todo list that aren't completed.
pub fn unfinished(t: &Task) -> Vec<&Todo> {
    if t.kind != TaskKind::Task {
        return vec![];
    }
    t.todos
        .iter()
        .filter(|x| x.status != TodoStatus::Completed)
        .collect()
}

/// The unfinished items that hold `t` where it is when it's moved to `to`: out of In progress, to anywhere but Needs
/// attention.
pub fn holding(t: &Task, to: Status) -> Vec<&Todo> {
    if t.status != Status::InProgress || to == Status::InProgress || to == Status::NeedsAttention {
        return vec![];
    }
    unfinished(t)
}

/// Why a move that `items` hold is refused: an agent's (`agent`), or the user's.
pub fn todos_refusal(items: &[&Todo], agent: bool) -> String {
    let list: Vec<String> = items
        .iter()
        .map(|x| {
            let status = match x.status {
                TodoStatus::InProgress => "in progress",
                s => s.as_str(),
            };
            format!("- [{status}] {}", x.text)
        })
        .collect();
    let how = if agent {
        "Its agent finishes them, or marks them completed (or takes them off its list) if they no longer apply. For another task, ask its agent \
         with send_to_task, or ask the user, who can move it anyway on the board."
    } else {
        "Its agent finishes them, or you can move it anyway (with \"todos_override\": true)."
    };
    format!(
        "the task's todo list has {} unfinished item{}, so it stays in progress until the list is complete:\n{}\n{how}",
        items.len(),
        if items.len() == 1 { "" } else { "s" },
        list.join("\n")
    )
}

// ---- links between tasks -------------------------------------------------------------------------------------

/// The tasks a decision was given, by id, in the order they were given (a later one of an id replaces an earlier,
/// keeping its place, as a JavaScript `Map` does).
#[derive(Debug, Clone, Default)]
pub struct TaskIndex<'a> {
    list: Vec<&'a Task>,
    by_id: HashMap<&'a str, usize>,
}

impl<'a> TaskIndex<'a> {
    pub fn get(&self, id: &str) -> Option<&'a Task> {
        self.by_id.get(id).map(|&i| self.list[i])
    }

    /// The tasks, in the order they were given.
    pub fn values(&self) -> impl Iterator<Item = &'a Task> + '_ {
        self.list.iter().copied()
    }
}

pub fn index_tasks(tasks: &[Task]) -> TaskIndex<'_> {
    let mut index = TaskIndex::default();
    for t in tasks {
        match index.by_id.get(t.id.as_str()) {
            Some(&i) => index.list[i] = t,
            None => {
                index.by_id.insert(&t.id, index.list.len());
                index.list.push(t);
            }
        }
    }
    index
}

/// Board order: position, then when it was made.
pub fn by_board(a: &Task, b: &Task) -> std::cmp::Ordering {
    a.position
        .partial_cmp(&b.position)
        .unwrap_or(std::cmp::Ordering::Equal)
        .then_with(|| a.created_at.cmp(&b.created_at))
}

/// Whether `n` is `/^[+-]?\d+$/`, and its value as `Number(n)`.
fn js_integer(n: &str) -> Option<f64> {
    let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<f64>().ok()
}

/// The task in `project` that `word` names: its id, or its key (with the project's key or one it had before), in
/// any case.
pub fn find_task<'a>(
    tasks: &TaskIndex<'a>,
    project: &ProjectFacts,
    word: &str,
) -> Option<&'a Task> {
    if let Some(t) = tasks.get(word)
        && t.project_id.as_deref() == Some(project.id.as_str())
    {
        return Some(t);
    }
    let dash = word.rfind('-')?;
    let (key, n) = (&word[..dash], &word[dash + 1..]);
    let n = js_integer(n)?;
    if !std::iter::once(&project.key)
        .chain(project.former_keys.iter())
        .any(|k| same_key(k, key))
    {
        return None;
    }
    by_number(tasks, &project.id, n)
}

/// A project's task by number, as the old `task_by_number` picks one (board order).
pub fn by_number<'a>(tasks: &TaskIndex<'a>, project: &str, n: f64) -> Option<&'a Task> {
    let mut found: Vec<&Task> = tasks
        .values()
        .filter(|t| {
            t.project_id.as_deref() == Some(project)
                && t.kind == TaskKind::Task
                && t.number as f64 == n
        })
        .collect();
    found.sort_by(|a, b| by_board(a, b));
    found.first().copied()
}

/// Whether following `links` from `from` through `tasks` reaches `to`.
fn reaches(
    tasks: &TaskIndex<'_>,
    from: &Task,
    to: &str,
    links: impl Fn(&Task) -> Vec<Option<String>>,
) -> bool {
    let mut stack = vec![from];
    let mut seen = std::collections::HashSet::from([from.id.clone()]);
    while let Some(next) = stack.pop() {
        for id in links(next).into_iter().flatten() {
            if id == to {
                return true;
            }
            if seen.insert(id.clone())
                && let Some(n) = tasks.get(&id)
            {
                stack.push(n);
            }
        }
    }
    false
}

/// The task `t` starts from, if it starts from one.
pub fn start_task(t: &Task) -> Option<String> {
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id.clone()),
        _ => None,
    }
}

fn is_hex(w: &str) -> bool {
    (7..=40).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_count(w: &str) -> Option<i64> {
    let digits = w.strip_prefix('+').unwrap_or(w);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = w.parse::<f64>().ok()?;
    (n <= 9_007_199_254_740_991.0).then_some(n as i64)
}

/// `#12`, `pr:12`'s `12`, or a pull request's URL, as a number and the `OWNER/REPO` the URL names.
fn pull_request(w: &str, prefixed: bool) -> Option<StartFrom> {
    let n = match w.strip_prefix('#') {
        Some(n) => Some(n),
        None if prefixed => Some(w),
        None => None,
    };
    if let Some(n) = n {
        return parse_count(n).map(|number| StartFrom::PullRequest { number, repo: None });
    }
    let rest = w
        .strip_prefix("https://")
        .or_else(|| w.strip_prefix("http://"))?;
    let slash = rest.find('/')?;
    let parts: Vec<&str> = rest[slash + 1..].split(['/', '#', '?']).collect();
    if parts.len() >= 4 && parts[2] == "pull" && !parts[0].is_empty() && !parts[1].is_empty() {
        let number = parse_count(parts[3])?;
        return Some(StartFrom::PullRequest {
            number,
            repo: Some(format!("{}/{}", parts[0], parts[1])),
        });
    }
    None
}

/// What a task's worktree starts from, for task `task_id` (None for a new one) in `project`: None or blank for the
/// project's base branch, a `StartFrom`, or text: `task:`, `branch:`, `pr:` or `commit:` and what it names, or bare,
/// tried as a task's key or id, a pull request (`#12` or its URL), a commit's SHA and then a branch.
pub fn check_start_from(
    tasks: &TaskIndex<'_>,
    project: &ProjectFacts,
    task_id: Option<&str>,
    given: Option<&StartFromInput>,
) -> Result<Option<StartFrom>, RpcError> {
    let sf = match given {
        None => return Ok(None),
        Some(StartFromInput::StartFrom(sf)) => sf.clone(),
        Some(StartFromInput::String(given)) => {
            let text = given.trim();
            if text.is_empty() {
                return Ok(None);
            }
            let colon = text.find(':');
            let prefix = colon.map_or("", |c| &text[..c]);
            let kind = ["task", "branch", "pr", "commit"]
                .into_iter()
                .find(|k| *k == prefix);
            let what = match (kind, colon) {
                (Some(_), Some(c)) => text[c + 1..].trim(),
                _ => text,
            };
            match kind {
                Some("task") => match find_task(tasks, project, what) {
                    Some(t) => StartFrom::Task {
                        task_id: t.id.clone(),
                    },
                    None => return Err(bad_start(format!("no task {what} in {}", project.name))),
                },
                Some("pr") => match pull_request(what, true) {
                    Some(pr) => pr,
                    None => {
                        return Err(bad_start(format!(
                            "\"{what}\" isn't a pull request's number or URL"
                        )));
                    }
                },
                Some("commit") => {
                    if !is_hex(what) {
                        return Err(bad_start(format!(
                            "\"{what}\" isn't a commit's SHA (7 to 40 hex digits)"
                        )));
                    }
                    StartFrom::Commit {
                        commit: what.to_lowercase(),
                    }
                }
                Some(_) => StartFrom::Branch {
                    branch: what.to_owned(),
                },
                None => {
                    if let Some(t) = find_task(tasks, project, what) {
                        StartFrom::Task {
                            task_id: t.id.clone(),
                        }
                    } else if let Some(pr) = pull_request(what, false) {
                        pr
                    } else if is_hex(what) {
                        StartFrom::Commit {
                            commit: what.to_lowercase(),
                        }
                    } else {
                        StartFrom::Branch {
                            branch: what.to_owned(),
                        }
                    }
                }
            }
        }
    };
    match &sf {
        StartFrom::Branch { branch } if !valid_branch_name(branch) => {
            return Err(bad_start(format!("\"{branch}\" isn't a valid branch name")));
        }
        StartFrom::Commit { commit } if !is_hex(commit) => {
            return Err(bad_start(format!(
                "\"{commit}\" isn't a commit's SHA (7 to 40 hex digits)"
            )));
        }
        StartFrom::PullRequest { number, .. } if *number < 1 => {
            return Err(bad_start("a pull request's number starts at 1"));
        }
        StartFrom::Task { task_id: id } => {
            let Some(t) = tasks.get(id) else {
                return Err(bad_start(format!("no task {id}")));
            };
            if t.kind != TaskKind::Task || t.project_id.as_deref() != Some(project.id.as_str()) {
                return Err(bad_start(format!(
                    "\"{}\" isn't a task in the same project",
                    t.title
                )));
            }
            if t.task_type == Some(TaskType::Stack) {
                return Err(bad_start(format!(
                    "\"{}\" is a stack's thread, with no branch to start from",
                    t.title
                )));
            }
            if Some(t.id.as_str()) == task_id {
                return Err(bad_start("a task can't start from itself"));
            }
            if !has_own_branch(t) {
                return Err(bad_start(format!(
                    "\"{}\" has no branch of its own to start from",
                    t.title
                )));
            }
            if let Some(me) = task_id
                && reaches(tasks, t, me, |x| vec![start_task(x), x.parent_id.clone()])
            {
                return Err(bad_start(format!(
                    "\"{}\" needs this task's worktree first (it starts from it, or is in it)",
                    t.title
                )));
            }
        }
        _ => {}
    }
    Ok(Some(sf))
}

/// The task a task in `project` merges into: None or blank for none, else a task's id or key in the project, with a
/// branch of its own, not done, and not one whose merge needs this task's first. Chains are fine.
pub fn check_merges_into<'a>(
    tasks: &TaskIndex<'a>,
    project: &ProjectFacts,
    task: Option<&Task>,
    given: Option<&str>,
) -> Result<Option<&'a Task>, RpcError> {
    let text = given.map(str::trim).unwrap_or("");
    if text.is_empty() {
        return Ok(None);
    }
    let Some(t) = find_task(tasks, project, text) else {
        return Err(bad_target(format!("no task {text} in {}", project.name)));
    };
    if t.kind != TaskKind::Task {
        return Err(bad_target(format!("{text} isn't a task")));
    }
    if t.task_type == Some(TaskType::Stack) {
        return Err(bad_target(format!(
            "\"{}\" is a stack's thread, with no branch to merge into",
            t.title
        )));
    }
    if task.is_some_and(|me| me.id == t.id) {
        return Err(bad_target("a task can't merge into itself"));
    }
    if !has_own_branch(t) {
        return Err(bad_target(format!(
            "\"{}\" has no branch of its own to merge into",
            t.title
        )));
    }
    if t.status == Status::Done {
        return Err(bad_target(format!(
            "\"{}\" is done already, so there's nothing to merge into",
            t.title
        )));
    }
    if let Some(me) = task
        && reaches(tasks, t, &me.id, |x| {
            vec![x.merges_into.clone(), start_task(x), x.parent_id.clone()]
        })
    {
        return Err(bad_target(format!(
            "\"{}\" merges into this task already, or builds on it",
            t.title
        )));
    }
    Ok(Some(t))
}

/// The dependencies asked for a task (`task_id`, None for a new one) in `project_id`: tasks in its project, not
/// itself, and not depending on it in turn; each once.
pub fn check_dependencies(
    tasks: &TaskIndex<'_>,
    task_id: Option<&str>,
    project_id: Option<&str>,
    ids: &[String],
) -> Result<Vec<String>, RpcError> {
    if project_id.is_none() && !ids.is_empty() {
        return Err(bad_deps("only tasks in a project can have dependencies"));
    }
    let mut out: Vec<String> = vec![];
    for id in ids {
        if out.contains(id) {
            continue;
        }
        let Some(dep) = tasks.get(id) else {
            return Err(bad_deps(format!("no task {id}")));
        };
        if dep.kind != TaskKind::Task || dep.project_id.as_deref() != project_id {
            return Err(bad_deps(format!(
                "\"{}\" isn't a task in the same project",
                dep.title
            )));
        }
        if dep.task_type == Some(TaskType::Stack) {
            return Err(bad_deps(format!(
                "\"{}\" is a stack's thread, which is never done",
                dep.title
            )));
        }
        if dep.task_type == Some(TaskType::Learning) {
            return Err(bad_deps(format!(
                "\"{}\" is a learning thread, which is never done",
                dep.title
            )));
        }
        if Some(dep.id.as_str()) == task_id {
            return Err(bad_deps("a task can't depend on itself"));
        }
        if let Some(me) = task_id
            && reaches(tasks, dep, me, |x| {
                x.depends_on.iter().cloned().map(Some).collect()
            })
        {
            return Err(bad_deps(format!(
                "\"{}\" already depends on this task",
                dep.title
            )));
        }
        out.push(dep.id.clone());
    }
    Ok(out)
}
