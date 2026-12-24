//! What a task's own view says of it: which tabs and sections it has and the words of those about where it goes. Ported
//! from apps/web/src/components/task (openingTab.ts, view/details) and components/board (MergesInto.tsx, StackedOn.tsx).

use std::collections::HashSet;
use std::sync::Arc;

use super::badges::{github_stack_url, on_github, restacker};
use super::query::{Kind, documents_only, is_group_task, is_merged, labels};
use super::relations::{Fate, Level, below_id, find, level};
use crate::Board;
use crate::model::{Status, Task, TrackedItem};

/// What kind of task it is, as far as its sections go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub group: bool,
    pub documents: bool,
    pub scratch: bool,
    pub assistant: bool,
    /// A thread that is never done: an assistant's, a pen's, a stack's, a learning subject's.
    pub lasting: bool,
    /// Its agent changes a repository.
    pub code: bool,
    /// Its work can go into another task's branch.
    pub merges_into: bool,
}

impl Facts {
    pub fn of(t: &Task) -> Self {
        let typed = |of: &str| t.kind == "task" && t.task_type.as_deref() == Some(of);
        let (group, documents, scratch, assistant) = (is_group_task(t), documents_only(t), typed("scratch"), typed("assistant"));
        let lasting = ["assistant", "pens", "pen", "stack", "learning"].into_iter().any(typed);
        let code = !group && !documents && !scratch && !lasting;
        let goes = t.merges_into.is_some();
        let merges_into = t.kind == "task"
            && t.project_id.is_some()
            && code
            && t.parent_id.is_none()
            && (t.use_worktree || t.branch.is_some() || goes)
            && (t.status != Status::Done || goes);
        Self { group, documents, scratch, assistant, lasting, code, merges_into }
    }
}

/// The document its agent made is there to be read, rather than being written.
pub fn document_ready(t: &Task) -> bool {
    t.document_at.is_some() && !t.running && !matches!(t.status, Status::InProgress | Status::NeedsAttention)
}

/// The name of the tab a task opens on.
pub fn opening_tab(t: &Task) -> &'static str {
    if let Some(label) = labels(t).first().filter(|_| document_ready(t)) {
        return label_id(*label);
    }
    let facts = Facts::of(t);
    if facts.documents || facts.lasting || !matches!(t.status, Status::Todo | Status::Backlog) { "thread" } else { "details" }
}

/// What the board calls a label.
pub fn label_id(label: Kind) -> &'static str {
    match label {
        Kind::Plan => "plan",
        Kind::Artifact => "artifact",
        _ => "diagram",
    }
}

/// How work the agent keeps an eye on is, by the task it is of when that has come further.
pub fn tracked_status<'a>(item: &'a TrackedItem, t: Option<&Task>) -> &'a str {
    let Some(t) = t.filter(|_| item.status != "failed" && item.status != "done") else { return &item.status };
    let waits = matches!(t.status, Status::NeedsAttention | Status::InReview);
    match item.status.as_str() {
        _ if t.status == Status::Done => "done",
        "working" | "waiting_task" if waits => "waiting_user",
        own => own,
    }
}

fn newest(mut tasks: Vec<Arc<Task>>) -> Vec<Arc<Task>> {
    tasks.sort_by_key(|t| std::cmp::Reverse(t.number));
    tasks
}

/// Another task of `t`'s project.
fn neighbour(t: &Task, other: &Task) -> bool {
    other.kind == "task" && other.host_id == t.host_id && other.project_id == t.project_id && other.id != t.id
}

/// The tasks `t` can be made to depend on.
pub fn dependable(board: &Board, t: &Task) -> Vec<Arc<Task>> {
    let fits = |o: &&Arc<Task>| {
        neighbour(t, o) && o.parent_id.is_none() && o.task_type.as_deref() != Some("learning") && !is_merged(o) && !t.depends_on.contains(&o.id)
    };
    newest(board.tasks.values().filter(fits).cloned().collect())
}

/// Whether `from` goes into `t`, or came from it, by however many others.
fn leads_back(board: &Board, from: &Arc<Task>, t: &Task) -> bool {
    let mut seen = HashSet::from([from.id.as_str()]);
    let mut rest = vec![from];
    while let Some(next) = rest.pop() {
        let start = next.start_from.as_ref().filter(|f| f.kind_of == "task").and_then(|f| f.task_id.as_deref());
        for id in [next.merges_into.as_deref(), start, next.parent_id.as_deref()].into_iter().flatten() {
            if id == t.id {
                return true;
            }
            if seen.insert(id) {
                rest.extend(find(board, t, id));
            }
        }
    }
    false
}

/// The tasks whose branch `t`'s work can go into.
pub fn targets(board: &Board, t: &Task) -> Vec<Arc<Task>> {
    let fits = |o: &&Arc<Task>| {
        neighbour(t, o)
            && o.status != Status::Done
            && o.task_type.as_deref() != Some("scratch")
            && !documents_only(o)
            && (o.use_worktree || o.branch.is_some())
            && !leads_back(board, o, t)
    };
    newest(board.tasks.values().filter(fits).cloned().collect())
}

/// `A, B and C`.
pub fn key_list<'a>(tasks: impl IntoIterator<Item = &'a Arc<Task>>) -> String {
    let keys: Vec<&str> = tasks.into_iter().map(|t| t.key.as_str()).collect();
    match keys.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => keys.concat(),
    }
}

/// What landing after another task means for `t` now. `base` is its project's own branch.
pub fn stacked_note(board: &Board, t: &Task, base: &str) -> Option<String> {
    let by = restacker(t);
    Some(match level(board, t)?.0 {
        Level::On(Fate::Open) if t.status == Status::ReadyForMerge => {
            format!("Its merge waits for that one to be merged. Then {by} restacks it onto where that went, and it merges there.")
        }
        Level::On(Fate::Open) if on_github(t) => {
            "Its pull request is in a stack on GitHub with that task's. It merges after that one: GitHub then restacks it onto where that went.".into()
        }
        Level::On(Fate::Open) => "Its pull request targets that task's branch, as an ordinary pull request (GitHub doesn't know they're related). It merges \
                                  after that one: the board then restacks it onto where that went."
            .into(),
        Level::Restacking => format!("That one is merged: {by} is restacking this onto where it went."),
        Level::Conflict => {
            "That one is merged, but the board couldn't restack this onto where it went: its agent is asked to. Its merge waits until then.".into()
        }
        Level::On(Fate::Merged) if t.status != Status::Done => {
            format!("That one is merged, so this goes where it went ({}).", t.base_branch.as_deref().filter(|b| !b.is_empty()).unwrap_or(base))
        }
        Level::On(_) => return None,
    })
}

/// What becomes of those that land after a task once it is merged.
pub fn levels_note(levels: &[Arc<Task>]) -> &'static str {
    let there = levels.iter().filter(|t| on_github(t)).count();
    match there {
        0 => "They land after this task: once it's merged, they're restacked onto where it went, by the board.",
        n if n == levels.len() => {
            "They land after this task: once it's merged, they're restacked onto where it went, by GitHub (they're in a stack there with it)."
        }
        _ => {
            "They land after this task: once it's merged, they're restacked onto where it went, by GitHub for those stacked on it there and by the board \
             for the others."
        }
    }
}

/// The tasks whose merge waits for a person to say where it goes, now that the one they went to is gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// The one that is gone; none when it was deleted.
    pub gone: Option<Arc<Task>>,
    /// They land after it rather than merge into it.
    pub stacked: bool,
    pub tasks: Vec<Arc<Task>>,
    /// The key of the task, or the branch, that it was going to itself.
    pub onward: String,
}

/// What of `gone_id`'s is held up. `base` is the project's own branch.
pub fn held(board: &Board, relations: &super::relations::Relations, host: &str, gone_id: &str, stacked: bool, base: &str) -> Option<Held> {
    let open = |t: &&Arc<Task>| t.status != Status::Done;
    let tasks = if stacked { relations.levels(host, gone_id).iter().filter(open).cloned().collect() } else { relations.reaching(host, gone_id) };
    let gone = board.tasks.get(&(host.to_owned(), gone_id.to_owned())).cloned();
    let of = |id: Option<&str>| gone.as_ref().zip(id).and_then(|(g, id)| find(board, g, id)).filter(open);
    let under = of(gone.as_ref().filter(|_| stacked).and_then(|g| below_id(g)));
    let onward = under.or_else(|| of(gone.as_ref().and_then(|g| g.merges_into.as_deref()))).map_or_else(|| base.to_owned(), |t| t.key.clone());
    (!tasks.is_empty()).then_some(Held { gone, stacked, tasks, onward })
}

impl Held {
    /// What happened, and what is asked.
    pub fn said(&self) -> String {
        let how = if self.stacked { "land after" } else { "merge into" };
        let one = self.tasks.len() == 1;
        let what = match &self.gone {
            Some(g) => format!("{} was closed without being merged", g.key),
            None => format!("The task they {how} was deleted"),
        };
        let keys = key_list(&self.tasks);
        let (waits, goes) = if one { (format!("{keys}'s merge waits"), "it goes") } else { (format!("the merges of {keys} wait"), "they all go") };
        let more = match &self.gone {
            _ if self.stacked => {
                format!(" The board restacks {} there, without its commits.", if one { "its branch" } else { "their branches" })
            }
            Some(g) => format!(" A branch that started from {}'s may still have its commits: its next merge asks you whether to keep them.", g.key),
            None => String::new(),
        };
        format!("{what}, so {waits}. Choose where {goes} now.{more}")
    }

    /// The words of the button that has them go on.
    pub fn onward_said(&self) -> String {
        match &self.gone {
            Some(g) => format!("Go where {} was going ({})", g.key, self.onward),
            None => format!("Merge into {} instead", self.onward),
        }
    }

    pub fn close_said(&self) -> String {
        if self.tasks.len() == 1 { "Close it too".into() } else { format!("Close them ({}) too", key_list(&self.tasks)) }
    }
}

/// What a branch began at, in words that can be typed too.
pub fn start_said(board: &Board, t: &Task) -> Option<String> {
    let from = t.start_from.as_ref()?;
    match from.kind_of.as_str() {
        "branch" => from.branch.clone(),
        "task" => Some(from.task_id.as_deref().and_then(|id| find(board, t, id)).map_or_else(|| "a deleted task".into(), |o| o.key.clone())),
        "pull_request" => {
            let number = from.number?;
            Some(from.repo.as_ref().map_or_else(|| format!("#{number}"), |repo| format!("https://github.com/{repo}/pull/{number}")))
        }
        _ => from.commit.clone(),
    }
}

/// The tasks that `t`'s agent made: those of its own group, or all when it has none, and the ones outside it.
pub fn made(board: &Board, t: &Task) -> (Vec<Arc<Task>>, Vec<Arc<Task>>) {
    let mut all: Vec<Arc<Task>> =
        board.tasks.values().filter(|o| o.kind == "task" && o.host_id == t.host_id && o.created_by.as_deref() == Some(&t.id)).cloned().collect();
    all.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.number.cmp(&b.number)));
    if !is_group_task(t) {
        return (all, Vec::new());
    }
    let inside = |o: &Arc<Task>| board.projects.iter().any(|p| p.host_id == o.host_id && Some(&p.id) == o.project_id.as_ref() && p.group_name == t.group_name);
    all.into_iter().partition(inside)
}

/// What a thread that isn't ordinary work is for: a heading and a paragraph.
pub fn about(board: &Board, t: &Task) -> Option<(&'static str, String)> {
    let facts = Facts::of(t);
    let folder = t.work_dir.as_deref().is_some_and(|d| !d.is_empty());
    if facts.scratch {
        let said = match (&t.project_id, folder) {
            (Some(_), _) => "Its agent works in the task's own folder, with no worktree, and reads the repository.",
            (None, true) => "In no project: its agent works in this folder, with no repository.",
            (None, false) => "In no project: its agent works in the task's own folder, with no repository.",
        };
        return Some(("Scratch", said.into()));
    }
    if t.kind != "task" {
        return None;
    }
    match t.task_type.as_deref()? {
        "pens" => Some((
            "Pens thread",
            "This profile's pens thread: one lasting conversation that arranges the pens, the tabs over the profile's board. Tell it what you're working on \
             and it sets them up; it doesn't change the tasks themselves unless you ask."
                .into(),
        )),
        "pen" => {
            let pen = board.pens.iter().find(|p| p.host_id == t.host_id && p.thread_id.as_ref() == Some(&t.id));
            let whose = pen.map_or_else(|| "The thread of a pen that's gone".into(), |p| format!("The {} pen's own thread", p.name));
            let said = "one lasting conversation about the pen's tasks. Its agent is told which tasks are in the pen, puts the tasks it creates there, and \
                        keeps notes on what the pen is for. It's renamed with the pen, and deleted with it.";
            Some(("Pen thread", format!("{whose}: {said}")))
        }
        "stack" => {
            let bottom = t.parent_id.as_deref().and_then(|id| find(board, t, id));
            let whose =
                bottom.map_or_else(|| "The thread of a stack that's gone".into(), |b| format!("The own thread of the stack that starts with {}", b.title));
            let said = "one lasting conversation that manages the stack as a whole. Message it to restack the levels onto each other, push them or set \
                        their pull requests right; the levels' agents hand it that work too. Its agent is told the levels, their branches and worktrees \
                        each time it starts.";
            Some(("Stack thread", format!("{whose}: {said}")))
        }
        "learning" => {
            let (reads, page) = match t.project_id {
                Some(_) => ("It reads the project's repository without changing it", "project"),
                None => ("Its subject isn't a part of a project, so it teaches from sources it finds and reads", "profile"),
            };
            let said = format!(
                "A learning subject's thread: one lasting conversation in which its agent teaches you the subject and questions you on it. {reads}, and the \
                 board keeps the record of what you were asked outside the conversation, so /new loses nothing. It's on the {page}'s Learn page, and \
                 removing the subject deletes it."
            );
            Some(("Learning thread", said))
        }
        _ => None,
    }
}

/// The stack on GitHub, as a link's words and its address.
pub fn stack_link(t: &Task) -> Option<(String, String)> {
    let url = github_stack_url(t).filter(|_| t.status != Status::Done)?;
    Some((format!("Stack #{} on GitHub", t.github_stack?), url))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::logic::relations::Relations;

    fn task(id: &str, number: u64, more: Value) -> Arc<Task> {
        let mut v = json!({ "id": id, "host_id": "h", "project_id": "x", "kind": "task", "status": "todo", "number": number, "key": format!("X-{number}"), "use_worktree": true });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(serde_json::from_value(v).unwrap())
    }

    fn board(tasks: &[Arc<Task>]) -> Board {
        Board { tasks: tasks.iter().map(|t| ((t.host_id.clone(), t.id.clone()), t.clone())).collect(), ..Board::default() }
    }

    fn keys(tasks: &[Arc<Task>]) -> String {
        key_list(tasks)
    }

    #[test]
    fn a_task_opens_on_what_there_is_to_see() {
        let on = |more: Value| opening_tab(&task("a", 1, more));
        assert_eq!([on(json!({})), on(json!({ "status": "in_review" }))], ["details", "thread"]);
        let plan = |status: &str, running: bool| json!({ "labels": ["plan"], "document_at": "x", "status": status, "running": running });
        assert_eq!([on(plan("in_review", false)), on(plan("in_review", true)), on(plan("needs_attention", false))], ["plan", "thread", "thread"]);
        assert_eq!([on(json!({ "task_type": "assistant" })), on(json!({ "work_dir": "d", "labels": ["plan"] }))], ["thread", "thread"]);
    }

    #[test]
    fn what_has_code_can_merge_into_another() {
        let of = |more: Value| Facts::of(&task("a", 1, more));
        assert!(of(json!({})).merges_into);
        assert!(!of(json!({ "status": "done" })).merges_into && of(json!({ "status": "done", "merges_into": "b" })).merges_into);
        assert!(!of(json!({ "task_type": "scratch" })).code && of(json!({ "task_type": "pen" })).lasting && !of(json!({ "work_dir": "w" })).code);
        assert!(of(json!({ "project_id": null, "group_name": "Apps" })).group);
    }

    #[test]
    fn a_task_goes_into_none_that_leads_back_to_it() {
        let a = task("a", 1, json!({}));
        let b = board(&[
            a.clone(),
            task("b", 2, json!({ "merges_into": "a" })),
            task("c", 3, json!({ "start_from": { "type": "task", "task_id": "b" } })),
            task("d", 4, json!({})),
            task("e", 5, json!({ "status": "done" })),
            task("f", 6, json!({ "task_type": "scratch" })),
            task("g", 7, json!({ "project_id": "y" })),
            task("h", 8, json!({ "use_worktree": false })),
        ]);
        assert_eq!(keys(&targets(&b, &a)), "X-4");
        assert_eq!(keys(&dependable(&b, &task("a", 1, json!({ "depends_on": ["d"] })))), "X-8, X-6, X-3 and X-2");
    }

    #[test]
    fn what_was_going_to_a_closed_task_is_held_until_someone_says_where() {
        let b = board(&[
            task("a", 1, json!({ "status": "done", "resolution": "wont_fix", "merges_into": "z" })),
            task("b", 2, json!({ "merges_into": "a" })),
            task("c", 3, json!({ "merges_into": "a", "status": "done" })),
            task("d", 4, json!({ "merges_into": "c" })),
            task("z", 9, json!({})),
            task("l", 5, json!({ "start_from": { "type": "task", "task_id": "gone" } })),
        ]);
        let r = Relations::new(&b);
        let into = held(&b, &r, "h", "a", false, "main").unwrap();
        assert_eq!((keys(&into.tasks), into.onward_said()), ("X-2 and X-4".into(), "Go where X-1 was going (X-9)".into()));
        assert!(into.said().starts_with("X-1 was closed without being merged, so the merges of X-2 and X-4 wait. Choose where they all go now."));
        let on = held(&b, &r, "h", "gone", true, "main").unwrap();
        assert_eq!((on.onward_said(), on.close_said()), ("Merge into main instead".into(), "Close it too".into()));
        assert!(on.said().starts_with("The task they land after was deleted, so X-5's merge waits. Choose where it goes now. The board restacks its branch"));
        assert!(held(&b, &r, "h", "z", false, "main").is_none());
    }

    #[test]
    fn tracked_work_is_as_far_as_its_task() {
        let item = |status: &str| TrackedItem { status: status.into(), ..TrackedItem::default() };
        let of = |own: &str, status: &str| tracked_status(&item(own), Some(&task("a", 1, json!({ "status": status })))).to_owned();
        assert_eq!([of("working", "in_review"), of("working", "done"), of("failed", "done")], ["waiting_user", "done", "failed"]);
        assert_eq!((of("waiting_user", "in_progress"), tracked_status(&item("working"), None).to_owned()), ("waiting_user".into(), "working".into()));
    }

    #[test]
    fn a_start_is_said_as_it_is_typed() {
        let b = board(&[task("a", 1, json!({}))]);
        let of = |from: Value| start_said(&b, &task("b", 2, json!({ "start_from": from })));
        assert_eq!(of(json!({ "type": "task", "task_id": "a" })).as_deref(), Some("X-1"));
        assert_eq!(of(json!({ "type": "pull_request", "number": 4 })).as_deref(), Some("#4"));
        assert_eq!(of(json!({ "type": "pull_request", "number": 4, "repo": "o/r" })).as_deref(), Some("https://github.com/o/r/pull/4"));
        assert_eq!((of(json!({ "type": "commit", "commit": "abc" })), of(Value::Null)), (Some("abc".into()), None));
    }
}
