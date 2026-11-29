//! Windows and pages (packages/contracts/src/thread/window.ts). A thread can run to thousands of items, so a client
//! starts from its last ones and loads earlier ones a page at a time. Items are only added at the end (an
//! `item.added` for an id the thread has replaces it in place) and never removed, so windows and pages say where they
//! are by index: the count of items before, not a stored position.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::{Item, ItemPage, Snapshot, SubagentStatus, ThreadRequest, ToolKind, ToolStatus};

/// The window of `state` with its last `limit` items, and what they need from before them: the subagent calls they and
/// the open requests belong to, the open requests' tool calls, and every subagent's call (one still running may go on
/// adding items to the window, and a client lists them all, as the Agents list does), with their own parents. Its
/// requests are the open ones and the resolved ones anchored in it or nowhere. Without a limit, or with one it is
/// within, it is the state itself. `state` must be whole (not a window).
pub fn snapshot_window(state: &Snapshot, limit: Option<i64>) -> Snapshot {
    let items = &state.items;
    let Some(limit) = limit else {
        return state.clone();
    };
    if items.len() as i64 <= limit {
        return state.clone();
    }
    let start = items.len() - limit.max(0) as usize;
    let at = indices(items);
    let mut need: Vec<&str> = vec![];
    for item in &items[start..] {
        need.push(item.parent_id().unwrap_or(""));
    }
    for r in &state.requests {
        if r.resolution().is_some() {
            continue;
        }
        need.push(r.parent_id().unwrap_or(""));
        need.push(r.tool_call_id().unwrap_or(""));
    }
    for item in &items[..start] {
        if is_subagent(item) {
            need.push(item.id());
        }
    }
    let context = context_of(items, &at, &need, start);
    let mut window: Vec<Item> = context.iter().map(|&i| items[i].clone()).collect();
    window.extend(items[start..].iter().cloned());
    let requests = state
        .requests
        .iter()
        .filter(|r| {
            if r.resolution().is_none() {
                return true;
            }
            let a = anchor(&at, r);
            a < 0 || a >= start as i64
        })
        .cloned()
        .collect();
    window_of(state, window, requests, start, &context)
}

/// The page of `state`'s items before index `before` (a window's start), at most `limit` of them, with the subagent
/// calls they belong to from before them, and the requests anchored in them. `state` must be whole.
pub fn item_page(state: &Snapshot, before: i64, limit: i64) -> ItemPage {
    let items = &state.items;
    let end = before.clamp(0, items.len() as i64) as usize;
    let start = end.saturating_sub(limit.max(0) as usize);
    let at = indices(items);
    let need: Vec<&str> = items[start..end]
        .iter()
        .map(|i| i.parent_id().unwrap_or(""))
        .collect();
    let context = context_of(items, &at, &need, start);
    let mut page: Vec<Item> = context.iter().map(|&i| items[i].clone()).collect();
    page.extend(items[start..end].iter().cloned());
    ItemPage {
        thread_id: state.thread.id.clone(),
        items: page,
        requests: state
            .requests
            .iter()
            .filter(|r| {
                let a = anchor(&at, r);
                a >= start as i64 && a < end as i64
            })
            .cloned()
            .collect(),
        start: start as i64,
        context: context.iter().map(|&i| i as i64).collect(),
        seq: state.seq,
    }
}

/// `state` (a window) with `page`, the page before its start, put in front of its items: the context items of both in
/// order (the page's version of one they share), less those the page's own items have, then the page's items, then its
/// own. The page's requests go in front of its own, the page's version of one it has replacing it in place. A page for
/// another thread, or that does not end at its start, changes nothing (it is `state` as it was).
pub fn with_page(state: &Snapshot, page: &ItemPage) -> Snapshot {
    let before = state.start.unwrap_or(0);
    let own: &[i64] = state.context.as_deref().unwrap_or(&[]);
    let theirs = &page.context;
    let body = &page.items[theirs.len().min(page.items.len())..];
    if page.thread_id != state.thread.id
        || before == 0
        || page.start + body.len() as i64 != before
        || page.start >= before
    {
        return state.clone();
    }
    let fresh: HashSet<&str> = body.iter().map(Item::id).collect();
    let mut ctx: BTreeMap<i64, &Item> = BTreeMap::new();
    // The window's context, then the page's, so the page's version of one they share is the one kept.
    for (list, positions) in [(&state.items, own), (&page.items, theirs.as_slice())] {
        for (i, &index) in positions.iter().enumerate() {
            if let Some(item) = list.get(i)
                && index < page.start
                && !fresh.contains(item.id())
            {
                ctx.insert(index, item);
            }
        }
    }
    let context: Vec<i64> = ctx.keys().copied().collect();
    let kept = state.items[own.len().min(state.items.len())..]
        .iter()
        .filter(|i| !fresh.contains(i.id()));
    let page_requests: HashMap<&str, &ThreadRequest> =
        page.requests.iter().map(|r| (r.id(), r)).collect();
    let mut requests: Vec<ThreadRequest> = page
        .requests
        .iter()
        .filter(|r| !state.requests.iter().any(|s| s.id() == r.id()))
        .cloned()
        .collect();
    requests.extend(
        state
            .requests
            .iter()
            .map(|r| (*page_requests.get(r.id()).unwrap_or(&r)).clone()),
    );
    let mut items: Vec<Item> = ctx.values().map(|i| (*i).clone()).collect();
    items.extend(body.iter().cloned());
    items.extend(kept.cloned());
    window_of(
        state,
        items,
        requests,
        page.start as usize,
        &context.iter().map(|&i| i as usize).collect::<Vec<_>>(),
    )
}

/// Where a request is in the thread's items: the index of its tool call; -1 if it has none (or the window lacks it).
pub fn request_anchor(items: &[Item], request: &ThreadRequest) -> i64 {
    anchor(&indices(items), request)
}

/// A subagent's call (a tool call of kind subagent), running or not.
pub fn is_subagent(item: &Item) -> bool {
    matches!(item, Item::ToolCall(c) if c.kind == ToolKind::Subagent)
}

/// A subagent's call whose subagent has not finished: by its subagent's status where it has one (a background
/// subagent's call completes as soon as it has started it), or else by the call's.
pub fn is_running_subagent(item: &Item) -> bool {
    match item {
        Item::ToolCall(c) if c.kind == ToolKind::Subagent => match &c.subagent {
            None => matches!(c.status, ToolStatus::Pending | ToolStatus::Running),
            Some(s) => s.status == SubagentStatus::Running,
        },
        _ => false,
    }
}

/// `state` with these items and requests, from `start` with `context`; a whole thread (start 0) has neither.
fn window_of(
    state: &Snapshot,
    items: Vec<Item>,
    requests: Vec<ThreadRequest>,
    start: usize,
    context: &[usize],
) -> Snapshot {
    Snapshot {
        thread: state.thread.clone(),
        items,
        requests,
        seq: state.seq,
        start: (start > 0).then_some(start as i64),
        context: (start > 0 && !context.is_empty())
            .then(|| context.iter().map(|&i| i as i64).collect()),
    }
}

fn anchor(at: &HashMap<&str, usize>, r: &ThreadRequest) -> i64 {
    r.tool_call_id()
        .and_then(|id| at.get(id))
        .map_or(-1, |&i| i as i64)
}

/// Each item's index by its id (the last, for an id twice).
fn indices(items: &[Item]) -> HashMap<&str, usize> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| (item.id(), i))
        .collect()
}

/// The indices before `start` of the items with an id in `need`, and of their parents, however nested; ascending.
fn context_of(
    items: &[Item],
    at: &HashMap<&str, usize>,
    need: &[&str],
    start: usize,
) -> Vec<usize> {
    let mut out = BTreeSet::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for &first in need {
        let mut id = Some(first);
        while let Some(this) = id {
            if this.is_empty() || !seen.insert(this) {
                break;
            }
            let Some(&i) = at.get(this) else { break };
            if i < start {
                out.insert(i);
            }
            id = items[i].parent_id();
        }
    }
    out.into_iter().collect()
}
