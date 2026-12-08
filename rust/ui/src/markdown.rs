//! Markdown as the page shows it anywhere (apps/web/src/components/task/thread/MarkdownView.tsx with TaskRef.tsx,
//! taskRefs.ts and DocLink.tsx): a task's key opens the task in a dialog over the page, a document of the board opens
//! in the board, any other link in a new tab. Every Markdown text of the UI is made with [`options`] and [`view`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, SharedString, Window};
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::{Route, Router};
use huntaway_client::storage::{ACTIVE_PROFILE, Store};
use huntaway_markdown::{LinkTarget, Markdown, Options, ResolveTask, TaskLink, opens_new_tab};
use huntaway_protocol::domain::{Task, TaskKind};

use crate::model::key_prefix;

type HTask = HostItem<Task>;

/// The loaded tasks by key (a project's former keys too), made again only when the tasks or projects change
/// (`taskIndex`).
struct Index {
    tasks: Arc<indexmap::IndexMap<String, HTask>>,
    projects: Arc<Vec<HostItem<huntaway_protocol::domain::Project>>>,
    by_key: HashMap<String, Vec<HTask>>,
}

thread_local! {
    static INDEX: RefCell<Option<Rc<Index>>> = const { RefCell::new(None) };
}

fn index(b: &Board) -> Rc<Index> {
    INDEX.with(|cached| {
        if let Some(i) = cached.borrow().as_ref()
            && Arc::ptr_eq(&i.tasks, &b.tasks)
            && Arc::ptr_eq(&i.projects, &b.projects)
        {
            return i.clone();
        }
        let projects: HashMap<&str, _> =
            b.projects.iter().map(|p| (p.item.id.as_str(), p)).collect();
        let mut by_key: HashMap<String, Vec<HTask>> = HashMap::new();
        for t in b.tasks.values().filter(|t| t.item.kind != TaskKind::Review) {
            let p = t.item.project_id.as_deref().and_then(|id| projects.get(id));
            let mut add = |prefix: &str| {
                by_key
                    .entry(format!("{prefix}-{}", t.item.number))
                    .or_default()
                    .push(t.clone())
            };
            add(&key_prefix(&t.item, p.map(|p| &*p.item)));
            for k in p.iter().flat_map(|p| &p.item.former_keys) {
                add(k);
            }
        }
        let made = Rc::new(Index {
            tasks: b.tasks.clone(),
            projects: b.projects.clone(),
            by_key,
        });
        *cached.borrow_mut() = Some(made.clone());
        made
    })
}

/// The task `key` names (`resolveTaskRef`): in profile `profile` when it's given (by its name, or its id, which `@`
/// completion puts when the name has spaces), otherwise the one on the same host and profile as the task open
/// (`near`), or in the profile the sidebar lists (`active`), before any other. With whether `profile` was one's.
pub fn resolve_task_ref(
    b: &Board,
    key: &str,
    profile: &str,
    near: Option<&HTask>,
    active: Option<&str>,
) -> Option<(HTask, bool)> {
    let index = index(b);
    let found = index.by_key.get(&key.to_uppercase())?;
    let profile_of = |t: &HTask| {
        b.profiles
            .iter()
            .find(|p| p.host_id == t.host_id && p.item.id == t.item.profile_id)
            .map(|p| p.item.name.as_str())
    };
    let near_host = near.map(|n| &n.host_id);
    if !profile.is_empty() {
        let mut of_it = found.iter().filter(|t| {
            profile_of(t).is_some_and(|n| n.to_lowercase() == profile.to_lowercase())
                || t.item.profile_id == profile
        });
        let all: Vec<&HTask> = of_it.by_ref().collect();
        if let Some(t) = all
            .iter()
            .find(|t| Some(&t.host_id) == near_host)
            .or(all.first())
        {
            return Some(((*t).clone(), true));
        }
    }
    found
        .iter()
        .find(|t| {
            near.is_some_and(|n| t.host_id == n.host_id && t.item.profile_id == n.item.profile_id)
        })
        .or_else(|| {
            found
                .iter()
                .find(|t| active.is_some() && profile_of(t) == active)
        })
        .or(found.first())
        .map(|t| (t.clone(), false))
}

/// The task whose page, panel or dialog is open, which a key without a profile is looked for beside (`useNearTaskId`).
fn near_task(router: &Router) -> Option<String> {
    router
        .task_modal()
        .or_else(|| router.panel().map(|p| p.task_id))
        .or_else(|| match router.route() {
            Route::Task { task_id } => Some(task_id),
            _ => None,
        })
}

/// Finds the tasks a text's keys name, on `client`'s board as it is when it's drawn. `near`: the task the text is of,
/// for a page with no router (a thread on its own).
pub fn resolver(client: &Client, near: Option<String>, cx: &App) -> ResolveTask {
    let board = client.board().clone();
    let page: Option<(Router, Store)> = crate::app::page(cx).map(|app| {
        let a = app.read(cx);
        (a.router.clone(), a.store.clone())
    });
    Rc::new(move |key: &str, profile: &str| {
        let b = board.get();
        let (near, active) = match &page {
            Some((router, store)) => (near_task(router), ACTIVE_PROFILE.get(store)),
            None => (near.clone(), None),
        };
        let near = near.and_then(|id| b.tasks.get(&id).cloned());
        let (task, qualified) =
            resolve_task_ref(&b, key, profile, near.as_ref(), active.as_deref())?;
        Some(TaskLink {
            id: task.item.id.clone(),
            title: task.item.title.clone(),
            qualified,
        })
    })
}

/// How a text of `client`'s board is drawn: its tasks' keys linked, its documents' links the board's own.
pub fn options(client: &Client, near: Option<String>, cx: &App) -> Options {
    Options {
        resolve_task: Some(resolver(client, near, cx)),
        origin: crate::spaces::viewer::origin_of(&client.server_url()),
        ..Options::default()
    }
}

/// [`options`] of the page's own client (none on a fixture's page, whose keys stay text).
pub fn page_options(cx: &App) -> Options {
    match crate::app::page(cx).and_then(|a| a.read(cx).client.clone()) {
        Some(client) => options(&client, None, cx),
        None => Options::default(),
    }
}

/// `text` as Markdown whose links open as MarkdownView's do ([`open`]).
pub fn view(
    text: impl Into<SharedString>,
    options: Options,
    cx: &mut Context<Markdown>,
) -> Markdown {
    let mut md = Markdown::new(text, options, cx);
    md.on_link(open);
    md
}

/// Opens a link of a Markdown text as MarkdownView's `<a>` does: a task in a dialog over the page (TaskRef.tsx,
/// HA-326), a board document in the board (DocLink.tsx), any other address in a new tab; with a key held (or the middle
/// button) a task or a document in a new tab too.
pub fn open(target: &LinkTarget, window: &mut Window, cx: &mut App) {
    let path = match target {
        LinkTarget::Url(url) => return open_address(url, cx),
        LinkTarget::Doc(doc) => doc.path.clone(),
        LinkTarget::Task(id, _) => huntaway_client::route::href(&Route::Task {
            task_id: id.clone(),
        }),
    };
    if opens_new_tab(window) {
        return open_address(&path, cx);
    }
    match target {
        LinkTarget::Task(id, _) => {
            let Some(app) = crate::app::page(cx) else {
                return;
            };
            app.read(cx).router.open_task_modal(id);
            app.update(cx, |_, cx| cx.notify());
        }
        _ => crate::app::page_navigate(&path, cx),
    }
}

/// Opens `url` in a new tab: one without a scheme (`/t/…`, `#user-content-fn-1`) is of the page's address, which the
/// browser adds itself and the desktop app takes from its server's.
pub fn open_address(url: &str, cx: &mut App) {
    let whole = if cfg!(target_family = "wasm") {
        None
    } else {
        crate::app::page(cx).and_then(|app| {
            let a = app.read(cx);
            let origin = crate::spaces::viewer::origin_of(&a.client.as_ref()?.server_url());
            let at = a
                .router
                .location
                .with(huntaway_client::route::Location::url);
            absolute(url, &origin, &at)
        })
    };
    huntaway_widgets::links::open_url(cx, whole.as_deref().unwrap_or(url));
}

/// `url` as a link at `origin` + `at` opens it, if it isn't a whole one.
fn absolute(url: &str, origin: &str, at: &str) -> Option<String> {
    if url::Url::parse(url).is_ok() {
        return None;
    }
    let base = url::Url::parse(origin).ok()?.join(at).ok()?;
    Some(base.join(url).ok()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn items<T: serde::de::DeserializeOwned>(list: &[Value]) -> Vec<HostItem<T>> {
        list.iter()
            .map(|v| HostItem {
                host_id: "h".into(),
                item: Arc::new(serde_json::from_value(v.clone()).unwrap()),
            })
            .collect()
    }

    /// The first of the demo board's `what`, with `patch` over it.
    fn like(what: &str, patch: Value) -> Value {
        let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
        let mut v = demo["snapshot"][what][0].clone();
        for (k, p) in patch.as_object().unwrap() {
            v[k] = p.clone();
        }
        v
    }

    fn board() -> Board {
        let profile = |id: &str| like("profiles", json!({"id": id, "name": id}));
        let project = |id: &str, profile: &str, key: &str, former: Value| {
            like(
                "projects",
                json!({"id": id, "profile_id": profile, "key": key, "former_keys": former}),
            )
        };
        let task = |id: &str, project: &str, profile: &str, number: i64, kind: &str| {
            like(
                "tasks",
                json!({"id": id, "project_id": project, "profile_id": profile, "number": number, "kind": kind, "title": id}),
            )
        };
        let tasks: Vec<HTask> = items(&[
            task("mine", "ha", "personal", 12, "task"),
            task("theirs", "ha2", "work", 12, "task"),
            task("sd", "sd", "work", 3, "task"),
            task("review", "sd", "work", 4, "review"),
        ]);
        Board {
            profiles: Arc::new(items(&[profile("personal"), profile("work")])),
            projects: Arc::new(items(&[
                project("ha", "personal", "HA", json!(["IA"])),
                project("ha2", "work", "HA", json!([])),
                project("sd", "work", "SD", json!([])),
            ])),
            tasks: Arc::new(tasks.into_iter().map(|t| (t.item.id.clone(), t)).collect()),
            ..Board::default()
        }
    }

    // apps/web/tests/unit/taskRefs.test.ts: "finds the task a key names, beside the open task first, then in the
    // active profile".
    #[test]
    fn finds_the_task_a_key_names() {
        let b = board();
        let id = |key: &str, profile: &str, near: Option<&str>, active: Option<&str>| {
            let near = near.map(|n| b.tasks[n].clone());
            resolve_task_ref(&b, key, profile, near.as_ref(), active)
                .map(|(t, _)| t.item.id.clone())
        };
        let is = |s: &str| Some(s.to_owned());
        // The open task's profile first, then the one the sidebar lists.
        assert_eq!(
            id("HA-12", "", Some("theirs"), Some("personal")),
            is("theirs")
        );
        assert_eq!(id("HA-12", "", Some("mine"), Some("work")), is("mine"));
        assert_eq!(id("HA-12", "", None, Some("work")), is("theirs"));
        // A profile's name picks its task.
        assert_eq!(
            id("HA-12", "work", Some("mine"), Some("personal")),
            is("theirs")
        );
        // A project's former key still names its tasks, and case doesn't matter.
        assert_eq!(id("IA-12", "", None, None), is("mine"));
        assert!(id("ha-12", "", None, None).is_some());
        // A key in another profile only; no such task; a review thread isn't named by a key.
        assert_eq!(id("SD-3", "", Some("mine"), Some("personal")), is("sd"));
        assert_eq!(id("HA-99", "", None, None), None);
        assert_eq!(id("SD-4", "", None, None), None);
        // A word that isn't a profile isn't part of it.
        let qualified = |profile| resolve_task_ref(&b, "SD-3", profile, None, None).unwrap().1;
        assert!(!qualified("fix"));
        assert!(qualified("work"));
    }

    #[test]
    fn a_link_of_the_page_is_at_its_servers_address() {
        let at = |url| absolute(url, "http://127.0.0.1:4000", "/p/1?task=2");
        assert_eq!(at("https://example.com/x"), None);
        assert_eq!(at("/t/9").as_deref(), Some("http://127.0.0.1:4000/t/9"));
        assert_eq!(
            at("#user-content-fn-1").as_deref(),
            Some("http://127.0.0.1:4000/p/1?task=2#user-content-fn-1")
        );
    }
}
