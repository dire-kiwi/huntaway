//! The merge of settings sync (apps/server/src/hosts/settingsSync/merge.ts; inventory 05 §9, Settings sync), as plain
//! functions, ported as they are: subtle and already right (docs/plan/08-hosts.md).
//!
//! Each synced field has an entry: its value and a version vector (a counter per host that changed it). Merging two
//! entries of a field:
//! - one whose vector covers the other's has seen every change the other has, and is kept: a host that was away
//!   catches up, and nothing is a conflict;
//! - two that neither covers were changed apart. The later change wins (by its host's clock, then by host id), the
//!   vectors join, and the value that lost is kept on the entry (`lost`) for the user to pick instead. Any later
//!   change to the field drops what was lost.
//!
//! A value a host had before it synced, or set while sync was off there, has no time: any change made on a syncing host
//! wins over it, and of two such values the one whose host began to sync first (`since`) does. Merging is idempotent,
//! commutative and associative (for changes made apart).

use std::collections::BTreeMap;

use huntaway_protocol::contracts::{SyncEntry, SyncLost};
use indexmap::IndexMap;
use serde_json::Value;

/// A version vector: how many times each host (by id) has changed a field.
pub type Vv = IndexMap<String, i64>;

/// How many lost values an entry keeps (the latest).
pub const MAX_LOST: usize = 10;
/// The most entries taken in one merge, and the longest value (as JSON).
pub const MAX_ENTRIES: usize = 5000;
pub const MAX_VALUE: usize = 256 * 1024;
/// The longest entry name and host id taken.
pub const MAX_NAME: usize = 500;
pub const MAX_HOST: usize = 200;

/// A number as JavaScript's `JSON.stringify` writes it: an integral float without its `.0`.
fn js_number(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    match n.as_f64() {
        Some(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i128),
        Some(f) if f.is_finite() => {
            let s = n.to_string();
            // JS writes an exponent with its sign: 1e+21, 1e-7.
            match s.split_once('e') {
                Some((m, e)) if !e.starts_with('-') && !e.starts_with('+') => format!("{m}e+{e}"),
                _ => s,
            }
        }
        _ => "null".into(),
    }
}

/// A value's JSON with its keys sorted at every level, so that two hosts write the same value the same way.
pub fn canon(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => js_number(n),
        Value::String(s) => serde_json::to_string(s).expect("a string encodes"),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canon).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            let parts: Vec<String> = sorted
                .into_iter()
                .map(|(k, x)| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).expect("a key encodes"),
                        canon(x)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

/// Canonical JSON of anything that serializes.
pub fn canon_of(v: &impl serde::Serialize) -> String {
    canon(&serde_json::to_value(v).unwrap_or(Value::Null))
}

/// JSON text as a value; null for text that is not JSON.
pub fn parse_json(text: &str) -> Value {
    huntaway_protocol::json_text::from_str(text).unwrap_or(Value::Null)
}

/// Whether vector `a` has every change `b` has.
pub fn covers(a: &Vv, b: &Vv) -> bool {
    b.iter()
        .all(|(host, n)| a.get(host).copied().unwrap_or(0) >= *n)
}

/// Two vectors joined, their hosts sorted.
pub fn join(a: &Vv, b: &Vv) -> Vv {
    let mut hosts: Vec<&String> = a.keys().chain(b.keys()).collect();
    hosts.sort();
    hosts.dedup();
    hosts
        .into_iter()
        .map(|h| {
            let n = a
                .get(h)
                .copied()
                .unwrap_or(0)
                .max(b.get(h).copied().unwrap_or(0));
            (h.clone(), n)
        })
        .collect()
}

/// A value with who set it and when: an entry's, or one that lost.
fn stamp(e: &SyncEntry) -> SyncLost {
    SyncLost {
        value: e.value.clone(),
        by: e.changed_by.clone(),
        at: e.changed_at.clone(),
        since: Some(e.since.clone()),
    }
}

/// Whether change `a` wins over `b` (a total order). A change with a time beats a value from before its host synced
/// (no time), and the later of two with times wins. Between two values from before sync, the one whose host began to
/// sync first wins. Then host id, then the value.
fn later(a: &SyncLost, b: &SyncLost) -> bool {
    if a.at != b.at {
        return a.at > b.at;
    }
    // (No time for when it began, as from nothing that's written here: after any that has one.)
    let sa = a.since.as_deref().filter(|s| !s.is_empty()).unwrap_or("9");
    let sb = b.since.as_deref().filter(|s| !s.is_empty()).unwrap_or("9");
    if a.at.is_empty() && sa != sb {
        return sa < sb;
    }
    if a.by != b.by {
        return a.by > b.by;
    }
    canon(&a.value) >= canon(&b.value)
}

/// The values that lost to `winner`, one per value (its latest loss), the latest `MAX_LOST`, in a fixed order.
fn lost_to(winner: &Value, all: Vec<SyncLost>) -> Vec<SyncLost> {
    let won = canon(winner);
    let mut by_value: IndexMap<String, SyncLost> = IndexMap::new();
    for l in all {
        let k = canon(&l.value);
        if k == won {
            continue;
        }
        match by_value.get(&k) {
            Some(have) if !later(&l, have) => {}
            _ => {
                by_value.insert(k, l);
            }
        }
    }
    let mut out: Vec<SyncLost> = by_value.into_values().collect();
    // JS's sort with a comparator of -1 or 1 (never 0): a stable merge sort over `later`.
    out.sort_by(|a, b| {
        if later(a, b) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    out.truncate(MAX_LOST);
    out
}

fn same_entry(a: &SyncEntry, b: &SyncEntry) -> bool {
    let key = |e: &SyncEntry| {
        canon(&serde_json::json!([
            e.value,
            e.vv,
            e.changed_at,
            e.changed_by,
            e.since,
            e.lost
        ]))
    };
    key(a) == key(b)
}

/// What a host that has `local` for a field keeps once it hears of `incoming`: None when that is `local` itself (nothing
/// changes), else the entry to keep.
pub fn merge_entry(local: Option<&SyncEntry>, incoming: &SyncEntry) -> Option<SyncEntry> {
    let Some(local) = local else {
        return Some(incoming.clone());
    };
    let ours = covers(&local.vv, &incoming.vv);
    let theirs = covers(&incoming.vv, &local.vv);
    if ours && !theirs {
        return None;
    }
    if theirs && !ours {
        return Some(incoming.clone());
    }
    // Changed apart (or, for vectors that are equal, the same entry: merging it changes nothing).
    let (w, l) = if later(&stamp(local), &stamp(incoming)) {
        (local, incoming)
    } else {
        (incoming, local)
    };
    let mut all: Vec<SyncLost> = w.lost.clone();
    all.extend(l.lost.iter().cloned());
    all.push(stamp(l));
    let merged = SyncEntry {
        name: local.name.clone(),
        value: w.value.clone(),
        vv: join(&local.vv, &incoming.vv),
        changed_at: w.changed_at.clone(),
        changed_by: w.changed_by.clone(),
        since: w.since.clone(),
        lost: lost_to(&w.value, all),
    };
    if same_entry(&merged, local) {
        None
    } else {
        Some(merged)
    }
}

/// `merge_entry` as the TS returns it: the entry kept, `local` itself when nothing changes.
pub fn merged(local: Option<&SyncEntry>, incoming: &SyncEntry) -> SyncEntry {
    match merge_entry(local, incoming) {
        Some(e) => e,
        None => local.expect("only a local entry is kept as it is").clone(),
    }
}

fn is_time(t: &str) -> bool {
    if t.is_empty() {
        return true;
    }
    let b = t.as_bytes();
    let digits = |r: std::ops::Range<usize>| r.into_iter().all(|i| b[i].is_ascii_digit());
    b.len() == 24
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
        && b[19] == b'.'
        && digits(20..23)
        && b[23] == b'Z'
}

/// A host id as an entry may name one. Lengths are JavaScript's: UTF-16 code units.
fn is_host(h: &str) -> bool {
    !h.is_empty() && h.encode_utf16().count() <= MAX_HOST
}

const MAX_SAFE: i64 = 9_007_199_254_740_991;

/// Why `entries` (another host's) can't be taken, or None when they can (the old `parse_entries`' limits).
pub fn entries_problem(entries: &[SyncEntry]) -> Option<String> {
    if entries.len() > MAX_ENTRIES {
        return Some(format!("at most {MAX_ENTRIES} entries"));
    }
    for e in entries {
        if e.name.is_empty() || e.name.encode_utf16().count() > MAX_NAME {
            return Some("an entry needs a name".into());
        }
        let bad = |what: &str| Some(format!("{}: {what}", e.name));
        if !e
            .vv
            .iter()
            .all(|(h, n)| is_host(h) && *n >= 1 && *n <= MAX_SAFE)
        {
            return bad("vv must be an object of counters by host id");
        }
        if !is_time(&e.changed_at) || !is_host(&e.changed_by) {
            return bad("changed_at must be a time and changed_by a host id");
        }
        if !is_time(&e.since) {
            return bad("since must be a time");
        }
        if canon(&e.value).encode_utf16().count() > MAX_VALUE {
            return bad("its value is too long");
        }
        if e.lost.len() > MAX_LOST {
            return bad(&format!("lost must be a list of at most {MAX_LOST}"));
        }
        if !e.lost.iter().all(|l| {
            is_time(&l.at)
                && is_time(l.since.as_deref().unwrap_or(""))
                && is_host(&l.by)
                && canon(&l.value).encode_utf16().count() <= MAX_VALUE
        }) {
            return bad("lost must be a list of {value, by, at}");
        }
    }
    None
}

/// An entry as taken: every lost value with its `since` ("" when it came without one).
fn tidy(e: &SyncEntry) -> SyncEntry {
    SyncEntry {
        name: e.name.clone(),
        value: e.value.clone(),
        vv: e.vv.clone(),
        changed_at: e.changed_at.clone(),
        changed_by: e.changed_by.clone(),
        since: e.since.clone(),
        lost: e
            .lost
            .iter()
            .map(|l| SyncLost {
                value: l.value.clone(),
                by: l.by.clone(),
                at: l.at.clone(),
                since: Some(l.since.clone().unwrap_or_default()),
            })
            .collect(),
    }
}

/// Why entries can't be taken: the `Invalid` of field `entries`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntriesInvalid(pub String);

/// Entries as another host sent them, checked.
pub fn check_entries(entries: &[SyncEntry]) -> Result<Vec<SyncEntry>, EntriesInvalid> {
    match entries_problem(entries) {
        None => Ok(entries.iter().map(tidy).collect()),
        Some(p) => Err(EntriesInvalid(p)),
    }
}

/// Entries of unknown shape (a host's answer), decoded and checked.
pub fn parse_entries(input: &Value) -> Result<Vec<SyncEntry>, EntriesInvalid> {
    let entries: Vec<SyncEntry> = serde_json::from_value(input.clone()).map_err(|_| {
        EntriesInvalid(
            "entries must be a list of {name, value, vv, changed_at, changed_by, since, lost}"
                .into(),
        )
    })?;
    check_entries(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const T1: &str = "2026-11-11T10:00:00.000Z";
    const T2: &str = "2026-11-11T11:00:00.000Z";
    const T3: &str = "2026-11-11T12:00:00.000Z";

    fn vv(pairs: &[(&str, i64)]) -> Vv {
        pairs.iter().map(|(h, n)| (h.to_string(), *n)).collect()
    }

    fn entry(value: &str, v: &[(&str, i64)], at: &str, by: &str, lost: Vec<SyncLost>) -> SyncEntry {
        SyncEntry {
            name: "global/default_model".into(),
            value: json!(value),
            vv: vv(v),
            changed_at: at.into(),
            changed_by: by.into(),
            since: "".into(),
            lost,
        }
    }

    #[test]
    fn a_kept_value_with_half_an_emoji_in_it_isnt_null() {
        assert_eq!(parse_json(r#""cut \ud83d""#), json!("cut \u{fffd}"));
        assert_eq!(parse_json("nope"), Value::Null);
    }

    fn lost(value: &str, by: &str, at: &str) -> SyncLost {
        SyncLost {
            value: json!(value),
            by: by.into(),
            at: at.into(),
            since: Some("".into()),
        }
    }

    fn fold(entries: &[&SyncEntry]) -> SyncEntry {
        let mut m: Option<SyncEntry> = None;
        for e in entries {
            m = Some(merged(m.as_ref(), e));
        }
        m.unwrap()
    }

    /// Entries compared as the TS's `deepStrictEqual` does: by value, keys in any order.
    fn same(a: &SyncEntry, b: &SyncEntry) -> bool {
        canon_of(a) == canon_of(b)
    }

    #[test]
    fn an_entry_that_has_seen_the_others_changes_is_kept() {
        let old = entry("opus", &[("a", 1)], T1, "a", vec![]);
        let newer = entry("sonnet", &[("a", 2), ("b", 1)], T2, "b", vec![]);
        assert_eq!(merge_entry(Some(&old), &newer), Some(newer.clone()));
        assert_eq!(merge_entry(Some(&newer), &old), None);
        assert_eq!(merge_entry(Some(&newer), &newer.clone()), None);
        assert_eq!(merge_entry(None, &old), Some(old.clone()));
        // Even when the one that's behind has the later clock.
        let behind = entry("haiku", &[("a", 1)], T3, "a", vec![]);
        assert_eq!(merge_entry(Some(&behind), &newer), Some(newer));
    }

    #[test]
    fn two_changes_made_apart_the_later_wins_and_the_loser_is_kept() {
        let a = entry("opus", &[("a", 2), ("b", 1)], T2, "a", vec![]);
        let b = entry("sonnet", &[("a", 1), ("b", 2)], T3, "b", vec![]);
        let m = merged(Some(&a), &b);
        assert!(same(
            &m,
            &entry(
                "sonnet",
                &[("a", 2), ("b", 2)],
                T3,
                "b",
                vec![lost("opus", "a", T2)]
            )
        ));
        assert!(same(&merged(Some(&b), &a), &m));
        assert_eq!(merge_entry(Some(&m), &a), None);
        assert_eq!(merge_entry(Some(&m), &b), None);
        let tie = merged(
            Some(&entry("opus", &[("a", 2)], T2, "a", vec![])),
            &entry("sonnet", &[("b", 2)], T2, "b", vec![]),
        );
        assert_eq!(tie.value, json!("sonnet"));
        let same_value = merged(
            Some(&entry("opus", &[("a", 2)], T2, "a", vec![])),
            &entry("opus", &[("b", 2)], T3, "b", vec![]),
        );
        assert!(same(
            &same_value,
            &entry("opus", &[("a", 2), ("b", 2)], T3, "b", vec![])
        ));
        let next = entry("haiku", &[("a", 3), ("b", 2)], T3, "a", vec![]);
        assert_eq!(merge_entry(Some(&m), &next), Some(next));
    }

    #[test]
    fn hosts_end_up_with_the_same_entry_whatever_order_they_merge_in() {
        let es = [
            entry("opus", &[("a", 1)], T1, "a", vec![]),
            entry("sonnet", &[("b", 1)], T3, "b", vec![]),
            entry("haiku", &[("c", 1)], T2, "c", vec![]),
            entry("sonnet", &[("d", 1)], "", "d", vec![]),
        ];
        let orders = [[0, 1, 2, 3], [3, 2, 1, 0], [1, 3, 0, 2], [2, 0, 3, 1]];
        let mut results: Vec<SyncEntry> = orders
            .iter()
            .map(|o| fold(&o.iter().map(|i| &es[*i]).collect::<Vec<_>>()))
            .collect();
        results.push(merged(
            Some(&merged(Some(&es[0]), &es[1])),
            &merged(Some(&es[2]), &es[3]),
        ));
        for r in &results {
            assert!(same(r, &results[0]), "{}", canon_of(r));
        }
        assert_eq!(results[0].value, json!("sonnet"));
        assert_eq!(canon_of(&results[0].vv), r#"{"a":1,"b":1,"c":1,"d":1}"#);
        let values: Vec<&Value> = results[0].lost.iter().map(|l| &l.value).collect();
        assert_eq!(values, vec![&json!("haiku"), &json!("opus")]);
    }

    #[test]
    fn of_two_values_from_before_sync_the_host_that_began_first_wins() {
        let mut first = entry("opus", &[("a", 1)], "", "a", vec![]);
        first.since = T1.into();
        let mut joiner = entry("haiku", &[("z", 1)], "", "z", vec![]);
        joiner.since = T2.into();
        let mut early = entry("haiku", &[("0", 1)], "", "0", vec![]);
        early.since = T2.into();
        for other in [&joiner, &early] {
            let m = merged(Some(&first), other);
            assert_eq!(m.value, json!("opus"));
            assert_eq!(m.since, T1);
            let lost: Vec<(Value, Option<String>)> = m
                .lost
                .iter()
                .map(|l| (l.value.clone(), l.since.clone()))
                .collect();
            assert_eq!(lost, vec![(json!("haiku"), Some(T2.to_owned()))]);
            assert!(same(&merged(Some(other), &first), &m));
        }
        assert_eq!(
            merged(Some(&first), &entry("fable", &[("z", 2)], T3, "z", vec![])).value,
            json!("fable")
        );
    }

    #[test]
    fn entries_from_another_host_are_checked() {
        let ok = entry("opus", &[("a", 1)], T1, "a", vec![]);
        let as_value = serde_json::to_value(&ok).unwrap();
        assert_eq!(parse_entries(&json!([as_value])).unwrap(), vec![ok.clone()]);
        let broken = |key: &str, v: Value| {
            let mut e = serde_json::to_value(&ok).unwrap();
            e[key] = v;
            json!([e])
        };
        for bad in [
            broken("vv", json!({"a": -1})),
            broken("vv", json!([])),
            broken("changed_at", json!("tomorrow")),
            broken("name", json!("")),
            broken("lost", json!([{}])),
        ] {
            assert!(parse_entries(&bad).is_err(), "{bad}");
        }
        assert!(parse_entries(&json!({})).is_err());
    }

    #[test]
    fn canonical_json_sorts_keys_at_every_level() {
        assert_eq!(
            canon(&json!({"b": [1, {"d": "x", "c": null}], "a": true})),
            r#"{"a":true,"b":[1,{"c":null,"d":"x"}]}"#
        );
        assert_eq!(
            canon(&json!("a \"quoted\"\nline")),
            r#""a \"quoted\"\nline""#
        );
        assert_eq!(canon(&json!(1.0)), "1");
        assert_eq!(canon(&json!(1.5)), "1.5");
    }

    // The algebra, over entries made the way hosts make them (merge.test.ts's properties), every history.
    const VALUES: [&str; 3] = ["opus", "sonnet", "haiku"];
    const TIMES: [&str; 4] = ["", T1, T2, T3];
    const SINCES: [&str; 2] = [T1, T2];

    fn of_history(a: i64, b: i64, c: i64, last: usize) -> Option<SyncEntry> {
        let hosts = ["a", "b", "c"];
        let counts = [a, b, c];
        let mut v = Vv::new();
        for (h, n) in hosts.iter().zip(counts) {
            if n > 0 {
                v.insert(h.to_string(), n);
            }
        }
        let by = if v.contains_key(hosts[last]) {
            hosts[last].to_owned()
        } else {
            v.keys().next()?.clone()
        };
        let k = (a * 9 + b * 3 + c) as usize
            + match by.as_str() {
                "a" => 0,
                "b" => 27,
                _ => 54,
            };
        let at = TIMES[k % TIMES.len()];
        Some(SyncEntry {
            name: "global/default_model".into(),
            value: json!(VALUES[k % VALUES.len()]),
            vv: v,
            changed_at: at.into(),
            changed_by: by,
            since: if at.is_empty() {
                SINCES[k % 2].into()
            } else {
                "".into()
            },
            lost: vec![],
        })
    }

    fn histories() -> Vec<SyncEntry> {
        let mut out = vec![];
        for a in 0..3 {
            for b in 0..3 {
                for c in 0..3 {
                    for last in 0..3 {
                        out.extend(of_history(a, b, c, last));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn merging_is_idempotent_commutative_and_settles() {
        let hs = histories();
        for e in &hs {
            assert_eq!(merge_entry(Some(e), &e.clone()), None);
        }
        for a in &hs {
            for b in &hs {
                assert_eq!(canon_of(&merged(Some(a), b)), canon_of(&merged(Some(b), a)));
                let m = merged(Some(a), b);
                assert_eq!(merge_entry(Some(&m), a), None);
                assert_eq!(merge_entry(Some(&m), b), None);
            }
        }
    }

    #[test]
    fn changes_made_apart_merge_to_one_entry_in_any_grouping_and_order() {
        // Every change apart is (host, n, value, at, since); three of them on hosts of their own, sampled.
        let mut changes = vec![];
        for host in ["a", "b", "c"] {
            for n in 0..3 {
                for value in VALUES {
                    for at in TIMES {
                        for since in SINCES {
                            changes.push((host, n, value, at, since));
                        }
                    }
                }
            }
        }
        let apart = |c: &(&str, i64, &str, &str, &str), i: usize| SyncEntry {
            name: "global/default_model".into(),
            value: json!(c.2),
            vv: vv(&[(&format!("{}{i}", c.0), c.1 + 1)]),
            changed_at: c.3.into(),
            changed_by: format!("{}{i}", c.0),
            since: if c.3.is_empty() {
                c.4.into()
            } else {
                "".into()
            },
            lost: vec![],
        };
        // A fixed xorshift, so a failure is the same every run.
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % changes.len() as u64) as usize
        };
        for _ in 0..20_000 {
            let (x, y, z) = (next(), next(), next());
            let (a, b, c) = (
                apart(&changes[x], 0),
                apart(&changes[y], 1),
                apart(&changes[z], 2),
            );
            let m = |p: &SyncEntry, q: &SyncEntry| merged(Some(p), q);
            let all = [
                m(&m(&a, &b), &c),
                m(&a, &m(&b, &c)),
                m(&m(&c, &a), &b),
                m(&b, &m(&c, &a)),
                m(&m(&b, &c), &a),
            ]
            .map(|e| canon_of(&e));
            assert!(all.iter().all(|e| *e == all[0]), "{all:?}");
        }
    }
}
