//! Queries, mutations and what reads a query again (packages/client/src/queries.ts, mutations.ts, invalidate.ts).
//!
//! A read that is not in the board snapshot (a task's git status, a document, an automation's runs) is a [`Query`]:
//! one per method, host and payload, shared by every reader, read while something holds it and for ten seconds after
//! (a plugin's page not at all). It is read again when a mutation of its group on its host has run (and the groups
//! [`invalidates`] adds), when what [`trigger`] picks from its host's board changes, on its refresh interval, and on the
//! window getting the focus back if a reader asked. A mutation's answer is not written into the board: the event that
//! follows it is.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use futures::future::LocalBoxFuture;
use serde_json::Value;

use crate::board::HostBoard;
use crate::observable::Observable;
use crate::runtime::{Rt, TaskGuard, spawn};
use crate::wire::CallError;

/// A read of a host: its answer once it has come (or why it failed), and whether it is being read (again) now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueryState {
    pub value: Option<Result<Value, CallError>>,
    pub waiting: bool,
}

/// How a reader wants a query kept.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct QueryOptions {
    /// Read again this often while it is held (a status that changes outside the board).
    pub refresh: Option<Duration>,
    /// Read again when the window gets the focus back.
    pub focus: bool,
}

/// The method's group: `git` for `git.status`.
pub fn group_of(method: &str) -> &str {
    method.split('.').next().unwrap_or(method)
}

/// The groups a mutation reads again on its host besides its own.
pub fn invalidates(method: &str) -> &'static [&'static str] {
    match method {
        "checkpoints.rewind" | "checkpoints.cancelRewind" => &["git"],
        // Removing worktrees frees disk space: the host's disk usage is measured again.
        "projects.removeMergedWorktrees" => &["analytics"],
        // Picking one of a prompt's tasks completes the others and removes their worktrees.
        "tasks.pickFanout" => &["git"],
        // A host's settings are part of what its status and its settings sync say.
        "host.updateSettings" => &["admin", "settingsSync"],
        // Signing in to a site in a Space marks the sign-in used.
        "spaces.signIn" => &["signIns"],
        _ => &[],
    }
}

/// The groups a mutation of `method` reads again: its own, and what [`invalidates`] adds.
pub fn groups_invalidated_by(method: &str) -> Vec<&str> {
    std::iter::once(group_of(method))
        .chain(invalidates(method).iter().copied())
        .collect()
}

fn text(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

/// What a query of `method` reads again on, as picked from its host's board; `None` for a method that follows nothing.
pub fn trigger(method: &str, board: &HostBoard, payload: &Value) -> Option<String> {
    let id = text(payload.get("id"));
    let task = |id: &str| board.tasks.get(id);
    // A task's run and worktree, which its git state changes with.
    let task_state = |id: &str| {
        task(id).map_or(String::new(), |t| {
            format!("{}:{}", t.running, wire_text(&t.worktree_state))
        })
    };
    // Its column and branch as well: what its diff against its base is taken from.
    let task_branch = |id: &str| {
        task(id).map_or(String::new(), |t| {
            format!(
                "{}:{}:{}:{}",
                t.running,
                wire_text(&t.worktree_state),
                t.status.as_str(),
                t.branch.as_deref().unwrap_or("")
            )
        })
    };
    let counted = |m: &HashMap<String, i64>, k: &str| m.get(k).copied().unwrap_or(0).to_string();
    let assistant_running = |profile: &str| {
        board
            .tasks
            .values()
            .find(|t| {
                t.profile_id == profile
                    && t.task_type
                        .as_ref()
                        .is_some_and(|ty| wire_text(ty) == "assistant")
            })
            .map_or(String::new(), |t| t.running.to_string())
    };
    Some(match method {
        "git.status" | "git.diff" | "git.files" | "git.readFile" | "git.symbol" => task_state(id),
        "git.taskDiff" | "git.mergeWork" => task_branch(id),
        "plugins.page" => board
            .plugins
            .get(text(payload.get("plugin")))
            .map_or(0, |p| p.reload)
            .to_string(),
        "tasks.skills" => task(id)
            .and_then(|t| t.claude_config_id.clone())
            .unwrap_or_default(),
        "projects.systemPrompt" => {
            let project = board.projects.iter().find(|p| p.id == id);
            format!(
                "{}:{}",
                project
                    .map(|p| serde_json::to_string(&**p).unwrap_or_default())
                    .unwrap_or_default(),
                board
                    .settings
                    .default_permission_mode
                    .as_ref()
                    .map(wire_text)
                    .unwrap_or_default()
            )
        }
        "tasks.fanout" => match task(id).and_then(|t| t.fanout_id.clone()) {
            None => String::new(),
            Some(f) => board
                .tasks
                .values()
                .filter(|t| t.fanout_id.as_deref() == Some(&f))
                .map(|t| {
                    format!(
                        "{}:{}:{}:{}",
                        t.id,
                        t.status.as_str(),
                        t.running,
                        wire_text(&t.worktree_state)
                    )
                })
                .collect::<Vec<_>>()
                .join(","),
        },
        "admin.status" => board.boot.clone(),
        "agentTools.get" => board.agent_tools.to_string(),
        "settingsSync.get" => serde_json::to_string(&*board.settings).unwrap_or_default(),
        "approvalRules.get" => counted(
            &board.approval_rules,
            &format!("rules {}", text(payload.get("profile_id"))),
        ),
        "approvalRules.log" => counted(
            &board.approval_rules,
            &format!("log {}", text(payload.get("profile_id"))),
        ),
        // A task's turns: its latest `checkpoints` event (a turn's was taken, or it was rewound), its run, its
        // worktree and its session (board/turns.ts's `versionByKey`).
        "checkpoints.turns" => {
            let id = text(payload.get("task_id"));
            let t = task(id);
            format!(
                "{}:{}:{}:{}",
                board.checkpoints.get(id).copied().unwrap_or(0),
                t.is_some_and(|t| t.running),
                t.map(|t| wire_text(&t.worktree_state)).unwrap_or_default(),
                t.and_then(|t| t.session_id.clone()).unwrap_or_default()
            )
        }
        "tasks.document" => task(id)
            .and_then(|t| t.document_at.clone())
            .unwrap_or_default(),
        "assistant.memory" | "assistant.memoryFile" | "assistant.memoryHistory" => {
            assistant_running(text(payload.get("profile_id")))
        }
        "learning.subjects" => {
            let key = payload
                .get("project_id")
                .and_then(Value::as_str)
                .or_else(|| payload.get("profile_id").and_then(Value::as_str))
                .unwrap_or("");
            counted(&board.learning, key)
        }
        "learning.subject" | "learning.guide" => counted(&board.learning, id),
        // HE-148: a project's generated images, and a task's, on each `images` event about the project.
        "images.list" => counted(&board.images, text(payload.get("project_id"))),
        "images.ofTask" => {
            let project = task(text(payload.get("task_id")))
                .and_then(|t| t.project_id.clone())
                .unwrap_or_default();
            counted(&board.images, &project)
        }
        // The latest `automations_changed` about the owner (a project, or a profile's routines), or the automation.
        "automations.list" => {
            let key = payload
                .get("project_id")
                .and_then(Value::as_str)
                .or_else(|| payload.get("profile_id").and_then(Value::as_str))
                .unwrap_or("");
            counted(&board.automations, key)
        }
        "automations.runs" => counted(&board.automations, id),
        // G5.3: a project's workflows, on its `workflows_changed`; a task's runs, on its `workflow_runs_changed` and its
        // project's `workflows_changed` (`workflowsAtom`, `workflowRunsAtom`).
        "workflows.list" => counted(&board.workflows, text(payload.get("project_id"))),
        "workflows.runsOfTask" => {
            let t = text(payload.get("task_id"));
            let project = task(t)
                .and_then(|t| t.project_id.clone())
                .unwrap_or_default();
            format!(
                "{}:{}",
                counted(&board.workflow_runs, t),
                counted(&board.workflows, &project)
            )
        }
        _ => return None,
    })
}

/// An enum value as its wire text (`setting_up`), for the triggers' strings.
fn wire_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Calls a method on a host: the client's `call`.
pub type Caller =
    Rc<dyn Fn(&str, &str, Value) -> LocalBoxFuture<'static, Result<Value, CallError>>>;

struct Entry {
    host: String,
    method: String,
    payload: Value,
    state: Observable<QueryState>,
    readers: Cell<usize>,
    focus: Cell<usize>,
    trigger: RefCell<Option<String>>,
    /// Its trigger changed while nothing read it: read again when something does.
    stale: Cell<bool>,
    fetch: RefCell<Option<TaskGuard>>,
    evict: RefCell<Option<TaskGuard>>,
}

/// Every query of a client.
pub struct Queries {
    rt: Rt,
    call: Caller,
    entries: RefCell<HashMap<String, Rc<Entry>>>,
    me: Weak<Queries>,
}

/// A held query: its state, read while this (or another reader of it) is held.
pub struct Query {
    pub state: Observable<QueryState>,
    entry: Rc<Entry>,
    queries: Weak<Queries>,
    focus: bool,
    _refresh: Option<TaskGuard>,
}

impl Drop for Query {
    fn drop(&mut self) {
        let e = &self.entry;
        e.readers.set(e.readers.get() - 1);
        if self.focus {
            e.focus.set(e.focus.get() - 1);
        }
        if e.readers.get() == 0
            && let Some(q) = self.queries.upgrade()
        {
            q.idle(e);
        }
    }
}

fn key_of(host: &str, method: &str, payload: &Value) -> String {
    format!("{host}\u{0}{method}\u{0}{payload}")
}

impl Queries {
    pub fn new(rt: Rt, call: Caller) -> Rc<Queries> {
        Rc::new_cyclic(|me| Queries {
            rt,
            call,
            entries: RefCell::new(HashMap::new()),
            me: me.clone(),
        })
    }

    /// What `method` answers on `host` with `payload`, read now unless another reader has it, and kept as `options`
    /// says. `board` is the host's board as it is now (for the query's trigger).
    pub fn query(
        &self,
        host: &str,
        method: &str,
        payload: Value,
        options: QueryOptions,
        board: Option<&HostBoard>,
    ) -> Query {
        let key = key_of(host, method, &payload);
        let existing = self.entries.borrow().get(&key).cloned();
        let entry = match existing {
            Some(e) => {
                if e.stale.replace(false) {
                    self.fetch(&e);
                }
                e
            }
            None => {
                let e = Rc::new(Entry {
                    host: host.to_owned(),
                    method: method.to_owned(),
                    trigger: RefCell::new(board.and_then(|b| trigger(method, b, &payload))),
                    stale: Cell::new(false),
                    payload,
                    state: Observable::new(QueryState::default()),
                    readers: Cell::new(0),
                    focus: Cell::new(0),
                    fetch: RefCell::new(None),
                    evict: RefCell::new(None),
                });
                self.entries.borrow_mut().insert(key, e.clone());
                self.fetch(&e);
                e
            }
        };
        entry.readers.set(entry.readers.get() + 1);
        entry.evict.borrow_mut().take();
        if options.focus {
            entry.focus.set(entry.focus.get() + 1);
        }
        let refresh = options.refresh.filter(|d| !d.is_zero()).map(|every| {
            let (rt, me, e) = (self.rt.clone(), self.me.clone(), Rc::downgrade(&entry));
            spawn(&*self.rt, async move {
                loop {
                    rt.sleep(every).await;
                    let (Some(q), Some(e)) = (me.upgrade(), e.upgrade()) else {
                        return;
                    };
                    q.fetch(&e);
                }
            })
        });
        Query {
            state: entry.state.clone(),
            entry,
            queries: self.me.clone(),
            focus: options.focus,
            _refresh: refresh,
        }
    }

    fn fetch(&self, e: &Rc<Entry>) {
        e.state.update(|s| {
            let was = s.waiting;
            s.waiting = true;
            !was
        });
        let call = (self.call)(&e.host, &e.method, e.payload.clone());
        let state = e.state.clone();
        let guard = spawn(&*self.rt, async move {
            let r = call.await;
            state.set(QueryState {
                value: Some(r),
                waiting: false,
            });
        });
        // A newer read replaces one still on its way.
        *e.fetch.borrow_mut() = Some(guard);
    }

    /// Nothing holds `e`: it goes after ten seconds (a plugin's page at once) unless something takes it again.
    fn idle(&self, e: &Rc<Entry>) {
        let key = key_of(&e.host, &e.method, &e.payload);
        if e.method == "plugins.page" {
            self.entries.borrow_mut().remove(&key);
            return;
        }
        let (rt, me) = (self.rt.clone(), self.me.clone());
        let guard = spawn(&*self.rt, async move {
            rt.sleep(Duration::from_secs(10)).await;
            if let Some(q) = me.upgrade() {
                let mut entries = q.entries.borrow_mut();
                if entries.get(&key).is_some_and(|e| e.readers.get() == 0) {
                    entries.remove(&key);
                }
            }
        });
        *e.evict.borrow_mut() = Some(guard);
    }

    /// Reads again the held queries of `groups` on `host`; forgets the ones nothing holds.
    pub fn invalidate(&self, host: &str, groups: &[&str]) {
        let hit: Vec<Rc<Entry>> = self
            .entries
            .borrow()
            .values()
            .filter(|e| e.host == host && groups.contains(&group_of(&e.method)))
            .cloned()
            .collect();
        for e in hit {
            if e.readers.get() > 0 {
                self.fetch(&e);
            } else {
                self.entries
                    .borrow_mut()
                    .remove(&key_of(&e.host, &e.method, &e.payload));
            }
        }
    }

    /// The host's board changed: reads again the held queries whose trigger now picks something else.
    pub fn board_changed(&self, host: &str, board: &HostBoard) {
        let entries: Vec<Rc<Entry>> = self
            .entries
            .borrow()
            .values()
            .filter(|e| e.host == host)
            .cloned()
            .collect();
        for e in entries {
            let now = trigger(&e.method, board, &e.payload);
            let changed = *e.trigger.borrow() != now;
            if changed {
                *e.trigger.borrow_mut() = now;
                if e.readers.get() > 0 {
                    self.fetch(&e);
                } else {
                    e.stale.set(true);
                }
            }
        }
    }

    /// The host has a new session: what couldn't be read without one is read again.
    pub fn reachable(&self, host: &str) {
        let hit: Vec<Rc<Entry>> = self
            .entries
            .borrow()
            .values()
            .filter(|e| {
                e.host == host
                    && e.state.with(|s| {
                        !s.waiting && matches!(s.value, Some(Err(CallError::Disconnected(_))))
                    })
            })
            .cloned()
            .collect();
        for e in hit {
            if e.readers.get() > 0 {
                self.fetch(&e);
            } else {
                e.stale.set(true);
            }
        }
    }

    /// The window got the focus back: reads again the queries a reader asked to be.
    pub fn focused(&self) {
        let hit: Vec<Rc<Entry>> = self
            .entries
            .borrow()
            .values()
            .filter(|e| e.focus.get() > 0)
            .cloned()
            .collect();
        for e in hit {
            self.fetch(&e);
        }
    }

    /// How many queries are kept.
    pub fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    // The cases of packages/client/test/queries.test.ts, with the trigger and idle rules.
    use super::*;
    use crate::board::apply_board_event;
    use crate::testing::TestRuntime;
    use crate::testing::fixtures::{snapshot, task};
    use serde_json::json;

    /// The calls the queries made: host, method and payload.
    type Calls = Rc<RefCell<Vec<(String, String, Value)>>>;

    fn setup() -> (Rc<TestRuntime>, Rc<Queries>, Calls) {
        let rt = TestRuntime::new();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let c = calls.clone();
        let n = Rc::new(Cell::new(0));
        let call: Caller = Rc::new(move |host: &str, method: &str, payload: Value| {
            c.borrow_mut()
                .push((host.to_owned(), method.to_owned(), payload));
            n.set(n.get() + 1);
            let v = json!(n.get());
            Box::pin(async move { Ok(v) })
        });
        let q = Queries::new(rt.clone(), call);
        (rt, q, calls)
    }

    fn board(t: Value) -> HostBoard {
        let b = HostBoard::empty("h");
        apply_board_event(&b, &snapshot(json!({"tasks": [t]})))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn one_read_for_every_reader_again_after_a_mutation_of_its_group() {
        let (rt, q, calls) = setup();
        let a = q.query(
            "h",
            "git.status",
            json!({"id": "task-1"}),
            QueryOptions::default(),
            None,
        );
        let b = q.query(
            "h",
            "git.status",
            json!({"id": "task-1"}),
            QueryOptions::default(),
            None,
        );
        rt.run();
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(a.state.get().value, Some(Ok(json!(1))));
        assert_eq!(b.state.get(), a.state.get());
        // Another group's mutation, or another host's, reads nothing again.
        q.invalidate("h", &groups_invalidated_by("tasks.update"));
        q.invalidate("other", &groups_invalidated_by("git.stage"));
        rt.run();
        assert_eq!(calls.borrow().len(), 1);
        q.invalidate("h", &groups_invalidated_by("checkpoints.rewind"));
        rt.run();
        assert_eq!(calls.borrow().len(), 2);
        assert_eq!(a.state.get().value, Some(Ok(json!(2))));
    }

    #[test]
    fn a_tasks_turns_are_read_again_on_its_checkpoints_run_and_session() {
        let payload = json!({"task_id": "task-1"});
        let at = |b: &HostBoard| trigger("checkpoints.turns", b, &payload).unwrap();
        let before = board(task(json!({})));
        assert_eq!(at(&before), at(&board(task(json!({"title": "Renamed"})))));
        assert_ne!(at(&before), at(&board(task(json!({"running": true})))));
        assert_ne!(at(&before), at(&board(task(json!({"session_id": "s-2"})))));
        let checkpoint = apply_board_event(
            &before,
            &json!({"type": "checkpoints", "seq": 13, "task_id": "task-1"}),
        )
        .unwrap()
        .unwrap();
        assert_ne!(at(&before), at(&checkpoint));
    }

    #[test]
    fn is_read_again_when_its_trigger_changes_and_kept_ten_seconds_after_its_last_reader() {
        let (rt, q, calls) = setup();
        let before = board(task(json!({})));
        let a = q.query(
            "h",
            "git.status",
            json!({"id": "task-1"}),
            QueryOptions::default(),
            Some(&before),
        );
        rt.run();
        // A change that isn't its trigger's reads nothing again; its run starting does.
        q.board_changed("h", &board(task(json!({"title": "Renamed"}))));
        rt.run();
        assert_eq!(calls.borrow().len(), 1);
        q.board_changed("h", &board(task(json!({"running": true}))));
        rt.run();
        assert_eq!(calls.borrow().len(), 2);
        drop(a);
        rt.advance(9_000);
        assert_eq!(q.len(), 1);
        // Taken again within the ten seconds: no new read.
        let again = q.query(
            "h",
            "git.status",
            json!({"id": "task-1"}),
            QueryOptions::default(),
            None,
        );
        rt.advance(5_000);
        assert_eq!((q.len(), calls.borrow().len()), (1, 2));
        drop(again);
        rt.advance(10_000);
        assert!(q.is_empty());
        // A plugin's page is dropped at once.
        drop(q.query(
            "h",
            "plugins.page",
            json!({"plugin": "docs"}),
            QueryOptions::default(),
            None,
        ));
        assert!(q.is_empty());
    }

    #[test]
    fn automations_are_read_again_on_their_owners_or_their_own_automations_changed() {
        let (rt, q, calls) = setup();
        let before = board(task(json!({})));
        let list = q.query(
            "h",
            "automations.list",
            json!({"project_id": "project-1"}),
            QueryOptions::default(),
            Some(&before),
        );
        let runs = q.query(
            "h",
            "automations.runs",
            json!({"id": "a2"}),
            QueryOptions::default(),
            Some(&before),
        );
        rt.run();
        assert_eq!(calls.borrow().len(), 2);
        // Another project's automation: neither is read again.
        let other = apply_board_event(
            &before,
            &json!({"type": "automations_changed", "seq": 5, "project_id": "project-2", "automation_id": "a9"}),
        )
        .unwrap()
        .unwrap();
        q.board_changed("h", &other);
        rt.run();
        assert_eq!(calls.borrow().len(), 2);
        // The project's a1: the list, not a2's runs.
        let changed = apply_board_event(
            &other,
            &json!({"type": "automations_changed", "seq": 6, "project_id": "project-1", "automation_id": "a1"}),
        )
        .unwrap()
        .unwrap();
        q.board_changed("h", &changed);
        rt.run();
        let methods: Vec<String> = calls.borrow().iter().map(|c| c.1.clone()).collect();
        assert_eq!(methods.last().map(String::as_str), Some("automations.list"));
        assert_eq!(methods.len(), 3);
        drop((list, runs));
    }

    #[test]
    fn refreshes_while_held_and_on_focus_if_asked() {
        let (rt, q, calls) = setup();
        let polled = q.query(
            "h",
            "admin.status",
            json!(null),
            QueryOptions {
                refresh: Some(Duration::from_secs(5)),
                focus: true,
            },
            None,
        );
        rt.run();
        rt.advance(10_000);
        assert_eq!(calls.borrow().len(), 3);
        q.focused();
        rt.run();
        assert_eq!(calls.borrow().len(), 4);
        drop(polled);
        rt.advance(10_000);
        assert_eq!(calls.borrow().len(), 4);
    }
}
