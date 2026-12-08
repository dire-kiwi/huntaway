//! One host's board, folded from its `board.watch` stream (packages/client/src/board/hostBoard.ts).
//! [`apply_board_event`] is pure and keeps every object that did not change identical.

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_protocol::domain::{
    AgentConfig, Approval, BoardSnapshot, HostSettings, Pen, Profile, Project, Task, Usage,
};
use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{keep, keep_list};

/// A host's restart or update in progress, as its events tell it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RestartState {
    pub phase: String,
    pub error: Option<String>,
    pub log: Vec<String>,
    /// The release download it follows (`release_download`): bytes and total.
    pub download: Option<(f64, Option<f64>)>,
}

/// A plugin's latest event on a host's board, and the number of its latest that reloads its pages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PluginEventState {
    pub last: Option<Arc<Value>>,
    pub reload: i64,
}

/// Everything one host's board stream has said so far.
#[derive(Debug, Clone)]
pub struct HostBoard {
    pub host_id: String,
    /// The boot of the host the stream came from, and the last event applied: where a resubscription continues from.
    pub boot: String,
    pub seq: i64,
    pub profiles: Arc<Vec<Arc<Profile>>>,
    pub configs: Arc<Vec<Arc<AgentConfig>>>,
    pub projects: Arc<Vec<Arc<Project>>>,
    pub archived: Arc<Vec<Arc<Project>>>,
    /// Every task of the host, those of archived projects too (the merged board leaves those out), in the order the
    /// snapshot gave them, new ones at the end.
    pub tasks: Arc<IndexMap<String, Arc<Task>>>,
    pub pens: Arc<Vec<Arc<Pen>>>,
    pub settings: Arc<HostSettings>,
    /// By agent config id.
    pub usage: Arc<IndexMap<String, Arc<Usage>>>,
    /// The board's own approvals waiting for the user, oldest first.
    pub approvals: Arc<Vec<Arc<Approval>>>,
    pub restart: Option<Arc<RestartState>>,
    /// By task: the number of the latest `checkpoints` event about it.
    pub checkpoints: Arc<HashMap<String, i64>>,
    /// By owner (project or profile) and by automation: the number of the latest `automations_changed` about it.
    pub automations: Arc<HashMap<String, i64>>,
    /// The number of the latest `agent_tools_changed`.
    pub agent_tools: i64,
    /// `rules <profile>` and `log <profile>`: the latest `approval_rules` and `approval_log`.
    pub approval_rules: Arc<HashMap<String, i64>>,
    /// By project: the latest `workflows_changed`.
    pub workflows: Arc<HashMap<String, i64>>,
    /// By task: the latest `workflow_runs_changed`.
    pub workflow_runs: Arc<HashMap<String, i64>>,
    /// By plugin.
    pub plugins: Arc<HashMap<String, PluginEventState>>,
    /// By subject, project and profile: the latest `learning` event about it.
    pub learning: Arc<HashMap<String, i64>>,
    /// HE-148: by project, the latest `images` event about it, which its generated images are read again on.
    pub images: Arc<HashMap<String, i64>>,
}

/// A host's settings before its first snapshot.
pub fn no_settings() -> HostSettings {
    HostSettings {
        default_model: None,
        default_effort: None,
        default_permission_mode: None,
        scratch_host: None,
        terminal_tools: vec![],
        public_url: None,
        release_prereleases: false,
        socks_proxy: None,
        settings_sync: false,
        experiments: Some(vec![]),
        role: None,
    }
}

impl HostBoard {
    /// A host's board before its first snapshot: what a stream folds into.
    pub fn empty(host_id: &str) -> HostBoard {
        HostBoard {
            host_id: host_id.to_owned(),
            boot: String::new(),
            seq: 0,
            profiles: Default::default(),
            configs: Default::default(),
            projects: Default::default(),
            archived: Default::default(),
            tasks: Default::default(),
            pens: Default::default(),
            settings: Arc::new(no_settings()),
            usage: Default::default(),
            approvals: Default::default(),
            restart: None,
            checkpoints: Default::default(),
            automations: Default::default(),
            agent_tools: 0,
            approval_rules: Default::default(),
            workflows: Default::default(),
            workflow_runs: Default::default(),
            plugins: Default::default(),
            learning: Default::default(),
            images: Default::default(),
        }
    }

    pub fn task(&self, id: &str) -> Option<&Arc<Task>> {
        self.tasks.get(id)
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn decode<T: DeserializeOwned>(v: Option<&Value>, what: &str) -> Option<T> {
    match serde_json::from_value(v?.clone()) {
        Ok(t) => Some(t),
        Err(e) => {
            log::warn!("a board event's {what} this client can't read: {e}");
            None
        }
    }
}

/// A list as received, with the objects of `prev` that did not change kept as they were.
fn reuse<T: PartialEq>(
    prev: &Arc<Vec<Arc<T>>>,
    next: Vec<T>,
    id: impl Fn(&T) -> &str,
) -> Arc<Vec<Arc<T>>> {
    let before: HashMap<&str, &Arc<T>> = prev.iter().map(|x| (id(x), x)).collect();
    let items = next
        .into_iter()
        .map(|x| {
            let was = before.get(id(&x)).copied();
            keep(was, x)
        })
        .collect();
    keep_list(prev, items)
}

/// `list` with `item` in its place (by id), or at the end.
fn upsert<T>(list: &Arc<Vec<Arc<T>>>, item: Arc<T>, id: impl Fn(&T) -> &str) -> Arc<Vec<Arc<T>>> {
    match list.iter().position(|x| id(x) == id(&item)) {
        Some(i) if Arc::ptr_eq(&list[i], &item) => list.clone(),
        Some(i) => {
            let mut v = (**list).clone();
            v[i] = item;
            Arc::new(v)
        }
        None => {
            let mut v = (**list).clone();
            v.push(item);
            Arc::new(v)
        }
    }
}

fn without<T>(list: &Arc<Vec<Arc<T>>>, gone: &str, id: impl Fn(&T) -> &str) -> Arc<Vec<Arc<T>>> {
    if list.iter().any(|x| id(x) == gone) {
        Arc::new(list.iter().filter(|x| id(x) != gone).cloned().collect())
    } else {
        list.clone()
    }
}

/// Whether two maps hold the same objects under the same keys, in the same order.
fn same_map<V>(a: &IndexMap<String, Arc<V>>, b: &IndexMap<String, Arc<V>>) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((ka, va), (kb, vb))| ka == kb && Arc::ptr_eq(va, vb))
}

fn counted(map: &Arc<HashMap<String, i64>>, keys: &[&str], seq: i64) -> Arc<HashMap<String, i64>> {
    let mut m = (**map).clone();
    for k in keys {
        m.insert((*k).to_owned(), seq);
    }
    Arc::new(m)
}

/// Applies one message of `board.watch` to a host's board: the board it leaves, or `None` when it changes nothing.
///
/// A snapshot replaces everything (keeping what did not change); an event at or below the board's `seq` is one it has
/// already (a late one, or one a replay repeats) and changes nothing. `hello` says which boot the stream is from;
/// `resync` changes nothing (the subscriber subscribes again without `since`). A kind this version does not know only
/// takes its number. Fails only for a snapshot this client can't read.
pub fn apply_board_event(board: &HostBoard, message: &Value) -> Result<Option<HostBoard>, String> {
    let kind = str_of(message, "type").unwrap_or("");
    match kind {
        "hello" => {
            let host_id = str_of(message, "host_id").unwrap_or(&board.host_id);
            let boot = str_of(message, "boot").unwrap_or("");
            if host_id == board.host_id && boot == board.boot {
                return Ok(None);
            }
            let mut next = board.clone();
            next.host_id = host_id.to_owned();
            next.boot = boot.to_owned();
            Ok(Some(next))
        }
        "resync" => Ok(None),
        "snapshot" => {
            let snap: BoardSnapshot = serde_json::from_value(message.clone())
                .map_err(|e| format!("the board's snapshot: {e}"))?;
            Ok(Some(from_snapshot(board, snap)))
        }
        _ => Ok(apply_event(board, kind, message)),
    }
}

fn from_snapshot(board: &HostBoard, snap: BoardSnapshot) -> HostBoard {
    let usage: IndexMap<String, Arc<Usage>> = snap
        .usage
        .into_iter()
        .map(|u| {
            let was = board.usage.get(&u.config_id);
            (u.config_id.clone(), keep(was, u))
        })
        .collect();
    let tasks: IndexMap<String, Arc<Task>> = snap
        .tasks
        .into_iter()
        .map(|t| {
            let was = board.tasks.get(&t.id);
            (t.id.clone(), keep(was, t))
        })
        .collect();
    HostBoard {
        seq: snap.seq,
        profiles: reuse(&board.profiles, snap.profiles, |p| &p.id),
        configs: reuse(&board.configs, snap.configs, |c| &c.id),
        projects: reuse(&board.projects, snap.projects, |p| &p.id),
        archived: reuse(&board.archived, snap.archived_projects, |p| &p.id),
        tasks: if same_map(&board.tasks, &tasks) {
            board.tasks.clone()
        } else {
            Arc::new(tasks)
        },
        pens: reuse(&board.pens, snap.pens, |p| &p.id),
        settings: keep(Some(&board.settings), snap.settings),
        usage: if same_map(&board.usage, &usage) {
            board.usage.clone()
        } else {
            Arc::new(usage)
        },
        approvals: reuse(&board.approvals, snap.approvals, |a| a.request_id()),
        ..board.clone()
    }
}

fn apply_event(board: &HostBoard, kind: &str, m: &Value) -> Option<HostBoard> {
    let seq = m.get("seq").and_then(Value::as_i64)?;
    if seq <= board.seq {
        return None;
    }
    let mut next = HostBoard {
        seq,
        ..board.clone()
    };
    match kind {
        "task" => {
            if let Some(task) = decode::<Task>(m.get("task"), "task") {
                let task = keep(board.tasks.get(&task.id), task);
                if !board
                    .tasks
                    .get(&task.id)
                    .is_some_and(|t| Arc::ptr_eq(t, &task))
                {
                    let mut tasks = (*board.tasks).clone();
                    tasks.insert(task.id.clone(), task);
                    next.tasks = Arc::new(tasks);
                }
            }
        }
        "task_deleted" => {
            if let Some(id) = str_of(m, "id")
                && board.tasks.contains_key(id)
            {
                let mut tasks = (*board.tasks).clone();
                tasks.shift_remove(id);
                next.tasks = Arc::new(tasks);
            }
        }
        "project" => {
            if let Some(project) = decode::<Project>(m.get("project"), "project") {
                let was = board
                    .projects
                    .iter()
                    .chain(board.archived.iter())
                    .find(|p| p.id == project.id);
                let project = keep(was, project);
                let id = project_id;
                // An archived project goes off the board; its tasks stay in the host's board, and the merged board
                // leaves them out.
                if project.archived_at.is_some() {
                    next.projects = without(&board.projects, &project.id, id);
                    next.archived = upsert(&board.archived, project, id);
                } else {
                    next.archived = without(&board.archived, &project.id, id);
                    next.projects = upsert(&board.projects, project, id);
                }
            }
        }
        "project_deleted" => {
            if let Some(gone) = str_of(m, "id") {
                // Its tasks go with it.
                if board
                    .tasks
                    .values()
                    .any(|t| t.project_id.as_deref() == Some(gone))
                {
                    next.tasks = Arc::new(
                        board
                            .tasks
                            .iter()
                            .filter(|(_, t)| t.project_id.as_deref() != Some(gone))
                            .map(|(k, t)| (k.clone(), t.clone()))
                            .collect(),
                    );
                }
                next.projects = without(&board.projects, gone, |p| &p.id);
                next.archived = without(&board.archived, gone, |p| &p.id);
            }
        }
        "profiles_changed" => {
            if let Some(profiles) = decode::<Vec<Profile>>(m.get("profiles"), "profiles") {
                next.profiles = reuse(&board.profiles, profiles, |p| &p.id);
            }
            if let Some(configs) = decode::<Vec<AgentConfig>>(m.get("configs"), "configs") {
                next.configs = reuse(&board.configs, configs, |c| &c.id);
            }
        }
        "settings_changed" => {
            if let Some(settings) = decode::<HostSettings>(m.get("settings"), "settings") {
                next.settings = keep(Some(&board.settings), settings);
            }
        }
        "agent_tools_changed" => next.agent_tools = seq,
        "pens" => {
            if let (Some(profile), Some(pens)) = (
                str_of(m, "profile_id"),
                decode::<Vec<Pen>>(m.get("pens"), "pens"),
            ) {
                next.pens = replace_pens(&board.pens, profile, pens);
            }
        }
        "usage" => {
            if let Some(usage) = decode::<Usage>(m.get("usage"), "usage") {
                let usage = keep(board.usage.get(&usage.config_id), usage);
                if !board
                    .usage
                    .get(&usage.config_id)
                    .is_some_and(|u| Arc::ptr_eq(u, &usage))
                {
                    let mut all = (*board.usage).clone();
                    all.insert(usage.config_id.clone(), usage);
                    next.usage = Arc::new(all);
                }
            }
        }
        "approval" => {
            // Asked (in its place, or at the end), or no longer waiting.
            let id = str_of(m, "request_id").unwrap_or("");
            match m.get("approval") {
                None | Some(Value::Null) => {
                    next.approvals = without(&board.approvals, id, |a| a.request_id());
                }
                Some(_) => {
                    if let Some(approval) = decode::<Approval>(m.get("approval"), "approval") {
                        let at = board.approvals.iter().position(|a| a.request_id() == id);
                        let approval = keep(at.map(|i| &board.approvals[i]), approval);
                        if !at.is_some_and(|i| Arc::ptr_eq(&board.approvals[i], &approval)) {
                            let mut all = (*board.approvals).clone();
                            match at {
                                Some(i) => all[i] = approval,
                                None => all.push(approval),
                            }
                            next.approvals = Arc::new(all);
                        }
                    }
                }
            }
        }
        "restart" => {
            // A new job starts its log afresh.
            let phase = str_of(m, "phase").unwrap_or("").to_owned();
            let starting = phase == "starting";
            let was = board.restart.as_deref();
            next.restart = Some(Arc::new(RestartState {
                error: str_of(m, "error").map(str::to_owned),
                log: if starting {
                    vec![]
                } else {
                    was.map(|r| r.log.clone()).unwrap_or_default()
                },
                download: if starting {
                    None
                } else {
                    was.and_then(|r| r.download)
                },
                phase,
            }));
        }
        "restart_log" => {
            let was = board.restart.as_deref();
            let mut log = was.map(|r| r.log.clone()).unwrap_or_default();
            log.push(str_of(m, "line").unwrap_or("").to_owned());
            if log.len() > 500 {
                log.drain(..log.len() - 500);
            }
            next.restart = Some(Arc::new(RestartState {
                phase: was.map_or("starting".into(), |r| r.phase.clone()),
                error: was.and_then(|r| r.error.clone()),
                log,
                download: was.and_then(|r| r.download),
            }));
        }
        "release_download" => {
            // A restart that follows the download shows how far it has got.
            if let Some(r) = board.restart.as_deref()
                && r.phase != "failed"
            {
                let download = m.get("download").and_then(|d| {
                    Some((
                        d.get("bytes")?.as_f64()?,
                        d.get("total").and_then(Value::as_f64),
                    ))
                });
                next.restart = Some(Arc::new(RestartState {
                    download,
                    ..r.clone()
                }));
            }
        }
        "checkpoints" => {
            if let Some(task) = str_of(m, "task_id") {
                next.checkpoints = counted(&board.checkpoints, &[task], seq);
            }
        }
        "automations_changed" => {
            let owner = str_of(m, "project_id").or_else(|| str_of(m, "profile_id"));
            let keys: Vec<&str> = owner
                .into_iter()
                .chain(str_of(m, "automation_id"))
                .collect();
            next.automations = counted(&board.automations, &keys, seq);
        }
        "workflows_changed" => {
            if let Some(p) = str_of(m, "project_id") {
                next.workflows = counted(&board.workflows, &[p], seq);
            }
        }
        "workflow_runs_changed" => {
            if let Some(t) = str_of(m, "task_id") {
                next.workflow_runs = counted(&board.workflow_runs, &[t], seq);
            }
        }
        "approval_rules" | "approval_log" => {
            if let Some(p) = str_of(m, "profile_id") {
                let key = format!(
                    "{} {p}",
                    if kind == "approval_rules" {
                        "rules"
                    } else {
                        "log"
                    }
                );
                next.approval_rules = counted(&board.approval_rules, &[&key], seq);
            }
        }
        "plugin" => {
            if let Some(plugin) = str_of(m, "plugin") {
                let was = board.plugins.get(plugin);
                let reload = if m.get("reload").and_then(Value::as_bool) == Some(true) {
                    seq
                } else {
                    was.map_or(0, |w| w.reload)
                };
                let mut plugins = (*board.plugins).clone();
                plugins.insert(
                    plugin.to_owned(),
                    PluginEventState {
                        last: Some(Arc::new(m.clone())),
                        reload,
                    },
                );
                next.plugins = Arc::new(plugins);
            }
        }
        "learning" => {
            // A subject of no project is its profile's alone.
            let keys: Vec<&str> = ["subject_id", "project_id", "profile_id"]
                .iter()
                .filter_map(|k| str_of(m, k))
                .collect();
            next.learning = counted(&board.learning, &keys, seq);
        }
        "images" => {
            let keys: Vec<&str> = str_of(m, "project_id").into_iter().collect();
            next.images = counted(&board.images, &keys, seq);
        }
        // What a release check found is read where Settings shows it; documents follow the docs plugin's events now;
        // replies and reports are for push. A kind this version doesn't know (a newer host's) takes its number.
        _ => {}
    }
    Some(next)
}

fn project_id(p: &Project) -> &str {
    &p.id
}

/// A profile's pens replaced by `pens`, keeping the others and the unchanged ones.
fn replace_pens(all: &Arc<Vec<Arc<Pen>>>, profile: &str, pens: Vec<Pen>) -> Arc<Vec<Arc<Pen>>> {
    let theirs: Arc<Vec<Arc<Pen>>> = Arc::new(
        all.iter()
            .filter(|p| p.profile_id == profile)
            .cloned()
            .collect(),
    );
    let kept = reuse(&theirs, pens, |p| &p.id);
    if Arc::ptr_eq(&kept, &theirs) {
        return all.clone();
    }
    Arc::new(
        all.iter()
            .filter(|p| p.profile_id != profile)
            .cloned()
            .chain(kept.iter().cloned())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    // The cases of packages/client/test/hostBoard.test.ts.
    use super::*;
    use crate::testing::fixtures::{
        config, pen, profile, project, settings, snapshot, task, usage,
    };
    use serde_json::json;

    const H: &str = "host-a";
    const LATER: &str = "2026-11-02T09:00:00.000Z";

    fn apply(b: &HostBoard, m: Value) -> HostBoard {
        apply_board_event(b, &m)
            .unwrap()
            .unwrap_or_else(|| b.clone())
    }

    fn fold(messages: Vec<Value>, from: HostBoard) -> HostBoard {
        messages.into_iter().fold(from, |b, m| apply(&b, m))
    }

    fn loaded() -> HostBoard {
        fold(
            vec![
                json!({"type": "hello", "host_id": H, "boot": "boot-1", "seq": 1}),
                snapshot(
                    json!({"tasks": [task(json!({})), task(json!({"id": "task-2", "number": 2, "key": "DEMO-2"}))]}),
                ),
            ],
            HostBoard::empty(H),
        )
    }

    #[test]
    fn takes_the_host_and_boot_from_hello_and_everything_from_the_snapshot() {
        let b = loaded();
        assert_eq!(b.host_id, H);
        assert_eq!(b.boot, "boot-1");
        assert_eq!(b.seq, 1);
        assert_eq!(b.tasks.keys().collect::<Vec<_>>(), ["task-1", "task-2"]);
        assert_eq!(
            b.profiles
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Default"]
        );
        assert_eq!(b.configs.len(), 1);
        assert_eq!(
            b.projects
                .iter()
                .map(|p| p.key.as_str())
                .collect::<Vec<_>>(),
            ["DEMO"]
        );
    }

    #[test]
    fn applies_each_kind_of_event() {
        let keys = |b: &HostBoard| b.projects.iter().map(|p| p.key.clone()).collect::<Vec<_>>();
        let mut b = loaded();
        type Check = Box<dyn Fn(&HostBoard)>;
        let steps: Vec<(Value, Check)> = vec![
            (
                json!({"type": "task", "seq": 2, "task": task(json!({"title": "Renamed", "updated_at": LATER}))}),
                Box::new(|b| assert_eq!(b.tasks["task-1"].title, "Renamed")),
            ),
            (
                json!({"type": "task", "seq": 3, "task": task(json!({"id": "task-3", "title": "New"}))}),
                Box::new(|b| assert_eq!(b.tasks["task-3"].title, "New")),
            ),
            (
                json!({"type": "task_deleted", "seq": 4, "id": "task-2", "project_id": "project-1"}),
                Box::new(|b| assert!(!b.tasks.contains_key("task-2"))),
            ),
            (
                json!({"type": "project", "seq": 5, "project": project(json!({"id": "project-2", "name": "Other", "key": "OTH"}))}),
                Box::new(move |b| assert_eq!(keys(b), ["DEMO", "OTH"])),
            ),
            (
                json!({"type": "project", "seq": 6, "project": project(json!({"id": "project-2", "name": "Other", "key": "OTH", "archived_at": "2026-11-03T00:00:00.000Z"}))}),
                Box::new(move |b| {
                    assert_eq!(keys(b), ["DEMO"]);
                    assert_eq!(
                        b.archived
                            .iter()
                            .map(|p| p.key.as_str())
                            .collect::<Vec<_>>(),
                        ["OTH"]
                    );
                }),
            ),
            (
                json!({"type": "project", "seq": 7, "project": project(json!({"id": "project-2", "name": "Other", "key": "OTH"}))}),
                Box::new(move |b| {
                    assert_eq!(keys(b), ["DEMO", "OTH"]);
                    assert!(b.archived.is_empty());
                }),
            ),
            (
                json!({"type": "project_deleted", "seq": 8, "id": "project-1"}),
                Box::new(move |b| {
                    assert_eq!(keys(b), ["OTH"]);
                    // Its tasks go with it.
                    assert!(b.tasks.is_empty());
                }),
            ),
            (
                json!({"type": "profiles_changed", "seq": 9, "profiles": [profile(json!({"name": "Renamed"}))], "configs": [config(json!({})), config(json!({"id": "config-2", "name": "Two"}))]}),
                Box::new(|b| {
                    assert_eq!(b.profiles[0].name, "Renamed");
                    assert_eq!(
                        b.configs
                            .iter()
                            .map(|c| c.name.as_str())
                            .collect::<Vec<_>>(),
                        ["Claude", "Two"]
                    );
                }),
            ),
            (
                json!({"type": "settings_changed", "seq": 10, "settings": settings(json!({"default_model": "opus"}))}),
                Box::new(|b| assert_eq!(b.settings.default_model.as_deref(), Some("opus"))),
            ),
            (
                json!({"type": "pens", "seq": 11, "profile_id": "profile-1", "pens": [pen(json!({}))]}),
                Box::new(|b| {
                    assert_eq!(
                        b.pens.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                        ["Pen"]
                    )
                }),
            ),
            (
                json!({"type": "usage", "seq": 12, "usage": usage(json!({"plan": "max"}))}),
                Box::new(|b| assert_eq!(b.usage["config-1"].plan.as_deref(), Some("max"))),
            ),
            // A task's checkpoints changed: what shows its turns reads them again.
            (
                json!({"type": "checkpoints", "seq": 13, "task_id": "task-1"}),
                Box::new(|b| assert_eq!(b.checkpoints.get("task-1"), Some(&13))),
            ),
        ];
        for (event, check) in steps {
            let seq = event["seq"].as_i64().unwrap();
            b = apply(&b, event);
            check(&b);
            assert_eq!(b.seq, seq);
        }
    }

    #[test]
    fn replaces_only_the_pens_of_the_profile_an_event_is_about() {
        let b = fold(
            vec![
                json!({"type": "pens", "seq": 2, "profile_id": "profile-1", "pens": [pen(json!({}))]}),
                json!({"type": "pens", "seq": 3, "profile_id": "profile-2", "pens": [pen(json!({"id": "pen-2", "profile_id": "profile-2", "name": "Theirs"}))]}),
                json!({"type": "pens", "seq": 4, "profile_id": "profile-1", "pens": []}),
            ],
            loaded(),
        );
        assert_eq!(
            b.pens.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Theirs"]
        );
    }

    #[test]
    fn applies_events_in_the_order_of_their_numbers() {
        let newer = apply(
            &loaded(),
            json!({"type": "task", "seq": 5, "task": task(json!({"title": "Newer", "updated_at": LATER}))}),
        );
        // A late event (an older change that arrives after a newer one), and a repeat, change nothing.
        let late = json!({"type": "task", "seq": 4, "task": task(json!({"title": "Older"}))});
        assert!(apply_board_event(&newer, &late).unwrap().is_none());
        let again = json!({"type": "task", "seq": 5, "task": task(json!({"title": "Again"}))});
        assert!(apply_board_event(&newer, &again).unwrap().is_none());
        assert_eq!(newer.tasks["task-1"].title, "Newer");
    }

    #[test]
    fn a_task_deleted_stays_deleted_when_a_late_event_about_it_comes_after() {
        let deleted = apply(
            &loaded(),
            json!({"type": "task_deleted", "seq": 6, "id": "task-1", "project_id": "project-1"}),
        );
        let late = apply(
            &deleted,
            json!({"type": "task", "seq": 5, "task": task(json!({"title": "From before the delete"}))}),
        );
        assert!(!late.tasks.contains_key("task-1"));
    }

    #[test]
    fn keeps_every_object_that_did_not_change_identical() {
        let board = loaded();
        let next = apply(
            &board,
            json!({"type": "task", "seq": 2, "task": task(json!({"id": "task-2", "number": 2, "key": "DEMO-2", "title": "Changed"}))}),
        );
        assert!(Arc::ptr_eq(&next.tasks["task-1"], &board.tasks["task-1"]));
        assert!(!Arc::ptr_eq(&next.tasks["task-2"], &board.tasks["task-2"]));
        assert!(Arc::ptr_eq(&next.projects, &board.projects));
        assert!(Arc::ptr_eq(&next.profiles, &board.profiles));
        // An event that says what the board has already changes its number and nothing else.
        let same = apply(
            &next,
            json!({"type": "task", "seq": 3, "task": task(json!({}))}),
        );
        assert!(Arc::ptr_eq(&same.tasks, &next.tasks));
        assert_eq!(same.seq, 3);
        // A snapshot (after a reconnect) keeps what it repeats.
        let again = apply(
            &same,
            snapshot(
                json!({"seq": 9, "tasks": [task(json!({})), task(json!({"id": "task-2", "number": 2, "key": "DEMO-2", "title": "Changed again"}))]}),
            ),
        );
        assert!(Arc::ptr_eq(&again.tasks["task-1"], &board.tasks["task-1"]));
        assert_eq!(again.tasks["task-2"].title, "Changed again");
        assert!(Arc::ptr_eq(&again.projects, &board.projects));
        assert!(Arc::ptr_eq(&again.settings, &board.settings));
        assert_eq!(again.seq, 9);
    }

    #[test]
    fn a_snapshot_replaces_the_board_whatever_its_number() {
        let b = apply(
            &fold(
                vec![
                    json!({"type": "task", "seq": 50, "task": task(json!({"title": "Old boot"}))}),
                ],
                loaded(),
            ),
            json!({"type": "hello", "host_id": H, "boot": "boot-2", "seq": 0}),
        );
        assert_eq!(b.seq, 50);
        let fresh = apply(&b, snapshot(json!({"seq": 2, "tasks": []})));
        assert_eq!(fresh.boot, "boot-2");
        assert_eq!(fresh.seq, 2);
        assert!(fresh.tasks.is_empty());
    }

    #[test]
    fn resync_a_repeated_hello_and_an_unknown_kind_change_nothing() {
        let board = loaded();
        assert!(
            apply_board_event(&board, &json!({"type": "resync", "seq": 7}))
                .unwrap()
                .is_none()
        );
        assert!(
            apply_board_event(
                &board,
                &json!({"type": "hello", "host_id": H, "boot": "boot-1", "seq": 7})
            )
            .unwrap()
            .is_none()
        );
        let after = apply(&board, json!({"type": "something_newer", "seq": 7}));
        assert_eq!(after.seq, 7);
        assert!(Arc::ptr_eq(&after.tasks, &board.tasks));
        assert!(Arc::ptr_eq(&after.projects, &board.projects));
    }

    #[test]
    fn a_snapshot_it_cant_read_fails_and_the_rest_of_the_board_events_too() {
        assert!(apply_board_event(&loaded(), &json!({"type": "snapshot", "seq": 3})).is_err());
        // A task event it can't read takes its number and nothing else.
        let b = loaded();
        let after = apply(
            &b,
            json!({"type": "task", "seq": 4, "task": {"id": "task-1"}}),
        );
        assert_eq!(after.seq, 4);
        assert!(Arc::ptr_eq(&after.tasks, &b.tasks));
    }

    #[test]
    fn follows_approvals_restarts_and_counted_events() {
        let approval = |id: &str| json!({"request_id": id, "status": "pending", "note": null, "task_id": "task-1", "created_at": LATER, "kind": "tool", "tool_name": "create_project", "input": {}});
        let b = fold(
            vec![
                json!({"type": "approval", "seq": 2, "request_id": "r1", "approval": approval("r1")}),
                json!({"type": "approval", "seq": 3, "request_id": "r2", "approval": approval("r2")}),
                json!({"type": "approval", "seq": 4, "request_id": "r1", "approval": null}),
                json!({"type": "restart", "seq": 5, "phase": "starting", "error": null}),
                json!({"type": "restart_log", "seq": 6, "line": "building"}),
                json!({"type": "release_download", "seq": 7, "download": {"bytes": 10, "total": 100}}),
                json!({"type": "automations_changed", "seq": 8, "project_id": "project-1", "profile_id": "profile-1", "automation_id": "a1"}),
                json!({"type": "plugin", "seq": 9, "plugin": "docs", "reload": true}),
                json!({"type": "plugin", "seq": 10, "plugin": "docs"}),
                json!({"type": "learning", "seq": 11, "subject_id": null, "project_id": null, "profile_id": "profile-1"}),
                json!({"type": "agent_tools_changed", "seq": 12}),
                json!({"type": "approval_rules", "seq": 13, "profile_id": "profile-1"}),
            ],
            loaded(),
        );
        assert_eq!(
            b.approvals
                .iter()
                .map(|a| a.request_id())
                .collect::<Vec<_>>(),
            ["r2"]
        );
        let r = b.restart.as_deref().unwrap();
        assert_eq!(
            (r.phase.as_str(), r.log.clone(), r.download),
            (
                "starting",
                vec!["building".to_owned()],
                Some((10.0, Some(100.0)))
            )
        );
        assert_eq!(b.automations.get("project-1"), Some(&8));
        assert_eq!(b.automations.get("a1"), Some(&8));
        assert_eq!(b.plugins["docs"].reload, 9);
        assert_eq!(b.plugins["docs"].last.as_ref().unwrap()["seq"], 10);
        assert_eq!(b.learning.get("profile-1"), Some(&11));
        assert_eq!(b.agent_tools, 12);
        assert_eq!(b.approval_rules.get("rules profile-1"), Some(&13));
    }
}
