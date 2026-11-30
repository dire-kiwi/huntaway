//! The reducer the server and the clients fold a thread's events with (packages/contracts/src/thread/reducer.ts).

use indexmap::IndexMap;
use serde_json::Value;

use super::{
    AnyThreadEvent, Delta, DeltaKind, Item, Preview, Snapshot, Thread, ThreadEvent, ThreadMessage,
    ThreadRequest, utf16_from, utf16_len,
};

/// A thread's state before any of its events.
pub fn initial_state(thread: Thread) -> Snapshot {
    Snapshot {
        thread,
        items: vec![],
        requests: vec![],
        seq: 0,
        start: None,
        context: None,
    }
}

/// Applies `event` to `state`; whether the state changed. Events for another thread, and saved events the state
/// already has (seq at or below `state.seq`, e.g. replayed after a reconnect), change nothing. An event of a newer
/// host's type only moves `seq` on.
pub fn apply_event(state: &mut Snapshot, event: &AnyThreadEvent) -> bool {
    if event.thread_id() != state.thread.id {
        return false;
    }
    let event = match event {
        AnyThreadEvent::Unknown(e) => {
            if e.seq <= state.seq {
                return false;
            }
            state.seq = e.seq;
            return true;
        }
        AnyThreadEvent::Known(e) => e,
    };
    if let ThreadEvent::Delta(d) = event {
        return apply_delta(state, d);
    }
    if event.seq() <= state.seq {
        return false;
    }
    apply_saved(state, event);
    state.seq = event.seq();
    true
}

/// Applies each of `events` in turn; whether any changed the state.
pub fn apply_events<'a>(
    state: &mut Snapshot,
    events: impl IntoIterator<Item = &'a AnyThreadEvent>,
) -> bool {
    let mut changed = false;
    for event in events {
        changed |= apply_event(state, event);
    }
    changed
}

/// The requests that are open: those not resolved yet.
pub fn open_requests(requests: &[ThreadRequest]) -> Vec<&ThreadRequest> {
    requests
        .iter()
        .filter(|r| r.resolution().is_none())
        .collect()
}

/// Whether `event` shows that saved events before it were missed: it is saved, and its seq is more than one past the
/// state's. A client that sees one takes a fresh window rather than apply it.
pub fn is_gap(state: &Snapshot, event: &AnyThreadEvent) -> bool {
    event.kind() != "delta" && event.thread_id() == state.thread.id && event.seq() > state.seq + 1
}

/// `item` with `patch`'s fields set and those set to null removed (`id` and `type` stay); `None` when that changes
/// nothing. A field is changed when its value differs (JavaScript compares objects by identity, so there a patch
/// that sets an equal object counts as a change). A patch that leaves something that isn't an item (a field of the
/// wrong type) is not applied.
pub fn patched(item: &Item, patch: &IndexMap<String, Value>) -> Option<Item> {
    let Ok(Value::Object(mut fields)) = serde_json::to_value(item) else {
        return None;
    };
    let mut changed = false;
    for (k, v) in patch {
        if k == "id" || k == "type" {
            continue;
        }
        if v.is_null() {
            changed |= fields.shift_remove(k).is_some();
        } else if fields.get(k) != Some(v) {
            fields.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    if !changed {
        return None;
    }
    serde_json::from_value(Value::Object(fields)).ok()
}

/// The preview after `message`: a snapshot's own; a preview's text put at its offset (what the preview has from there
/// already is skipped, and a thread opened mid-reply shows the rest as it comes); a new reply for a preview with another
/// id; none once an item is added to the main conversation (the reply was saved, or the conversation moved on).
pub fn preview_after(preview: Option<Preview>, message: &ThreadMessage) -> Option<Preview> {
    match message {
        ThreadMessage::ThreadSnapshot(s) => s.preview.clone(),
        ThreadMessage::ThreadPreview(p) => {
            if p.text.is_empty() {
                return preview;
            }
            let current = match preview {
                Some(c) if c.item_id == p.item_id => c,
                _ => Preview {
                    item_id: p.item_id.clone(),
                    text: String::new(),
                },
            };
            let have = utf16_len(&current.text) as i64 - p.offset;
            if have >= utf16_len(&p.text) as i64 {
                return Some(current);
            }
            let rest = if have > 0 {
                utf16_from(&p.text, have as usize)
            } else {
                &p.text
            };
            Some(Preview {
                text: current.text + rest,
                item_id: current.item_id,
            })
        }
        ThreadMessage::ThreadEvent(ThreadEvent::ItemAdded(e)) if e.item.parent_id().is_none() => {
            None
        }
        _ => preview,
    }
}

/// A delta from before the last saved event the state has is already in it. Its text goes at `offset`: what the item
/// already has from there (a snapshot taken after the delta was sent) is skipped, and the rest appended. An offset past
/// the end of the text means deltas were missed: it is skipped, and the item's final text puts it right.
fn apply_delta(state: &mut Snapshot, event: &Delta) -> bool {
    if event.seq < state.seq || event.text.is_empty() {
        return false;
    }
    let Some(item) = state
        .items
        .iter_mut()
        .rev()
        .find(|i| i.id() == event.item_id)
    else {
        return false;
    };
    let text = match (item, event.kind) {
        (Item::AssistantMessage(m), DeltaKind::Text) => &mut m.text,
        (Item::Reasoning(r), DeltaKind::Reasoning) => &mut r.text,
        _ => return false,
    };
    let have = utf16_len(text) as i64 - event.offset;
    if have < 0 || have >= utf16_len(&event.text) as i64 {
        return false;
    }
    text.push_str(utf16_from(&event.text, have as usize));
    true
}

fn apply_saved(state: &mut Snapshot, event: &ThreadEvent) {
    match event {
        ThreadEvent::ItemAdded(e) => match last_index(&state.items, e.item.id(), Item::id) {
            Some(at) => state.items[at] = e.item.clone(),
            None => state.items.push(e.item.clone()),
        },
        ThreadEvent::ItemUpdated(e) => {
            if let Some(at) = last_index(&state.items, &e.item_id, Item::id)
                && let Some(next) = patched(&state.items[at], &e.patch)
            {
                state.items[at] = next;
            }
        }
        ThreadEvent::RequestOpened(e) => {
            match last_index(&state.requests, e.request.id(), ThreadRequest::id) {
                Some(at) => state.requests[at] = e.request.clone(),
                None => state.requests.push(e.request.clone()),
            }
        }
        ThreadEvent::RequestResolved(e) => {
            if let Some(at) = last_index(&state.requests, &e.request_id, ThreadRequest::id) {
                state.requests[at].set_resolution(Some(e.resolution.clone()));
            }
        }
        ThreadEvent::Delta(_) => {}
    }
}

/// Updates are nearly always to recent items and requests, so it looks from the end.
fn last_index<T>(list: &[T], id: &str, id_of: fn(&T) -> &str) -> Option<usize> {
    list.iter().rposition(|x| id_of(x) == id)
}
