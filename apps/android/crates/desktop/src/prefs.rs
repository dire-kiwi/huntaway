//! What a person chose of how a board looks, kept for the next launch.

use std::collections::{BTreeMap, BTreeSet};

use huntaway_client::logic::query::Sort;
use huntaway_client::logic::relations::Stack;
use serde::{Deserialize, Serialize};

use crate::state::State;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Board,
    List,
    Graph,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub view: View,
    pub sort: Sort,
    /// The backlog has a column rather than a strip.
    pub backlog: bool,
    /// The archive is unfolded in the list.
    pub archived: bool,
    /// A stack's levels have a card each, rather than one for them all.
    pub spread: bool,
    /// The stacks that are the other way than the rest.
    pub otherwise: BTreeSet<String>,
    /// The pen that each profile's board shows, by its key.
    pub pen: BTreeMap<String, String>,
    /// The lanes that are folded, as `<profile>/<pen>`.
    pub folded: BTreeSet<String>,
    /// The sections of a task that were folded or unfolded by hand: whether each is open.
    pub folds: BTreeMap<String, bool>,
    /// What an assistant is done with isn't listed.
    pub hides_tracked: bool,
    /// Diffs are side by side.
    pub split: bool,
    /// The files that git ignores are listed too.
    pub ignored: bool,
    /// Tasks that are compared are shown one at a time.
    pub alone: bool,
    /// The browser's part of a task's width, in hundredths.
    pub browser_share: Option<u8>,
    /// The page that each task's browser was last at, by `<host>:<task>`, the newest last.
    pub browsed: Vec<(String, String)>,
    /// How the items of each assistant's briefs were rated, by `<host>:<task>` and then `<kind>:<topic>`: `up` or `down`.
    pub rated: BTreeMap<String, BTreeMap<String, String>>,
}

impl Prefs {
    pub fn gathers(&self, s: &Stack) -> bool {
        self.spread == self.otherwise.contains(&s.key())
    }

    pub fn gather(&mut self, stack: &str, gathered: bool) {
        if gathered == self.spread {
            self.otherwise.insert(stack.to_owned())
        } else {
            self.otherwise.remove(stack)
        };
    }
}

impl State {
    /// Changes how the board looks, and keeps it.
    pub fn prefer(&mut self, change: impl FnOnce(&mut Prefs)) {
        change(&mut self.prefs);
        self.keep();
    }
}
