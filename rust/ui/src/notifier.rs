//! Tells the user of task changes on the boards the page shows (layout/notifier.ts, state/notify.ts): system
//! notifications and a sound from one tab of the browser (the one holding the `ia.notifications` Web Lock, else the freshest
//! heartbeat: [`PushHost::leading`]), for live changes only (the client's `on_live_task_change`), never for what a
//! snapshot or a reconnect brings. A task that goes to Needs attention, Ready for merge or Done notifies at once;
//! Ready to review once it has stayed so for [`REVIEW_GRACE`]. Not when it's open in a focused window (this one, or
//! another of the browser's: the focused tab shares its task under `ia.focusedTask`), nor for a move
//! a tab of this browser made itself in the last 15 seconds (`ia.movedHere`, which [`note_move`] writes), nor for a
//! run the user stopped. Clicking one opens its task. The count in the tab's title is the page's (rust/web's
//! `page.rs`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use gpui::{App, Entity};
use huntaway_client::storage::Store;
use huntaway_protocol::contracts::{Resolution, ReviewState, Status, Task, TaskKind};
use serde_json::{Value, json};

use crate::app::AppState;
use crate::push::{self, PageEvent, Permission};
use crate::settings::notifications::{KEY, Prefs, plays_sound, shows_notifications};

/// How long a task that's ready to review has to stay so before it notifies (a review starts a moment after its run
/// ends, and a run can carry on straight away: either would be a false alarm).
pub const REVIEW_GRACE: Duration = Duration::from_millis(5_000);

/// The task open in the focused tab, if one of the browser's tabs on this board is focused: `{tab, task}`.
const FOCUS_KEY: &str = "ia.focusedTask";

/// What a user's own move keeps away, and for how long.
const MOVES_KEY: &str = "ia.movedHere";
const MOVE_MS: i64 = 15_000;

/// What a run the user stopped says: their own doing, so it doesn't notify.
const STOPPED: &str = "Stopped by user";

/// The events, as `ia.notifications` keeps their switches (`events`, in [`crate::settings::notifications::EVENTS`]'s
/// order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Attention,
    Review,
    Merge,
    Done,
}

impl Event {
    fn index(self) -> usize {
        self as usize
    }
    fn status(self) -> Status {
        match self {
            Event::Attention => Status::NeedsAttention,
            Event::Review => Status::InReview,
            Event::Merge => Status::ReadyForMerge,
            Event::Done => Status::Done,
        }
    }
}

fn ready_to_check(t: &Task) -> bool {
    crate::model::ready_to_check(t)
}

/// What a change of a task from `prev` to `next` notifies of (`taskEvent`).
pub fn task_event(prev: &Task, next: &Task) -> Option<Event> {
    if next.kind != TaskKind::Task {
        return None;
    }
    if next.status == Status::NeedsAttention && prev.status != Status::NeedsAttention {
        return (next.attention_reason.as_deref() != Some(STOPPED)).then_some(Event::Attention);
    }
    if ready_to_check(next) && !ready_to_check(prev) {
        return Some(Event::Review);
    }
    if next.status == Status::ReadyForMerge && prev.status != Status::ReadyForMerge {
        return Some(Event::Merge);
    }
    if next.status == Status::Done && prev.status != Status::Done {
        return Some(Event::Done);
    }
    None
}

/// Whether the task is still as `e` said, so its notification still applies (`stillApplies`).
fn still_applies(e: Event, t: &Task) -> bool {
    if e == Event::Review {
        ready_to_check(t)
    } else {
        t.status == e.status()
    }
}

/// A notification's title and text (`notificationText`): the task's key and title, and what happened.
pub fn notification_text(e: Event, t: &Task) -> (String, String) {
    let body = match e {
        Event::Attention => match t.attention_reason.as_deref().filter(|r| !r.is_empty()) {
            Some(r) => format!("Needs attention: {r}"),
            None => "Needs attention".into(),
        },
        Event::Review => {
            if t.review
                .as_ref()
                .is_some_and(|r| r.state == ReviewState::Passed)
            {
                "Ready to review: its review passed".into()
            } else {
                "Ready to review".into()
            }
        }
        Event::Merge => "Ready for merge".into(),
        Event::Done => match t.resolution {
            Some(Resolution::NotDone) => "Closed: not done".into(),
            Some(Resolution::WontFix) => "Closed: won't fix".into(),
            _ => "Done".into(),
        },
    };
    let body = if body.chars().count() > 200 {
        format!("{}…", body.chars().take(199).collect::<String>())
    } else {
        body
    };
    (format!("{} {}", t.key, t.title), body)
}

fn now_ms() -> i64 {
    huntaway_widgets::time::now_ms()
}

/// Notes that this browser moved task `id` on `host` to `status` (`noteMove`): before the request, as the task's event
/// reaches every tab before the answer does. Kept for every tab of the browser.
pub fn note_move(store: &Store, host: &str, id: &str, status: &str) {
    let t = now_ms();
    let mut moves: serde_json::Map<String, Value> = store
        .raw(MOVES_KEY)
        .and_then(|r| serde_json::from_str::<Value>(&r).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    moves.retain(|_, m| m["at"].as_i64().is_some_and(|at| t - at < MOVE_MS));
    moves.insert(format!("{host}:{id}"), json!({"status": status, "at": t}));
    store.set_raw(MOVES_KEY, Some(&Value::Object(moves).to_string()));
}

/// Whether a tab of this browser moved the task to `status` in the last few seconds (`movedHere`).
fn moved_here(store: &Store, host: &str, id: &str, status: Status) -> bool {
    let Some(moves) = store
        .raw(MOVES_KEY)
        .and_then(|r| serde_json::from_str::<Value>(&r).ok())
    else {
        return false;
    };
    let m = &moves[format!("{host}:{id}")];
    m["status"].as_str() == Some(status.as_str())
        && m["at"].as_i64().is_some_and(|at| now_ms() - at < MOVE_MS)
}

/// What a notification shown by this tab said, and what closes it.
struct Shown {
    event: Event,
    close: Rc<dyn Fn()>,
}

#[derive(Default)]
struct State {
    /// By task id.
    shown: HashMap<String, Shown>,
    /// The tasks whose "ready to review" waits out its grace: the wait's generation, which a cancel moves on.
    pending: HashMap<String, u64>,
    next: u64,
}

/// What the browser's tabs share of which task is open in the focused one (`shareFocus`, `openInFocus`).
struct Focus {
    /// This tab, for what tabs share.
    tab: String,
    store: Store,
    router: huntaway_client::route::Router,
}

impl Focus {
    /// What the last focused tab wrote: itself and the task open in it.
    fn read(&self) -> Option<(String, Option<String>)> {
        let v: Value = serde_json::from_str(&self.store.raw(FOCUS_KEY)?).ok()?;
        Some((
            v["tab"].as_str()?.into(),
            v["task"].as_str().map(Into::into),
        ))
    }

    /// Writes this tab's task while it's `focused`, and takes it back once it isn't.
    fn share(&self, focused: bool) {
        let cur = self.read();
        let mine = cur.as_ref().is_some_and(|(tab, _)| *tab == self.tab);
        if focused {
            let task = open_task_id(&self.router);
            if !mine || cur.is_some_and(|(_, t)| t != task) {
                let v = json!({"tab": self.tab, "task": task});
                self.store.set_raw(FOCUS_KEY, Some(&v.to_string()));
            }
        } else if mine {
            self.store.set_raw(FOCUS_KEY, None);
        }
    }

    /// Whether task `id` is open in a focused window: this one (`focused`), or another of the browser's.
    fn open(&self, id: &str, focused: bool) -> bool {
        let task = if focused {
            open_task_id(&self.router)
        } else {
            self.read().and_then(|(_, t)| t)
        };
        task.as_deref() == Some(id)
    }
}

/// Closes task `id`'s notification, once it's been opened (`closeOpened`).
fn close_opened(state: &Rc<RefCell<State>>, id: Option<String>) {
    let shown = id.and_then(|id| state.borrow_mut().shown.remove(&id));
    if let Some(s) = shown {
        (s.close)();
    }
}

/// Starts telling the user, once per page (the web build, once it has the client).
pub fn start(app: &Entity<AppState>, client: &huntaway_client::Client, cx: &mut App) {
    // The client's callback has no `App`: what it sees goes to a task that has.
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<(Option<Arc<Task>>, Arc<Task>)>();
    client.on_live_task_change(move |prev, next| {
        let _ = tx.unbounded_send((prev.cloned(), next.clone()));
    });
    let (clicks, mut clicked) = futures::channel::mpsc::unbounded::<String>();
    let state = Rc::new(RefCell::new(State::default()));
    let focus = {
        let a = app.read(cx);
        Rc::new(Focus {
            tab: huntaway_client::random_bytes(8)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            store: a.store.clone(),
            router: a.router.clone(),
        })
    };
    if let Some(host) = push::host(cx) {
        follow_page(host, focus.clone(), state.clone(), cx);
    }
    let app_c = app.clone();
    cx.spawn(async move |cx| {
        while let Some(id) = clicked.next().await {
            app_c.update(cx, |a, _| a.router.open_task(&id, None, false));
        }
    })
    .detach();
    let app = app.clone();
    cx.spawn(async move |cx| {
        while let Some((prev, next)) = rx.next().await {
            let on = On {
                app: app.clone(),
                state: state.clone(),
                focus: focus.clone(),
                clicks: clicks.clone(),
            };
            cx.update(|cx| changed(&on, prev.as_deref(), &next, cx));
        }
    })
    .detach();
}

/// Which task the focused tab shows, for all of them; a task opened in it has nothing more to tell. And the sound,
/// which a click or a key lets the page play.
fn follow_page(
    host: Rc<dyn push::PushHost>,
    focus: Rc<Focus>,
    state: Rc<RefCell<State>>,
    cx: &mut App,
) {
    let focus_changed = {
        let (host, focus, state) = (host.clone(), focus.clone(), state.clone());
        Rc::new(move || {
            let focused = host.focused();
            focus.share(focused);
            if focused {
                close_opened(&state, open_task_id(&focus.router));
            }
        })
    };
    let (changed, page) = (focus_changed.clone(), host.clone());
    let (focus_c, state_c) = (focus.clone(), state);
    host.on_page_event(Box::new(move |e| match e {
        PageEvent::Focus => changed(),
        PageEvent::Gone => focus_c.share(false),
        PageEvent::Gesture => {
            if plays_sound(&Prefs::parse(focus_c.store.raw(KEY).as_deref()).mode) {
                page.unlock_sound();
            }
        }
        PageEvent::Stored(key) => {
            if key == FOCUS_KEY {
                close_opened(&state_c, focus_c.read().and_then(|(_, task)| task));
            }
        }
    }));
    focus.share(host.focused());
    let mut moves = focus.router.location.changes();
    cx.spawn(async move |_| {
        while moves.next().await.is_some() {
            focus_changed();
        }
    })
    .detach();
}

/// What telling the user of a change takes.
#[derive(Clone)]
struct On {
    app: Entity<AppState>,
    state: Rc<RefCell<State>>,
    focus: Rc<Focus>,
    clicks: futures::channel::mpsc::UnboundedSender<String>,
}

fn changed(on: &On, prev: Option<&Task>, next: &Arc<Task>, cx: &mut App) {
    let state = &on.state;
    // What it said is over: answered, or moved on.
    let over = state
        .borrow()
        .shown
        .get(&next.id)
        .is_some_and(|s| !still_applies(s.event, next));
    if over && let Some(s) = state.borrow_mut().shown.remove(&next.id) {
        (s.close)();
    }
    // A task first seen now (new, or not loaded yet) was in its column before anything here could tell.
    let Some(prev) = prev else { return };
    if !ready_to_check(next) {
        state.borrow_mut().pending.remove(&next.id);
    }
    let Some(e) = task_event(prev, next) else {
        return;
    };
    if e != Event::Review {
        present(on, next, e, cx);
        return;
    }
    if state.borrow().pending.contains_key(&next.id) {
        return;
    }
    let generation = {
        let mut s = state.borrow_mut();
        s.next += 1;
        let g = s.next;
        s.pending.insert(next.id.clone(), g);
        g
    };
    let (on, id) = (on.clone(), next.id.clone());
    let timer = cx.background_executor().timer(REVIEW_GRACE);
    cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| {
            if on.state.borrow().pending.get(&id) != Some(&generation) {
                return;
            }
            on.state.borrow_mut().pending.remove(&id);
            let now = on.app.read(cx).board.tasks.get(&id).map(|t| t.item.clone());
            if let Some(t) = now.filter(|t| ready_to_check(t)) {
                present(&on, &t, Event::Review, cx);
            }
        });
    })
    .detach();
}

/// The task open in this tab: in the side panel, or on its own page.
fn open_task_id(router: &huntaway_client::route::Router) -> Option<String> {
    if let Some(p) = router.panel() {
        return Some(p.task_id);
    }
    match router.route() {
        huntaway_client::route::Route::Task { task_id } => Some(task_id),
        _ => None,
    }
}

fn present(on: &On, t: &Arc<Task>, e: Event, cx: &mut App) {
    let Some(host) = push::host(cx) else { return };
    let state = &on.state;
    let a = on.app.read(cx);
    let prefs = Prefs::parse(a.store.raw(KEY).as_deref());
    if prefs.mode == "off" || !prefs.events[e.index()] || !host.leading() {
        return;
    }
    // Open in a focused window: nothing to tell.
    if on.focus.open(&t.id, host.focused()) {
        return;
    }
    let host_id = a
        .board
        .tasks
        .get(&t.id)
        .map(|i| i.host_id.to_string())
        .unwrap_or_default();
    if moved_here(&a.store, &host_id, &t.id, e.status()) {
        return;
    }
    if plays_sound(&prefs.mode) {
        host.chime(e == Event::Attention);
    }
    if !shows_notifications(&prefs.mode) || host.permission() != Permission::Granted {
        return;
    }
    let (title, body) = notification_text(e, t);
    // A task has one notification at a time: its latest.
    if let Some(s) = state.borrow_mut().shown.remove(&t.id) {
        (s.close)();
    }
    let (clicks, id) = (on.clicks.clone(), t.id.clone());
    if let Some(close) = host.show_task_notification(
        &title,
        &body,
        Box::new(move || {
            let _ = clicks.unbounded_send(id.clone());
        }),
    ) {
        state
            .borrow_mut()
            .shown
            .insert(t.id.clone(), Shown { event: e, close });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(status: &str, more: Value) -> Task {
        let mut v = json!({
            "id": "t1", "profile_id": "p", "project_id": "pr", "kind": "task", "parent_id": null, "task_type": null,
            "labels": [], "group_name": null, "number": 3, "key": "DEM-3", "pen_id": null, "fanout_id": null,
            "created_by": null, "position": 0, "work_dir": null, "title": "A task", "title_pinned": false,
            "description": "", "status": status, "resolution": null, "done_at": null, "attention_reason": null,
            "starred": false, "remind_at": null, "reminder": null, "preview_url": null, "pr_url": null,
            "pr_checks": null, "external_links": [], "todos": [], "tracked": [], "context": null, "document_at": null,
            "cost_usd": 0, "last_activity_at": "2026-01-01T00:00:00.000Z", "created_at": "2026-01-01T00:00:00.000Z",
            "updated_at": "2026-01-01T00:00:00.000Z", "use_worktree": false, "worktree_path": null,
            "worktree_state": "none", "worktree_error": null, "branch": null, "base_branch": null, "start_from": null,
            "merges_into": null, "carries": null, "restack": null, "github_stack": null, "stack_title": null,
            "stack_description": null, "stack_pinned": false, "stack_run": null, "merging": false, "remerge": false,
            "merge_approval": null, "depends_on": [], "waiting": false, "session_id": null, "running": false,
            "run_started_at": null, "steerable": false, "limit_reset_at": null, "agent_wait": null,
            "background_work": null, "servers": [], "queued_message": null, "steering": [], "model": null,
            "effort": null, "permission_mode": null, "claude_config_id": null, "auto_allow": [], "review": null, "summaries": [], "rewind": null
        });
        for (k, val) in more.as_object().cloned().unwrap_or_default() {
            v[k] = val;
        }
        serde_json::from_value(v).unwrap_or_else(|e| panic!("a task: {e}"))
    }

    #[test]
    fn moves_notify_as_notify_ts_says() {
        let todo = task("todo", json!({}));
        let waiting = task("needs_attention", json!({}));
        assert_eq!(task_event(&todo, &waiting), Some(Event::Attention));
        let stopped = task("needs_attention", json!({"attention_reason": STOPPED}));
        assert_eq!(task_event(&todo, &stopped), None);
        assert_eq!(
            task_event(&todo, &task("in_review", json!({}))),
            Some(Event::Review)
        );
        assert_eq!(
            task_event(&todo, &task("in_review", json!({"running": true}))),
            None
        );
        assert_eq!(
            task_event(&todo, &task("done", json!({}))),
            Some(Event::Done)
        );
        assert_eq!(task_event(&waiting, &waiting), None);
        assert_eq!(
            notification_text(Event::Attention, &waiting),
            ("DEM-3 A task".to_string(), "Needs attention".to_string())
        );
        let wont = task("done", json!({"resolution": "wont_fix"}));
        assert_eq!(notification_text(Event::Done, &wont).1, "Closed: won't fix");
    }

    /// A tab of one browser (`store`) at `url`.
    fn tab(name: &str, store: &Store, url: &str) -> Focus {
        Focus {
            tab: name.into(),
            store: store.clone(),
            router: huntaway_client::route::Router::new(Rc::new(
                huntaway_client::route::MemoryHistory::new(url),
            )),
        }
    }

    #[test]
    fn the_focused_tab_shares_the_task_it_shows() {
        let store = Store::memory();
        let one = tab("one", &store, "/p/x?task=t1");
        let other = tab("two", &store, "/p/x");
        one.share(true);
        assert_eq!(
            store.raw(FOCUS_KEY).as_deref(),
            Some(r#"{"tab":"one","task":"t1"}"#)
        );
        assert!(
            other.open("t1", false),
            "open in the browser's other, focused tab"
        );
        assert!(!other.open("t2", false));
        assert!(!other.open("t1", true), "the focused tab shows no task");
        // The other tab gets the focus, then this one hears it lost it: what the other wrote stays.
        other.share(true);
        one.share(false);
        assert_eq!(
            store.raw(FOCUS_KEY).as_deref(),
            Some(r#"{"tab":"two","task":null}"#)
        );
        assert!(!one.open("t1", false));
        // Nobody is focused once it goes.
        other.share(false);
        assert_eq!(store.raw(FOCUS_KEY), None);
        // A task's own page counts as open too.
        let page = tab("three", &store, "/t/t9");
        page.share(true);
        assert!(one.open("t9", false));
    }
}
