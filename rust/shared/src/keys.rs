//! Project keys (docs/plan/inventory/09-data-model.md, section 3f): the prefix of a project's task keys, 1 to 10
//! letters or digits, unique in its profile counting every project's former keys too, so old task keys keep naming
//! their tasks. Plain functions, shared by the server and the clients.

/// Lower case for ASCII letters only, as the old server compared keys and names.
pub fn ascii_lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// What a key check needs of a profile's projects.
pub trait KeyedProject {
    fn id(&self) -> &str;
    fn key(&self) -> &str;
    fn former_keys(&self) -> &[String];
}

/// A project's keys, for a caller with nothing else to implement `KeyedProject` on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectKeys {
    pub id: String,
    pub name: String,
    pub key: String,
    pub former_keys: Vec<String>,
}

impl KeyedProject for ProjectKeys {
    fn id(&self) -> &str {
        &self.id
    }
    fn key(&self) -> &str {
        &self.key
    }
    fn former_keys(&self) -> &[String] {
        &self.former_keys
    }
}

/// Group tasks' keys are `G-<n>`, scratch tasks' `S-<n>` and the assistant's `A-<n>`, so no project can have those.
pub const RESERVED: &[(&str, &str)] = &[
    ("G", "group tasks"),
    ("S", "scratch tasks"),
    ("A", "the assistant"),
];

/// What a reserved key is for, if `key` (exactly, in upper case) is one.
pub fn reserved(key: &str) -> Option<&'static str> {
    RESERVED
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, what)| *what)
}

/// The key a name suggests (the old `derive_key`): the initials of its first three words, or the first three letters
/// of one word; `T` if none.
pub fn derive_key(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let key: String = if words.len() >= 2 {
        words.iter().take(3).map(|w| &w[..1]).collect()
    } else {
        words
            .first()
            .map(|w| &w[..w.len().min(3)])
            .unwrap_or("")
            .to_owned()
    };
    if key.is_empty() {
        "T".to_owned()
    } else {
        key.to_ascii_uppercase()
    }
}

/// Which of `projects`, other than `project_id`, has or had `key`, whatever its case.
pub fn key_owner<'a, P: KeyedProject>(
    projects: &'a [P],
    project_id: Option<&str>,
    key: &str,
) -> Option<&'a P> {
    let k = ascii_lower(key);
    projects.iter().find(|p| {
        Some(p.id()) != project_id
            && (ascii_lower(p.key()) == k || p.former_keys().iter().any(|f| ascii_lower(f) == k))
    })
}

/// The key a new project named `name` gets when it is given none: derived, clear of the reserved keys and of the
/// profile's projects' keys (`OMS2` after `OMS`).
pub fn new_project_key<P: KeyedProject>(projects: &[P], name: &str) -> String {
    let derived = derive_key(name);
    let base = if reserved(&derived).is_some() {
        format!("{derived}P")
    } else {
        derived
    };
    (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base}{n}")
            }
        })
        .find(|key| key_owner(projects, None, key).is_none())
        .unwrap_or(base)
}

/// A key as given, trimmed and in upper case.
pub fn normalize_key(key: &str) -> String {
    crate::js::trim(key).to_uppercase()
}

/// A project's former keys once its key changes from `before_key` (with `before_former_keys`) to `key`: the old one
/// last, the new one not among them.
pub fn former_keys_after(
    before_key: &str,
    before_former_keys: &[String],
    key: &str,
) -> Vec<String> {
    before_former_keys
        .iter()
        .filter(|k| *k != key && *k != before_key)
        .cloned()
        .chain(std::iter::once(before_key.to_owned()))
        .collect()
}

// packages/shared has no tests of its own for keys (the server's project tests cover them); these check the doc
// comments' examples.
#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, key: &str, former: &[&str]) -> ProjectKeys {
        ProjectKeys {
            id: id.to_owned(),
            name: String::new(),
            key: key.to_owned(),
            former_keys: former.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn keys_are_derived_and_kept_clear_of_others() {
        for (name, key) in [
            ("Open Media Server", "OMS"),
            ("huntaway", "HUN"),
            ("a b c d", "ABC"),
            ("é", "T"),
            ("Go", "GO"),
            ("x-y", "XY"),
        ] {
            assert_eq!(derive_key(name), key, "{name}");
        }
        let projects = [project("1", "OMS", &[]), project("2", "X", &["gp"])];
        assert_eq!(new_project_key(&projects, "Open Media Server"), "OMS2");
        assert_eq!(new_project_key(&projects, "Group"), "GRO");
        assert_eq!(new_project_key(&projects, "g"), "GP2");
        assert_eq!(key_owner(&projects, Some("1"), "oms"), None);
        assert_eq!(
            key_owner(&projects, None, "GP").map(|p| p.id.as_str()),
            Some("2")
        );
        assert_eq!(normalize_key(" he "), "HE");
        let former = ["A".to_owned(), "B".to_owned()];
        assert_eq!(former_keys_after("C", &former, "A"), ["B", "C"]);
    }
}
