//! The cases of packages/contracts/test/thread/{reducer,window,protocol}.test.ts. Where the TypeScript checks that a
//! function returned the very object it was given (`toBe`), these check that `apply_event` says it changed nothing and
//! the state is equal to what it was; the identity of untouched items is not a Rust notion and isn't checked.

use serde_json::{Value, json};

use super::*;

fn item(v: Value) -> Item {
    serde_json::from_value(v).unwrap()
}

fn ev(v: Value) -> AnyThreadEvent {
    serde_json::from_value(v).unwrap()
}

fn thread() -> Thread {
    serde_json::from_value(
        json!({"id": "th", "harness": "claude", "status": "idle", "created_at": "2026-11-01T00:00:00Z"}),
    )
    .unwrap()
}

fn user() -> Value {
    json!({"id": "u1", "type": "user_message", "text": "hi"})
}
fn call() -> Value {
    json!({"id": "tc1", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {"command": "ls"}, "status": "pending"})
}
fn reply() -> Value {
    json!({"id": "a1", "type": "assistant_message", "text": ""})
}

fn added(seq: i64, item: Value) -> AnyThreadEvent {
    added_to("th", seq, item)
}
fn added_to(thread_id: &str, seq: i64, item: Value) -> AnyThreadEvent {
    ev(json!({"type": "item.added", "thread_id": thread_id, "seq": seq, "item": item}))
}
fn unknown(kind: &str, seq: i64) -> AnyThreadEvent {
    unknown_in("th", kind, seq)
}
fn unknown_in(thread_id: &str, kind: &str, seq: i64) -> AnyThreadEvent {
    ev(json!({"type": kind, "thread_id": thread_id, "seq": seq}))
}
fn delta(text: &str, offset: i64, item_id: &str, seq: i64) -> AnyThreadEvent {
    ev(
        json!({"type": "delta", "thread_id": "th", "seq": seq, "item_id": item_id, "kind": "text", "offset": offset, "text": text}),
    )
}
fn d(text: &str, offset: i64) -> AnyThreadEvent {
    delta(text, offset, "a1", 3)
}

/// A state with user, call and reply in it, at seq 3.
fn started() -> Snapshot {
    let mut s = initial_state(thread());
    apply_events(
        &mut s,
        &[added(1, user()), added(2, call()), added(3, reply())],
    );
    s
}

/// `state` after `event`, and whether it changed.
fn after(state: &Snapshot, event: &AnyThreadEvent) -> (Snapshot, bool) {
    let mut next = state.clone();
    let changed = apply_event(&mut next, event);
    (next, changed)
}

fn unchanged(state: &Snapshot, event: &AnyThreadEvent) {
    let (next, changed) = after(state, event);
    assert!(!changed, "{event:?} changed the state");
    assert_eq!(&next, state);
}

fn ids_items(items: &[Item]) -> Vec<&str> {
    items.iter().map(Item::id).collect()
}
fn ids_requests(rs: &[ThreadRequest]) -> Vec<&str> {
    rs.iter().map(ThreadRequest::id).collect()
}
fn text_of(i: &Item) -> &str {
    match i {
        Item::AssistantMessage(m) => &m.text,
        Item::Reasoning(r) => &r.text,
        Item::UserMessage(u) => &u.text,
        _ => "",
    }
}

// ---- applyEvent ------------------------------------------------------------------------------------------------

#[test]
fn adds_items_to_the_end_keeping_the_others() {
    let s = started();
    assert_eq!(s.items, vec![item(user()), item(call()), item(reply())]);
    assert_eq!(s.seq, 3);
    let (next, changed) = after(
        &s,
        &added(
            4,
            json!({"id": "n1", "type": "notice", "level": "info", "text": "x"}),
        ),
    );
    assert!(changed);
    assert_eq!(next.items.len(), 4);
    assert_eq!(next.items[..3], s.items[..]);
    assert_eq!(next.thread, s.thread);
    assert_eq!(next.requests, s.requests);
}

#[test]
fn replaces_an_added_item_with_an_id_it_has_in_place() {
    let s = started();
    let mut again = call();
    again["status"] = json!("running");
    let (next, _) = after(&s, &added(4, again.clone()));
    assert_eq!(next.items, vec![item(user()), item(again), item(reply())]);
}

#[test]
fn patches_an_item_setting_fields_removing_nulls_leaving_id_and_type() {
    let (s, _) = after(
        &started(),
        &ev(
            json!({"type": "item.updated", "thread_id": "th", "seq": 4, "item_id": "tc1",
            "patch": {"status": "completed", "result": {"content": "a\nb"}, "command": "ls", "id": "other", "type": "notice"}}),
        ),
    );
    let mut want = call();
    want["status"] = json!("completed");
    want["result"] = json!({"content": "a\nb"});
    want["command"] = json!("ls");
    assert_eq!(s.items[1], item(want));
    let (next, _) = after(
        &s,
        &ev(
            json!({"type": "item.updated", "thread_id": "th", "seq": 5, "item_id": "tc1", "patch": {"command": null}}),
        ),
    );
    let Item::ToolCall(c) = &next.items[1] else {
        panic!()
    };
    assert_eq!(c.command, None);
    assert_eq!(next.items[0], s.items[0]);
    assert_eq!(next.items[2], s.items[2]);
}

#[test]
fn keeps_an_item_a_patch_doesnt_change() {
    let s = started();
    let (next, changed) = after(
        &s,
        &ev(
            json!({"type": "item.updated", "thread_id": "th", "seq": 4, "item_id": "tc1", "patch": {"status": "pending", "title": null}}),
        ),
    );
    assert!(changed, "seq moves on");
    assert_eq!(next.items, s.items);
    assert_eq!(next.seq, 4);
    let patch =
        serde_json::from_value(json!({"status": "pending", "title": null, "id": "x"})).unwrap();
    assert_eq!(patched(&item(call()), &patch), None);
}

#[test]
fn counts_an_update_to_an_item_it_doesnt_have() {
    let s = started();
    let (next, _) = after(
        &s,
        &ev(
            json!({"type": "item.updated", "thread_id": "th", "seq": 4, "item_id": "nope", "patch": {"text": "x"}}),
        ),
    );
    assert_eq!(next.items, s.items);
    assert_eq!(next.seq, 4);
}

#[test]
fn appends_deltas_to_text_without_counting_them() {
    let s = started();
    let mut next = s.clone();
    apply_events(&mut next, &[d("Hel", 0), d("lo", 3)]);
    let mut want = reply();
    want["text"] = json!("Hello");
    assert_eq!(next.items[2], item(want));
    assert_eq!(next.items[..2], s.items[..2]);
    assert_eq!(next.seq, 3);
    // Not for items it doesn't have, items without text, or from before the state's last saved event.
    unchanged(&s, &delta("x", 0, "nope", 3));
    unchanged(&s, &delta("x", 0, "tc1", 3));
    unchanged(&s, &delta("x", 0, "a1", 2));
    // One from after it (the state missed saved events) still applies.
    let (later, _) = after(&s, &delta("x", 0, "a1", 9));
    assert_eq!(text_of(&later.items[2]), "x");
}

#[test]
fn appends_reasoning_deltas() {
    let (s, _) = after(
        &initial_state(thread()),
        &added(1, json!({"id": "r1", "type": "reasoning", "text": "a"})),
    );
    let (next, _) = after(
        &s,
        &ev(
            json!({"type": "delta", "thread_id": "th", "seq": 1, "item_id": "r1", "kind": "reasoning", "offset": 1, "text": "b"}),
        ),
    );
    assert_eq!(text_of(&next.items[0]), "ab");
}

#[test]
fn skips_what_of_a_delta_the_state_already_has() {
    // A snapshot taken after "Hel" and "lo" were sent has them in, and they come again after it.
    let mut s = started();
    apply_events(&mut s, &[d("Hel", 0), d("lo", 3)]);
    unchanged(&s, &d("Hel", 0));
    unchanged(&s, &d("lo", 3));
    unchanged(&s, &d("el", 1));
    // Part of it in already: the rest is appended.
    let (next, _) = after(&s, &d("lo, world", 3));
    assert_eq!(text_of(&next.items[2]), "Hello, world");
    let mut again = s.clone();
    apply_events(&mut again, &[d("Hel", 0), d("lo", 3), d(", world", 5)]);
    assert_eq!(text_of(&again.items[2]), "Hello, world");
}

#[test]
fn skips_a_delta_past_the_end_of_the_text() {
    // Deltas were missed: the item's final text puts it right.
    let (s, _) = after(&started(), &d("Hel", 0));
    unchanged(&s, &d("p", 5));
}

#[test]
fn ignores_a_delta_whose_kind_isnt_its_items() {
    let (s, _) = after(
        &started(),
        &added(4, json!({"id": "r1", "type": "reasoning", "text": ""})),
    );
    unchanged(
        &s,
        &ev(
            json!({"type": "delta", "thread_id": "th", "seq": 4, "item_id": "a1", "kind": "reasoning", "offset": 0, "text": "x"}),
        ),
    );
    unchanged(
        &s,
        &ev(
            json!({"type": "delta", "thread_id": "th", "seq": 4, "item_id": "r1", "kind": "text", "offset": 0, "text": "x"}),
        ),
    );
}

#[test]
fn returns_the_state_itself_for_an_empty_delta() {
    unchanged(&started(), &d("", 0));
}

#[test]
fn opens_and_resolves_requests() {
    let s = started();
    let p1 =
        json!({"id": "p1", "type": "permission", "name": "Bash", "kind": "shell", "input": {}});
    let mut open = s.clone();
    apply_events(
        &mut open,
        &[
            ev(json!({"type": "request.opened", "thread_id": "th", "seq": 4, "request": p1})),
            ev(
                json!({"type": "request.opened", "thread_id": "th", "seq": 5,
                "request": {"id": "q1", "type": "question", "questions": [{"id": "a", "question": "?"}]}}),
            ),
        ],
    );
    assert_eq!(ids_requests(&open.requests), ["p1", "q1"]);
    assert_eq!(open.items, s.items);
    assert_eq!(open_requests(&open.requests).len(), 2);
    let (resolved, _) = after(
        &open,
        &ev(
            json!({"type": "request.resolved", "thread_id": "th", "seq": 6, "request_id": "p1", "resolution": {"outcome": "allow"}}),
        ),
    );
    // It stays where it was, with its resolution.
    let mut first = open.requests[0].clone();
    first.set_resolution(Some(
        serde_json::from_value(json!({"outcome": "allow"})).unwrap(),
    ));
    assert_eq!(resolved.requests, vec![first, open.requests[1].clone()]);
    assert!(open.requests[0].resolution().is_none());
    assert_eq!(open_requests(&resolved.requests), vec![&open.requests[1]]);
    let (again, _) = after(
        &resolved,
        &ev(
            json!({"type": "request.resolved", "thread_id": "th", "seq": 7, "request_id": "p1", "resolution": {"outcome": "deny"}}),
        ),
    );
    assert_eq!(
        serde_json::to_value(again.requests[0].resolution()).unwrap(),
        json!({"outcome": "deny"})
    );
    let (missing, _) = after(
        &again,
        &ev(
            json!({"type": "request.resolved", "thread_id": "th", "seq": 8, "request_id": "nope", "resolution": {"outcome": "allow"}}),
        ),
    );
    assert_eq!(missing.requests, again.requests);
    assert_eq!(missing.seq, 8);
    // Opened again with its id, it is replaced in place, and open again.
    let (reopened, _) = after(
        &missing,
        &ev(json!({"type": "request.opened", "thread_id": "th", "seq": 9, "request": p1})),
    );
    assert_eq!(ids_requests(&reopened.requests), ["p1", "q1"]);
    assert_eq!(open_requests(&reopened.requests).len(), 2);
}

#[test]
fn ignores_events_it_already_has_and_other_threads_events() {
    let s = started();
    let mut r = reply();
    r["text"] = json!("again");
    unchanged(&s, &added(3, r));
    unchanged(&s, &added(1, user()));
    unchanged(&s, &added_to("other", 4, user()));
    unchanged(
        &s,
        &ev(
            json!({"type": "delta", "thread_id": "other", "seq": 3, "item_id": "a1", "kind": "text", "offset": 0, "text": "x"}),
        ),
    );
    unchanged(&s, &unknown_in("other", "turn.paused", 4));
}

#[test]
fn counts_event_types_it_doesnt_know() {
    // A newer host's, and the old protocol's that are no longer declared.
    for kind in [
        "turn.paused",
        "turn.started",
        "thread.updated",
        "items.removed",
    ] {
        let s = started();
        let e = unknown(kind, 4);
        assert!(matches!(e, AnyThreadEvent::Unknown(_)));
        let (next, changed) = after(&s, &e);
        assert!(changed);
        let mut want = s.clone();
        want.seq = 4;
        assert_eq!(next, want);
        unchanged(&next, &e);
    }
}

#[test]
fn counts_an_event_of_a_known_type_it_cant_read_and_applies_nothing_of_it() {
    // An item of a newer host's type: the stream decodes the event as an unknown one.
    let s = started();
    let newer = ev(json!({"type": "item.added", "thread_id": "th", "seq": 4}));
    assert!(matches!(newer, AnyThreadEvent::Unknown(_)));
    let (next, _) = after(&s, &newer);
    let mut want = s.clone();
    want.seq = 4;
    assert_eq!(next, want);
}

#[test]
fn is_gap_is_true_for_a_saved_event_more_than_one_past_the_state() {
    let s = started();
    assert!(!is_gap(&s, &unknown("turn.started", 4)));
    assert!(!is_gap(&s, &added(3, user())));
    assert!(is_gap(&s, &added(5, user())));
    assert!(is_gap(&s, &unknown("turn.started", 5)));
    assert!(!is_gap(&s, &delta("", 0, "a1", 5)));
    assert!(!is_gap(&s, &unknown_in("other", "turn.started", 9)));
}

/// The web's tests/threads.test.ts (HA-212: the app folds with the server's reducer).
#[test]
fn folds_a_threads_events_deltas_included_and_windows_them() {
    let mut s = initial_state(thread());
    apply_events(
        &mut s,
        &[
            added(
                1,
                json!({"id": "a1", "type": "assistant_message", "text": ""}),
            ),
            ev(
                json!({"type": "delta", "thread_id": "th", "seq": 1, "item_id": "a1", "kind": "text", "offset": 0, "text": "Hello"}),
            ),
            added(
                2,
                json!({"id": "a2", "type": "assistant_message", "text": "Bye"}),
            ),
        ],
    );
    assert_eq!(
        s.items.iter().map(text_of).collect::<Vec<_>>(),
        ["Hello", "Bye"]
    );
    assert_eq!(s.seq, 2);
    assert_eq!(ids_items(&snapshot_window(&s, Some(1)).items), ["a2"]);
}

#[test]
fn offsets_are_utf16_units() {
    // Not in the TypeScript's tests: "😀" is two UTF-16 units, as JavaScript counts a delta's offset.
    let (s, _) = after(&started(), &d("😀", 0));
    let (next, _) = after(&s, &d("😀b", 0));
    assert_eq!(text_of(&next.items[2]), "😀b");
    let (next, _) = after(&s, &d("c", 2));
    assert_eq!(text_of(&next.items[2]), "😀c");
    assert_eq!(utf16_len("a😀"), 3);
    assert_eq!(utf16_from("a😀b", 1), "😀b");
    assert_eq!(utf16_from("a😀b", 2), "b");
    assert_eq!(utf16_from("a😀b", 3), "b");
    assert_eq!(utf16_from("ab", 9), "");
}

// ---- windows ---------------------------------------------------------------------------------------------------

fn wthread() -> Thread {
    serde_json::from_value(
        json!({"id": "th", "harness": "claude", "status": "waiting", "created_at": "2026-11-01T00:00:00Z"}),
    )
    .unwrap()
}
fn msg(id: &str, parent: Option<&str>) -> Value {
    let mut v = json!({"id": id, "type": "assistant_message", "text": id});
    if let Some(p) = parent {
        v["parent_id"] = json!(p);
    }
    v
}
fn agent(id: &str, parent: Option<&str>) -> Value {
    let mut v = json!({"id": id, "type": "tool_call", "name": "Agent", "kind": "subagent", "input": {}, "status": "completed"});
    if let Some(p) = parent {
        v["parent_id"] = json!(p);
    }
    v
}
fn permission(id: &str, extra: Value) -> Value {
    let mut v =
        json!({"id": id, "type": "permission", "name": "Bash", "kind": "shell", "input": {}});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

/// 0 m0, 1 sa (a subagent), 2 m2, 3 sb (sa's subagent), 4 m4, 5 b1 (sb's), 6 m6, 7 tc (sa's call), 8 m8, 9 m9; requests:
/// p-old answered at m2, p-sa open from sa for tc, p-new answered at m8, p-turn and p-none answered with no call.
fn state() -> Snapshot {
    serde_json::from_value(json!({
        "thread": wthread(),
        "items": [
            msg("m0", None), agent("sa", None), msg("m2", None), agent("sb", Some("sa")), msg("m4", None),
            msg("b1", Some("sb")), msg("m6", None),
            {"id": "tc", "type": "tool_call", "name": "Bash", "kind": "shell", "input": {}, "status": "pending", "parent_id": "sa"},
            msg("m8", None), msg("m9", None),
        ],
        "requests": [
            permission("p-old", json!({"tool_call_id": "m2", "resolution": {"outcome": "allow"}})),
            permission("p-sa", json!({"tool_call_id": "tc", "parent_id": "sa"})),
            permission("p-new", json!({"tool_call_id": "m8", "resolution": {"outcome": "deny"}})),
            permission("p-turn", json!({"resolution": {"outcome": "cancel"}})),
            permission("p-none", json!({"resolution": {"outcome": "cancel"}})),
        ],
        "seq": 20,
    }))
    .unwrap()
}

/// `s` with tool call `id` changed.
fn with_changed(s: &Snapshot, id: &str, change: Value) -> Snapshot {
    let mut s = s.clone();
    for i in &mut s.items {
        if i.id() == id && matches!(i, Item::ToolCall(_)) {
            let mut v = serde_json::to_value(&*i).unwrap();
            for (k, x) in change.as_object().unwrap() {
                v[k] = x.clone();
            }
            *i = item(v);
        }
    }
    s
}

fn no_requests(s: Snapshot) -> Snapshot {
    Snapshot {
        requests: vec![],
        ..s
    }
}

#[test]
fn a_window_is_the_state_itself_without_a_limit_or_with_one_its_within() {
    let s = state();
    assert_eq!(snapshot_window(&s, None), s);
    assert_eq!(snapshot_window(&s, Some(10)), s);
    assert_eq!(snapshot_window(&s, Some(50)), s);
}

#[test]
fn a_window_has_the_last_items_the_parents_they_and_open_requests_need_and_the_requests_anchored_in_it()
 {
    let w = snapshot_window(&state(), Some(2));
    assert_eq!(w.start, Some(8));
    // p-sa is open: its call (tc) and its subagent (sa) come too, and so does every subagent's call (sb).
    assert_eq!(w.context, Some(vec![1, 3, 7]));
    assert_eq!(ids_items(&w.items), ["sa", "sb", "tc", "m8", "m9"]);
    assert_eq!(
        ids_requests(&w.requests),
        ["p-sa", "p-new", "p-turn", "p-none"]
    );
    assert_eq!(w.seq, 20);
    assert_eq!(w.thread, state().thread);
}

#[test]
fn a_window_brings_the_subagents_its_items_belong_to_however_nested() {
    let w = snapshot_window(&no_requests(state()), Some(5));
    assert_eq!(w.start, Some(5));
    assert_eq!(w.context, Some(vec![1, 3]));
    assert_eq!(
        ids_items(&w.items),
        ["sa", "sb", "b1", "m6", "tc", "m8", "m9"]
    );
}

#[test]
fn a_window_brings_every_subagents_call_running_or_not_with_theirs() {
    // sb (sa's) is running but quiet: none of its items, nor a request of its, is in the window.
    let quiet = with_changed(&no_requests(state()), "sb", json!({"status": "running"}));
    let w = snapshot_window(&quiet, Some(2));
    assert_eq!(w.context, Some(vec![1, 3]));
    assert_eq!(ids_items(&w.items), ["sa", "sb", "m8", "m9"]);
    // It goes on: its new item has its call to belong to.
    let (next, _) = after(&w, &added(21, msg("b10", Some("sb"))));
    let Some(Item::ToolCall(sb)) = next.items.iter().find(|i| i.id() == "sb") else {
        panic!()
    };
    assert_eq!(sb.status, ToolStatus::Running);
    // One that has ended comes too (HA-218): a client lists every subagent of the thread, as the Agents list does.
    for status in ["pending", "cancelled"] {
        let s = with_changed(&quiet, "sb", json!({"status": status}));
        assert_eq!(snapshot_window(&s, Some(2)).context, Some(vec![1, 3]));
    }
    for sub in ["running", "completed"] {
        let s = with_changed(
            &quiet,
            "sb",
            json!({"status": "completed", "subagent": {"status": sub, "background": true}}),
        );
        assert_eq!(snapshot_window(&s, Some(2)).context, Some(vec![1, 3]));
    }
}

#[test]
fn a_window_leaves_context_out_when_it_needs_nothing_from_before_it() {
    // No subagent calls, nor items of theirs.
    let s = state();
    let flat = Snapshot {
        items: s
            .items
            .iter()
            .filter(|i| !matches!(i, Item::ToolCall(_)) && i.parent_id().is_none())
            .cloned()
            .collect(),
        requests: vec![],
        ..s
    };
    let w = snapshot_window(&flat, Some(1));
    assert_eq!(
        serde_json::to_value(&w).unwrap(),
        json!({"thread": wthread(), "items": [msg("m9", None)], "requests": [], "seq": 20, "start": 5})
    );
}

#[test]
fn a_page_has_the_items_before_an_index_the_parents_they_need_and_the_requests_anchored_in_them() {
    let p = item_page(&state(), 6, 2);
    assert_eq!(
        (p.thread_id.as_str(), p.start, p.context.clone(), p.seq),
        ("th", 4, vec![1, 3], 20)
    );
    assert_eq!(ids_items(&p.items), ["sa", "sb", "m4", "b1"]);
    assert!(p.requests.is_empty());
    let q = item_page(&state(), 4, 4);
    assert_eq!(q.start, 0);
    assert!(q.context.is_empty());
    assert_eq!(ids_items(&q.items), ["m0", "sa", "m2", "sb"]);
    assert_eq!(ids_requests(&q.requests), ["p-old"]);
}

#[test]
fn a_page_keeps_within_the_list() {
    assert_eq!(item_page(&state(), 50, 1).start, 9);
    let p = item_page(&state(), -3, 5);
    assert_eq!(p.start, 0);
    assert!(p.items.is_empty());
    assert!(p.context.is_empty());
}

#[test]
fn with_page_puts_pages_in_front_of_a_window_until_its_whole() {
    let whole = state();
    let mut w = snapshot_window(&whole, Some(2));
    for limit in [3, 2] {
        let page = item_page(&whole, w.start.unwrap_or(0), limit);
        w = with_page(&w, &page);
        // The same as a window that had that many to begin with.
        assert_eq!(
            w,
            snapshot_window(&whole, Some(whole.items.len() as i64 - page.start))
        );
    }
    assert_eq!(w.start, Some(3));
    w = with_page(&w, &item_page(&whole, 3, 10));
    assert_eq!(w, whole);
    assert_eq!(w.start, None);
    assert_eq!(w.context, None);
}

#[test]
fn with_page_orders_the_context_of_both_by_index() {
    // A window whose context is the subagents' calls (1, 3); a page from 4 whose context is sa and sb (1, 3).
    let whole = state();
    let w = snapshot_window(&no_requests(whole.clone()), Some(4));
    assert_eq!(w.context, Some(vec![1, 3]));
    let next = with_page(&w, &item_page(&whole, 6, 2));
    assert_eq!(next.start, Some(4));
    assert_eq!(next.context, Some(vec![1, 3]));
    assert_eq!(
        ids_items(&next.items),
        ["sa", "sb", "m4", "b1", "m6", "tc", "m8", "m9"]
    );
}

#[test]
fn with_page_takes_the_pages_version_of_an_item_or_request_it_has() {
    let whole = state();
    let w = snapshot_window(&whole, Some(2));
    let (later, _) = after(
        &whole,
        &ev(
            json!({"type": "item.updated", "thread_id": "th", "seq": 21, "item_id": "sa", "patch": {"status": "failed"}}),
        ),
    );
    let next = with_page(&w, &item_page(&later, 8, 1));
    let Item::ToolCall(sa) = &next.items[0] else {
        panic!()
    };
    assert_eq!((sa.id.as_str(), sa.status), ("sa", ToolStatus::Failed));
    assert_eq!(next.seq, 20);
}

#[test]
fn with_page_ignores_a_page_for_another_thread_or_that_doesnt_end_at_its_start() {
    let whole = state();
    let w = snapshot_window(&whole, Some(2));
    assert_eq!(with_page(&w, &item_page(&whole, 7, 2)), w);
    let other = ItemPage {
        thread_id: "other".into(),
        ..item_page(&whole, 8, 2)
    };
    assert_eq!(with_page(&w, &other), w);
    assert_eq!(with_page(&whole, &item_page(&whole, 0, 2)), whole);
}

#[test]
fn a_window_takes_events_as_any_state_does() {
    let w = snapshot_window(&state(), Some(2));
    let (next, _) = after(&w, &added(21, msg("m10", None)));
    assert_eq!(next.start, Some(8));
    assert_eq!(next.context, Some(vec![1, 3, 7]));
    assert_eq!(ids_items(&next.items).last(), Some(&"m10"));
    // An update to an item it doesn't have only advances seq.
    let (gone, _) = after(
        &next,
        &ev(
            json!({"type": "item.updated", "thread_id": "th", "seq": 22, "item_id": "m0", "patch": {"text": "x"}}),
        ),
    );
    assert_eq!(gone.items, next.items);
    assert_eq!(gone.seq, 22);
}

#[test]
fn a_requests_anchor_is_its_tool_call_else_minus_one() {
    let s = state();
    let anchors: Vec<i64> = s
        .requests
        .iter()
        .map(|r| request_anchor(&s.items, r))
        .collect();
    assert_eq!(anchors, [2, 7, 8, -1, -1]);
}

#[test]
fn tells_a_subagents_call_and_whether_its_subagent_is_still_going() {
    let s = state();
    let subs: Vec<&str> = s
        .items
        .iter()
        .filter(|i| is_subagent(i))
        .map(Item::id)
        .collect();
    assert_eq!(subs, ["sa", "sb"]);
    let running = |change: Value| -> Vec<String> {
        with_changed(&s, "sb", change)
            .items
            .iter()
            .filter(|i| is_running_subagent(i))
            .map(|i| i.id().to_owned())
            .collect()
    };
    assert!(running(json!({})).is_empty());
    assert_eq!(running(json!({"status": "running"})), ["sb"]);
    assert_eq!(running(json!({"status": "pending"})), ["sb"]);
    // A background subagent's call completes when it starts; its subagent's status says whether it is going.
    assert_eq!(
        running(
            json!({"status": "completed", "subagent": {"status": "running", "background": true}})
        ),
        ["sb"]
    );
    assert!(
        running(
            json!({"status": "running", "subagent": {"status": "completed", "background": true}})
        )
        .is_empty()
    );
}

// ---- the schemas as the wire has them (protocol.test.ts) -------------------------------------------------------

fn message(v: Value) -> Option<ThreadMessage> {
    serde_json::from_value(v).ok()
}

#[test]
fn decodes_each_kind_of_message_as_its_own_type() {
    let snapshot = json!({
        "type": "snapshot",
        "thread": {"id": "th", "harness": "codex", "status": "idle", "created_at": "2026-11-01T00:00:00.000Z"},
        "items": [], "requests": [], "seq": 0, "preview": null,
    });
    let m = message(snapshot.clone()).unwrap();
    assert!(matches!(m, ThreadMessage::ThreadSnapshot(_)));
    assert_eq!(serde_json::to_value(&m).unwrap(), snapshot);
    let added = json!({"type": "item.added", "thread_id": "th", "seq": 1,
        "item": {"id": "legacy:12", "type": "user_message", "text": "hi", "metadata": {"auto": true}}});
    let m = message(added.clone()).unwrap();
    assert!(matches!(
        m,
        ThreadMessage::ThreadEvent(ThreadEvent::ItemAdded(_))
    ));
    assert_eq!(serde_json::to_value(&m).unwrap(), added);
    let preview = json!({"type": "preview", "thread_id": "th", "seq": 1, "item_id": "stream:x:1", "offset": 0, "text": "Hel"});
    let m = message(preview.clone()).unwrap();
    assert!(matches!(m, ThreadMessage::ThreadPreview(_)));
    assert_eq!(serde_json::to_value(&m).unwrap(), preview);
}

#[test]
fn decodes_a_newer_hosts_event_or_a_known_one_it_cannot_read_as_an_unknown_event() {
    let m = message(json!({"type": "turn.started", "thread_id": "th", "seq": 3, "turn_id": "t1"}))
        .unwrap();
    assert!(matches!(m, ThreadMessage::UnknownEvent(_)));
    assert_eq!(
        serde_json::to_value(&m).unwrap(),
        json!({"type": "turn.started", "thread_id": "th", "seq": 3})
    );
    let m = message(json!({"type": "item.added", "thread_id": "th", "seq": 4, "item": {"id": "x", "type": "hologram"}})).unwrap();
    assert_eq!(
        serde_json::to_value(&m).unwrap(),
        json!({"type": "item.added", "thread_id": "th", "seq": 4})
    );
}

#[test]
fn leaves_out_what_the_old_protocol_had_and_the_board_never_produced() {
    let decoded: Snapshot = serde_json::from_value(json!({
        "thread": {"id": "th", "harness": "claude", "status": "idle", "created_at": "2026-11-01T00:00:00Z",
            "usage": {"input_tokens": 1, "output_tokens": 2}},
        "items": [
            {"id": "u1", "type": "user_message", "text": "hi", "client_id": "c1", "queued": true, "turn_id": "t1"},
            {"id": "tr1", "type": "turn_result", "ok": true, "usage": {"input_tokens": 1, "output_tokens": 2},
                "session": {"id": "s"}, "duration_ms": 5},
        ],
        "requests": [{"id": "q1", "type": "question", "questions": [{"id": "a", "question": "?"}], "turn_id": "t1", "user_messages": 1}],
        "seq": 2,
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&decoded).unwrap(),
        json!({
            "thread": {"id": "th", "harness": "claude", "status": "idle", "created_at": "2026-11-01T00:00:00Z"},
            "items": [
                {"id": "u1", "type": "user_message", "text": "hi"},
                {"id": "tr1", "type": "turn_result", "ok": true, "duration_ms": 5},
            ],
            "requests": [{"id": "q1", "type": "question", "questions": [{"id": "a", "question": "?"}]}],
            "seq": 2,
        })
    );
}

#[test]
fn takes_a_question_request_with_no_questions_for_an_event_it_cannot_read() {
    let m = message(
        json!({"type": "request.opened", "thread_id": "th", "seq": 1,
        "request": {"id": "q", "type": "question", "questions": []}}),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&m).unwrap(),
        json!({"type": "request.opened", "thread_id": "th", "seq": 1})
    );
}

#[test]
fn decodes_one_of_each_command_with_the_threads_id_or_without_it() {
    let commands = json!([
        {"type": "send", "thread_id": "th", "text": "Fix the failing test"},
        {"type": "send", "text": "Without the thread's id"},
        {"type": "interrupt", "thread_id": "th"},
        {"type": "respond", "thread_id": "th", "request_id": "p1", "resolution": {"outcome": "allow", "always": true}},
        {"type": "respond", "thread_id": "th", "request_id": "p2", "resolution": {"outcome": "deny", "message": "Don't touch the lockfile."}},
        {"type": "respond", "thread_id": "th", "request_id": "q1", "resolution": {"outcome": "answer", "answers": {"runner": ["vitest"]}}},
        {"type": "set_options", "thread_id": "th", "model": "sonnet", "effort": "high", "permission_mode": "accept_edits"},
        {"type": "rewind", "thread_id": "th", "item_id": "legacy:12", "conversation": true, "branch": false},
        {"type": "new_session", "thread_id": "th"},
        {"type": "compact", "thread_id": "th"},
    ]);
    let decoded: Vec<Command> = serde_json::from_value(commands.clone()).unwrap();
    assert_eq!(serde_json::to_value(&decoded).unwrap(), commands);
    let mut kinds: Vec<&str> = commands
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["type"].as_str().unwrap())
        .collect();
    kinds.sort();
    kinds.dedup();
    assert_eq!(
        kinds,
        [
            "compact",
            "interrupt",
            "new_session",
            "respond",
            "rewind",
            "send",
            "set_options"
        ]
    );
}

#[test]
fn refuses_a_mode_in_claude_codes_spelling() {
    assert!(
        serde_json::from_value::<Command>(
            json!({"type": "set_options", "permission_mode": "acceptEdits"})
        )
        .is_err()
    );
}

// ---- previewAfter ----------------------------------------------------------------------------------------------

fn pv(item_id: &str, offset: i64, text: &str) -> ThreadMessage {
    message(json!({"type": "preview", "thread_id": "th", "seq": 3, "item_id": item_id, "offset": offset, "text": text})).unwrap()
}
fn p(item_id: &str, text: &str) -> Option<Preview> {
    Some(Preview {
        item_id: item_id.into(),
        text: text.into(),
    })
}
fn snapshot_with(preview: Option<Preview>) -> ThreadMessage {
    message(json!({
        "type": "snapshot",
        "thread": {"id": "th", "harness": "claude", "status": "running", "created_at": "2026-11-01T00:00:00Z"},
        "items": [], "requests": [], "seq": 0, "preview": preview,
    }))
    .unwrap()
}

#[test]
fn puts_streamed_text_at_its_offset_skipping_what_it_has() {
    let folded = [pv("s:1", 0, "Hel"), pv("s:1", 3, "lo")]
        .iter()
        .fold(None, preview_after);
    assert_eq!(folded, p("s:1", "Hello"));
    assert_eq!(
        preview_after(p("s:1", "Hello"), &pv("s:1", 0, "Hel")),
        p("s:1", "Hello")
    );
    assert_eq!(
        preview_after(p("s:1", "Hello"), &pv("s:1", 3, "lo, world")),
        p("s:1", "Hello, world")
    );
    assert_eq!(
        preview_after(p("s:1", "Hello"), &pv("s:1", 5, "")),
        p("s:1", "Hello")
    );
}

#[test]
fn shows_the_rest_of_a_reply_opened_mid_way_and_starts_again_for_another_reply() {
    assert_eq!(
        preview_after(None, &pv("s:1", 7, "world")),
        p("s:1", "world")
    );
    assert_eq!(
        preview_after(p("s:1", "Hello"), &pv("s:2", 0, "Next")),
        p("s:2", "Next")
    );
}

#[test]
fn ends_when_an_item_is_added_to_the_main_conversation_not_a_subagents() {
    let main = message(json!({"type": "item.added", "thread_id": "th", "seq": 4,
        "item": {"id": "legacy:9:0", "type": "assistant_message", "text": "Hello"}}))
    .unwrap();
    assert_eq!(preview_after(p("s:1", "Hello"), &main), None);
    let sub = message(json!({"type": "item.added", "thread_id": "th", "seq": 4,
        "item": {"id": "a", "type": "assistant_message", "text": "x", "parent_id": "toolu_1"}}))
    .unwrap();
    assert_eq!(preview_after(p("s:1", "Hello"), &sub), p("s:1", "Hello"));
    let updated = message(json!({"type": "item.updated", "thread_id": "th", "seq": 5, "item_id": "a", "patch": {"text": "y"}})).unwrap();
    assert_eq!(
        preview_after(p("s:1", "Hello"), &updated),
        p("s:1", "Hello")
    );
}

#[test]
fn is_the_snapshots_own_after_a_snapshot() {
    assert_eq!(preview_after(p("s:1", "old"), &snapshot_with(None)), None);
    assert_eq!(
        preview_after(None, &snapshot_with(p("s:2", "so far"))),
        p("s:2", "so far")
    );
}

// ---- recorded threads ------------------------------------------------------------------------------------------

/// The demo board's `threads.watch` messages (tests/fixtures/demo, from the TypeScript server): a client folding them
/// with this reducer gets the snapshot it started from, and the window of the whole of it is the snapshot again.
#[test]
fn folds_the_demo_boards_threads() {
    let text = include_str!("../../tests/fixtures/demo/rpc_threads.tsv");
    let mut snapshots = 0;
    for line in text.lines() {
        let Some(("threads.watch#success", json)) = line.split_once('\t') else {
            continue;
        };
        let m: ThreadMessage = serde_json::from_str(json).unwrap();
        if let ThreadMessage::ThreadSnapshot(s) = &m {
            snapshots += 1;
            let state = Snapshot {
                thread: s.thread.clone(),
                items: s.items.clone(),
                requests: s.requests.clone(),
                seq: s.seq,
                start: s.start,
                context: s.context.clone(),
            };
            let mut again = initial_state(s.thread.clone());
            for (n, i) in s.items.iter().enumerate() {
                apply_event(
                    &mut again,
                    &AnyThreadEvent::Known(ThreadEvent::ItemAdded(ItemAdded {
                        r#type: Default::default(),
                        thread_id: s.thread.id.clone(),
                        seq: n as i64 + 1,
                        item: i.clone(),
                    })),
                );
            }
            assert_eq!(again.items, state.items);
            if state.start.is_none() {
                assert_eq!(snapshot_window(&state, None), state);
            }
        }
    }
    assert!(snapshots > 0);
}
