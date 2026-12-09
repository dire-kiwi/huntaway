//! A task's thread as a UI shows it (packages/client/src/thread/thread.ts): a window of its last items from
//! `threads.watch`, folded with the contract's reducer, and older pages put in front of it with `threads.page`. A
//! dropped connection subscribes again from the last event it had (`since`); the server replays what was missed or
//! sends a fresh window. The reply being written (`preview`) is kept apart, so a token changes only what shows it.
//!
//! The reducer (`applyEvent`, `previewAfter`, `withPage` of packages/contracts/src/thread) is ported here over JSON
//! items. To move: into huntaway-protocol, over its typed items, once R1.2 has them.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use serde_json::{Map, Value, json};

use crate::board::watch::{FIRST_BACKOFF, MOST_BACKOFF};
use crate::observable::Observable;
use crate::runtime::{TaskGuard, spawn};
use crate::session::Session;
use crate::wire::CallError;

/// How many items a thread's first window has, and each older page.
pub const WINDOW_ITEMS: i64 = 300;
pub const PAGE_ITEMS: i64 = 200;

/// The events of the thread protocol this build knows.
const KNOWN: [&str; 5] = [
    "item.added",
    "item.updated",
    "request.opened",
    "request.resolved",
    "delta",
];

/// A window of a thread: its last items (with the context items they need from before), its requests, the number of the
/// last event in it, and where it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadWindow {
    pub thread: Arc<Value>,
    pub items: Arc<Vec<Arc<Value>>>,
    pub requests: Arc<Vec<Arc<Value>>>,
    pub seq: i64,
    pub start: Option<i64>,
    pub context: Option<Vec<i64>>,
}

/// The reply being written: its item and its text so far.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub item_id: String,
    pub text: String,
}

/// What a thread view has (what itemThreads.ts's `ItemThread` was).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadView {
    /// The window, with the older pages loaded into it; None until the first snapshot.
    pub snap: Option<ThreadWindow>,
    /// An older page is loading.
    pub loading: bool,
    /// Why the thread can't be shown, or None.
    pub failed: Option<String>,
    /// How many events of a type this build doesn't know have come.
    pub unknown: u32,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn arcs(v: Option<&Value>) -> Arc<Vec<Arc<Value>>> {
    Arc::new(
        v.and_then(Value::as_array)
            .map(|a| a.iter().cloned().map(Arc::new).collect())
            .unwrap_or_default(),
    )
}

impl ThreadWindow {
    /// A snapshot message's window, without the stream's own fields.
    pub fn from_snapshot(m: &Value) -> ThreadWindow {
        ThreadWindow {
            thread: Arc::new(m.get("thread").cloned().unwrap_or(Value::Null)),
            items: arcs(m.get("items")),
            requests: arcs(m.get("requests")),
            seq: m.get("seq").and_then(Value::as_i64).unwrap_or(0),
            start: m.get("start").and_then(Value::as_i64),
            context: m
                .get("context")
                .and_then(Value::as_array)
                .map(|c| c.iter().filter_map(Value::as_i64).collect()),
        }
    }

    fn thread_id(&self) -> &str {
        s(&self.thread, "id").unwrap_or("")
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s` from UTF-16 unit `from` (JavaScript's `slice`).
fn utf16_from(s: &str, from: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&units[from.min(units.len())..])
}

fn index_of(list: &[Arc<Value>], id: &str) -> Option<usize> {
    list.iter().rposition(|x| s(x, "id") == Some(id))
}

fn replaced(list: &Arc<Vec<Arc<Value>>>, at: usize, v: Arc<Value>) -> Arc<Vec<Arc<Value>>> {
    let mut l = (**list).clone();
    l[at] = v;
    Arc::new(l)
}

fn pushed(list: &Arc<Vec<Arc<Value>>>, v: Arc<Value>) -> Arc<Vec<Arc<Value>>> {
    let mut l = (**list).clone();
    l.push(v);
    Arc::new(l)
}

/// The item with `patch`'s fields set, and those set to null removed (`id` and `type` stay); None if that changes
/// nothing.
pub fn patched(item: &Value, patch: &Map<String, Value>) -> Option<Value> {
    let obj = item.as_object()?;
    let changes: Vec<(&String, &Value)> = patch
        .iter()
        .filter(|(k, v)| {
            *k != "id"
                && *k != "type"
                && if v.is_null() {
                    obj.contains_key(*k)
                } else {
                    obj.get(*k) != Some(*v)
                }
        })
        .collect();
    if changes.is_empty() {
        return None;
    }
    let mut next = obj.clone();
    for (k, v) in changes {
        if v.is_null() {
            next.shift_remove(k);
        } else {
            next.insert(k.clone(), v.clone());
        }
    }
    Some(Value::Object(next))
}

fn with_item(
    state: &ThreadWindow,
    id: &str,
    change: impl FnOnce(&Value) -> Option<Value>,
) -> Option<ThreadWindow> {
    let at = index_of(&state.items, id)?;
    let next = change(&state.items[at])?;
    Some(ThreadWindow {
        items: replaced(&state.items, at, Arc::new(next)),
        ..state.clone()
    })
}

/// The state after `event`, or None when it changes nothing (another thread's, or one it has already).
pub fn apply_event(state: &ThreadWindow, event: &Value) -> Option<ThreadWindow> {
    if s(event, "thread_id") != Some(state.thread_id()) {
        return None;
    }
    let kind = s(event, "type").unwrap_or("");
    let seq = event.get("seq").and_then(Value::as_i64).unwrap_or(0);
    if !KNOWN.contains(&kind) {
        // A newer host's event type: there is nothing to do with it but count it.
        return (seq > state.seq).then(|| ThreadWindow {
            seq,
            ..state.clone()
        });
    }
    if kind == "delta" {
        return apply_delta(state, event, seq);
    }
    if seq <= state.seq {
        return None;
    }
    let mut next = apply_saved(state, kind, event).unwrap_or_else(|| state.clone());
    next.seq = seq;
    Some(next)
}

/// A delta from before the last saved event the state has is already in it; its text goes at `offset`.
fn apply_delta(state: &ThreadWindow, event: &Value, seq: i64) -> Option<ThreadWindow> {
    let text = s(event, "text").unwrap_or("");
    if seq < state.seq || text.is_empty() {
        return None;
    }
    let offset = event.get("offset").and_then(Value::as_i64).unwrap_or(0);
    let text_kind = s(event, "kind") == Some("text");
    with_item(state, s(event, "item_id")?, |item| {
        let ty = s(item, "type")?;
        if ty != "assistant_message" && ty != "reasoning" {
            return None;
        }
        if (ty == "assistant_message") != text_kind {
            return None;
        }
        let have_text = s(item, "text").unwrap_or("");
        let have = utf16_len(have_text) as i64 - offset;
        if have < 0 || have >= utf16_len(text) as i64 {
            return None;
        }
        let mut next = item.clone();
        next["text"] = Value::String(format!("{have_text}{}", utf16_from(text, have as usize)));
        Some(next)
    })
}

fn apply_saved(state: &ThreadWindow, kind: &str, event: &Value) -> Option<ThreadWindow> {
    match kind {
        "item.added" => {
            let item = Arc::new(event.get("item")?.clone());
            let items = match index_of(&state.items, s(&item, "id")?) {
                Some(at) => replaced(&state.items, at, item),
                None => pushed(&state.items, item),
            };
            Some(ThreadWindow {
                items,
                ..state.clone()
            })
        }
        "item.updated" => {
            let patch = event.get("patch")?.as_object()?;
            with_item(state, s(event, "item_id")?, |item| patched(item, patch))
        }
        "request.opened" => {
            let request = Arc::new(event.get("request")?.clone());
            let requests = match index_of(&state.requests, s(&request, "id")?) {
                Some(at) => replaced(&state.requests, at, request),
                None => pushed(&state.requests, request),
            };
            Some(ThreadWindow {
                requests,
                ..state.clone()
            })
        }
        _ => {
            let at = index_of(&state.requests, s(event, "request_id")?)?;
            let mut request = (*state.requests[at]).clone();
            request["resolution"] = event.get("resolution").cloned().unwrap_or(Value::Null);
            Some(ThreadWindow {
                requests: replaced(&state.requests, at, Arc::new(request)),
                ..state.clone()
            })
        }
    }
}

fn is_snapshot(m: &Value) -> bool {
    s(m, "type") == Some("snapshot") && m.get("items").is_some()
}

fn is_preview(m: &Value) -> bool {
    s(m, "type") == Some("preview") && m.get("offset").is_some()
}

/// The preview after `message`: a snapshot's own; a preview's text put at its offset; none once an item is added to
/// the main conversation.
pub fn preview_after(preview: Option<&Preview>, message: &Value) -> Option<Preview> {
    if is_snapshot(message) {
        let p = message.get("preview")?;
        return Some(Preview {
            item_id: s(p, "item_id")?.to_owned(),
            text: s(p, "text").unwrap_or("").to_owned(),
        });
    }
    if is_preview(message) {
        let text = s(message, "text").unwrap_or("");
        let item_id = s(message, "item_id").unwrap_or("");
        if text.is_empty() {
            return preview.cloned();
        }
        let current = match preview {
            Some(p) if p.item_id == item_id => p.clone(),
            _ => Preview {
                item_id: item_id.to_owned(),
                text: String::new(),
            },
        };
        let offset = message.get("offset").and_then(Value::as_i64).unwrap_or(0);
        let have = utf16_len(&current.text) as i64 - offset;
        if have >= utf16_len(text) as i64 {
            return Some(current);
        }
        let rest = if have > 0 {
            utf16_from(text, have as usize)
        } else {
            text.to_owned()
        };
        return Some(Preview {
            item_id: current.item_id.clone(),
            text: current.text + &rest,
        });
    }
    if s(message, "type") == Some("item.added")
        && message
            .get("item")
            .is_some_and(|i| i.get("parent_id").is_none_or(Value::is_null))
    {
        return None;
    }
    preview.cloned()
}

/// A view after one message of `threads.watch` (pure): a snapshot replaces the window; an event is folded in, one of a
/// type this build doesn't know counted. Previews don't change the view.
pub fn apply_thread_message(view: &ThreadView, message: &Value) -> Option<ThreadView> {
    if is_snapshot(message) {
        return Some(ThreadView {
            snap: Some(ThreadWindow::from_snapshot(message)),
            failed: None,
            ..view.clone()
        });
    }
    if is_preview(message) {
        return None;
    }
    let known = s(message, "type").is_some_and(|t| KNOWN.contains(&t));
    let unknown = view.unknown + u32::from(!known);
    let snap = view.snap.as_ref().and_then(|w| apply_event(w, message));
    if snap.is_none() && unknown == view.unknown {
        return None;
    }
    Some(ThreadView {
        snap: snap.or_else(|| view.snap.clone()),
        unknown,
        ..view.clone()
    })
}

/// The window with `page` (the items before its start) put in front of it (pure; `withPage` and `withOlderPage`).
/// What the window has already stays as the events have left it: the page's copies are older.
pub fn with_older_page(state: &ThreadWindow, page: &Value) -> ThreadWindow {
    let before = state.start.unwrap_or(0);
    let own = state.context.clone().unwrap_or_default();
    let theirs: Vec<i64> = page
        .get("context")
        .and_then(Value::as_array)
        .map(|c| c.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let known_items: std::collections::HashMap<&str, &Arc<Value>> = state
        .items
        .iter()
        .filter_map(|i| Some((s(i, "id")?, i)))
        .collect();
    let known_requests: std::collections::HashMap<&str, &Arc<Value>> = state
        .requests
        .iter()
        .filter_map(|r| Some((s(r, "id")?, r)))
        .collect();
    let page_items: Vec<Arc<Value>> = page
        .get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|i| match s(i, "id").and_then(|id| known_items.get(id)) {
                    Some(k) => (*k).clone(),
                    None => Arc::new(i.clone()),
                })
                .collect()
        })
        .unwrap_or_default();
    let page_requests: Vec<Arc<Value>> = page
        .get("requests")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| match s(r, "id").and_then(|id| known_requests.get(id)) {
                    Some(k) => (*k).clone(),
                    None => Arc::new(r.clone()),
                })
                .collect()
        })
        .unwrap_or_default();
    let page_start = page.get("start").and_then(Value::as_i64).unwrap_or(0);
    let body = &page_items[theirs.len().min(page_items.len())..];
    if s(page, "thread_id") != Some(state.thread_id())
        || before == 0
        || page_start + body.len() as i64 != before
        || page_start >= before
    {
        return state.clone();
    }
    let fresh: std::collections::HashSet<&str> = body.iter().filter_map(|i| s(i, "id")).collect();
    let mut ctx: std::collections::BTreeMap<i64, Arc<Value>> = Default::default();
    let mut keep = |list: &[Arc<Value>], positions: &[i64]| {
        for (i, index) in positions.iter().enumerate() {
            if let Some(item) = list.get(i)
                && *index < page_start
                && !s(item, "id").is_some_and(|id| fresh.contains(id))
            {
                ctx.insert(*index, item.clone());
            }
        }
    };
    keep(&state.items, &own);
    keep(&page_items, &theirs);
    let kept = state.items[own.len().min(state.items.len())..]
        .iter()
        .filter(|i| !s(i, "id").is_some_and(|id| fresh.contains(id)))
        .cloned();
    let by_id: std::collections::HashMap<&str, &Arc<Value>> = page_requests
        .iter()
        .filter_map(|r| Some((s(r, "id")?, r)))
        .collect();
    let requests: Vec<Arc<Value>> = page_requests
        .iter()
        .filter(|r| !state.requests.iter().any(|x| s(x, "id") == s(r, "id")))
        .cloned()
        .chain(
            state
                .requests
                .iter()
                .map(|r| match s(r, "id").and_then(|id| by_id.get(id)) {
                    Some(p) => (*p).clone(),
                    None => r.clone(),
                }),
        )
        .collect();
    let context: Vec<i64> = ctx.keys().copied().collect();
    let items: Vec<Arc<Value>> = ctx
        .values()
        .cloned()
        .chain(body.iter().cloned())
        .chain(kept)
        .collect();
    ThreadWindow {
        thread: state.thread.clone(),
        items: Arc::new(items),
        requests: Arc::new(requests),
        seq: state.seq,
        start: (page_start > 0).then_some(page_start),
        context: (page_start > 0 && !context.is_empty()).then_some(context),
    }
}

/// A task's thread, followed live while this is held.
pub struct Thread {
    pub view: Observable<ThreadView>,
    pub preview: Observable<Option<Preview>>,
    session: RefCell<Session>,
    task_id: String,
    watch: RefCell<Option<TaskGuard>>,
}

impl Thread {
    /// Subscribes to `task_id`'s thread on `session`.
    pub fn open(session: Session, task_id: &str) -> Rc<Thread> {
        let view = Observable::new(ThreadView::default());
        let preview = Observable::new(None);
        let watch = RefCell::new(Some(watching(&session, task_id, &view, &preview)));
        Rc::new(Thread {
            view,
            preview,
            session: RefCell::new(session),
            task_id: task_id.to_owned(),
            watch,
        })
    }

    /// Subscribes again from scratch (`reloadThread`: a failed one, when asked to try again).
    pub fn reload(&self) {
        // The old one first, so nothing it still hears lands in the new view.
        self.watch.take();
        self.preview.set_if_changed(None);
        self.view.set(ThreadView::default());
        self.start();
    }

    /// Its host's session was made again: goes on from the last event it had on `session`.
    pub fn follow(&self, session: &Session) {
        if self.session.borrow().is(session) {
            return;
        }
        self.watch.take();
        *self.session.borrow_mut() = session.clone();
        self.view.update(|v| v.failed.take().is_some());
        self.start();
    }

    fn start(&self) {
        let guard = watching(
            &self.session.borrow(),
            &self.task_id,
            &self.view,
            &self.preview,
        );
        *self.watch.borrow_mut() = Some(guard);
    }

    /// Loads the page before the window's start (`threads.page`) and puts it in front; nothing while one loads or when
    /// there is none before.
    pub async fn older(&self) -> Result<(), CallError> {
        let before = RefCell::new(None);
        self.view
            .update(|v| match v.snap.as_ref().and_then(|s| s.start) {
                Some(start) if start > 0 && !v.loading => {
                    *before.borrow_mut() = Some(start);
                    v.loading = true;
                    true
                }
                _ => false,
            });
        let Some(before) = before.into_inner() else {
            return Ok(());
        };
        let call = self.session.borrow().call(
            "threads.page",
            json!({"task_id": self.task_id, "before": before, "limit": PAGE_ITEMS}),
        );
        let page = call.await;
        self.view.update(|v| {
            v.loading = false;
            if let (Ok(page), Some(snap)) = (&page, &v.snap) {
                v.snap = Some(with_older_page(snap, page));
            }
            true
        });
        page.map(|_| ())
    }
}

/// [`watch_thread`], going until the guard is dropped.
fn watching(
    session: &Session,
    task_id: &str,
    view: &Observable<ThreadView>,
    preview: &Observable<Option<Preview>>,
) -> TaskGuard {
    spawn(
        &**session.runtime(),
        watch_thread(
            session.clone(),
            task_id.to_owned(),
            view.clone(),
            preview.clone(),
        ),
    )
}

async fn watch_thread(
    session: Session,
    task_id: String,
    view: Observable<ThreadView>,
    preview: Observable<Option<Preview>>,
) {
    let rt = session.runtime().clone();
    let mut backoff = FIRST_BACKOFF;
    loop {
        let since = view.with(|v| v.snap.as_ref().map(|s| s.seq));
        let mut payload = json!({"task_id": task_id, "limit": WINDOW_ITEMS});
        if let Some(seq) = since {
            payload["since"] = json!(seq);
        }
        let mut heard = false;
        let mut stream = session.stream("threads.watch", payload);
        let failed = loop {
            match stream.next().await {
                None => break None,
                Some(Err(e)) => break Some(e),
                Some(Ok(message)) => {
                    heard = true;
                    let next = view.with(|v| apply_thread_message(v, &message));
                    if let Some(next) = next {
                        view.set(next);
                    }
                    let p = preview.with(|p| preview_after(p.as_ref(), &message));
                    preview.set_if_changed(p);
                }
            }
        };
        drop(stream);
        if let Some(e) = &failed {
            let last = if e.is_tagged("NotFound") {
                Some("This task isn't on its host any more.")
            } else if e.is_tagged("Unauthorized") || e.is_tagged("Forbidden") {
                Some("This board's token can't read the thread.")
            } else {
                None
            };
            if let Some(why) = last {
                view.update(|v| {
                    v.failed = Some(why.into());
                    true
                });
                return;
            }
        }
        // Again once connected; not at once when nothing came, so a host that keeps ending it is not asked in a loop. One
        // answered with an error (a snapshot this end can't read, a defect) waits longer each time, to 30 s as the
        // board's. A drop is no such answer: resuming a thread that missed nothing brings no message however long it
        // was open.
        session.wait_connected().await;
        let refused = matches!(
            failed,
            Some(CallError::Failed(_) | CallError::Died(_) | CallError::Decode(_))
        );
        if heard || !refused {
            backoff = FIRST_BACKOFF;
        }
        if !heard {
            rt.sleep(backoff).await;
            if refused {
                backoff = (backoff * 2).min(MOST_BACKOFF);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // The cases of packages/client/test/thread.test.ts that are the reducer's and the window's.
    use super::*;
    use crate::session::{Endpoint, SessionOptions};
    use crate::testing::{FakeHost, TestRuntime};

    /// `task-1`'s thread, watched on `a` from a window it has.
    fn watched(rt: &Rc<TestRuntime>, a: &FakeHost) -> (Session, Observable<ThreadView>, TaskGuard) {
        let session = Session::new(
            rt.clone(),
            Rc::new(a.clone()),
            Endpoint::Url("ws://host-a/api/rpc".into()),
            SessionOptions::new(Some("t".into())),
        );
        let view = Observable::new(ThreadView {
            snap: Some(ThreadWindow::from_snapshot(&snapshot(
                json!([msg("i1", "Hi")]),
                3,
            ))),
            ..ThreadView::default()
        });
        let guard = watching(&session, "task-1", &view, &Observable::new(None));
        rt.run();
        (session, view, guard)
    }

    fn subscriptions(a: &FakeHost) -> usize {
        a.calls()
            .iter()
            .filter(|(m, _)| m == "threads.watch")
            .count()
    }

    #[test]
    fn a_quiet_thread_subscribes_again_as_soon_each_time_it_drops() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        // Nothing missed: the host sends nothing.
        a.on("threads.watch", |_| Box::pin(futures::future::pending()));
        let (_s, _view, _g) = watched(&rt, &a);
        assert_eq!(subscriptions(&a), 1);
        for n in 2..=9 {
            rt.advance(3_600_000);
            a.drop_connection();
            rt.run();
            a.reconnect();
            // The session's own reconnect delay (0.5 s), then 1 s.
            rt.advance(1500);
            assert_eq!(subscriptions(&a), n);
            assert_eq!(a.calls().last().unwrap().1["since"], 3);
        }
    }

    #[test]
    fn subscribes_again_later_and_later_while_the_thread_cant_be_read() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.answer("threads.watch", |_| {
            Err(json!({"__die": "the thread couldn't be read"}))
        });
        let (_s, _view, _g) = watched(&rt, &a);
        for wait in [1000, 2000, 4000, 8000, 16000, 30000, 30000] {
            let before = subscriptions(&a);
            rt.advance(wait - 500);
            assert_eq!(subscriptions(&a), before, "not before {wait} ms");
            rt.advance(500);
            assert_eq!(subscriptions(&a), before + 1, "after {wait} ms");
        }
        // A drop starts the waits again.
        a.on("threads.watch", |_| Box::pin(futures::future::pending()));
        rt.advance(30000);
        let before = subscriptions(&a);
        a.drop_connection();
        rt.run();
        a.reconnect();
        rt.advance(1500);
        assert_eq!(subscriptions(&a), before + 1);
    }

    fn thread() -> Value {
        json!({"id": "th-1", "task_id": "task-1"})
    }

    fn snapshot(items: Value, seq: i64) -> Value {
        json!({"type": "snapshot", "thread": thread(), "items": items, "requests": [], "seq": seq, "preview": null})
    }

    fn msg(id: &str, text: &str) -> Value {
        json!({"id": id, "type": "assistant_message", "text": text})
    }

    #[test]
    fn folds_events_into_the_window_and_counts_what_it_doesnt_know() {
        let v = apply_thread_message(
            &ThreadView::default(),
            &snapshot(json!([msg("i1", "Hel")]), 3),
        )
        .unwrap();
        // A delta at the item's end, one that repeats what it has, an item added, and one updated.
        let v = apply_thread_message(&v, &json!({"type": "delta", "thread_id": "th-1", "seq": 3, "item_id": "i1", "kind": "text", "offset": 3, "text": "lo"})).unwrap();
        assert_eq!(v.snap.as_ref().unwrap().items[0]["text"], "Hello");
        assert!(apply_thread_message(&v, &json!({"type": "delta", "thread_id": "th-1", "seq": 3, "item_id": "i1", "kind": "text", "offset": 0, "text": "He"})).is_none());
        let v = apply_thread_message(&v, &json!({"type": "item.added", "thread_id": "th-1", "seq": 4, "item": msg("i2", "Next")})).unwrap();
        let v = apply_thread_message(&v, &json!({"type": "item.updated", "thread_id": "th-1", "seq": 5, "item_id": "i2", "patch": {"text": "Changed"}})).unwrap();
        let snap = v.snap.as_ref().unwrap();
        assert_eq!((snap.items.len(), snap.seq), (2, 5));
        assert_eq!(snap.items[1]["text"], "Changed");
        // Saved events it has already change nothing; a newer host's type is counted.
        assert!(apply_thread_message(&v, &json!({"type": "item.added", "thread_id": "th-1", "seq": 5, "item": msg("i3", "Old")})).is_none());
        let v = apply_thread_message(
            &v,
            &json!({"type": "something_newer", "thread_id": "th-1", "seq": 6}),
        )
        .unwrap();
        assert_eq!((v.unknown, v.snap.as_ref().unwrap().seq), (1, 6));
        // Another thread's event changes nothing.
        assert!(
            apply_thread_message(
                &v,
                &json!({"type": "item.added", "thread_id": "th-2", "seq": 9, "item": msg("x", "x")})
            )
            .is_none()
        );
    }

    #[test]
    fn opens_and_resolves_requests_and_removes_patched_nulls() {
        let v = apply_thread_message(
            &ThreadView::default(),
            &snapshot(
                json!([{"id": "i1", "type": "tool_call", "status": "running", "extra": 1}]),
                1,
            ),
        )
        .unwrap();
        let v = apply_thread_message(&v, &json!({"type": "request.opened", "thread_id": "th-1", "seq": 2, "request": {"id": "r1", "kind": "permission"}})).unwrap();
        let v = apply_thread_message(&v, &json!({"type": "request.resolved", "thread_id": "th-1", "seq": 3, "request_id": "r1", "resolution": {"decision": "allow"}})).unwrap();
        let v = apply_thread_message(&v, &json!({"type": "item.updated", "thread_id": "th-1", "seq": 4, "item_id": "i1", "patch": {"extra": null, "status": "done"}})).unwrap();
        let snap = v.snap.unwrap();
        assert_eq!(snap.requests[0]["resolution"]["decision"], "allow");
        assert_eq!(
            *snap.items[0],
            json!({"id": "i1", "type": "tool_call", "status": "done"})
        );
    }

    #[test]
    fn follows_the_reply_being_written() {
        let p = preview_after(
            None,
            &json!({"type": "preview", "item_id": "i9", "offset": 0, "text": "Hi"}),
        );
        assert_eq!(
            p,
            Some(Preview {
                item_id: "i9".into(),
                text: "Hi".into()
            })
        );
        // What it has from the offset is skipped; the rest is put on.
        let p = preview_after(
            p.as_ref(),
            &json!({"type": "preview", "item_id": "i9", "offset": 1, "text": "i there"}),
        );
        assert_eq!(p.as_ref().unwrap().text, "Hi there");
        // Saved, it goes.
        assert_eq!(
            preview_after(
                p.as_ref(),
                &json!({"type": "item.added", "thread_id": "th-1", "seq": 9, "item": msg("i9", "Hi there")})
            ),
            None
        );
    }

    #[test]
    fn puts_an_older_page_in_front_of_the_window() {
        let mut window = ThreadWindow::from_snapshot(&snapshot(
            json!([msg("i3", "three"), msg("i4", "four")]),
            4,
        ));
        window.start = Some(2);
        let page = json!({"thread_id": "th-1", "items": [msg("i1", "one"), msg("i2", "two")], "requests": [], "start": 0, "context": [], "seq": 4});
        let w = with_older_page(&window, &page);
        assert_eq!(
            w.items
                .iter()
                .map(|i| i["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["i1", "i2", "i3", "i4"]
        );
        assert_eq!(w.start, None);
        // A page that doesn't end at the window's start changes nothing.
        let gap = json!({"thread_id": "th-1", "items": [msg("i1", "one")], "requests": [], "start": 0, "context": [], "seq": 4});
        assert_eq!(with_older_page(&window, &gap), window);
    }
}
