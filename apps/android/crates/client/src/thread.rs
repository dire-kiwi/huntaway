//! A thread as its `threads.watch` builds it: the reducer, the window and the reply being written
//! (packages/contracts/src/thread/{reducer,window}.ts and packages/client/src/thread/thread.ts).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

use crate::model::{Item, Request, Resolution};
use crate::wire::{lenient, number, patched, text};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub thread_id: String,
    /// The context items, then the window's own.
    pub items: Vec<Arc<Item>>,
    pub requests: Vec<Arc<Request>>,
    pub seq: u64,
    /// How many items of the thread come before the window's.
    pub start: usize,
    /// Which of those the window brings, as the parents its items and requests need.
    pub context: Vec<usize>,
}

/// The reply being written.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Preview {
    pub item_id: String,
    pub text: String,
}

impl Snapshot {
    /// None for a snapshot that can't be read.
    pub fn read(message: &Value) -> Option<Self> {
        let start = number(message, "start").unwrap_or(0) as usize;
        Some(Self {
            thread_id: message.get("thread")?.get("id")?.as_str()?.into(),
            items: arcs(message, "items")?,
            requests: arcs(message, "requests")?,
            seq: number(message, "seq")?,
            start,
            context: if start > 0 { indices(message) } else { Vec::new() },
        })
    }

    /// Takes a message that isn't a snapshot. True when something shown changed.
    pub fn apply(&mut self, event: &Value) -> bool {
        let Some(seq) = number(event, "seq").filter(|_| text(event, "thread_id") == self.thread_id) else { return false };
        let kind = text(event, "type");
        match kind {
            "preview" => return false,
            "delta" => return seq >= self.seq && self.delta(event),
            _ if seq <= self.seq => return false,
            _ => self.seq = seq,
        }
        match kind {
            "item.added" => event.get("item").is_some_and(|item| put(&mut self.items, item, |i: &Item| &i.id)),
            "request.opened" => event.get("request").is_some_and(|request| put(&mut self.requests, request, |r: &Request| &r.id)),
            "item.updated" => {
                let id = text(event, "item_id");
                let (Some(item), Some(patch)) = (self.items.iter_mut().rfind(|i| i.id == id), event.get("patch").and_then(Value::as_object)) else {
                    return false;
                };
                let next = patched(&**item, patch);
                let changed = **item != next;
                if changed {
                    *item = Arc::new(next);
                }
                changed
            }
            "request.resolved" => {
                let id = text(event, "request_id");
                let (Some(request), Some(resolution)) = (self.requests.iter_mut().rfind(|r| r.id == id), event.get("resolution")) else { return false };
                Arc::make_mut(request).resolution = Some(lenient::<Resolution>(resolution));
                true
            }
            _ => false,
        }
    }

    fn delta(&mut self, event: &Value) -> bool {
        let id = text(event, "item_id");
        let Some(item) = self.items.iter_mut().rfind(|i| i.id == id) else { return false };
        let of = if item.kind_of == "assistant_message" { "text" } else { "reasoning" };
        if !matches!(item.kind_of.as_str(), "assistant_message" | "reasoning") || text(event, "kind") != of {
            return false;
        }
        let Some(new) = number(event, "offset").and_then(|offset| unseen(&item.text, offset, text(event, "text"))) else { return false };
        Arc::make_mut(item).text.push_str(new);
        true
    }

    /// Puts a page of older items (`threads.page`) before the window. An item it has is newer than the page's.
    pub fn with_page(&mut self, page: &Value) -> bool {
        let (Some(start), Some(items), Some(requests)) = (number(page, "start"), arcs::<Item>(page, "items"), arcs::<Request>(page, "requests")) else {
            return false;
        };
        let (start, theirs) = (start as usize, indices(page));
        let body = items.get(theirs.len()..).unwrap_or_default();
        if text(page, "thread_id") != self.thread_id || start >= self.start || start + body.len() != self.start {
            return false;
        }
        let mine: HashMap<&str, &Arc<Item>> = self.items.iter().map(|i| (i.id.as_str(), i)).collect();
        let newest = |item: &Arc<Item>| Arc::clone(mine.get(item.id.as_str()).copied().unwrap_or(item));
        let fresh: HashSet<&str> = body.iter().map(|i| i.id.as_str()).collect();
        let mut context = BTreeMap::new();
        for (at, item) in self.context.iter().zip(&self.items).chain(theirs.iter().zip(&items)) {
            if *at < start && !fresh.contains(item.id.as_str()) {
                context.insert(*at, newest(item));
            }
        }
        let own = self.items.iter().skip(self.context.len()).filter(|i| !fresh.contains(i.id.as_str())).cloned();
        let joined = context.values().cloned().chain(body.iter().map(newest)).chain(own).collect();
        let had: HashSet<&str> = self.requests.iter().map(|r| r.id.as_str()).collect();
        let mut older: Vec<_> = requests.into_iter().filter(|r| !had.contains(r.id.as_str())).collect();
        older.append(&mut self.requests);
        self.requests = older;
        self.items = joined;
        self.start = start;
        self.context = if start > 0 { context.into_keys().collect() } else { Vec::new() };
        true
    }
}

impl Preview {
    /// What is being written after `message`. True when it changed.
    pub fn after(preview: &mut Option<Self>, message: &Value) -> bool {
        let next = match text(message, "type") {
            "snapshot" => message.get("preview").filter(|p| !p.is_null()).map(|p| Self { item_id: text(p, "item_id").into(), text: text(p, "text").into() }),
            "preview" => {
                let (id, new) = (text(message, "item_id"), text(message, "text"));
                let Some(offset) = number(message, "offset").filter(|_| !new.is_empty()) else { return false };
                if preview.as_ref().is_none_or(|p| p.item_id != id) {
                    *preview = Some(Self { item_id: id.into(), text: String::new() });
                }
                let Some(current) = preview else { return false };
                // Text that starts past the end follows a part that was lost: better shown than not.
                let have = utf16_len(&current.text) as u64;
                let Some(new) = unseen(&current.text, offset.min(have), new) else { return false };
                current.text.push_str(new);
                return true;
            }
            "item.added" if message.get("item").is_some_and(|i| i.is_object() && text(i, "parent_id").is_empty()) => None,
            _ => return false,
        };
        let changed = *preview != next;
        *preview = next;
        changed
    }
}

/// What of `new`, which starts at `offset` in UTF-16 units as JavaScript counts, comes after `have`.
fn unseen<'a>(have: &str, offset: u64, new: &'a str) -> Option<&'a str> {
    let skip = utf16_len(have).checked_sub(offset as usize)?;
    let mut units = 0;
    let (at, _) = new.char_indices().find(|(_, c)| {
        let here = units >= skip;
        units += c.len_utf16();
        here
    })?;
    Some(&new[at..])
}

fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

fn arcs<T: serde::de::DeserializeOwned + Default>(message: &Value, key: &str) -> Option<Vec<Arc<T>>> {
    Some(message.get(key)?.as_array()?.iter().map(|x| Arc::new(lenient(x))).collect())
}

fn indices(message: &Value) -> Vec<usize> {
    message.get("context").and_then(Value::as_array).into_iter().flatten().filter_map(|i| Some(i.as_u64()? as usize)).collect()
}

/// Adds `value` to the end, or in the place of the one with its id.
fn put<T: serde::de::DeserializeOwned + Default + PartialEq>(list: &mut Vec<Arc<T>>, value: &Value, id: impl Fn(&T) -> &String) -> bool {
    let new: T = lenient(value);
    match list.iter_mut().rfind(|x| id(x) == id(&new)) {
        Some(had) if **had == new => return false,
        Some(had) => *had = Arc::new(new),
        None => list.push(Arc::new(new)),
    }
    true
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message(id: &str, text: &str) -> Value {
        json!({ "id": id, "type": "assistant_message", "text": text })
    }

    fn snapshot(items: &[Value]) -> Value {
        json!({ "type": "snapshot", "thread": { "id": "th", "status": "idle" }, "items": items, "requests": [], "seq": items.len(), "preview": null })
    }

    fn started() -> Snapshot {
        let call = json!({ "id": "tc1", "type": "tool_call", "name": "Bash", "kind": "shell", "input": { "command": "ls" }, "status": "pending" });
        Snapshot::read(&snapshot(&[json!({ "id": "u1", "type": "user_message", "text": "hi" }), call, message("a1", "")])).unwrap()
    }

    fn event(kind: &str, seq: u64, rest: Value) -> Value {
        let mut event = json!({ "type": kind, "thread_id": "th", "seq": seq });
        event.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        event
    }

    fn delta(offset: u64, text: &str) -> Value {
        event("delta", 3, json!({ "item_id": "a1", "kind": "text", "offset": offset, "text": text }))
    }

    fn ids(s: &Snapshot) -> Vec<&str> {
        s.items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn adds_and_replaces_items_keeping_the_others() {
        let mut s = started();
        let first = s.items[0].clone();
        assert!(s.apply(&event("item.added", 4, json!({ "item": { "id": "n1", "type": "notice", "level": "info", "text": "x" } }))));
        assert_eq!((ids(&s), s.seq), (vec!["u1", "tc1", "a1", "n1"], 4));
        assert!(s.apply(&event("item.added", 5, json!({ "item": { "id": "tc1", "type": "tool_call", "status": "running" } }))));
        assert_eq!((ids(&s), s.items[1].status.as_str()), (vec!["u1", "tc1", "a1", "n1"], "running"));
        assert!(Arc::ptr_eq(&first, &s.items[0]));
    }

    #[test]
    fn patches_items() {
        let mut s = started();
        let patch = json!({ "status": "completed", "result": { "content": "a\nb" }, "command": "ls", "id": "other", "type": "notice" });
        assert!(s.apply(&event("item.updated", 4, json!({ "item_id": "tc1", "patch": patch }))));
        let item = &s.items[1];
        assert_eq!((item.id.as_str(), item.kind_of.as_str(), item.status.as_str(), item.command.as_deref()), ("tc1", "tool_call", "completed", Some("ls")));
        assert_eq!((item.result.as_ref().unwrap().content.as_str(), &item.input), ("a\nb", &json!({ "command": "ls" })));
        assert!(s.apply(&event("item.updated", 5, json!({ "item_id": "tc1", "patch": { "command": null } }))));
        assert_eq!(s.items[1].command, None);
        assert!(!s.apply(&event("item.updated", 6, json!({ "item_id": "tc1", "patch": { "status": "completed", "title": null } }))));
        assert!(!s.apply(&event("item.updated", 7, json!({ "item_id": "nope", "patch": { "text": "x" } }))));
        assert_eq!(s.seq, 7);
    }

    #[test]
    fn appends_deltas_once_without_counting_them() {
        let mut s = started();
        assert!(s.apply(&delta(0, "Hel")) && s.apply(&delta(3, "lo")));
        for seen in [delta(0, "Hel"), delta(3, "lo"), delta(1, "el"), delta(9, "p"), delta(5, "")] {
            assert!(!s.apply(&seen), "{seen}");
        }
        assert!(s.apply(&delta(3, "lo, world")));
        assert_eq!((s.items[2].text.as_str(), s.seq), ("Hello, world", 3));
        let of = |rest: Value| event("delta", 3, rest);
        assert!(!s.apply(&of(json!({ "item_id": "a1", "kind": "reasoning", "offset": 12, "text": "x" }))));
        assert!(!s.apply(&of(json!({ "item_id": "tc1", "kind": "text", "offset": 0, "text": "x" }))));
        assert!(!s.apply(&event("delta", 2, json!({ "item_id": "a1", "kind": "text", "offset": 12, "text": "x" }))));
    }

    #[test]
    fn counts_offsets_in_utf16_units() {
        let mut s = started();
        assert!(s.apply(&delta(0, "Kia ora 👋 ")));
        assert!(!s.apply(&delta(10, " ")), "👋 is two units, one more than its characters");
        assert!(s.apply(&delta(8, "👋 e hoa")));
        assert!(s.apply(&delta(16, "é")));
        assert_eq!(s.items[2].text, "Kia ora 👋 e hoaé");
        assert_eq!(unseen("a", 0, "👋b"), Some("b"), "cut in the middle of a pair");
    }

    #[test]
    fn opens_and_resolves_requests() {
        let mut s = started();
        let request = json!({ "id": "p1", "type": "permission", "name": "Bash", "input": {} });
        assert!(s.apply(&event("request.opened", 4, json!({ "request": request }))));
        assert!(s.apply(&event("request.opened", 5, json!({ "request": { "id": "q1", "type": "question", "questions": [{ "id": "a", "question": "?" }] } }))));
        assert!(s.apply(&event("request.resolved", 6, json!({ "request_id": "p1", "resolution": { "outcome": "allow" } }))));
        assert_eq!(s.requests.iter().map(|r| r.resolution.as_ref().map(|x| x.outcome.as_str())).collect::<Vec<_>>(), [Some("allow"), None]);
        assert_eq!(s.requests[1].questions[0].question, "?");
        assert!(!s.apply(&event("request.resolved", 7, json!({ "request_id": "nope", "resolution": { "outcome": "allow" } }))));
        assert!(s.apply(&event("request.opened", 8, json!({ "request": request }))));
        assert_eq!((s.requests.len(), &s.requests[0].resolution), (2, &None));
    }

    #[test]
    fn ignores_old_events_other_threads_and_what_it_cannot_read() {
        let mut s = started();
        let was = s.clone();
        let mut other = event("item.added", 4, json!({ "item": message("x", "") }));
        other["thread_id"] = json!("other");
        for ignored in [event("item.added", 3, json!({ "item": message("a1", "again") })), other, json!({ "type": "item.added" }), json!(null)] {
            assert!(!s.apply(&ignored));
            assert_eq!(s, was);
        }
        for (seq, kind) in [(4, "turn.paused"), (5, "item.added"), (6, "item.updated"), (7, "request.opened")] {
            assert!(!s.apply(&event(kind, seq, json!({}))));
            assert_eq!((s.seq, &s.items), (seq, &was.items));
        }
    }

    fn agent(id: &str, parent: Option<&str>) -> Value {
        json!({ "id": id, "type": "tool_call", "kind": "subagent", "status": "completed", "parent_id": parent })
    }

    /// Items m0 sa m2 sb(sa) m4 b1(sb) m6 tc(sa) m8 m9, windowed to the last two.
    fn windowed() -> Snapshot {
        let mut window = snapshot(&[agent("sa", None), agent("sb", Some("sa")), agent("tc", Some("sa")), message("m8", "8"), message("m9", "9")]);
        window["start"] = json!(8);
        window["context"] = json!([1, 3, 7]);
        window["requests"] = json!([{ "id": "p-sa", "tool_call_id": "tc" }]);
        window["seq"] = json!(20);
        Snapshot::read(&window).unwrap()
    }

    fn page(start: u64, context: &[u64], items: &[Value]) -> Value {
        json!({ "thread_id": "th", "start": start, "context": context, "items": items, "requests": [], "seq": 20 })
    }

    #[test]
    fn puts_pages_before_the_window_until_it_is_whole() {
        let mut s = windowed();
        let mut first = page(5, &[1, 3], &[agent("sa", None), agent("sb", Some("sa")), message("b1", ""), message("m6", ""), agent("tc", Some("sa"))]);
        first["requests"] = json!([{ "id": "p-old" }, { "id": "p-sa", "resolution": { "outcome": "deny" } }]);
        assert!(s.with_page(&first));
        assert_eq!((ids(&s), s.start, s.context.as_slice()), (vec!["sa", "sb", "b1", "m6", "tc", "m8", "m9"], 5, [1, 3].as_slice()));
        assert_eq!(s.requests.iter().map(|r| (r.id.as_str(), r.resolution.is_some())).collect::<Vec<_>>(), [("p-old", false), ("p-sa", false)]);
        assert!(s.with_page(&page(0, &[], &[message("m0", ""), agent("sa", None), message("m2", ""), agent("sb", Some("sa")), message("m4", "")])));
        assert_eq!(ids(&s), ["m0", "sa", "m2", "sb", "m4", "b1", "m6", "tc", "m8", "m9"]);
        assert_eq!((s.start, s.context.len(), s.seq), (0, 0, 20));
    }

    #[test]
    fn keeps_its_own_newer_version_of_a_paged_item() {
        let mut s = windowed();
        assert!(s.apply(&event("item.updated", 21, json!({ "item_id": "tc", "patch": { "status": "failed" } }))));
        assert!(s.with_page(&page(7, &[1], &[agent("sa", None), agent("tc", Some("sa"))])));
        assert_eq!((ids(&s), s.items[2].status.as_str()), (vec!["sa", "sb", "tc", "m8", "m9"], "failed"));
        assert_eq!(s.context, [1, 3]);
    }

    #[test]
    fn ignores_a_page_that_does_not_end_at_its_start() {
        let mut s = windowed();
        let was = s.clone();
        let mut other = page(7, &[], &[message("tc", "")]);
        other["thread_id"] = json!("other");
        for bad in [page(6, &[], &[message("m6", "")]), page(8, &[], &[]), other, json!({}), page(7, &[1, 2, 3], &[message("x", "")])] {
            assert!(!s.with_page(&bad));
            assert_eq!(s, was);
        }
    }

    #[test]
    fn follows_the_reply_being_written() {
        let mut p = None;
        let preview = |id: &str, offset: u64, text: &str| event("preview", 0, json!({ "item_id": id, "offset": offset, "text": text }));
        let said = |p: &Option<Preview>| p.as_ref().map(|p| p.text.clone());
        assert!(Preview::after(&mut p, &preview("s1", 0, "Hé👋")));
        assert!(Preview::after(&mut p, &preview("s1", 4, "lo")));
        assert!(!Preview::after(&mut p, &preview("s1", 4, "lo")));
        assert!(!Preview::after(&mut p, &preview("s1", 6, "")));
        assert!(Preview::after(&mut p, &preview("s1", 4, "lo, world")));
        assert_eq!(said(&p).as_deref(), Some("Hé👋lo, world"));
        assert!(Preview::after(&mut p, &preview("s2", 0, "Next")));
        assert_eq!(said(&p).as_deref(), Some("Next"));
        assert!(!Preview::after(&mut p, &event("item.added", 4, json!({ "item": { "id": "x", "parent_id": "sa" } }))));
        assert!(Preview::after(&mut p, &event("item.added", 5, json!({ "item": message("m", "Next") }))));
        assert_eq!(p, None);
        let mut whole = snapshot(&[]);
        whole["preview"] = json!({ "item_id": "s3", "text": "So far" });
        assert!(Preview::after(&mut p, &whole));
        assert_eq!(said(&p).as_deref(), Some("So far"));
    }
}
