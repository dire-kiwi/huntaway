//! The keys the app takes while nothing is typed in, and which of them a person changed (apps/web/src/shortcuts.ts).

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Shortcut {
    NextProfile,
    PreviousProfile,
    Assistant,
    Projects,
    NewTask,
    Search,
    CompareNext,
    ComparePrevious,
}

pub const ANYWHERE: &str = "Anywhere";
pub const BOARD: &str = "Board";
pub const COMPARE: &str = "Compare view, one at a time";
pub const GROUPS: [&str; 4] = [ANYWHERE, BOARD, COMPARE, "Changes tab"];

impl Shortcut {
    pub const ALL: [Self; 8] =
        [Self::NextProfile, Self::PreviousProfile, Self::Assistant, Self::Projects, Self::NewTask, Self::Search, Self::CompareNext, Self::ComparePrevious];

    fn about(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::NextProfile => ("profile.next", ANYWHERE, "Next profile", "p"),
            Self::PreviousProfile => ("profile.previous", ANYWHERE, "Previous profile", "P"),
            Self::Assistant => ("assistant", ANYWHERE, "Open the profile's assistant", "a"),
            Self::Projects => ("project.search", ANYWHERE, "Search projects", "g"),
            Self::NewTask => ("task.new", ANYWHERE, "New task", "c"),
            Self::Search => ("search", BOARD, "Go to the search field", "/"),
            Self::CompareNext => ("compare.next", COMPARE, "Next task", "]"),
            Self::ComparePrevious => ("compare.previous", COMPARE, "Previous task", "["),
        }
    }

    pub fn id(self) -> &'static str {
        self.about().0
    }

    pub fn group(self) -> &'static str {
        self.about().1
    }

    pub fn label(self) -> &'static str {
        self.about().2
    }

    pub fn default_key(self) -> &'static str {
        self.about().3
    }

    /// Both can be meant by one key press.
    fn meets(self, other: Self) -> bool {
        self.group() == other.group() || self.group() == ANYWHERE || other.group() == ANYWHERE
    }
}

/// The keys that can't be changed: where, what they do, and the keys.
pub fn fixed(mac: bool) -> [(&'static str, &'static str, &'static str); 8] {
    [
        (ANYWHERE, "Close the open dialog, menu, panel or task", "Esc"),
        (ANYWHERE, "Search projects", if mac { "⌘K" } else { "Ctrl+K" }),
        (ANYWHERE, "Submit a dialog or an editor", if mac { "⌘↵" } else { "Ctrl+Enter" }),
        (ANYWHERE, "Pick an answer on the latest question card", "1–9"),
        (ANYWHERE, "Dictate into the message field: press to start and again to finish, or hold while you speak", if mac { "⌘⇧D" } else { "Ctrl+Shift+D" }),
        (COMPARE, "Next or previous task", "→ ←"),
        (COMPARE, "Go to a task", "1–9"),
        ("Changes tab", "Its own keys: press ? there for the list", "?"),
    ]
}

/// A letter or a symbol.
pub fn is_key(said: &str) -> bool {
    let mut chars = said.chars();
    chars.next().is_some_and(|c| !c.is_whitespace() && !c.is_control()) && chars.next().is_none()
}

/// The keys that were changed, by [`Shortcut::id`].
pub type Changed = BTreeMap<String, String>;

pub fn key_of(changed: &Changed, of: Shortcut) -> &str {
    changed.get(of.id()).map_or(of.default_key(), String::as_str)
}

pub fn is(changed: &Changed, of: Shortcut, said: &str) -> bool {
    key_of(changed, of) == said
}

/// What `key` does already where `of` counts.
pub fn taken(changed: &Changed, of: Shortcut, key: &str) -> Option<String> {
    if matches!(key.as_bytes(), [b'1'..=b'9']) {
        return Some(if of.group() == COMPARE { "Go to a task" } else { "Pick an answer on the latest question card" }.into());
    }
    let other = Shortcut::ALL.into_iter().find(|s| *s != of && s.meets(of) && is(changed, *s, key))?;
    Some(if other.group() == of.group() { other.label().into() } else { format!("{} ({})", other.label(), other.group()) })
}

/// Gives `of` another key, or its own again.
pub fn change(changed: &mut Changed, of: Shortcut, key: Option<&str>) -> Result<(), String> {
    let key = key.unwrap_or(of.default_key());
    if !is_key(key) {
        return Err("Press a letter or symbol".into());
    }
    if let Some(what) = taken(changed, of, key) {
        return Err(format!("{key} is “{what}” here"));
    }
    if key == of.default_key() {
        changed.remove(of.id());
    } else {
        changed.insert(of.id().into(), key.into());
    }
    Ok(())
}

/// `changed` without what is no key, and without keys that do two things.
pub fn sound(mut changed: Changed) -> Changed {
    changed.retain(|id, key| is_key(key) && Shortcut::ALL.iter().any(|s| s.id() == id && s.default_key() != key));
    loop {
        let clash: Vec<_> =
            Shortcut::ALL.into_iter().filter(|s| changed.get(s.id()).is_some_and(|key| taken(&changed, *s, key).is_some())).map(Shortcut::id).collect();
        if clash.is_empty() {
            return changed;
        }
        changed.retain(|id, _| !clash.contains(&id.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_does_one_thing_where_it_counts() {
        let mut keys = Changed::new();
        assert_eq!(change(&mut keys, Shortcut::NewTask, Some("g")), Err("g is “Search projects” here".into()));
        assert_eq!(change(&mut keys, Shortcut::NewTask, Some("/")), Err("/ is “Go to the search field (Board)” here".into()));
        assert_eq!(change(&mut keys, Shortcut::NewTask, Some("3")), Err("3 is “Pick an answer on the latest question card” here".into()));
        assert_eq!(change(&mut keys, Shortcut::NewTask, Some(" ")), Err("Press a letter or symbol".into()));
        assert_eq!(change(&mut keys, Shortcut::Search, Some("]")), Ok(()), "the comparison isn't the board");
        assert_eq!(change(&mut keys, Shortcut::NewTask, Some("n")), Ok(()));
        assert!(is(&keys, Shortcut::NewTask, "n") && !is(&keys, Shortcut::NewTask, "c"));
        // Its old key is free for another, and it can't have it back meanwhile.
        assert_eq!(change(&mut keys, Shortcut::Projects, Some("c")), Ok(()));
        assert_eq!(change(&mut keys, Shortcut::NewTask, None), Err("c is “Search projects” here".into()));
        assert_eq!((change(&mut keys, Shortcut::Projects, None), change(&mut keys, Shortcut::NewTask, None)), (Ok(()), Ok(())));
        assert_eq!(keys.keys().collect::<Vec<_>>(), ["search"]);
    }

    #[test]
    fn what_was_kept_and_makes_no_sense_is_left_out() {
        let kept = |all: &[(&str, &str)]| sound(all.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect());
        assert_eq!(kept(&[("task.new", "n"), ("gone", "x"), ("search", "ab")]).into_keys().collect::<Vec<_>>(), ["task.new"]);
        assert!(kept(&[("task.new", "x"), ("assistant", "x")]).is_empty(), "both are its");
    }
}
