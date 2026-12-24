//! Merging what hosts say of one setting. Each entry counts the changes of it each host has seen (`vv`), so one that has
//! seen all of another's is newer; of two made apart the later wins, and the value that lost is kept for the user.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::contract::types::{SyncEntry, SyncLost};
use crate::error::{Res, invalid};
use crate::platform::json;
use crate::platform::time;

const MAX_LOST: usize = 10;
const MAX_ENTRIES: usize = 5000;
const MAX_VALUE: usize = 256 * 1024;
const MAX_NAME: usize = 500;
const MAX_HOST: usize = 200;

/// A value as every host writes it: its keys in order.
pub fn canon(v: &Value) -> String {
    match v {
        Value::Array(all) => format!("[{}]", all.iter().map(canon).collect::<Vec<_>>().join(",")),
        Value::Object(all) => {
            let mut keys: Vec<&String> = all.keys().collect();
            keys.sort();
            let pairs: Vec<String> = keys.into_iter().map(|k| format!("{}:{}", Value::from(k.as_str()), canon(&all[k]))).collect();
            format!("{{{}}}", pairs.join(","))
        }
        // As JavaScript has one kind of number.
        #[allow(clippy::cast_possible_truncation, reason = "it is whole and small")]
        Value::Number(n) => match n.as_f64().filter(|f| n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15) {
            Some(whole) => (whole as i64).to_string(),
            None => n.to_string(),
        },
        v => v.to_string(),
    }
}
pub fn parse(text: &str) -> Value {
    json::from_str(text).unwrap_or(Value::Null)
}

type Seen = BTreeMap<String, i64>;
fn covers(a: &Seen, b: &Seen) -> bool {
    b.iter().all(|(host, n)| a.get(host).unwrap_or(&0) >= n)
}

fn stamp(e: &SyncEntry) -> SyncLost {
    SyncLost { value: e.value.clone(), by: e.changed_by.clone(), at: e.changed_at.clone(), since: Some(e.since.clone()) }
}
/// Whether the first is the later one. Of two from before the hosts synced, that of the host that began first is.
fn is_later(a: &SyncLost, b: &SyncLost) -> bool {
    let since = |l: &'_ SyncLost| l.since.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "9".into());
    if a.at != b.at {
        return a.at > b.at;
    }
    if a.at.is_empty() && since(a) != since(b) {
        return since(a) < since(b);
    }
    if a.by == b.by { canon(&a.value) >= canon(&b.value) } else { a.by > b.by }
}
fn lost_to(winner: &Value, all: impl IntoIterator<Item = SyncLost>) -> Vec<SyncLost> {
    let won = canon(winner);
    let mut by_value: BTreeMap<String, SyncLost> = BTreeMap::new();
    for lost in all {
        let key = canon(&lost.value);
        if key != won && by_value.get(&key).is_none_or(|had| is_later(&lost, had)) {
            by_value.insert(key, lost);
        }
    }
    let mut all: Vec<SyncLost> = by_value.into_values().collect();
    all.sort_by(|a, b| if is_later(a, b) { Ordering::Less } else { Ordering::Greater });
    all.truncate(MAX_LOST);
    all
}

/// The two as one, or none when what is here says all that came.
pub fn merged(here: Option<&SyncEntry>, came: &SyncEntry) -> Option<SyncEntry> {
    let Some(here) = here else { return Some(came.clone()) };
    let (ours, theirs) = (covers(&here.vv, &came.vv), covers(&came.vv, &here.vv));
    if ours != theirs {
        return theirs.then(|| came.clone());
    }
    let (won, lost) = if is_later(&stamp(here), &stamp(came)) { (here, came) } else { (came, here) };
    let mut vv = here.vv.clone();
    for (host, n) in &came.vv {
        let had = vv.entry(host.clone()).or_default();
        *had = (*had).max(*n);
    }
    let all = won.lost.iter().chain(&lost.lost).cloned().chain([stamp(lost)]);
    let new = SyncEntry { vv, lost: lost_to(&won.value, all), ..won.clone() };
    let key = |e: &SyncEntry| canon(&serde_json::to_value(e).unwrap_or_default());
    (key(&new) != key(here)).then_some(new)
}

/// Entries from another host, when they are as they should be.
pub fn checked(entries: Vec<SyncEntry>) -> Res<Vec<SyncEntry>> {
    let no = |why: String| Err(invalid("entries", why));
    // As hosts write it: another way of writing the same time would sort otherwise.
    let is_time = |t: &str| t.is_empty() || time::parse(t).is_some_and(|ms| time::iso(ms) == t);
    let is_host = |h: &str| !h.is_empty() && h.len() <= MAX_HOST;
    if entries.len() > MAX_ENTRIES {
        return no(format!("at most {MAX_ENTRIES} entries"));
    }
    for e in &entries {
        if e.name.is_empty() || e.name.len() > MAX_NAME {
            return no("an entry needs a name".into());
        }
        let bad = |what: &str| no(format!("{}: {what}", e.name));
        if !e.vv.iter().all(|(host, n)| is_host(host) && (1..=(1 << 53) - 1).contains(n)) {
            return bad("vv must be an object of counters by host id");
        }
        if !is_time(&e.changed_at) || !is_host(&e.changed_by) {
            return bad("changed_at must be a time and changed_by a host id");
        }
        if !is_time(&e.since) {
            return bad("since must be a time");
        }
        if canon(&e.value).len() > MAX_VALUE {
            return bad("its value is too long");
        }
        if e.lost.len() > MAX_LOST {
            return bad(&format!("lost must be a list of at most {MAX_LOST}"));
        }
        let fine = |l: &SyncLost| is_time(&l.at) && is_time(l.since.as_deref().unwrap_or_default()) && is_host(&l.by) && canon(&l.value).len() <= MAX_VALUE;
        if !e.lost.iter().all(fine) {
            return bad("lost must be a list of {value, by, at}");
        }
    }
    let tidy = |l: SyncLost| SyncLost { since: Some(l.since.unwrap_or_default()), ..l };
    Ok(entries.into_iter().map(|e| SyncEntry { lost: e.lost.into_iter().map(tidy).collect(), ..e }).collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const T1: &str = "2026-11-11T10:00:00.000Z";
    const T2: &str = "2026-11-11T11:00:00.000Z";
    const T3: &str = "2026-11-11T12:00:00.000Z";

    fn entry(value: &str, vv: &[(&str, i64)], at: &str, by: &str) -> SyncEntry {
        SyncEntry {
            name: "global/default_model".into(),
            value: json!(value),
            vv: vv.iter().map(|(h, n)| ((*h).to_owned(), *n)).collect(),
            changed_at: at.into(),
            changed_by: by.into(),
            ..SyncEntry::default()
        }
    }
    fn both(a: &SyncEntry, b: &SyncEntry) -> SyncEntry {
        merged(Some(a), b).unwrap_or_else(|| a.clone())
    }
    fn lost(e: &SyncEntry) -> Vec<String> {
        e.lost.iter().map(|l| format!("{}@{}@{}", l.value.as_str().unwrap(), l.by, l.at)).collect()
    }

    #[test]
    fn catching_up_is_not_a_conflict() {
        let (old, new) = (entry("opus", &[("a", 1)], T1, "a"), entry("sonnet", &[("a", 2), ("b", 1)], T2, "b"));
        assert_eq!((both(&old, &new), merged(Some(&new), &old), merged(Some(&new), &new.clone())), (new.clone(), None, None));
        assert_eq!(both(&entry("haiku", &[("a", 1)], T3, "a"), &new), new);
    }

    #[test]
    fn of_two_made_apart_the_later_wins() {
        let (a, b) = (entry("opus", &[("a", 2), ("b", 1)], T2, "a"), entry("sonnet", &[("a", 1), ("b", 2)], T3, "b"));
        let m = both(&a, &b);
        assert_eq!((m.value.as_str(), m.vv["a"], m.vv["b"], lost(&m)), (Some("sonnet"), 2, 2, vec![format!("opus@a@{T2}")]));
        assert_eq!((both(&b, &a), merged(Some(&m), &a), merged(Some(&m), &b)), (m.clone(), None, None));
        assert_eq!(both(&entry("opus", &[("a", 2)], T2, "a"), &entry("sonnet", &[("b", 2)], T2, "b")).value, "sonnet");
        assert!(both(&entry("opus", &[("a", 2)], T2, "a"), &entry("opus", &[("b", 2)], T3, "b")).lost.is_empty());
        let next = entry("haiku", &[("a", 3), ("b", 2)], T3, "a");
        assert_eq!(both(&m, &next), next);
    }

    #[test]
    fn the_order_hosts_merge_in_makes_no_difference() {
        let all = [
            entry("opus", &[("a", 1)], T1, "a"),
            entry("sonnet", &[("b", 1)], T3, "b"),
            entry("haiku", &[("c", 1)], T2, "c"),
            entry("sonnet", &[("d", 1)], "", "d"),
        ];
        let in_order = |o: [usize; 4]| o[1..].iter().fold(all[o[0]].clone(), |m, i| both(&m, &all[*i]));
        let first = in_order([0, 1, 2, 3]);
        for order in [[3, 2, 1, 0], [1, 3, 0, 2], [2, 0, 3, 1]] {
            assert_eq!(in_order(order), first);
        }
        assert_eq!(both(&both(&all[0], &all[1]), &both(&all[2], &all[3])), first);
        assert_eq!((first.value.as_str(), lost(&first)), (Some("sonnet"), vec![format!("haiku@c@{T2}"), format!("opus@a@{T1}")]));
    }

    #[test]
    fn of_two_from_before_sync_the_first_to_sync_wins() {
        let since = |e: SyncEntry, at: &str| SyncEntry { since: at.into(), ..e };
        let first = since(entry("opus", &[("a", 1)], "", "a"), T1);
        for by in ["z", "0"] {
            let other = since(entry("haiku", &[(by, 1)], "", by), T2);
            let m = both(&first, &other);
            assert_eq!((m.value.as_str(), m.since.as_str(), both(&other, &first)), (Some("opus"), T1, m.clone()));
            assert_eq!(m.lost[0].since.as_deref(), Some(T2));
        }
        assert_eq!(both(&first, &entry("fable", &[("z", 2)], T3, "z")).value, "fable");
    }

    #[test]
    fn entries_from_another_host_are_checked() {
        let fine = entry("opus", &[("a", 1)], T1, "a");
        assert_eq!(checked(vec![fine.clone()]).unwrap(), std::slice::from_ref(&fine));
        let bad = [
            SyncEntry { vv: BTreeMap::from([("a".into(), -1)]), ..fine.clone() },
            SyncEntry { changed_at: "tomorrow".into(), ..fine.clone() },
            SyncEntry { name: String::new(), ..fine.clone() },
            SyncEntry { lost: vec![SyncLost::default()], ..fine },
        ];
        for one in bad {
            assert!(checked(vec![one.clone()]).is_err(), "{one:?}");
        }
        assert_eq!(canon(&json!({"b": [1, 2.0, {"d": "x", "c": null}], "a": true})), r#"{"a":true,"b":[1,2,{"c":null,"d":"x"}]}"#);
        assert_eq!(canon(&json!("a \"quoted\"\nline")), r#""a \"quoted\"\nline""#);
    }
}
