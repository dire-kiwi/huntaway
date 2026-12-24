//! What agents are told. The texts are the ones of the server in TypeScript: `texts` is written from them by
//! `prompts.mjs`, but for `memory` and `pull_requests`, which come by hand with their areas.

pub mod memory;
pub mod pull_requests;
mod texts;

pub use texts::*;

/// How long a text is in JavaScript, which the lengths in the prompts' code are of.
fn utf16(s: &str) -> i64 {
    i64::try_from(s.encode_utf16().count()).unwrap_or(i64::MAX)
}
/// A text without its last characters.
fn drop_last(s: &str, n: usize) -> String {
    let mut chars = s.chars();
    for _ in 0..n {
        chars.next_back();
    }
    chars.as_str().to_owned()
}
fn at<T>(list: &[T], n: i64) -> usize {
    usize::try_from(n).unwrap_or(0).min(list.len())
}
fn up_to<T: Clone>(list: &[T], n: i64) -> Vec<T> {
    list[..at(list, n)].to_vec()
}
fn from_at<T: Clone>(list: &[T], n: i64) -> Vec<T> {
    list[at(list, n)..].to_vec()
}

#[cfg(test)]
fn arg<T: serde::de::DeserializeOwned>(args: &[serde_json::Value], n: usize) -> T {
    serde_json::from_value(args.get(n).cloned().unwrap_or_default()).unwrap_or_else(|e| panic!("argument {n}: {e}: {args:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each prompt says what the server in TypeScript says of the same things (`cases.json`, by `prompts.mjs`).
    #[test]
    fn say_what_the_typescript_says() {
        let cases: Vec<(String, Vec<serde_json::Value>, String)> = serde_json::from_str(include_str!("cases.json")).unwrap();
        assert!(cases.len() > 100);
        let wrong: Vec<_> = cases.iter().filter(|(name, args, said)| crate::platform::text::hash(texts::call(name, args))[..16] != **said).collect();
        let first = wrong.first().map(|(name, args, _)| format!("{name} of {args:?} says:\n{}", texts::call(name, args)));
        let mut names: Vec<_> = wrong.iter().map(|(name, ..)| name).collect();
        names.dedup();
        assert!(wrong.is_empty(), "{} of {} differ, of {names:?}: {}", wrong.len(), cases.len(), first.unwrap_or_default());
    }
}
