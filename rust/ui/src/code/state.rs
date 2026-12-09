//! Where the Code and Changes tabs of a task are, kept for the page's life by host and task (code/state.ts, and
//! Changes.tsx's `changesState`): the tab left and come back to, or another task opened, finds them as they were.

use std::collections::{BTreeSet, HashMap};

use gpui::{App, Global};

use super::tree::ancestors;

/// A file, and a line of it (from 1) to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    pub line: Option<usize>,
}

/// A symbol looked up: its name, and the file it was clicked in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Looked {
    pub name: String,
    pub from: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeState {
    pub at: Option<Place>,
    /// Where the back button goes: the places before, the last most recent.
    pub back: Vec<Place>,
    pub open: BTreeSet<String>,
    pub symbol: Option<Looked>,
    /// The side panel's outline of the file, when no symbol is looked up.
    pub outline: bool,
}

const MAX_BACK: usize = 50;

/// Goes to `place` (opening the folders it's in), the place it was at kept to go back to.
pub fn go_to(s: &CodeState, place: Place) -> CodeState {
    if s.at.as_ref() == Some(&place) {
        return s.clone();
    }
    let mut open = s.open.clone();
    open.extend(ancestors(&place.path));
    let mut back = s.back.clone();
    if let Some(at) = &s.at {
        back.push(at.clone());
        if back.len() > MAX_BACK {
            back.remove(0);
        }
    }
    CodeState {
        at: Some(place),
        back,
        open,
        ..s.clone()
    }
}

/// Goes back to the place before.
pub fn go_back(s: &CodeState) -> CodeState {
    let Some(at) = s.back.last().cloned() else {
        return s.clone();
    };
    let mut open = s.open.clone();
    open.extend(ancestors(&at.path));
    CodeState {
        back: s.back[..s.back.len() - 1].to_vec(),
        at: Some(at),
        open,
        ..s.clone()
    }
}

pub fn toggle_folder(s: &CodeState, path: &str) -> CodeState {
    let mut open = s.open.clone();
    if !open.remove(path) {
        open.insert(path.to_string());
    }
    CodeState { open, ..s.clone() }
}

/// The Changes tab's place: the file picked, the folders closed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangesPlace {
    pub at: Option<String>,
    pub closed: BTreeSet<String>,
}

/// Every task's places, by `<host>:<task>`.
#[derive(Default)]
pub struct Places {
    pub code: HashMap<String, CodeState>,
    pub changes: HashMap<String, ChangesPlace>,
}

impl Global for Places {}

pub fn code_state(key: &str, cx: &App) -> CodeState {
    cx.try_global::<Places>()
        .and_then(|p| p.code.get(key).cloned())
        .unwrap_or_default()
}

pub fn set_code_state(key: &str, cx: &mut App, f: impl FnOnce(&CodeState) -> CodeState) {
    let places = cx.default_global::<Places>();
    let now = places.code.get(key).cloned().unwrap_or_default();
    places.code.insert(key.to_string(), f(&now));
}

pub fn changes_place(key: &str, cx: &App) -> ChangesPlace {
    cx.try_global::<Places>()
        .and_then(|p| p.changes.get(key).cloned())
        .unwrap_or_default()
}

pub fn set_changes_place(key: &str, cx: &mut App, f: impl FnOnce(&mut ChangesPlace)) {
    let places = cx.default_global::<Places>();
    f(places.changes.entry(key.to_string()).or_default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, line: Option<usize>) -> Place {
        Place {
            path: path.into(),
            line,
        }
    }

    #[test]
    fn places_gone_to_are_kept_to_go_back_to() {
        let s = go_to(&CodeState::default(), at("src/a/b.ts", None));
        assert_eq!(s.open.iter().cloned().collect::<Vec<_>>(), ["src", "src/a"]);
        assert!(s.back.is_empty());
        let s = go_to(&s, at("src/c.ts", Some(3)));
        assert_eq!(s.back, [at("src/a/b.ts", None)]);
        // The same place again: nothing kept.
        assert_eq!(go_to(&s, at("src/c.ts", Some(3))), s);
        let b = go_back(&s);
        assert_eq!(b.at, Some(at("src/a/b.ts", None)));
        assert!(b.back.is_empty());
        assert_eq!(go_back(&b), b);
        let t = toggle_folder(&b, "src");
        assert!(!t.open.contains("src"));
        assert!(toggle_folder(&t, "src").open.contains("src"));
    }
}
