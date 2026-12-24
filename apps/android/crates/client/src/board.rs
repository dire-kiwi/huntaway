//! One host's board as its `board.watch` builds it (packages/client/src/board/hostBoard.ts), and every host's merged
//! (packages/client/src/board/board.ts).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use crate::Board;
use crate::logic::query::by_name;
use crate::model::{Config, Host, HostSettings, Pen, Profile, Project, Prompt, Session, Task, Usage};
use crate::wire::{lenient, number, patched, text};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HostBoard {
    pub host_id: String,
    pub boot: String,
    pub seq: u64,
    /// It has had a snapshot.
    pub loaded: bool,
    pub profiles: Vec<Profile>,
    pub projects: Vec<Project>,
    pub configs: Vec<Config>,
    pub pens: Vec<Pen>,
    pub settings: HostSettings,
    pub archived: Vec<Project>,
    pub tasks: HashMap<String, Arc<Task>>,
    pub usage: Vec<Usage>,
    /// When what the board itself doesn't have last changed (`triggers` in packages/client/src/invalidate.ts), by its
    /// topic and id.
    pub news: HashMap<String, u64>,
}

impl HostBoard {
    /// Takes a message of the stream. True when something the apps show changed.
    pub fn apply(&mut self, message: &Value) -> bool {
        let kind = text(message, "type");
        match kind {
            "hello" => {
                let changed = self.host_id != text(message, "host_id");
                self.host_id = text(message, "host_id").into();
                self.boot = text(message, "boot").into();
                return changed;
            }
            "resync" => return false,
            "snapshot" => return self.replace(message),
            _ => {}
        }
        let Some(seq) = number(message, "seq").filter(|seq| *seq > self.seq) else { return false };
        self.seq = seq;
        let told = news_of(kind, message);
        self.news.extend(told.iter().map(|of| (of.clone(), seq)));
        let shown = match kind {
            "task" => message.get("task").is_some_and(|task| self.put(task)),
            "task_patch" => {
                let (Some(task), Some(patch)) = (self.tasks.get_mut(text(message, "id")), message.get("patch").and_then(Value::as_object)) else {
                    return false;
                };
                let next = patched(&**task, patch);
                let changed = **task != next;
                if changed {
                    *task = Arc::new(next);
                }
                changed
            }
            "task_deleted" => self.tasks.remove(text(message, "id")).is_some(),
            "project" => message.get("project").is_some_and(|project| self.put_project(project)),
            "project_deleted" => {
                let id = text(message, "id");
                let had = (self.projects.len(), self.tasks.len());
                self.projects.retain(|p| p.id != id);
                self.tasks.retain(|_, t| t.project_id.as_deref() != Some(id));
                let old = self.archived.len();
                self.archived.retain(|p| p.id != id);
                (old, had) != (self.archived.len(), (self.projects.len(), self.tasks.len()))
            }
            "profiles_changed" => {
                let (profiles, configs) = (self.profiles_of(message), self.configs_of(message));
                let changed = profiles != self.profiles || configs != self.configs;
                (self.profiles, self.configs) = (profiles, configs);
                changed
            }
            "pens" => {
                let of = text(message, "profile_id");
                let mut pens: Vec<Pen> = self.pens.iter().filter(|p| p.profile_id != of).cloned().collect();
                pens.extend(self.pens_of(message));
                let changed = pens != self.pens;
                self.pens = pens;
                changed
            }
            "settings_changed" => {
                let settings = settings_of(message);
                let changed = settings != self.settings;
                self.settings = settings;
                changed
            }
            "usage" => {
                let usage = Usage { host_id: self.host_id.clone(), ..message.get("usage").map(lenient).unwrap_or_default() };
                let changed = !self.usage.contains(&usage);
                self.usage.retain(|u| u.config_id != usage.config_id);
                self.usage.push(usage);
                changed
            }
            _ => false,
        };
        shown || !told.is_empty()
    }

    /// Takes the task a call answered with, unless the stream has already brought a later one.
    pub fn answered(&mut self, task: &Value) -> bool {
        let later = self.tasks.get(text(task, "id")).is_some_and(|had| had.updated_at.as_str() > text(task, "updated_at"));
        !later && self.put(task)
    }

    fn put(&mut self, task: &Value) -> bool {
        let task = self.task_of(task);
        if task.id.is_empty() || self.tasks.get(&task.id).is_some_and(|had| **had == task) {
            return false;
        }
        self.tasks.insert(task.id.clone(), Arc::new(task));
        true
    }

    fn task_of(&self, task: &Value) -> Task {
        Task { host_id: self.host_id.clone(), ..lenient(task) }
    }

    fn profiles_of(&self, message: &Value) -> Vec<Profile> {
        list(message, "profiles").iter().map(|p| Profile { host_id: self.host_id.clone(), ..lenient(p) }).collect()
    }

    fn configs_of(&self, message: &Value) -> Vec<Config> {
        list(message, "configs").iter().map(|c| Config { host_id: self.host_id.clone(), ..lenient(c) }).collect()
    }

    fn pens_of(&self, message: &Value) -> Vec<Pen> {
        list(message, "pens").iter().map(|p| Pen { host_id: self.host_id.clone(), ..lenient(p) }).collect()
    }

    fn projects_of(&self, message: &Value, key: &str) -> Vec<Project> {
        list(message, key).iter().map(|p| Project { host_id: self.host_id.clone(), ..lenient(p) }).collect()
    }

    fn put_project(&mut self, value: &Value) -> bool {
        let project = Project { host_id: self.host_id.clone(), ..lenient(value) };
        let at = self.projects.iter().position(|p| p.id == project.id);
        let was = self.archived.iter().position(|p| p.id == project.id).map(|at| self.archived.remove(at));
        if project.archived_at.is_some() {
            let changed = was.as_ref() != Some(&project);
            self.archived.push(project);
            return changed | at.map(|at| self.projects.remove(at)).is_some();
        }
        let back = was.is_some();
        match at {
            Some(at) if self.projects[at] == project => back,
            Some(at) => {
                self.projects[at] = project;
                true
            }
            None => {
                self.projects.push(project);
                true
            }
        }
    }

    fn replace(&mut self, message: &Value) -> bool {
        let (Some(seq), Some(tasks)) = (number(message, "seq"), message.get("tasks").and_then(Value::as_array)) else { return false };
        let mut next = Self {
            host_id: self.host_id.clone(),
            boot: self.boot.clone(),
            seq,
            loaded: true,
            profiles: self.profiles_of(message),
            configs: self.configs_of(message),
            pens: self.pens_of(message),
            settings: settings_of(message),
            projects: self.projects_of(message, "projects"),
            archived: self.projects_of(message, "archived_projects"),
            tasks: HashMap::with_capacity(tasks.len()),
            usage: list(message, "usage").iter().map(|u| Usage { host_id: self.host_id.clone(), ..lenient(u) }).collect(),
            news: self.news.clone(),
        };

        for task in tasks {
            let task = self.task_of(task);
            if task.id.is_empty() {
                continue;
            }
            let kept = self.tasks.get(&task.id).filter(|had| ***had == task).cloned();
            next.tasks.insert(task.id.clone(), kept.unwrap_or_else(|| Arc::new(task)));
        }
        std::mem::swap(self, &mut next);
        next.seq = self.seq;
        *self != next
    }
}

/// What an event says has changed, for the calls that answer with it.
fn news_of(kind: &str, message: &Value) -> Vec<String> {
    let of = |topic: &str, ids: &[&str]| ids.iter().map(|id| text(message, id)).filter(|id| !id.is_empty()).map(|id| format!("{topic}/{id}")).collect();
    match kind {
        "agent_tools_changed" => vec!["tools".into()],
        "checkpoints" => of("checkpoints", &["task_id"]),
        "automations_changed" => of("automations", &["automation_id", "project_id", "profile_id"]),
        "workflows_changed" => of("workflows", &["project_id"]),
        "workflow_runs_changed" => of("workflow-runs", &["task_id"]),
        "approval_rules" => of("rules", &["profile_id"]),
        "approval_log" => of("log", &["profile_id"]),
        "learning" => of("learning", &["subject_id", "project_id", "profile_id"]),
        "images" => of("images", &["project_id"]),
        "project" => message.get("project").map(|p| format!("project/{}", text(p, "id"))).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn settings_of(message: &Value) -> HostSettings {
    message.get("settings").map(lenient).unwrap_or_default()
}

fn list<'a>(message: &'a Value, key: &str) -> &'a [Value] {
    message.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// What one host brings to the board.
pub(crate) struct Part<'a> {
    pub board: Option<&'a HostBoard>,
    pub session: &'a Session,
    /// As the hub lists it, for a host that isn't the hub itself.
    pub host: Host,
    pub prompts: &'a [Prompt],
}

/// Merges the hosts' boards, the hub's own first. `listed`: the hub has sent its hosts.
pub(crate) fn merge(was_loaded: bool, parts: &[Part<'_>], listed: bool) -> Board {
    let awaited = |p: &Part<'_>| p.board.is_none() && p.host.connected && matches!(p.session, Session::Connecting | Session::Live);
    let mut board = Board {
        loaded: was_loaded || listed && parts.first().is_some_and(|own| own.board.is_some()) && !parts.iter().skip(1).any(awaited),
        local_host_id: parts.first().map(|own| own.host.id.clone()),
        ..Board::default()
    };
    let mut seen = HashSet::new();
    for part in parts {
        let live = *part.session == Session::Live;
        let settings = part.board.map(|b| b.settings.clone()).unwrap_or_default();
        board.hosts.push(Host { connected: live, settings, ..part.host.clone() });
        board.sessions.insert(part.host.id.clone(), part.session.clone());
        if live {
            board.prompts.extend(part.prompts.iter().cloned());
        }
        let Some(own) = part.board else { continue };
        board.profiles.extend(own.profiles.iter().cloned());
        board.projects.extend(own.projects.iter().cloned());
        board.archived.extend(own.archived.iter().cloned());
        board.configs.extend(own.configs.iter().cloned());
        board.pens.extend(own.pens.iter().cloned());
        board.usage.extend(own.usage.iter().cloned());
        board.news.extend(own.news.iter().map(|(of, seq)| ((own.host_id.clone(), of.clone()), *seq)));
        for (id, task) in &own.tasks {
            if !task.project_id.as_ref().is_some_and(|p| own.archived.iter().any(|a| a.id == *p)) && seen.insert(id) {
                board.tasks.insert((own.host_id.clone(), id.clone()), task.clone());
            }
        }
    }
    let same = |p: &Project| (p.name.clone(), p.host_id.clone(), p.id.clone());
    board.projects.sort_by(|a, b| by_name(&a.name, &b.name).then_with(|| same(a).cmp(&same(b))));
    board
}

/// Whether the hub or the host itself says it speaks another protocol.
pub(crate) fn needs_update(host: &Host) -> bool {
    !host.local && (host.status == "needs_update" || host.protocol.is_some_and(|p| p != crate::wire::PROTOCOL))
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    pub(crate) fn task(id: &str, title: &str) -> Value {
        json!({ "id": id, "profile_id": "profile-1", "project_id": "project-1", "kind": "task", "key": "DEMO-1", "title": title,
            "status": "todo", "position": 1, "updated_at": "2026-11-02T08:00:00.000Z" })
    }

    pub(crate) fn snapshot(seq: u64, tasks: &[Value]) -> Value {
        json!({ "type": "snapshot", "compact": true, "seq": seq, "profiles": [{ "id": "profile-1", "name": "Default" }], "configs": [],
            "projects": [{ "id": "project-1", "profile_id": "profile-1", "name": "Demo", "key": "DEMO" }], "archived_projects": [],
            "tasks": tasks, "settings": { "anything": 1 } })
    }

    fn board_of(host: &str, messages: &[Value]) -> HostBoard {
        let mut board = HostBoard::default();
        board.apply(&json!({ "type": "hello", "host_id": host, "boot": "boot-1", "seq": 1 }));
        for message in messages {
            board.apply(message);
        }
        board
    }

    fn loaded() -> HostBoard {
        board_of("host-a", &[snapshot(1, &[task("task-1", "A task"), task("task-2", "Two")])])
    }

    fn keys(b: &HostBoard) -> Vec<&str> {
        b.projects.iter().map(|p| p.key.as_str()).collect()
    }

    #[test]
    fn what_has_no_place_on_the_board_is_told_of() {
        let mut b = board_of("host-1", &[snapshot(1, &[])]);
        assert!(b.apply(&json!({ "type": "learning", "seq": 2, "profile_id": "profile-1", "project_id": null, "subject_id": "s", "removed": false })));
        assert!(b.apply(&json!({ "type": "workflow_runs_changed", "seq": 3, "task_id": "task-1" })));
        assert_eq!(b.news.get("learning/s").zip(b.news.get("learning/profile-1")), Some((&2, &2)));
        assert_eq!((b.news.get("workflow-runs/task-1"), b.news.len()), (Some(&3), 3));
        let usage = |percent| json!({ "config_id": "c", "limits": [{ "id": "session", "label": "Session", "percent": percent, "resets_at": null }] });
        assert!(b.apply(&json!({ "type": "usage", "seq": 4, "usage": usage(10.0) })));
        assert!(!b.apply(&json!({ "type": "usage", "seq": 5, "usage": usage(10.0) })), "nothing shown changed");
        assert!(b.apply(&json!({ "type": "usage", "seq": 6, "usage": usage(12.5) })));
        assert_eq!((b.usage.len(), b.usage[0].limits[0].percent, b.usage[0].host_id.as_str()), (1, 12.5, "host-1"));
    }

    #[test]
    fn applies_a_snapshot_and_every_event_in_order() {
        let mut b = loaded();
        assert_eq!((b.host_id.as_str(), b.boot.as_str(), b.seq, b.tasks.len()), ("host-a", "boot-1", 1, 2));
        assert_eq!((b.tasks["task-1"].host_id.as_str(), b.profiles[0].host_id.as_str(), b.projects[0].host_id.as_str()), ("host-a", "host-a", "host-a"));
        assert!(b.apply(&json!({ "type": "task", "seq": 2, "task": task("task-1", "Renamed") })));
        assert!(b.apply(&json!({ "type": "task_patch", "seq": 3, "id": "task-1", "patch": { "status": "in_progress", "running": true } })));
        assert_eq!((b.tasks["task-1"].title.as_str(), b.tasks["task-1"].running), ("Renamed", true));
        assert!(!b.apply(&json!({ "type": "task_patch", "seq": 4, "id": "task-1", "patch": { "remind_at": 3 } })), "nothing shown changed");
        assert!(!b.apply(&json!({ "type": "task_patch", "seq": 5, "id": "nope", "patch": { "running": true } })));
        assert!(b.apply(&json!({ "type": "task_deleted", "seq": 6, "id": "task-2", "project_id": "project-1" })));
        let other = |archived: Value| json!({ "id": "project-2", "name": "Other", "key": "OTH", "archived_at": archived });
        assert!(b.apply(&json!({ "type": "project", "seq": 7, "project": other(Value::Null) })));
        assert_eq!(keys(&b), ["DEMO", "OTH"]);
        assert!(b.apply(&json!({ "type": "project", "seq": 8, "project": other(json!("2026-11-03T00:00:00.000Z")) })));
        assert_eq!((keys(&b), b.archived.iter().any(|p| p.id == "project-2")), (vec!["DEMO"], true));
        assert!(b.apply(&json!({ "type": "project", "seq": 9, "project": other(Value::Null) })));
        assert_eq!((keys(&b), b.archived.len()), (vec!["DEMO", "OTH"], 0));
        assert!(b.apply(&json!({ "type": "project_deleted", "seq": 10, "id": "project-1" })));
        assert_eq!((keys(&b), b.tasks.len()), (vec!["OTH"], 0));
        assert!(b.apply(&json!({ "type": "profiles_changed", "seq": 11, "profiles": [{ "id": "profile-1", "name": "Work" }], "configs": [] })));
        assert_eq!((b.profiles[0].name.as_str(), b.seq), ("Work", 11));
        assert!(b.apply(&json!({ "type": "settings_changed", "seq": 12, "settings": { "default_permission_mode": "auto" } })));
        assert_eq!(merge(false, &[part("host-a", &Session::Live, Some(&b))], true).hosts[0].settings.default_permission_mode.as_deref(), Some("auto"));
    }

    #[test]
    fn pens_come_with_the_snapshot_and_change_a_profile_at_a_time() {
        let mut message = snapshot(1, &[]);
        message["pens"] =
            json!([{ "id": "pen-1", "profile_id": "profile-1", "name": "Launch" }, { "id": "pen-2", "profile_id": "profile-2", "name": "Later" }]);
        let mut b = board_of("host-a", &[message]);
        let names = |b: &HostBoard| b.pens.iter().map(|p| format!("{} {}", p.host_id, p.name)).collect::<Vec<_>>();
        assert_eq!(names(&b), ["host-a Launch", "host-a Later"]);
        assert!(
            b.apply(&json!({ "type": "pens", "seq": 2, "profile_id": "profile-1", "pens": [{ "id": "pen-1", "profile_id": "profile-1", "name": "Release" }] }))
        );
        assert_eq!(names(&b), ["host-a Later", "host-a Release"]);
        assert_eq!(merge(false, &[part("host-a", &Session::Live, Some(&b))], true).pens.len(), 2);
    }

    #[test]
    fn ignores_stale_repeated_and_unknown_messages() {
        let mut b = loaded();
        assert!(b.apply(&json!({ "type": "task_deleted", "seq": 6, "id": "task-1" })));
        let was = b.clone();
        for message in [
            json!({ "type": "task", "seq": 5, "task": task("task-1", "Late") }),
            json!({ "type": "task", "seq": 6, "task": task("task-1", "Again") }),
            json!({ "type": "resync", "seq": 9 }),
            json!({ "type": "hello", "host_id": "host-a", "boot": "boot-1", "seq": 9 }),
            json!({ "type": "snapshot" }),
            json!({ "type": "task" }),
            json!("nonsense"),
        ] {
            assert!(!b.apply(&message));
            assert_eq!(b, was, "{message}");
        }
        assert!(!b.apply(&json!({ "type": "something_newer", "seq": 7 })));
        assert_eq!((b.seq, &b.tasks), (7, &was.tasks));
    }

    #[test]
    fn keeps_unchanged_tasks_and_takes_a_new_boots_snapshot() {
        let mut b = loaded();
        let one = b.tasks["task-1"].clone();
        assert!(!b.apply(&snapshot(9, &[task("task-1", "A task"), task("task-2", "Two")])));
        assert_eq!(b.seq, 9);
        assert!(b.apply(&snapshot(10, &[task("task-1", "A task"), task("task-2", "Changed")])));
        assert!(Arc::ptr_eq(&one, &b.tasks["task-1"]));
        b.apply(&json!({ "type": "hello", "host_id": "host-a", "boot": "boot-2", "seq": 0 }));
        assert!(b.apply(&snapshot(2, &[])));
        assert_eq!((b.boot.as_str(), b.seq, b.tasks.len()), ("boot-2", 2, 0));
    }

    #[test]
    fn one_odd_task_never_blanks_the_board() {
        let b = board_of("host-a", &[snapshot(1, &[json!(3), json!({ "id": "odd", "title": 4, "status": "later" }), task("task-1", "A task")])]);
        assert!(b.loaded);
        assert_eq!((b.tasks["odd"].title.as_str(), b.tasks["task-1"].title.as_str()), ("", "A task"));
    }

    #[test]
    fn a_later_task_beats_an_answer() {
        let mut b = loaded();
        let mut later = task("task-1", "Later");
        later["updated_at"] = json!("2026-11-02T09:00:00.000Z");
        assert!(b.apply(&json!({ "type": "task", "seq": 2, "task": later })));
        assert!(!b.answered(&task("task-1", "The answer")));
        assert_eq!(b.tasks["task-1"].title, "Later");
    }

    fn host(id: &str) -> Host {
        Host { id: id.into(), name: id.into(), connected: true, ..Host::default() }
    }

    fn part<'a>(id: &str, session: &'a Session, board: Option<&'a HostBoard>) -> Part<'a> {
        Part { board, session, host: host(id), prompts: &[] }
    }

    #[test]
    fn merges_hosts_with_the_first_ones_tasks_and_sorts_projects() {
        let a = board_of("host-a", &[snapshot(1, &[task("task-1", "a's")])]);
        let b = board_of("host-b", &[snapshot(1, &[task("task-1", "b's"), task("task-b", "only b's")])]);
        let board = merge(false, &[part("host-a", &Session::Live, Some(&a)), part("host-b", &Session::Live, Some(&b))], true);
        let mut ids: Vec<_> = board.tasks.iter().map(|((h, id), t)| (h.as_str(), id.as_str(), t.title.as_str())).collect();
        ids.sort_unstable();
        assert_eq!(ids, [("host-a", "task-1", "a's"), ("host-b", "task-b", "only b's")]);
        assert_eq!(board.profiles.iter().map(|p| p.host_id.as_str()).collect::<Vec<_>>(), ["host-a", "host-b"]);

        let mut message = snapshot(1, &[task("task-1", "A"), json!({ "id": "task-2", "project_id": "project-2" })]);
        message["projects"] = json!([{ "id": "1", "name": "zeta" }, { "id": "3", "name": "Alpha 10" }, { "id": "4", "name": "alpha 9" }]);
        message["archived_projects"] = json!([{ "id": "project-2", "name": "Old" }]);
        let a = board_of("host-a", &[message]);
        let board = merge(false, &[part("host-a", &Session::Live, Some(&a))], true);
        assert_eq!(board.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["alpha 9", "Alpha 10", "zeta"]);
        assert_eq!(board.tasks.keys().map(|(_, id)| id.as_str()).collect::<Vec<_>>(), ["task-1"]);
    }

    #[test]
    fn is_loaded_once_every_connected_host_has_come() {
        let a = board_of("host-a", &[snapshot(1, &[])]);
        let own = || part("host-a", &Session::Live, Some(&a));
        let offline = Session::Offline("dropped".into());
        assert!(!merge(false, &[part("host-a", &Session::Connecting, None)], true).loaded);
        assert!(!merge(false, &[own()], false).loaded, "the hosts haven't come");
        assert!(merge(false, &[own()], true).loaded);
        assert!(!merge(false, &[own(), part("host-b", &Session::Connecting, None)], true).loaded);
        assert!(!merge(false, &[own(), part("host-b", &Session::Live, None)], true).loaded);
        assert!(merge(true, &[own(), part("host-b", &Session::Connecting, None)], true).loaded, "it stays loaded");
        assert!(merge(false, &[own(), part("host-b", &offline, None)], true).loaded);
        assert!(merge(false, &[own(), part("host-b", &Session::NeedsUpdate, None)], true).loaded);
        let away = Part { host: Host { connected: false, ..host("host-b") }, ..part("host-b", &Session::Connecting, None) };
        assert!(merge(false, &[own(), away], true).loaded);
        let dropped = merge(false, &[part("host-a", &offline, Some(&a))], true);
        assert_eq!((dropped.loaded, dropped.hosts[0].connected, dropped.projects.len()), (true, false, 1));
    }
}
