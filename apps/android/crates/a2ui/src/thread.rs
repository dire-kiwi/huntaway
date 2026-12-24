//! A thread's surfaces: what its replies drew and drew again, and the user's clicks since, in order.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;

use crate::compile::compile;
use crate::macros;
use crate::message::{Segment, segments};
use crate::surface::{Board, Data, Surface};

/// What the thread says: a closed block of a reply (its key: the item and the offset in it), or a click.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Entry {
    Block { key: String, source: String },
    Action { key: String, surface: String },
}

/// What a block shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Failed {
        error: String,
        /// The surface it updates that the thread hasn't drawn, when that is why: one drawn before the part of the
        /// thread that is loaded, if there is more before it.
        missing: Option<String>,
    },
    Drawn {
        surfaces: Vec<Shown>,
        /// What it drew is drawn again by a later block.
        superseded: bool,
        /// What it drew was deleted by a later block and not drawn again.
        removed: bool,
    },
}

/// A surface a block drew, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub id: String,
    /// A click on it went to the agent since it was drawn: it is locked until the agent draws it again.
    pub answered: bool,
    /// A click on it is on its way.
    pub sending: bool,
}

struct Applied {
    entry: Entry,
    /// What went wrong, for a block that isn't drawn.
    failed: Option<(String, Option<String>)>,
    /// The surfaces it drew, in the end.
    drew: Vec<String>,
}

#[derive(Default)]
pub struct Surfaces {
    /// The surfaces as the blocks write them, which the next is checked against.
    written: Board,
    /// The same as they are drawn: with what the user typed and picked.
    drawn: Board,
    applied: Vec<Applied>,
    /// The last block to draw each surface.
    owner: IndexMap<String, String>,
    answered: HashSet<String>,
    sending: HashSet<String>,
    /// The entries applied so far, kept over a rebuild: only one that comes in new ends a click on its way, not one
    /// played again when an older page comes in.
    seen: HashSet<Entry>,
}

type Failure = (String, Option<String>);

impl Surfaces {
    /// Brings the surfaces up to the thread's entries. What was applied already is kept; anything else (an entry before
    /// the end changed or went) builds them again. Whether anything changed.
    pub fn sync(&mut self, entries: &[Entry]) -> bool {
        let same = self.applied.len() <= entries.len() && self.applied.iter().zip(entries).all(|(a, e)| a.entry == *e);
        if same && self.applied.len() == entries.len() {
            return false;
        }
        let kept = if same { Vec::new() } else { self.clear() };
        for entry in &entries[self.applied.len()..] {
            let applied = self.apply(entry);
            self.applied.push(applied);
            self.seen.insert(entry.clone());
        }
        for (surface, owner, source, data) in kept {
            if self.owner.get(&surface) == Some(&owner)
                && self.source(&owner) == Some(&source)
                && let Some(drawn) = self.drawn.0.get_mut(&surface)
            {
                drawn.data = data;
            }
        }
        true
    }

    fn source(&self, key: &str) -> Option<&String> {
        self.applied.iter().find_map(|a| match &a.entry {
            Entry::Block { key: k, source } if k == key => Some(source),
            _ => None,
        })
    }

    /// Takes everything down, and gives each surface's data (what the user typed or picked and hasn't sent) with the
    /// block that drew it last.
    fn clear(&mut self) -> Vec<(String, String, String, Data)> {
        let mut kept = Vec::new();
        for (surface, owner) in &self.owner {
            if let (Some(drawn), Some(source)) = (self.drawn.0.get(surface), self.source(owner)) {
                kept.push((surface.clone(), owner.clone(), source.clone(), drawn.data.clone()));
            }
        }
        self.written = Board::default();
        self.drawn = Board::default();
        self.applied.clear();
        self.owner.clear();
        self.answered.clear();
        kept
    }

    fn apply(&mut self, entry: &Entry) -> Applied {
        let fresh = !self.seen.contains(entry);
        let (failed, drew) = match entry {
            Entry::Action { surface, .. } => {
                self.answered.insert(surface.clone());
                if fresh {
                    self.sending.remove(surface);
                }
                (None, Vec::new())
            }
            Entry::Block { key, source } => match self.block(key, source, fresh) {
                Ok(drew) => (None, drew),
                Err(failed) => (Some(failed), Vec::new()),
            },
        };
        Applied { entry: entry.clone(), failed, drew }
    }

    /// Draws a block, and gives the surfaces it drew.
    fn block(&mut self, key: &str, source: &str, fresh: bool) -> Result<Vec<String>, Failure> {
        // A block that names no surface gets its own, so two such blocks never collide.
        let made = compile(source, &format!("reply-{key}")).and_then(|messages| {
            self.written.check(&messages)?;
            let drawn = macros::lowered(&messages)?;
            Ok((messages, drawn))
        });
        let (messages, drawn) = made.map_err(|error| {
            let missing = updated(source).find(|id| !self.drawn.0.contains_key(id));
            (error, missing)
        })?;
        self.drawn.draw(&drawn).map_err(|error| (error, None))?;
        let (mut ids, mut deleted): (Vec<String>, bool) = (Vec::new(), false);
        for message in &messages {
            if let Some(gone) = message["deleteSurface"]["surfaceId"].as_str() {
                // It isn't its to show, nor any block's: the one that drew it says it was removed.
                deleted = true;
                ids.retain(|id| id != gone);
                self.owner.shift_remove(gone);
                self.answered.remove(gone);
                if fresh {
                    self.sending.remove(gone);
                }
            } else if let Some(id) = ["createSurface", "updateComponents", "updateDataModel"].iter().find_map(|k| message[*k]["surfaceId"].as_str())
                && !ids.iter().any(|had| had == id)
            {
                ids.push(id.to_string());
            }
        }
        if ids.is_empty() && !deleted {
            return Err(("The block draws no surface.".to_string(), None));
        }
        for id in &ids {
            self.owner.insert(id.clone(), key.to_string());
            self.answered.remove(id);
            // The agent drew it again: a click still marked as on its way (one that never reached the thread) is moot.
            if fresh {
                self.sending.remove(id);
            }
        }
        Ok(ids)
    }

    /// What the block shows, or nothing for one that isn't in the thread's entries (yet).
    pub fn view(&self, key: &str) -> Option<View> {
        let at = self.applied.iter().find(|a| matches!(&a.entry, Entry::Block { key: k, .. } if k == key))?;
        if let Some((error, missing)) = &at.failed {
            return Some(View::Failed { error: error.clone(), missing: missing.clone() });
        }
        let ids = self.owner.iter().filter(|(id, owner)| *owner == key && self.drawn.0.contains_key(*id));
        let surfaces: Vec<Shown> =
            ids.map(|(id, _)| Shown { id: id.clone(), answered: self.answered.contains(id), sending: self.sending.contains(id) }).collect();
        // Nothing of it left: a later block drew it again, or deleted it (or it only deleted: it shows nothing).
        let superseded = surfaces.is_empty() && at.drew.iter().any(|id| self.owner.contains_key(id));
        let removed = surfaces.is_empty() && !superseded && !at.drew.is_empty();
        Some(View::Drawn { surfaces, superseded, removed })
    }

    pub fn surface(&self, id: &str) -> Option<&Surface> {
        self.drawn.0.get(id)
    }

    /// Whether a click on it went to the agent, or is on its way.
    pub fn is_locked(&self, id: &str) -> bool {
        self.answered.contains(id) || self.sending.contains(id)
    }

    /// Puts what the user typed or picked in a surface's data. A path that can't have it is the agent's mistake: it
    /// stays as it is.
    pub fn set(&mut self, id: &str, path: &str, value: Value) -> bool {
        self.drawn.0.get_mut(id).is_some_and(|s| s.data.set(path, Some(value)).is_ok())
    }

    /// Marks a click on a surface as on its way, or as failed, until the thread shows it.
    pub fn send(&mut self, id: &str, sending: bool) {
        if sending {
            self.sending.insert(id.to_string());
        } else {
            self.sending.remove(id);
        }
    }
}

/// The surfaces a block's `surface("<id>", update=true)` lines name.
fn updated(source: &str) -> impl Iterator<Item = String> {
    static LINES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"surface\(\s*"([^"\\]+)"\s*,\s*update\s*=\s*true\s*\)"#).expect("a fixed pattern"));
    LINES.captures_iter(source).map(|c| c[1].to_string())
}

/// What checking a reply found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    Drawn {
        blocks: usize,
        surfaces: Vec<String>,
    },
    /// The first error, and which block it is in, from 1.
    Failed {
        block: usize,
        error: String,
    },
}

/// Why a reply with `<a2ui>` in it and no block the board draws fails.
pub const NOT_A_BLOCK: &str = "The <a2ui> tag isn't a block the board draws: it must start a line of its own, outside a code fence, with </a2ui> on a line of its own after the Express. As it is, the user sees it as text.";

/// Checks a reply's blocks as the board would draw them, in order. `before` is the thread's earlier blocks' sources. A
/// reply with no `<a2ui>` at all is checked as one block's Express.
pub fn check(text: &str, before: &[String]) -> Checked {
    let blocks: Vec<(String, bool)> = if text.contains("<a2ui>") {
        let blocks = segments(text).into_iter().filter_map(|s| match s {
            Segment::Block { source, closed, .. } => Some((source, closed)),
            Segment::Markdown { .. } => None,
        });
        blocks.collect()
    } else {
        vec![(text.to_string(), true)]
    };
    if blocks.is_empty() {
        return Checked::Failed { block: 1, error: NOT_A_BLOCK.to_string() };
    }
    if let Some(unclosed) = blocks.iter().position(|(_, closed)| !closed) {
        return Checked::Failed { block: unclosed + 1, error: "The block has no closing </a2ui> line.".to_string() };
    }
    let mut entries: Vec<Entry> = before.iter().enumerate().map(|(i, source)| Entry::Block { key: format!("earlier-{i}"), source: source.clone() }).collect();
    entries.extend(blocks.iter().enumerate().map(|(i, (source, _))| Entry::Block { key: format!("block-{i}"), source: source.clone() }));
    let mut surfaces = Surfaces::default();
    surfaces.sync(&entries);
    let mut drawn: Vec<String> = Vec::new();
    for i in 0..blocks.len() {
        match surfaces.view(&format!("block-{i}")) {
            Some(View::Failed { error, .. }) => return Checked::Failed { block: i + 1, error },
            Some(View::Drawn { surfaces, .. }) => drawn.extend(surfaces.into_iter().map(|s| s.id)),
            None => {}
        }
    }
    Checked::Drawn { blocks: blocks.len(), surfaces: drawn }
}
