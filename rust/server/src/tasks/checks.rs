//! What a task may be given.

use std::collections::HashSet;

use serde_json::Value;

use super::kind::has_own_branch;
use super::lanes::{by_board, start_task};
use super::repo::Index;
use crate::contract::types::{DocumentLabel, ExternalLink, Project, StartFrom, Status, Task, TaskKind, TaskType, Todo, TodoStatus};
use crate::error::{Error, Res, invalid};
use crate::platform::text::{head, plural, some};
use crate::platform::time;

fn bad_start(why: impl std::fmt::Display) -> Error {
    invalid("start_from", format!("start_from: {why}"))
}
fn bad_target(why: impl std::fmt::Display) -> Error {
    invalid("merges_into", format!("merges_into: {why}"))
}
fn bad_deps(why: impl Into<String>) -> Error {
    invalid("depends_on", why)
}

/// A title made of the start of a description, until the board has a better one.
pub fn placeholder_title(description: &str) -> String {
    let lines: Vec<&str> = description.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.first() == Some(&"Attached files:") {
        let names: Vec<&str> = lines[1..].iter().filter_map(|l| l.strip_prefix("- ")).map(|l| l.rsplit(['/', '\\']).next().unwrap_or(l)).collect();
        return match names.as_slice() {
            [] => "New task".into(),
            [one] => format!("Attached {one}"),
            [first, more @ ..] => format!("Attached {first} and {} more", more.len()),
        };
    }
    let line = lines.first().unwrap_or(&"New task").trim_start_matches('#').trim();
    if line.chars().count() <= 60 {
        return line.to_owned();
    }
    let cut = head(line, 60);
    let cut = cut.rfind(' ').filter(|at| *at > 20).map_or(cut, |at| &cut[..at]);
    format!("{}…", cut.trim_end())
}

pub fn valid_branch_name(name: &str) -> bool {
    let bad_end = name.is_empty() || name == "@" || name.starts_with('-') || name.ends_with(['.', '/']) || name.contains("..") || name.contains("@{");
    !bad_end
        && !name.chars().any(|c| c.is_ascii_control() || " ~^:?*[\\".contains(c))
        && name.split('/').all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

/// A time as the board keeps it, from an RFC 3339 one.
pub fn rfc3339_utc(text: &str) -> Option<String> {
    let shape = regex::Regex::new(r"^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$").ok()?;
    if shape.is_match(text) { time::normal(text) } else { None }
}

const MAX_LINKS: usize = 20;

pub fn external_links(given: Option<&Vec<ExternalLink>>) -> Res<Vec<ExternalLink>> {
    let mut out: Vec<ExternalLink> = vec![];
    for l in given.into_iter().flatten() {
        let link = ExternalLink { id: l.id.trim().into(), url: l.url.trim().into(), title: head(l.title.trim(), 500).into(), ..l.clone() };
        if link.id.is_empty() || link.id.len() > 100 {
            return Err(invalid("external_links", "external_links need an id"));
        }
        if !(link.url.starts_with("https://") || link.url.starts_with("http://")) {
            return Err(invalid("external_links", "external_links need an http(s) url"));
        }
        if !out.iter().any(|o| o.provider == link.provider && o.id == link.id) {
            out.push(link);
        }
    }
    if out.len() > MAX_LINKS { Err(invalid("external_links", format!("external_links can have at most {MAX_LINKS}"))) } else { Ok(out) }
}

pub fn fanout(given: Option<&String>) -> Res<Option<String>> {
    match given.and_then(|f| some(f)) {
        Some(f) if f.len() > 64 || !f.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) => {
            Err(invalid("fanout_id", "fanout_id must be up to 64 letters, digits, - or _"))
        }
        f => Ok(f),
    }
}

/// The labels in the order the board has them, each once.
pub fn labels(given: &[DocumentLabel]) -> Vec<DocumentLabel> {
    DocumentLabel::ALL.iter().filter(|l| given.contains(l)).copied().collect()
}

pub fn url(field: &str, given: Option<&String>) -> Res<Option<String>> {
    match given.and_then(|u| some(u)) {
        Some(url) if !(url.starts_with("http://") || url.starts_with("https://")) => Err(invalid(field, format!("{field} must be null or an http(s) URL"))),
        url => Ok(url),
    }
}

pub fn base_branch(given: Option<&String>) -> Res<Option<String>> {
    match given.and_then(|b| some(b)) {
        Some(name) if !valid_branch_name(&name) => Err(invalid("base_branch", format!("base_branch \"{name}\" isn't a valid branch name"))),
        name => Ok(name),
    }
}

pub const MAX_REMINDER: usize = 500;

/// Whether the note of a reminder may be this, with a time to remind at or without.
pub fn reminder(given: Option<&String>, timed: bool) -> Res<Option<String>> {
    let note = given.and_then(|r| some(r));
    if note.as_ref().is_some_and(|n| n.chars().count() > MAX_REMINDER) {
        return Err(invalid("reminder", format!("reminder must be at most {MAX_REMINDER} characters")));
    }
    if note.is_some() && !timed {
        return Err(invalid("reminder", "a reminder needs remind_at, the time to remind you"));
    }
    Ok(note)
}
pub fn remind_at(given: Option<&String>) -> Res<Option<String>> {
    match given.and_then(|r| some(r)) {
        None => Ok(None),
        Some(text) => rfc3339_utc(&text).map(Some).ok_or_else(|| invalid("remind_at", "remind_at must be null or a time like 2026-05-01T09:00:00Z")),
    }
}

pub fn unfinished(t: &Task) -> Vec<&Todo> {
    if t.kind == TaskKind::Task { t.todos.iter().filter(|x| x.status != TodoStatus::Completed).collect() } else { vec![] }
}
/// The unfinished items that keep a task from going there.
pub fn holding(t: &Task, to: Status) -> Vec<&Todo> {
    if t.status != Status::InProgress || matches!(to, Status::InProgress | Status::NeedsAttention) { vec![] } else { unfinished(t) }
}
pub fn todos_refusal(items: &[&Todo], agent: bool) -> String {
    let mark = |s: TodoStatus| s.as_str().replace('_', " ");
    let list = items.iter().map(|x| format!("- [{}] {}", mark(x.status), x.text)).collect::<Vec<_>>().join("\n");
    let how = if agent {
        "Its agent finishes them, or marks them completed (or takes them off its list) if they no longer apply. For another task, ask its agent with send_to_task, or ask the user, who can move it anyway on the board."
    } else {
        "Its agent finishes them, or you can move it anyway (with \"todos_override\": true)."
    };
    let items = plural(items.len(), "unfinished item");
    format!("the task's todo list has {items}, so it stays in progress until the list is complete:\n{list}\n{how}")
}

/// A task of the project by its id or its key (`HE-12`, with a key the project had before too).
pub fn find<'a>(tasks: &Index<'a>, project: &Project, word: &str) -> Option<&'a Task> {
    if let Some(task) = tasks.get(word).filter(|t| t.project_id.as_deref() == Some(&project.id)) {
        return Some(task);
    }
    let (key, n) = word.rsplit_once('-')?;
    let n: i64 = n.parse().ok()?;
    if !project.key.eq_ignore_ascii_case(key) && !project.former_keys.iter().any(|k| k.eq_ignore_ascii_case(key)) {
        return None;
    }
    let same = |t: &&Task| t.project_id.as_deref() == Some(&project.id) && t.kind == TaskKind::Task && t.number == n;
    tasks.values().copied().filter(same).min_by(by_board)
}

/// Whether following these links from one task comes to another.
fn reaches<'a>(tasks: &Index<'a>, from: &'a Task, to: &str, links: impl Fn(&'a Task) -> Vec<&'a str>) -> bool {
    let mut stack = vec![from];
    let mut seen = HashSet::from([from.id.as_str()]);
    while let Some(next) = stack.pop() {
        for id in links(next) {
            if id == to {
                return true;
            }
            if seen.insert(id) {
                stack.extend(tasks.get(id));
            }
        }
    }
    false
}

fn is_hex(w: &str) -> bool {
    (7..=40).contains(&w.len()) && w.chars().all(|c| c.is_ascii_hexdigit())
}

/// A pull request by its number (`#12`, or `12` after `pr:`) or its URL.
pub fn pull_request(w: &str, prefixed: bool) -> Option<StartFrom> {
    let count = |w: &str| w.strip_prefix('+').unwrap_or(w).parse::<u32>().ok().map(i64::from);
    if let Some(n) = w.strip_prefix('#').or(prefixed.then_some(w))
        && !n.contains("://")
    {
        return count(n).map(|number| StartFrom::PullRequest { number, repo: None });
    }
    let (_, path) = w.strip_prefix("https://").or_else(|| w.strip_prefix("http://"))?.split_once('/')?;
    let parts: Vec<&str> = path.split(['/', '#', '?']).collect();
    match parts.as_slice() {
        [owner, repo, "pull", n, ..] if !owner.is_empty() && !repo.is_empty() => {
            count(n).map(|number| StartFrom::PullRequest { number, repo: Some(format!("{owner}/{repo}")) })
        }
        _ => None,
    }
}

/// Where a task starts from, as it is given: an object, or words like `task:HE-12`, `pr:34`, `branch:x` or `x`.
pub fn start_from(tasks: &Index<'_>, project: &Project, task: Option<&str>, given: Option<&Value>) -> Res<Option<StartFrom>> {
    let start = match given {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => match some(text) {
            None => return Ok(None),
            Some(text) => start_of_words(tasks, project, &text)?,
        },
        Some(object) => serde_json::from_value(object.clone()).map_err(bad_start)?,
    };
    match &start {
        StartFrom::Branch { branch } if !valid_branch_name(branch) => return Err(bad_start(format!("\"{branch}\" isn't a valid branch name"))),
        StartFrom::Commit { commit } if !is_hex(commit) => return Err(bad_start(format!("\"{commit}\" isn't a commit's SHA (7 to 40 hex digits)"))),
        StartFrom::PullRequest { number, .. } if *number < 1 => return Err(bad_start("a pull request's number starts at 1")),
        StartFrom::Task { task_id } => {
            let t = *tasks.get(task_id.as_str()).ok_or_else(|| bad_start(format!("no task {task_id}")))?;
            let title = &t.title;
            if t.kind != TaskKind::Task || t.project_id.as_deref() != Some(&project.id) {
                return Err(bad_start(format!("\"{title}\" isn't a task in the same project")));
            }
            if t.task_type == Some(TaskType::Stack) {
                return Err(bad_start(format!("\"{title}\" is a stack's thread, with no branch to start from")));
            }
            if Some(t.id.as_str()) == task {
                return Err(bad_start("a task can't start from itself"));
            }
            if !has_own_branch(t) {
                return Err(bad_start(format!("\"{title}\" has no branch of its own to start from")));
            }
            if task.is_some_and(|id| reaches(tasks, t, id, |x| start_task(x).into_iter().chain(x.parent_id.as_deref()).collect())) {
                return Err(bad_start(format!("\"{title}\" needs this task's worktree first (it starts from it, or is in it)")));
            }
        }
        _ => {}
    }
    Ok(Some(start))
}

fn start_of_words(tasks: &Index<'_>, project: &Project, text: &str) -> Res<StartFrom> {
    let named = text.split_once(':').filter(|(kind, _)| ["task", "branch", "pr", "commit"].contains(kind));
    let (kind, what) = named.map_or((None, text), |(kind, what)| (Some(kind), what.trim()));
    let task = || find(tasks, project, what).map(|t| StartFrom::Task { task_id: t.id.clone() });
    let commit = || is_hex(what).then(|| StartFrom::Commit { commit: what.to_lowercase() });
    let branch = || StartFrom::Branch { branch: what.to_owned() };
    match kind {
        Some("task") => task().ok_or_else(|| bad_start(format!("no task {what} in {}", project.name))),
        Some("pr") => pull_request(what, true).ok_or_else(|| bad_start(format!("\"{what}\" isn't a pull request's number or URL"))),
        Some("commit") => commit().ok_or_else(|| bad_start(format!("\"{what}\" isn't a commit's SHA (7 to 40 hex digits)"))),
        Some(_) => Ok(branch()),
        None => Ok(task().or_else(|| pull_request(what, false)).or_else(commit).unwrap_or_else(branch)),
    }
}

/// The task it is to merge into, or none for the base branch.
pub fn merges_into<'a>(tasks: &Index<'a>, project: &Project, task: Option<&Task>, given: Option<&String>) -> Res<Option<&'a Task>> {
    let Some(text) = given.and_then(|m| some(m)) else { return Ok(None) };
    let t = find(tasks, project, &text).ok_or_else(|| bad_target(format!("no task {text} in {}", project.name)))?;
    let title = &t.title;
    if t.kind != TaskKind::Task {
        return Err(bad_target(format!("{text} isn't a task")));
    }
    if t.task_type == Some(TaskType::Stack) {
        return Err(bad_target(format!("\"{title}\" is a stack's thread, with no branch to merge into")));
    }
    if task.is_some_and(|own| own.id == t.id) {
        return Err(bad_target("a task can't merge into itself"));
    }
    if !has_own_branch(t) {
        return Err(bad_target(format!("\"{title}\" has no branch of its own to merge into")));
    }
    if t.status == Status::Done {
        return Err(bad_target(format!("\"{title}\" is done already, so there's nothing to merge into")));
    }
    let links = |x: &'a Task| x.merges_into.as_deref().into_iter().chain(start_task(x)).chain(x.parent_id.as_deref()).collect();
    if task.is_some_and(|own| reaches(tasks, t, &own.id, links)) {
        return Err(bad_target(format!("\"{title}\" merges into this task already, or builds on it")));
    }
    Ok(Some(t))
}

pub fn dependencies(tasks: &Index<'_>, task: Option<&str>, project: Option<&str>, ids: &[String]) -> Res<Vec<String>> {
    if project.is_none() && !ids.is_empty() {
        return Err(bad_deps("only tasks in a project can have dependencies"));
    }
    let mut out: Vec<String> = vec![];
    for id in ids {
        if out.contains(id) {
            continue;
        }
        let dep = *tasks.get(id.as_str()).ok_or_else(|| bad_deps(format!("no task {id}")))?;
        let title = &dep.title;
        if dep.kind != TaskKind::Task || dep.project_id.as_deref() != project {
            return Err(bad_deps(format!("\"{title}\" isn't a task in the same project")));
        }
        if dep.task_type == Some(TaskType::Stack) {
            return Err(bad_deps(format!("\"{title}\" is a stack's thread, which is never done")));
        }
        if dep.task_type == Some(TaskType::Learning) {
            return Err(bad_deps(format!("\"{title}\" is a learning thread, which is never done")));
        }
        if Some(dep.id.as_str()) == task {
            return Err(bad_deps("a task can't depend on itself"));
        }
        if task.is_some_and(|own| reaches(tasks, dep, own, |x| x.depends_on.iter().map(String::as_str).collect())) {
            return Err(bad_deps(format!("\"{title}\" already depends on this task")));
        }
        out.push(dep.id.clone());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::lanes::tests::task;
    use super::super::repo::index;
    use super::*;

    #[test]
    fn a_title_of_a_description() {
        assert_eq!(placeholder_title("\n## Fix it\nmore"), "Fix it");
        assert_eq!(placeholder_title("Attached files:\n- /a/b.png\n- c.txt"), "Attached b.png and 1 more");
        let long = "word ".repeat(20);
        assert_eq!(placeholder_title(&long), format!("{}…", "word ".repeat(12).trim_end()));
    }

    #[test]
    fn branch_names() {
        for ok in ["a", "ia/he-1-x", "a.b"] {
            assert!(valid_branch_name(ok), "{ok}");
        }
        for no in ["", "@", "-a", "a..b", "a b", "a/.b", "a.lock", "a/", "a@{b"] {
            assert!(!valid_branch_name(no), "{no}");
        }
    }

    #[test]
    fn where_a_task_starts() {
        let project = Project { id: "p".into(), key: "HE".into(), former_keys: vec!["OLD".into()], ..Project::default() };
        let of = |id: &str, n| Task { project_id: Some("p".into()), number: n, ..task(id) };
        let own = Task { start_from: Some(StartFrom::Task { task_id: "a".into() }), ..of("b", 2) };
        let rows = [of("a", 1), own];
        let tasks = index(&rows);
        let start = |words: &str, task: Option<&str>| start_from(&tasks, &project, task, Some(&json!(words)));
        assert_eq!(start("he-1", None).unwrap(), Some(StartFrom::Task { task_id: "a".into() }));
        assert_eq!(start("old-1", None).unwrap(), Some(StartFrom::Task { task_id: "a".into() }));
        assert_eq!(start("pr: 12", None).unwrap(), Some(StartFrom::PullRequest { number: 12, repo: None }));
        assert_eq!(start("https://github.com/o/r/pull/3/files", None).unwrap(), Some(StartFrom::PullRequest { number: 3, repo: Some("o/r".into()) }));
        assert_eq!(start("ABCDEF0", None).unwrap(), Some(StartFrom::Commit { commit: "abcdef0".into() }));
        assert_eq!(start("feature", None).unwrap(), Some(StartFrom::Branch { branch: "feature".into() }));
        assert!(start("HE-2", Some("a")).unwrap_err().text().contains("needs this task's worktree first"));
        assert!(start("task:HE-9", None).unwrap_err().text().contains("no task HE-9"));
    }
}
