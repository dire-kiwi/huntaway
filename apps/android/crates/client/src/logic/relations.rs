//! How tasks hang together: what one waits for, merges into, is stacked on, or was made with. Ported from
//! apps/web/src/components/board (Dependencies.tsx, MergesInto.tsx, StackedOn.tsx, Sets.tsx, Fanout.tsx, stacks.ts).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::board::status_label;
use super::query::{is_merged, labels, merge_queued};
use crate::Board;
use crate::model::{Status, Task};

/// How far a chain of merged tasks is followed.
const DEEP: usize = 16;

/// What happened to the task another one goes into or lands after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Open,
    Merged,
    /// Done without being merged: who goes there waits for a person to say where it goes now.
    Closed,
    Deleted,
}

impl Fate {
    fn of(t: Option<&Arc<Task>>) -> Self {
        match t {
            None => Self::Deleted,
            Some(t) if is_merged(t) => Self::Merged,
            Some(t) if t.status == Status::Done => Self::Closed,
            Some(_) => Self::Open,
        }
    }

    pub fn holds(self) -> bool {
        matches!(self, Self::Closed | Self::Deleted)
    }
}

/// How a level stands to the one below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The one below is merged and its branch goes onto where that went.
    Restacking,
    Conflict,
    On(Fate),
}

/// The task `t` lands after, whose branch its own started from.
pub fn below_id(t: &Task) -> Option<&str> {
    let from = t.start_from.as_ref().filter(|f| t.kind == "task" && t.merges_into.is_none() && f.kind_of == "task")?;
    from.task_id.as_deref()
}

/// What a status is called of a task that others hang on.
pub fn fate_label(t: &Task) -> &'static str {
    match Fate::of(Some(&Arc::new(t.clone()))) {
        Fate::Merged => "merged",
        Fate::Closed => "closed",
        _ => status_label(t.status),
    }
}

/// How much of something is done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// The board's tasks by what they hang on, built once for a revision of the board.
#[derive(Clone, Debug, Default)]
pub struct Relations {
    into: Index,
    above: Index,
    sets: Index,
    fanouts: Index,
    made: HashMap<(String, String), Progress>,
}

/// Tasks by a host and the id of what they hang on.
type Index = HashMap<(String, String), Vec<Arc<Task>>>;

fn index(board: &Board, of: impl Fn(&Task) -> Option<&str>, order: impl Fn(&Task, &Task) -> std::cmp::Ordering) -> Index {
    let mut index = Index::new();
    for t in board.tasks.values() {
        if let Some(id) = of(t) {
            index.entry((t.host_id.clone(), id.to_owned())).or_default().push(t.clone());
        }
    }
    for list in index.values_mut() {
        list.sort_by(|a, b| order(a, b).then_with(|| a.id.cmp(&b.id)));
    }
    index
}

impl Relations {
    pub fn new(board: &Board) -> Self {
        let number = |a: &Task, b: &Task| a.number.cmp(&b.number);
        let made = |a: &Task, b: &Task| a.created_at.cmp(&b.created_at).then_with(|| a.key.cmp(&b.key));
        Self {
            into: index(board, |t| t.merges_into.as_deref().filter(|_| t.kind == "task"), number),
            above: index(board, below_id, number),
            sets: index(board, |t| t.lead_id.as_deref(), made),
            fanouts: index(board, |t| t.fanout_id.as_deref(), |a, b| a.created_at.cmp(&b.created_at).then_with(|| number(a, b))),
            made: made_by(board),
        }
    }

    fn of<'a>(index: &'a Index, t: &Task, id: &str) -> &'a [Arc<Task>] {
        index.get(&(t.host_id.clone(), id.to_owned())).map_or(&[], Vec::as_slice)
    }

    /// Those that merge into `t`'s branch.
    pub fn incoming(&self, t: &Task) -> &[Arc<Task>] {
        Self::of(&self.into, t, &t.id)
    }

    /// The open ones that merge into the task `id` on `host` in the end: past those that did already.
    pub fn reaching(&self, host: &str, id: &str) -> Vec<Arc<Task>> {
        let (mut found, mut seen, mut next) = (Vec::new(), HashSet::from([id.to_owned()]), vec![id.to_owned()]);
        while let Some(at) = next.pop() {
            for t in self.into.get(&(host.to_owned(), at)).into_iter().flatten() {
                if seen.insert(t.id.clone()) {
                    if t.status != Status::Done {
                        found.push(t.clone());
                    } else if is_merged(t) {
                        next.push(t.id.clone());
                    }
                }
            }
        }
        found
    }

    /// Those that land after the task `id` on `host`.
    pub fn levels(&self, host: &str, id: &str) -> &[Arc<Task>] {
        self.above.get(&(host.to_owned(), id.to_owned())).map_or(&[], Vec::as_slice)
    }

    /// Those that land after `t` and are still open.
    pub fn open_levels(&self, t: &Task) -> Vec<&Arc<Task>> {
        Self::of(&self.above, t, &t.id).iter().filter(|l| l.status != Status::Done).collect()
    }

    /// The set `t` is in, its lead first; empty for a task on its own.
    pub fn set(&self, board: &Board, t: &Task) -> Vec<Arc<Task>> {
        let lead = t.lead_id.as_deref().unwrap_or(&t.id);
        let rest = Self::of(&self.sets, t, lead);
        if rest.is_empty() {
            return Vec::new();
        }
        find(board, t, lead).into_iter().chain(rest).cloned().collect()
    }

    /// Those that were made from one prompt with `t`, itself too.
    pub fn fanout(&self, t: &Task) -> &[Arc<Task>] {
        t.fanout_id.as_deref().map_or(&[], |id| Self::of(&self.fanouts, t, id))
    }

    /// How many of the tasks that a plan or a group task made are done.
    pub fn progress(&self, t: &Task) -> Option<Progress> {
        self.made.get(&(t.host_id.clone(), t.id.clone())).copied()
    }

    /// Those of `t`'s set that its merge waits for.
    pub fn set_waits(&self, board: &Board, t: &Task) -> Vec<Arc<Task>> {
        if !merge_queued(t) {
            return Vec::new();
        }
        let ready = |x: &Task| x.status == Status::ReadyForMerge && x.merge_approval.as_deref() != Some("pending");
        self.set(board, t).into_iter().filter(|x| x.id != t.id && x.kind == "task" && x.status != Status::Done && !ready(x)).collect()
    }
}

fn made_by(board: &Board) -> HashMap<(String, String), Progress> {
    let mut made: HashMap<_, Progress> = HashMap::new();
    for t in board.tasks.values().filter(|t| t.kind == "task") {
        let Some(maker) = t.created_by.as_deref().and_then(|id| find(board, t, id)) else { continue };
        let group = maker.group_name.as_ref().filter(|g| maker.project_id.is_none() && !g.is_empty());
        let counts = match group {
            Some(group) => {
                board.projects.iter().any(|p| p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref() && p.group_name.as_ref() == Some(group))
            }
            None => labels(maker).contains(&super::query::Kind::Plan),
        };
        if counts {
            let progress = made.entry((maker.host_id.clone(), maker.id.clone())).or_default();
            progress.total += 1;
            progress.done += usize::from(t.status == Status::Done);
        }
    }
    made
}

/// The task `id` on `t`'s host.
pub fn find<'a>(board: &'a Board, t: &Task, id: &str) -> Option<&'a Arc<Task>> {
    board.tasks.get(&(t.host_id.clone(), id.to_owned()))
}

/// The tasks `t` depends on that aren't merged, as far as the board has them.
pub fn unmet<'a>(board: &'a Board, t: &Task) -> Vec<&'a Arc<Task>> {
    t.depends_on.iter().filter_map(|id| find(board, t, id)).filter(|d| !is_merged(d)).collect()
}

/// Where `t` merges in the end: past the merged ones, the first task that isn't, and what became of it.
pub fn target<'a>(board: &'a Board, t: &Task) -> Option<(Fate, Option<&'a Arc<Task>>)> {
    let mut id = t.merges_into.clone()?;
    let mut last = None;
    for _ in 0..DEEP {
        let at = find(board, t, &id);
        let fate = Fate::of(at);
        last = at;
        match at.and_then(|at| at.merges_into.clone()) {
            Some(next) if fate == Fate::Merged => id = next,
            _ => return Some((fate, at)),
        }
    }
    Some((Fate::of(last), last))
}

/// How `t` stands to the one it lands after, if it does.
pub fn level<'a>(board: &'a Board, t: &Task) -> Option<(Level, Option<&'a Arc<Task>>)> {
    let id = below_id(t);
    let below = id.and_then(|id| find(board, t, id));
    let restack = t.restack.as_deref().filter(|_| t.status != Status::Done);
    match restack {
        Some("due") => Some((Level::Restacking, below)),
        Some("conflict") => Some((Level::Conflict, below)),
        _ => id.map(|_| (Level::On(Fate::of(below)), below)),
    }
}

/// Tasks that land one after another: `main` from the bottom up, `beside` those that branch off it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    pub main: Vec<Arc<Task>>,
    pub beside: Vec<Arc<Task>>,
}

impl Stack {
    pub fn bottom(&self) -> &Arc<Task> {
        &self.main[0]
    }

    pub fn tasks(&self) -> impl Iterator<Item = &Arc<Task>> {
        self.main.iter().chain(&self.beside)
    }

    /// `<host id>:<task id>` of its bottom.
    pub fn key(&self) -> String {
        format!("{}:{}", self.bottom().host_id, self.bottom().id)
    }

    pub fn open(&self) -> impl Iterator<Item = &Arc<Task>> {
        self.main.iter().filter(|t| t.status != Status::Done)
    }

    /// The column it stands in: that of the level that needs a person most.
    pub fn column(&self) -> Status {
        const ORDER: [Status; 6] = [Status::NeedsAttention, Status::InProgress, Status::InReview, Status::ReadyForMerge, Status::Todo, Status::Backlog];
        ORDER.into_iter().find(|s| self.tasks().any(|t| t.status == *s)).unwrap_or(Status::Done)
    }
}

/// The stacks among `tasks`, each with two levels or more.
pub fn stacks(tasks: &[Arc<Task>]) -> Vec<Stack> {
    let here: HashSet<(&str, &str)> = tasks.iter().map(|t| (t.host_id.as_str(), t.id.as_str())).collect();
    let mut above: HashMap<(&str, &str), Vec<&Arc<Task>>> = HashMap::new();
    let below = |t: &'_ Arc<Task>| below_id(t).is_some_and(|id| here.contains(&(t.host_id.as_str(), id)));
    for t in tasks.iter().filter(|t| below(t)) {
        above.entry((&t.host_id, below_id(t).unwrap_or_default())).or_default().push(t);
    }
    for list in above.values_mut() {
        list.sort_by_key(|t| t.number);
    }
    let on = |t: &Arc<Task>| above.get(&(t.host_id.as_str(), t.id.as_str())).cloned().unwrap_or_default();
    let mut found = Vec::new();
    for bottom in tasks.iter().filter(|t| !below(t) && !on(t).is_empty()) {
        let mut seen = HashSet::from([bottom.id.clone()]);
        let (mut main, mut beside) = (vec![bottom.clone()], Vec::new());
        let mut at = Some(bottom.clone());
        while let Some(level) = at {
            let ups: Vec<_> = on(&level).into_iter().filter(|t| !seen.contains(&t.id)).collect();
            let next = ups.iter().find(|t| t.github_stack.is_some()).or(ups.first()).map(|t| Arc::clone(t));
            if let Some(next) = &next {
                seen.insert(next.id.clone());
                main.push(next.clone());
            }
            let mut rest: Vec<_> = ups.into_iter().filter(|t| next.as_ref().is_none_or(|n| n.id != t.id)).rev().collect();
            while let Some(t) = rest.pop() {
                if seen.insert(t.id.clone()) {
                    beside.push(t.clone());
                    rest.extend(on(t).into_iter().rev());
                }
            }
            at = next;
        }
        found.push(Stack { main, beside });
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::model::Project;

    fn task(id: &str, number: u64, more: Value) -> Arc<Task> {
        let mut v = json!({ "id": id, "host_id": "h", "project_id": "x", "kind": "task", "status": "todo", "number": number, "key": format!("X-{number}") });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(serde_json::from_value(v).unwrap())
    }

    fn board(tasks: &[Arc<Task>]) -> Board {
        let project = Project { host_id: "h".into(), id: "x".into(), group_name: Some("Apps".into()), ..Project::default() };
        Board { projects: vec![project], tasks: tasks.iter().map(|t| ((t.host_id.clone(), t.id.clone()), t.clone())).collect(), ..Board::default() }
    }

    fn ids<'a>(tasks: impl IntoIterator<Item = &'a Arc<Task>>) -> String {
        tasks.into_iter().map(|t| t.id.as_str()).collect()
    }

    fn after(id: &str) -> Value {
        json!({ "start_from": { "type": "task", "task_id": id } })
    }

    #[test]
    fn a_target_is_followed_through_what_is_merged() {
        let b = board(&[
            task("a", 1, json!({ "merges_into": "b" })),
            task("b", 2, json!({ "status": "done", "merges_into": "c" })),
            task("c", 3, json!({ "status": "done", "resolution": "wont_fix" })),
            task("d", 4, json!({ "merges_into": "gone" })),
            task("e", 5, json!({ "merges_into": "f", "status": "done" })),
            task("f", 6, json!({ "status": "done", "merges_into": "e" })),
        ]);
        let of = |id: &str| target(&b, &b.tasks[&("h".into(), id.into())]).map(|(fate, t)| (fate, t.map(|t| t.id.as_str())));
        assert_eq!(of("a"), Some((Fate::Closed, Some("c"))));
        assert_eq!((of("d"), of("c")), (Some((Fate::Deleted, None)), None));
        assert_eq!(of("e").map(|(fate, _)| fate), Some(Fate::Merged), "a ring ends");
        let r = Relations::new(&b);
        assert_eq!(ids(r.incoming(&b.tasks[&("h".into(), "c".into())])), "b");
    }

    #[test]
    fn a_level_stands_on_what_became_of_the_one_below() {
        let mut due = after("b");
        due["restack"] = json!("due");
        let mut into = after("a");
        into["merges_into"] = json!("a");
        let b = board(&[task("a", 1, json!({})), task("b", 2, after("a")), task("c", 3, due), task("d", 4, after("gone")), task("e", 5, into)]);
        let of = |id: &str| level(&b, &b.tasks[&("h".into(), id.into())]).map(|(l, _)| l);
        assert_eq!(
            [of("a"), of("b"), of("c"), of("d"), of("e")],
            [None, Some(Level::On(Fate::Open)), Some(Level::Restacking), Some(Level::On(Fate::Deleted)), None]
        );
        assert_eq!(ids(Relations::new(&b).open_levels(&b.tasks[&("h".into(), "a".into())])), "b");
    }

    #[test]
    fn sets_fanouts_and_plans_know_their_own() {
        let merging = |status: &str| json!({ "lead_id": "a", "status": status, "merging": status == "ready_for_merge" });
        let lead = task("a", 1, json!({ "status": "ready_for_merge", "merging": true, "labels": ["plan"] }));
        let b = board(&[
            lead.clone(),
            task("b", 2, merging("in_review")),
            task("c", 3, merging("ready_for_merge")),
            task("d", 4, json!({ "fanout_id": "f", "created_by": "a", "status": "done" })),
            task("e", 5, json!({ "fanout_id": "f", "created_by": "a" })),
            task("g", 6, json!({ "project_id": null, "group_name": "Apps" })),
            task("i", 7, json!({ "created_by": "g" })),
            task("j", 8, json!({ "created_by": "e", "project_id": null })),
        ]);
        let r = Relations::new(&b);
        let t = |id: &str| b.tasks[&("h".into(), id.into())].clone();
        assert_eq!((ids(&r.set(&b, &t("c"))), ids(&r.set(&b, &lead)), ids(&r.set(&b, &t("d")))), ("abc".into(), "abc".into(), String::new()));
        assert_eq!((ids(&r.set_waits(&b, &lead)), ids(&r.set_waits(&b, &t("b")))), ("b".into(), String::new()));
        assert_eq!((ids(r.fanout(&t("e"))), ids(r.fanout(&lead))), ("de".into(), String::new()));
        assert_eq!(
            [r.progress(&lead), r.progress(&t("g")), r.progress(&t("e"))],
            [Some(Progress { done: 1, total: 2 }), Some(Progress { done: 0, total: 1 }), None]
        );
    }

    #[test]
    fn unmet_dependencies_are_those_not_merged() {
        let t = task("a", 1, json!({ "depends_on": ["b", "c", "gone"] }));
        let b = board(&[t.clone(), task("b", 2, json!({ "status": "done" })), task("c", 3, json!({}))]);
        assert_eq!(ids(unmet(&b, &t)), "c");
    }

    #[test]
    fn a_stack_goes_up_the_branch_that_github_has() {
        let mut on_github = after("a");
        on_github["github_stack"] = json!(7);
        on_github["status"] = json!("in_review");
        let tasks = [
            task("a", 1, json!({ "status": "done" })),
            task("b", 2, after("a")),
            task("c", 3, on_github),
            task("d", 4, after("b")),
            task("e", 5, after("c")),
            task("z", 6, json!({})),
        ];
        let found = stacks(&tasks);
        assert_eq!(found.len(), 1);
        assert_eq!((ids(&found[0].main), ids(&found[0].beside), found[0].key()), ("ace".into(), "bd".into(), "h:a".into()));
        assert_eq!((found[0].column(), ids(found[0].open())), (Status::InReview, "ce".into()));
        assert!(stacks(&[task("a", 1, after("b")), task("b", 2, after("a"))]).is_empty(), "a ring has no bottom");
    }
}
