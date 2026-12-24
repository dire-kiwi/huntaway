//! Which of the servers that updates installed is started (apps/desktop/src/shared/versions.ts). What it reads is
//! `state.json` in the data folder's `app`, which the server writes when it updates itself.

use std::cmp::Ordering;

use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
struct Version<'a> {
    parts: [u64; 3],
    /// What stands behind a `-`, by its dots.
    pre: Vec<&'a str>,
}

fn parse(said: &str) -> Option<Version<'_>> {
    let said = said.trim();
    let said = said.strip_prefix('v').unwrap_or(said);
    let fine = |tag: &str| !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let said = match said.split_once('+') {
        Some((said, build)) => fine(build).then_some(said)?,
        None => said,
    };
    let (numbers, pre) = match said.split_once('-') {
        Some((numbers, pre)) => (numbers, fine(pre).then(|| pre.split('.').collect())?),
        None => (said, Vec::new()),
    };
    let numbers: Vec<u64> = numbers.split('.').map(|n| n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse().ok()).flatten()).collect::<Option<_>>()?;
    Some(Version { parts: numbers.try_into().ok()?, pre })
}

pub fn is_version(said: &str) -> bool {
    parse(said).is_some()
}

/// How two versions stand to each other; nothing when one is none.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (parse(a)?, parse(b)?);
    // A release is newer than what led up to it.
    let whole = a.parts.cmp(&b.parts).then_with(|| a.pre.is_empty().cmp(&b.pre.is_empty()));
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u64>().ok()).flatten();
    let part = |(a, b): (&&str, &&str)| match (number(a), number(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.cmp(b),
    };
    let pre = || a.pre.iter().zip(&b.pre).map(part).find(|o| o.is_ne()).unwrap_or_else(|| a.pre.len().cmp(&b.pre.len()));
    Some(whole.then_with(pre))
}

fn bad(state: &Value) -> impl Iterator<Item = &str> {
    state["bad"].as_array().into_iter().flatten().filter_map(Value::as_str)
}

/// The versions that the state names, the one to start first in front.
pub fn named(state: &Value) -> impl Iterator<Item = &str> {
    ["trying", "current", "previous"].into_iter().filter_map(|key| state[key].as_str())
}

/// The installed version to start: none that failed before, and none older than the app.
pub fn choose(state: &Value, least: &str, skip: &[String], installed: impl Fn(&str) -> bool) -> Option<String> {
    let fits = |v: &&str| !bad(state).any(|b| b == *v) && !skip.iter().any(|s| s == v) && compare(v, least).is_some_and(Ordering::is_ge) && installed(v);
    named(state).find(fits).map(str::to_owned)
}

/// The state with `version` as one that didn't start.
pub fn mark_bad(state: Value, version: &str) -> Value {
    let mut state = if state.is_object() { state } else { json!({}) };
    let mut all: Vec<String> = bad(&state).map(str::to_owned).collect();
    if !all.iter().any(|b| b == version) {
        all.push(version.to_owned());
    }
    state["bad"] = json!(all);
    if state["trying"] == version {
        state["trying"] = Value::Null;
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_stand_in_their_order() {
        let rising = ["0.9.0", "1.0.0-1", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0", "v1.0.1", "1.10.0"];
        for pair in rising.windows(2) {
            assert_eq!(compare(pair[0], pair[1]), Some(Ordering::Less), "{pair:?}");
            assert_eq!(compare(pair[1], pair[0]), Some(Ordering::Greater), "{pair:?}");
        }
        assert_eq!(compare("1.2.3+a", " v1.2.3+b "), Some(Ordering::Equal));
        for none in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.3-", "1.+2.3", "../1.2.3", "1.2.3-a/b"] {
            assert_eq!(compare(none, "1.0.0"), None, "{none}");
        }
    }

    #[test]
    fn the_newest_that_may_run_is_started_and_one_that_failed_is_not() {
        let state = json!({ "trying": "0.4.0", "current": "0.3.0", "previous": "0.2.0", "bad": ["0.1.5"] });
        let all = |_: &str| true;
        assert_eq!(choose(&state, "0.1.0", &[], all).as_deref(), Some("0.4.0"));
        assert_eq!(choose(&state, "0.1.0", &["0.4.0".into()], all).as_deref(), Some("0.3.0"));
        assert_eq!(choose(&state, "0.1.0", &[], |v| v == "0.2.0").as_deref(), Some("0.2.0"));
        assert_eq!(choose(&state, "0.5.0", &[], all), None, "the app's own is newer");
        assert_eq!(choose(&Value::Null, "0.1.0", &[], all), None);

        let marked = mark_bad(state, "0.4.0");
        assert_eq!(marked, json!({ "trying": null, "current": "0.3.0", "previous": "0.2.0", "bad": ["0.1.5", "0.4.0"] }));
        assert_eq!(choose(&marked, "0.1.0", &[], all).as_deref(), Some("0.3.0"));
        assert_eq!(mark_bad(Value::Null, "0.3.0"), json!({ "bad": ["0.3.0"] }));
        assert_eq!(mark_bad(marked.clone(), "0.4.0"), marked);
    }
}
