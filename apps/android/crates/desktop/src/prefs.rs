//! What a person chose of how a board looks, kept for the next launch.

use std::collections::{BTreeMap, BTreeSet};

use huntaway_client::logic::inbox;
use huntaway_client::logic::new_task::Last;
use huntaway_client::logic::query::Sort;
use huntaway_client::logic::relations::Stack;
use huntaway_client::logic::sidebar::Marks;
use huntaway_client::logic::{notify, shortcuts};
use serde::{Deserialize, Serialize};

use crate::add_project::Source;
use crate::analytics;
use crate::page::Place;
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
    /// The threads are the workspace, by an inbox, rather than the board.
    pub threads: bool,
    /// The profile that was shown last, and where each was left.
    pub profile: Option<String>,
    pub places: BTreeMap<String, Place>,
    pub marks: Marks,
    /// The parts of the sidebar that aren't as they are at first: folded groups, sections and the like, by their key.
    pub turned: BTreeSet<String>,
    pub inbox_sort: inbox::Sort,
    /// Which threads each profile's inbox lists.
    pub inbox_only: BTreeMap<String, inbox::Only>,
    /// What was picked for the last new task, by where it went.
    pub new_task: Last,
    /// Where the last project that was added came from.
    pub add_from: Source,
    pub analytics: analytics::Prefs,
    /// What is left of the logins' plans isn't shown in the sidebar.
    pub hides_usage: bool,
    pub notify: notify::Settings,
    /// How many steps larger everything is than it is at first.
    pub zoom: i8,
    /// The keys that were changed.
    pub keys: shortcuts::Changed,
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

    /// Folds or unfolds a part of the sidebar.
    pub fn turn(&mut self, key: &str) {
        self.prefer(|p| {
            if !p.turned.remove(key) {
                p.turned.insert(key.to_owned());
            }
        });
    }
}
