//! A stack's own thread (apps/server/src/tasks/StackThreads.ts; HE-105): one lasting thread per stack, which the user
//! messages to restack it rather than chasing each level's agent, and which its levels' agents hand stack work to. It's
//! a task of the stack's project (`task_type` `stack`, keyed and numbered as the project's), under the stack's bottom
//! task (`parent_id`), off the board's columns; the Stack card opens it.
//!
//! The pure rules (`settle_threads` and what it reads) and the service: `thread` (`tasks.stackThread`), `find`, and
//! `settle`, the reactor's step that moves a project's stack threads where their stacks are and gives back the ones
//! with no stack left, for the caller to delete; and `before_delete`/`rehome`, `TaskDeletion`'s: the thread of a
//! deleted task's stack goes where its part of the stack will have a home, read before the levels on a merged task are
//! unstacked. `Areas::tasks_delete` also gives a thread still under a deleted task to the first level on it
//! (`lanes::stack_thread_heir`), and `settle` then moves it on where its stack's home is.

use std::sync::Arc;

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::decide::same_start;
use huntaway_board::tasks::facts::{NewRow, NumberFamily};
use huntaway_board::tasks::lanes::{StackState, stack_of, stack_state, stacked_on};
use huntaway_board::tasks::repo;
use huntaway_board::{Areas, Fail, new_id, now};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Status, Task, TaskKind, TaskType};
use huntaway_protocol::errors::RpcError;

/// A stack thread's title, after its stack's: its own title, else its bottom task's.
pub fn stack_thread_title(bottom: &Task) -> String {
    let own = bottom
        .stack_title
        .as_deref()
        .map(huntaway_prompts::js::trim)
        .filter(|t| !t.is_empty());
    format!("Stack: {}", own.unwrap_or(&bottom.title))
}

/// Whether `t` is a stack's own thread.
pub fn is_stack_thread(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Stack)
}

/// The thread of the stack whose levels are `levels`, among `rows`: the one under its bottom, else one under another
/// of its levels. None when it has none yet.
pub fn stack_thread_of<'a>(rows: &'a [Task], levels: &[&Task]) -> Option<&'a Task> {
    let at = |t: &Task| {
        levels
            .iter()
            .position(|l| Some(l.id.as_str()) == t.parent_id.as_deref())
    };
    let mut found: Vec<(usize, &Task)> = rows
        .iter()
        .filter(|t| is_stack_thread(t))
        .filter_map(|t| at(t).map(|i| (i, t)))
        .collect();
    found.sort_by_key(|(i, _)| *i);
    found.first().map(|(_, t)| *t)
}

/// Board order of threads: the oldest first.
fn oldest_first(a: &Task, b: &Task) -> std::cmp::Ordering {
    a.created_at
        .cmp(&b.created_at)
        .then_with(|| a.id.cmp(&b.id))
}

/// A thread moved under another task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub id: String,
    pub to: String,
}

/// What `before_delete` reads of a task to be deleted (`DeleteFacts`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteFacts {
    pub thread: Option<String>,
    pub on: Vec<String>,
}

/// What `settle_threads` decided: threads moved under a stack's bottom, and threads with no stack left to look after.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settled {
    pub moves: Vec<Move>,
    pub drops: Vec<String>,
}

/// Whether stack level `t` is held until the user says where it goes: the level below it was deleted, or closed without
/// being merged, and it isn't done.
pub fn held_level(rows: &[Task], t: &Task) -> bool {
    if t.status == Status::Done {
        return false;
    }
    matches!(
        stack_state(rows, t),
        StackState::Deleted | StackState::Closed
    )
}

/// A level's group: its stack's levels, or just it while it's held; None for a task in neither.
fn group_of<'a>(rows: &'a [Task], t: &'a Task) -> Option<Vec<&'a Task>> {
    match stack_of(rows, t) {
        Some(s) => Some(s.levels),
        None => held_level(rows, t).then(|| vec![t]),
    }
}

/// The stack threads under any of `levels`, the oldest first.
fn threads_under<'a>(rows: &'a [Task], levels: &[String]) -> Vec<&'a Task> {
    let mut out: Vec<&Task> = rows
        .iter()
        .filter(|t| {
            is_stack_thread(t)
                && levels
                    .iter()
                    .any(|l| Some(l.as_str()) == t.parent_id.as_deref())
        })
        .collect();
    out.sort_by(|a, b| oldest_first(a, b));
    out
}

/// Where a thread of task `id`'s stack goes, among `rows`: its stack's bottom, or the task itself while it's held;
/// None for none (gone, a stack thread, or a task in no stack).
pub fn home_in(rows: &[Task], id: &str) -> Option<String> {
    let level = rows.iter().find(|r| r.id == id && !is_stack_thread(r))?;
    match stack_of(rows, level) {
        Some(s) => Some(s.bottom.id.clone()),
        None => held_level(rows, level).then(|| level.id.clone()),
    }
}

/// Whether every level of the stack (or held level) at `home` is done.
fn all_done(rows: &[Task], home: &str) -> bool {
    rows.iter()
        .find(|r| r.id == home)
        .and_then(|level| group_of(rows, level))
        .is_none_or(|g| g.iter().all(|t| t.status == Status::Done))
}

/// Where the stack threads a change of a task touches go (`before` and `after` the change, None when it was made or
/// deleted), among `rows` (its project's tasks of its profile as they are now, the threads too). Only the threads of
/// the stack the task was in before the change (read from `rows` with the task as it was) and of the one it's in now
/// are touched. Each stays with its stack, under its bottom, or under a level held on a deleted or closed level below
/// until the user says where it goes. One whose part of the old stack has neither, or is all done while another part
/// isn't, follows another part that has a home; with none, it goes. Two threads in one stack: the older stays.
pub fn settle_threads(rows: &[Task], before: Option<&Task>, after: Option<&Task>) -> Settled {
    let Some(changed) = after.or(before) else {
        return Settled::default();
    };
    if is_stack_thread(changed) {
        return Settled::default();
    }
    let home_of = |id: &str| home_in(rows, id);
    // The threads and their parents, in the rows' order, as moved so far.
    let mut parent: Vec<(String, Option<String>)> = rows
        .iter()
        .filter(|t| is_stack_thread(t))
        .map(|t| (t.id.clone(), t.parent_id.clone()))
        .collect();
    let mut moves: Vec<Move> = vec![];
    let mut drops: Vec<String> = vec![];
    let mv =
        |parent: &mut Vec<(String, Option<String>)>, moves: &mut Vec<Move>, t: &str, to: &str| {
            let Some(entry) = parent.iter_mut().find(|(id, _)| id == t) else {
                return;
            };
            if entry.1.as_deref() != Some(to) {
                moves.push(Move {
                    id: t.to_owned(),
                    to: to.to_owned(),
                });
            }
            entry.1 = Some(to.to_owned());
        };
    let mut touched: Vec<String> = vec![];
    let touch = |touched: &mut Vec<String>, h: &str| {
        if !touched.iter().any(|x| x == h) {
            touched.push(h.to_owned());
        }
    };

    // The stack it was in before the change, with the task as it was.
    let mut then: Vec<Task> = rows
        .iter()
        .filter(|r| r.id != changed.id)
        .cloned()
        .collect();
    if let Some(b) = before {
        then.push(b.clone());
    }
    let old: Option<Vec<String>> = before.and_then(|b| {
        let b = then.iter().find(|t| t.id == b.id)?;
        group_of(&then, b).map(|g| g.iter().map(|t| t.id.clone()).collect())
    });
    if let Some(old) = &old {
        let mut homes: Vec<String> = vec![];
        for l in old {
            if let Some(h) = home_of(l)
                && !homes.contains(&h)
            {
                homes.push(h);
            }
        }
        // A part with a level still to land first: a thread is for the work still going on.
        let mut ranked: Vec<String> = homes
            .iter()
            .filter(|h| !all_done(rows, h))
            .cloned()
            .collect();
        ranked.extend(homes.iter().filter(|h| all_done(rows, h)).cloned());
        let mut claimed: Vec<String> = vec![];
        for t in threads_under(rows, old) {
            let own = t.parent_id.as_deref().and_then(home_of);
            let keep = own.as_ref().is_some_and(|own| {
                !claimed.contains(own)
                    && !(all_done(rows, own)
                        && ranked.iter().any(|h| h != own && !all_done(rows, h)))
            });
            let home = if keep {
                own
            } else {
                ranked.iter().find(|h| !claimed.contains(h)).cloned()
            };
            match home {
                None => drops.push(t.id.clone()),
                Some(home) => {
                    claimed.push(home.clone());
                    touch(&mut touched, &home);
                    mv(&mut parent, &mut moves, &t.id, &home);
                }
            }
        }
    }
    // The stack it's in now (two stacks joined, say) keeps its older thread, as does any it moved a thread to.
    if let Some(now) = after.and_then(|a| home_of(&a.id)) {
        touch(&mut touched, &now);
    }
    for home in &touched {
        let mut threads: Vec<&Task> = parent
            .iter()
            .filter(|(t, p)| {
                !drops.contains(t)
                    && p.as_deref().and_then(home_of).as_deref() == Some(home.as_str())
            })
            .filter_map(|(t, _)| rows.iter().find(|r| &r.id == t))
            .collect();
        threads.sort_by(|a, b| oldest_first(a, b));
        for t in threads.iter().skip(1) {
            drops.push(t.id.clone());
        }
        if let Some(first) = threads.first() {
            let id = first.id.clone();
            mv(&mut parent, &mut moves, &id, home);
        }
    }
    // A thread that goes isn't moved first.
    moves.retain(|m| !drops.contains(&m.id));
    Settled { moves, drops }
}

/// Whether a change of a task can change which stack a thread's level is in, where its bottom is, or whether a level
/// is held (done or not).
fn moves_stacks(before: Option<&Task>, after: Option<&Task>) -> bool {
    let (Some(b), Some(a)) = (before, after) else {
        return true;
    };
    !same_start(b.start_from.as_ref(), a.start_from.as_ref())
        || b.merges_into != a.merges_into
        || b.kind != a.kind
        || b.project_id != a.project_id
        || b.profile_id != a.profile_id
        || (b.status == Status::Done) != (a.status == Status::Done)
}

/// A stack's rows (its project's tasks of its profile) and its levels' ids.
type StackIn = (Vec<Task>, Vec<String>);

/// The stack threads' service.
pub struct StackThreads {
    areas: Arc<Areas>,
}

fn invalid(reason: &str) -> Fail {
    Fail::Error(RpcError::invalid("id", reason))
}

impl StackThreads {
    pub fn new(areas: Arc<Areas>) -> StackThreads {
        StackThreads { areas }
    }

    /// A project's tasks of a profile, the threads too.
    fn project_rows(&self, project: Option<&str>, profile: &str) -> Result<Vec<Task>, Fail> {
        let Some(p) = project else { return Ok(vec![]) };
        let all = self.areas.db.read(|c| repo::project_tasks(c, p))?;
        Ok(all
            .into_iter()
            .filter(|x| x.kind == TaskKind::Task && x.profile_id == profile)
            .collect())
    }

    /// `beforeDelete`: before `task` is deleted (and the levels on a merged one unstacked), the thread of the stack it's
    /// in, and the levels that land on it, as `rehome` needs them once they're unstacked.
    pub fn before_delete(&self, task: &Task) -> Result<DeleteFacts, Fail> {
        let rows = self.project_rows(task.project_id.as_deref(), &task.profile_id)?;
        let group = if is_stack_thread(task) {
            None
        } else {
            group_of(&rows, task)
        };
        let thread = rows
            .iter()
            .find(|t| is_stack_thread(t) && t.parent_id.as_deref() == Some(task.id.as_str()))
            .or_else(|| {
                let ids: Vec<String> = group?.iter().map(|l| l.id.clone()).collect();
                threads_under(&rows, &ids).first().copied()
            })
            .map(|t| t.id.clone());
        let on = stacked_on(&rows, &task.id)
            .into_iter()
            .filter(|t| t.kind == TaskKind::Task && t.merges_into.is_none() && !is_stack_thread(t))
            .map(|t| t.id.clone())
            .collect();
        Ok(DeleteFacts { thread, on })
    }

    /// `rehome`: once the levels on `task` are unstacked, before its row goes, the stack's thread goes where its part of
    /// the stack will have a home without `task` (`home_in`), else under the home of a level that landed on it. The
    /// thread when it has none and would go with the row (its run is for the caller to stop); else None.
    pub async fn rehome(&self, task: &Task, facts: &DeleteFacts) -> Result<Option<String>, Fail> {
        let Some(thread_id) = &facts.thread else {
            return Ok(None);
        };
        let rows: Vec<Task> = self
            .project_rows(task.project_id.as_deref(), &task.profile_id)?
            .into_iter()
            .filter(|t| t.id != task.id)
            .collect();
        let Some(thread) = rows.iter().find(|t| &t.id == thread_id) else {
            return Ok(None);
        };
        let own = thread.parent_id.as_deref().and_then(|p| home_in(&rows, p));
        let homes: Vec<String> = facts
            .on
            .iter()
            .filter_map(|id| home_in(&rows, id))
            .collect();
        let open = homes.iter().find(|h| !all_done(&rows, h));
        // Its own part keeps it, unless that's all done and a part that landed on the task isn't.
        let home = match own {
            Some(own) if open.is_none() || !all_done(&rows, &own) => Some(own),
            _ => open.or(homes.first()).cloned(),
        };
        let Some(home) = home else {
            return Ok(
                (thread.parent_id.as_deref() == Some(task.id.as_str())).then(|| thread.id.clone())
            );
        };
        if thread.parent_id.as_deref() != Some(home.as_str()) {
            self.move_under(&thread.id, &home).await;
        }
        Ok(None)
    }

    /// Moves thread `id` under task `to` (the board's change).
    pub async fn move_under(&self, id: &str, to: &str) {
        let done = self
            .areas
            .tasks_change(
                id,
                |t| {
                    (t.parent_id.as_deref() != Some(to)).then(|| TaskColumns {
                        parent_id: Some(Some(to.to_owned())),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
        if let Err(e) = done {
            tracing::debug!(module = "tasks", "task={id} moving a stack thread: {e:?}");
        }
    }

    /// The reactor's step for a task's change (made, deleted, or changed in what it starts from or merges into): its
    /// project's stack threads moved where `settle_threads` says. The threads with no stack left, for the caller to
    /// delete (stopping their runs).
    pub async fn settle(&self, before: Option<&Task>, after: Option<&Task>) -> Vec<String> {
        let Some(task) = after.or(before) else {
            return vec![];
        };
        if task.kind != TaskKind::Task && before.map(|b| b.kind) != Some(TaskKind::Task) {
            return vec![];
        }
        if !moves_stacks(before, after) {
            return vec![];
        }
        // Where it was too, when it moved between projects or profiles.
        let mut places: Vec<&Task> = vec![];
        for t in [after, before].into_iter().flatten() {
            if t.project_id.is_some()
                && !places
                    .iter()
                    .any(|q| q.project_id == t.project_id && q.profile_id == t.profile_id)
            {
                places.push(t);
            }
        }
        let mut drops = vec![];
        for place in places {
            let rows = match self.project_rows(place.project_id.as_deref(), &place.profile_id) {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(module = "tasks", "reading a project's stack threads: {e:?}");
                    continue;
                }
            };
            if !rows.iter().any(is_stack_thread) {
                continue;
            }
            let here =
                |t: &Task| t.project_id == place.project_id && t.profile_id == place.profile_id;
            let plan = settle_threads(&rows, before.filter(|t| here(t)), after.filter(|t| here(t)));
            for m in &plan.moves {
                self.move_under(&m.id, &m.to).await;
            }
            drops.extend(plan.drops);
        }
        drops
    }

    /// The stack `t` is in, from its project's tasks of its profile, with those tasks: the rows and the levels' ids.
    fn stack_in(c: &rusqlite::Connection, t: &Task) -> Result<Option<StackIn>, Fail> {
        let (Some(p), TaskKind::Task) = (&t.project_id, t.kind) else {
            return Ok(None);
        };
        let rows: Vec<Task> = repo::project_tasks(c, p)?
            .into_iter()
            .filter(|x| x.kind == TaskKind::Task && x.profile_id == t.profile_id)
            .collect();
        let Some(me) = rows.iter().find(|x| x.id == t.id) else {
            return Ok(None);
        };
        let levels = stack_of(&rows, me).map(|s| s.levels.iter().map(|l| l.id.clone()).collect());
        Ok(levels.map(|l| (rows, l)))
    }

    /// The thread of the stack `task` is in, if it has one; never made here.
    pub fn find(&self, task: &Task) -> Result<Option<Task>, Fail> {
        self.areas.db.read(|c| {
            let Some((rows, levels)) = Self::stack_in(c, task)? else {
                return Ok(None);
            };
            let refs: Vec<&Task> = levels
                .iter()
                .filter_map(|id| rows.iter().find(|r| &r.id == id))
                .collect();
            Ok(stack_thread_of(&rows, &refs).cloned())
        })
    }

    /// The thread of the stack task `id` is in (any level), made the first time it's asked for: in the stack's
    /// project, under its bottom, titled after it. Emits `task` when it's made. `Invalid` for a task in no stack.
    pub fn thread(&self, id: &str) -> Result<Task, Fail> {
        let asked = self
            .areas
            .db
            .read(|c| repo::get(c, id))?
            .ok_or_else(|| Fail::Error(RpcError::not_found("task", id)))?;
        if is_stack_thread(&asked) {
            return Ok(asked);
        }
        self.areas.db.tx(|tx| {
            // Looked for in the transaction that makes it, so two first opens make one.
            let Some((rows, levels)) = Self::stack_in(tx, &asked)? else {
                return Err(invalid("the task isn't in a stack"));
            };
            let refs: Vec<&Task> = levels
                .iter()
                .filter_map(|id| rows.iter().find(|r| &r.id == id))
                .collect();
            if let Some(had) = stack_thread_of(&rows, &refs) {
                return Ok(had.clone());
            }
            let Some(bottom) = refs.first() else {
                return Err(invalid("the task isn't in a stack"));
            };
            let Some(project) = bottom
                .project_id
                .as_deref()
                .map(|p| repo::project(tx, p))
                .transpose()?
                .flatten()
            else {
                return Err(invalid("the stack isn't in a project"));
            };
            let configs = repo::configs(tx, &bottom.profile_id, Some(&project))?;
            let thread_id = new_id();
            repo::insert(
                tx,
                &thread_id,
                &NewRow {
                    family: NumberFamily::Project,
                    profile_id: bottom.profile_id.clone(),
                    project_id: bottom.project_id.clone(),
                    generate_title: false,
                    columns: TaskColumns {
                        title: Some(stack_thread_title(bottom)),
                        title_pinned: Some(true),
                        description: Some(String::new()),
                        status: Some(Status::Todo),
                        task_type: Some(Some(TaskType::Stack)),
                        parent_id: Some(Some(bottom.id.clone())),
                        use_worktree: Some(false),
                        claude_config_id: Some(configs.first().cloned()),
                        ..Default::default()
                    },
                },
                &now(),
            )?;
            let task = repo::load(tx, &thread_id)?;
            if let Ok(v) = serde_json::to_value(&task) {
                tx.emit("task", [("task".to_owned(), v)]);
            }
            Ok(task)
        })
    }
}

/// Task rows for the tests (merge/tests/rows.ts's `task(id, over)`: task `id`, a letter whose place in the alphabet is its
/// number and position, in In review on branch `ia/x-<id>`), as huntaway-board's tests build them.
#[cfg(test)]
pub(crate) mod test_rows {
    use huntaway_protocol::contracts::{Status, Task, TaskKind, WorktreeState};

    fn base(id: &str, at: &str) -> Task {
        Task {
            id: id.into(),
            profile_id: "p".into(),
            project_id: Some("pr".into()),
            kind: TaskKind::Task,
            parent_id: None,
            task_type: None,
            labels: vec![],
            group_name: None,
            number: 1,
            key: "X-1".into(),
            pen_id: None,
            fanout_id: None,
            created_by: None,
            lead_id: None,
            learning_subject_id: None,
            position: 1.0,
            work_dir: None,
            title: "Fix it".into(),
            title_pinned: false,
            description: "How".into(),
            status: Status::Todo,
            resolution: None,
            done_at: None,
            attention_reason: None,
            starred: false,
            remind_at: None,
            reminder: None,
            preview_url: None,
            pr_url: None,
            pr_checks: None,
            external_links: vec![],
            todos: vec![],
            tracked: vec![],
            context: None,
            document_at: None,
            cost_usd: 0.0,
            last_activity_at: at.into(),
            created_at: at.into(),
            updated_at: at.into(),
            use_worktree: true,
            worktree_path: None,
            worktree_state: WorktreeState::None,
            worktree_error: None,
            branch: None,
            base_branch: None,
            set_branch: None,
            start_from: None,
            merges_into: None,
            carries: None,
            restack: None,
            github_stack: None,
            stack_title: None,
            stack_description: None,
            stack_pinned: false,
            stack_run: None,
            merging: false,
            remerge: false,
            merge_approval: None,
            depends_on: vec![],
            waiting: false,
            session_id: None,
            running: false,
            run_started_at: None,
            steerable: false,
            limit_reset_at: None,
            model_fallback: None,
            agent_wait: None,
            background_work: None,
            servers: vec![],
            queued_message: None,
            steering: vec![],
            model: None,
            effort: None,
            permission_mode: None,
            output_style: None,
            claude_config_id: None,
            auto_allow: vec![],
            review: None,
            review_unread: None,
            summaries: vec![],
            rewind: None,
        }
    }

    /// merge/tests/rows.ts's `task(id, over)`.
    pub fn row(id: &str, over: impl FnOnce(&mut Task)) -> Task {
        let mut t = base(id, "2026-11-01T10:00:00.000Z");
        let n = i64::from(id.as_bytes()[0]) - 96;
        t.number = n;
        t.key = format!("X-{id}");
        t.position = n as f64;
        t.title = id.to_uppercase();
        t.description = String::new();
        t.status = Status::InReview;
        t.worktree_state = WorktreeState::Ready;
        t.branch = Some(format!("ia/x-{id}"));
        t.base_branch = Some("main".into());
        over(&mut t);
        t
    }
}

#[cfg(test)]
mod tests {
    //! tasks/settleThreads.test.ts.

    use super::*;
    use huntaway_protocol::contracts::{Resolution, StartFrom};

    fn task(id: &str, over: impl FnOnce(&mut Task)) -> Task {
        super::test_rows::row(id, over)
    }
    fn plain(id: &str) -> Task {
        task(id, |_| {})
    }
    fn on(id: &str, below: &str) -> Task {
        on_with(id, below, |_| {})
    }
    fn on_with(id: &str, below: &str, over: impl FnOnce(&mut Task)) -> Task {
        task(id, |t| {
            t.start_from = Some(StartFrom::Task {
                task_id: below.into(),
            });
            over(t);
        })
    }
    fn thread(id: &str, under: &str, made: &str) -> Task {
        task(id, |t| {
            t.task_type = Some(TaskType::Stack);
            t.parent_id = Some(under.into());
            t.created_at = made.into();
        })
    }
    const MADE: &str = "2026-11-01T10:00:00.000Z";
    fn mv(id: &str, to: &str) -> Move {
        Move {
            id: id.into(),
            to: to.into(),
        }
    }
    fn s(moves: Vec<Move>, drops: &[&str]) -> Settled {
        Settled {
            moves,
            drops: drops.iter().map(|d| d.to_string()).collect(),
        }
    }

    #[test]
    fn follows_the_level_held_on_a_deleted_middle_level_or_the_part_still_a_stack() {
        let b = on("b", "a");
        assert_eq!(
            settle_threads(
                &[plain("a"), on("c", "b"), thread("s", "a", MADE)],
                Some(&b),
                None
            ),
            s(vec![mv("s", "c")], &[])
        );
        assert_eq!(
            settle_threads(
                &[
                    plain("a"),
                    on("c", "b"),
                    on("d", "c"),
                    thread("s", "a", MADE)
                ],
                Some(&b),
                None
            ),
            s(vec![mv("s", "c")], &[])
        );
        assert_eq!(
            settle_threads(
                &[
                    plain("z"),
                    on("a", "z"),
                    on("c", "b"),
                    thread("s", "z", MADE)
                ],
                Some(&on("b", "a")),
                None
            ),
            s(vec![], &[])
        );
    }

    #[test]
    fn decides_a_change_it_comes_to_late_from_the_change() {
        assert_eq!(
            settle_threads(
                &[plain("a"), on("c", "b"), thread("s", "a", MADE)],
                None,
                Some(&on("b", "a"))
            ),
            s(vec![], &[])
        );
    }

    #[test]
    fn moves_to_a_new_bottom_follows_a_split_and_goes_once_no_part_has_a_home() {
        assert_eq!(
            settle_threads(
                &[
                    plain("z"),
                    on("a", "z"),
                    on("b", "a"),
                    thread("s", "a", MADE)
                ],
                Some(&plain("a")),
                Some(&on("a", "z"))
            ),
            s(vec![mv("s", "z")], &[])
        );
        assert_eq!(
            settle_threads(
                &[plain("a"), plain("b"), on("c", "b"), thread("s", "a", MADE)],
                Some(&on("b", "a")),
                Some(&plain("b"))
            ),
            s(vec![mv("s", "b")], &[])
        );
        let closed = on_with("c", "b", |t| {
            t.status = Status::Done;
            t.resolution = Some(Resolution::NotDone);
        });
        assert_eq!(
            settle_threads(
                &[plain("a"), closed.clone(), thread("s", "c", MADE)],
                Some(&on("c", "b")),
                Some(&closed)
            ),
            s(vec![], &["s"])
        );
    }

    #[test]
    fn keeps_the_older_thread_of_two_stacks_joined_from_the_stack_that_moved_too() {
        let rows = [
            plain("a"),
            on("b", "a"),
            on("c", "b"),
            on("d", "c"),
            thread("s", "a", "2026-11-02T10:00:00.000Z"),
            thread("t", "c", MADE),
        ];
        assert_eq!(
            settle_threads(&rows, Some(&plain("c")), Some(&on("c", "b"))),
            s(vec![mv("t", "a")], &["s"])
        );
    }

    #[test]
    fn leaves_a_part_thats_all_done_for_one_with_work_still_to_land() {
        let merged = |t: &mut Task| {
            t.status = Status::Done;
            t.resolution = Some(Resolution::Done);
        };
        let rows = [
            task("a", merged),
            on_with("b", "a", merged),
            plain("c"),
            on("d", "c"),
            thread("s", "a", MADE),
        ];
        assert_eq!(
            settle_threads(&rows, Some(&on("c", "b")), Some(&plain("c"))),
            s(vec![mv("s", "c")], &[])
        );
    }

    #[test]
    fn keeps_the_older_thread_of_two_stacks_joined() {
        let rows = [
            plain("a"),
            on("b", "a"),
            on("c", "b"),
            on("d", "c"),
            thread("s", "a", MADE),
            thread("t", "c", "2026-11-02T10:00:00.000Z"),
        ];
        assert_eq!(
            settle_threads(&rows, Some(&plain("c")), Some(&on("c", "b"))),
            s(vec![], &["t"])
        );
    }
}
