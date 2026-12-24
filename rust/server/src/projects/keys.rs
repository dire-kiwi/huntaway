//! The keys tasks are named by: a project's own, and those it had before.

use crate::contract::types::Project;
use crate::error::{Res, invalid};

fn reserved(key: &str) -> Option<&'static str> {
    match key {
        "G" => Some("group tasks"),
        "S" => Some("scratch tasks"),
        "A" => Some("the assistant"),
        _ => None,
    }
}

fn derive(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let key: String = match words.as_slice() {
        [] => "T".into(),
        [one] => one.chars().take(3).collect(),
        several => several.iter().take(3).filter_map(|w| w.chars().next()).collect(),
    };
    key.to_uppercase()
}

/// The project that has a key, or had it.
pub fn owner<'a>(projects: &'a [Project], own: Option<&str>, key: &str) -> Option<&'a Project> {
    projects.iter().find(|p| Some(p.id.as_str()) != own && (p.key.eq_ignore_ascii_case(key) || p.former_keys.iter().any(|f| f.eq_ignore_ascii_case(key))))
}

pub fn new(projects: &[Project], name: &str) -> String {
    let derived = derive(name);
    let base = if reserved(&derived).is_some() { format!("{derived}P") } else { derived };
    let mut n = 1;
    loop {
        let key = if n == 1 { base.clone() } else { format!("{base}{n}") };
        if owner(projects, None, &key).is_none() {
            return key;
        }
        n += 1;
    }
}

pub fn normal(key: &str) -> String {
    key.trim().to_uppercase()
}

pub fn check(projects: &[Project], own: Option<&str>, key: String) -> Res<String> {
    let no = |why: String| Err(invalid("key", why));
    if let Some(by) = reserved(&key) {
        return no(format!("the key {key} is used by {by}; pick another"));
    }
    if key.is_empty() || key.len() > 10 || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return no("the key must be 1 to 10 letters or digits".into());
    }
    match owner(projects, own, &key) {
        None => Ok(key),
        Some(other) if other.key.eq_ignore_ascii_case(&key) => no(format!("the project \"{}\" already has the key {key}", other.name)),
        Some(other) => no(format!("the key {key} was the project \"{}\"'s, and its old task keys still use it", other.name)),
    }
}

pub fn former_after(before: &Project, key: &str) -> Vec<String> {
    before.former_keys.iter().filter(|k| **k != key && **k != before.key).chain([&before.key]).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_of_a_name() {
        let with = |key: &str| Project { id: key.into(), name: key.into(), key: key.into(), former_keys: vec!["OLD".into()], ..Project::default() };
        assert_eq!(new(&[], "huntaway-effect"), "HE");
        assert_eq!(new(&[with("HE")], "huntaway-effect"), "HE2");
        assert_eq!(new(&[], "Go"), "GO");
        assert_eq!(new(&[], "g"), "GP");
        assert_eq!(new(&[], "…"), "T");
        assert_eq!(check(&[with("HE")], None, "OLD".into()).unwrap_err().text(), "the key OLD was the project \"HE\"'s, and its old task keys still use it");
        assert_eq!(check(&[with("HE")], Some("HE"), "HE".into()).unwrap(), "HE");
        assert_eq!(former_after(&with("HE"), "OLD"), ["HE"]);
    }
}
