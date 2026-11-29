//! A thread's A2UI surfaces (packages/a2ui/src/thread.ts) and the check of a reply's blocks (check.ts, what the
//! `a2ui_check` board tool answers): one renderer state for the whole thread, so a later reply can change a surface
//! an earlier one drew (`surface("<id>", update=true)`). Each closed block is compiled against the inference catalogs
//! (the board's, with its macros), lowered by the board's transform (the macros expanded) and applied to the renderer's
//! processor. When the thread's start changes (an older page loaded, a rewind), it is rebuilt from scratch.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::Value as Json;

use crate::board::{BoardTransform, board_transform};
use crate::catalog::BASIC_CATALOG_ID;
use crate::express::Compiler;
use crate::express::processor::{Processor, RendererState, Surface};
use crate::macros::DEFAULT_MACRO_CATALOG_ID;
use crate::message::{Segment, segments};
use crate::rules::{error_text, surface_ids_of};

/// What the thread says, in order: a closed `<a2ui>` block of a reply (its key: the item and the offset), or a click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadEntry {
    Block { key: String, source: String },
    Action { key: String, surface_id: String },
}

impl ThreadEntry {
    /// As `seen` keeps it: a block's key and source (an edited block is new), a click's key.
    fn seen_key(&self) -> String {
        match self {
            ThreadEntry::Block { key, source } => format!("block\u{0}{key}\u{0}{source}"),
            ThreadEntry::Action { key, .. } => format!("action\u{0}{key}"),
        }
    }
}

/// A surface a block drew, and where it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SurfaceView {
    pub id: String,
    /// The user's click on it went to the agent since it was drawn: it is locked until the agent draws it again.
    pub answered: bool,
    /// A click on it is on its way.
    pub sending: bool,
}

/// What one block shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockView {
    /// It drew nothing, and why. `missing` is the surface it updates that the thread hasn't drawn, when that's why.
    Failed {
        error: String,
        missing: Option<String>,
    },
    Drawn {
        surfaces: Vec<SurfaceView>,
        /// What it drew is drawn again by a later block.
        superseded: bool,
        /// What it drew was deleted by a later block and not drawn again.
        removed: bool,
    },
}

/// Lowers a block's messages for the renderer.
pub enum Transform {
    /// As they are.
    None,
    /// The board's macros expanded.
    Board(Box<BoardTransform>),
}

struct Applied {
    entry: ThreadEntry,
    view: Option<Result<(), (String, Option<String>)>>,
    drew: Vec<String>,
}

/// The catalogs a thread's surfaces are drawn with and written against: the renderer's (the basic one) and the
/// inference catalogs (the basic one and, for the board, the macros').
#[derive(Debug, Clone)]
pub struct Catalogs {
    pub render: Vec<String>,
    pub inference: Vec<String>,
}

impl Catalogs {
    /// The board's: drawn with the basic catalog, written against it and the macros.
    pub fn board() -> Catalogs {
        Catalogs {
            render: vec![BASIC_CATALOG_ID.into()],
            inference: vec![BASIC_CATALOG_ID.into(), DEFAULT_MACRO_CATALOG_ID.into()],
        }
    }

    /// The basic catalog alone.
    pub fn basic() -> Catalogs {
        Catalogs {
            render: vec![BASIC_CATALOG_ID.into()],
            inference: vec![BASIC_CATALOG_ID.into()],
        }
    }
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// A thread's surfaces.
pub struct ThreadSurfaces {
    catalogs: Catalogs,
    make_transform: Box<dyn Fn() -> Transform>,
    transform: Transform,
    processor: Processor,
    state: RendererState,
    applied: Vec<Applied>,
    /// The last block to draw each surface.
    owner: Vec<(String, String)>,
    answered: HashSet<String>,
    sending: HashSet<String>,
    seen: HashSet<String>,
    version: u64,
}

impl ThreadSurfaces {
    /// A thread's surfaces over `catalogs`, its blocks lowered by what `transform` makes (one per rebuild).
    pub fn new(catalogs: Catalogs, transform: impl Fn() -> Transform + 'static) -> ThreadSurfaces {
        let t = transform();
        ThreadSurfaces {
            processor: Processor::new(&refs(&catalogs.render), false),
            state: RendererState::new(&refs(&catalogs.inference)),
            catalogs,
            make_transform: Box::new(transform),
            transform: t,
            applied: Vec::new(),
            owner: Vec::new(),
            answered: HashSet::new(),
            sending: HashSet::new(),
            seen: HashSet::new(),
            version: 0,
        }
    }

    /// The board's thread surfaces: its catalogs, its macros lowered.
    pub fn board() -> ThreadSurfaces {
        ThreadSurfaces::new(Catalogs::board(), || {
            Transform::Board(Box::new(board_transform()))
        })
    }

    /// Over the basic catalog alone, nothing lowered.
    pub fn basic() -> ThreadSurfaces {
        ThreadSurfaces::new(Catalogs::basic(), || Transform::None)
    }

    fn reset(&mut self) {
        self.processor = Processor::new(&refs(&self.catalogs.render), false);
        self.state = RendererState::new(&refs(&self.catalogs.inference));
        self.transform = (self.make_transform)();
        self.applied.clear();
        self.owner.clear();
        self.answered.clear();
    }

    fn owner_of(&self, id: &str) -> Option<&str> {
        self.owner
            .iter()
            .find(|(s, _)| s == id)
            .map(|(_, o)| o.as_str())
    }

    fn set_owner(&mut self, id: &str, owner: &str) {
        match self.owner.iter_mut().find(|(s, _)| s == id) {
            Some(slot) => slot.1 = owner.to_string(),
            None => self.owner.push((id.to_string(), owner.to_string())),
        }
    }

    /// Brings the surfaces up to the thread's `entries`. What was applied already is kept; anything else (an entry
    /// before the end changed or went) rebuilds them. Whether anything changed.
    pub fn sync(&mut self, entries: &[ThreadEntry]) -> bool {
        let same = self.applied.len() <= entries.len()
            && self.applied.iter().zip(entries).all(|(a, e)| a.entry == *e);
        if same && self.applied.len() == entries.len() {
            return false;
        }
        let kept = if same {
            None
        } else {
            Some(self.surface_data())
        };
        if !same {
            self.reset();
        }
        for entry in &entries[self.applied.len()..] {
            let (view, drew) = self.apply(entry);
            self.applied.push(Applied {
                entry: entry.clone(),
                view,
                drew,
            });
            self.seen.insert(entry.seen_key());
        }
        if let Some(kept) = kept {
            self.restore(kept);
        }
        self.version += 1;
        true
    }

    /// Each surface's data now, with the block that drew it last and that block's source.
    fn surface_data(&self) -> Vec<(String, String, String, Json)> {
        self.owner
            .iter()
            .filter_map(|(id, owner)| {
                let source = self.applied.iter().find_map(|a| match &a.entry {
                    ThreadEntry::Block { key, source } if key == owner => Some(source.clone()),
                    _ => None,
                })?;
                let data = self.processor.surfaces.get(id)?.data.clone();
                Some((id.clone(), owner.clone(), source, data))
            })
            .collect()
    }

    /// Puts a rebuild's surfaces' data back where the same block (same key and source) drew the surface last.
    fn restore(&mut self, kept: Vec<(String, String, String, Json)>) {
        for (id, owner, source, data) in kept {
            if self.owner_of(&id) != Some(owner.as_str()) {
                continue;
            }
            let same_source = self.applied.iter().any(|a| matches!(&a.entry, ThreadEntry::Block { key, source: s } if *key == owner && *s == source));
            if !same_source {
                continue;
            }
            if let Some(s) = self.processor.surfaces.get_mut(&id) {
                s.data = data;
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn apply(
        &mut self,
        entry: &ThreadEntry,
    ) -> (Option<Result<(), (String, Option<String>)>>, Vec<String>) {
        let fresh = !self.seen.contains(&entry.seen_key());
        let (key, source) = match entry {
            ThreadEntry::Action { surface_id, .. } => {
                self.answered.insert(surface_id.clone());
                if fresh {
                    self.sending.remove(surface_id);
                }
                return (None, Vec::new());
            }
            ThreadEntry::Block { key, source } => (key.clone(), source.clone()),
        };
        let refs: Vec<&str> = self.catalogs.inference.iter().map(String::as_str).collect();
        // A block that names no surface gets its own, so two such blocks never collide.
        let compiled = Compiler::new(&refs)
            .compile(&source, &format!("reply-{key}"))
            .and_then(|messages| self.state.apply_block(&messages).map(|_| messages));
        let messages = match compiled {
            Ok(m) => m,
            Err(e) => {
                let missing = updated_ids(&source)
                    .into_iter()
                    .find(|id| !self.processor.surfaces.contains_key(id));
                return (Some(Err((error_text(&e).to_string(), missing))), Vec::new());
            }
        };
        let lowered = match &mut self.transform {
            Transform::None => Ok(messages.clone()),
            Transform::Board(t) => t.apply(&messages).map_err(|e| e.message().to_string()),
        };
        let lowered = match lowered {
            Ok(l) => l,
            Err(e) => {
                let missing = updated_ids(&source)
                    .into_iter()
                    .find(|id| !self.processor.surfaces.contains_key(id));
                return (Some(Err((error_text(&e).to_string(), missing))), Vec::new());
            }
        };
        let mut first_error = None;
        for m in &lowered {
            if let Err(e) = self.processor.process(m)
                && first_error.is_none()
            {
                first_error = Some(e);
            }
        }
        if let Some(e) = first_error {
            return (Some(Err((error_text(&e).to_string(), None))), Vec::new());
        }
        let mut ids: Vec<String> = Vec::new();
        let mut deleted = false;
        for m in &messages {
            if let Some(gone) = m
                .get("deleteSurface")
                .and_then(|b| b.get("surfaceId"))
                .and_then(Json::as_str)
            {
                deleted = true;
                ids.retain(|i| i != gone);
                self.owner.retain(|(s, _)| s != gone);
                self.answered.remove(gone);
                if fresh {
                    self.sending.remove(gone);
                }
            } else {
                for id in surface_ids_of(std::slice::from_ref(m)) {
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
        if ids.is_empty() && !deleted {
            return (
                Some(Err(("The block draws no surface.".into(), None))),
                Vec::new(),
            );
        }
        for id in &ids {
            self.set_owner(id, &key);
            self.answered.remove(id);
            // The agent drew it again: a click still marked as on its way is moot.
            if fresh {
                self.sending.remove(id);
            }
        }
        (Some(Ok(())), ids)
    }

    /// What the block `key` shows, or `None` for a block not (yet) in the thread's entries.
    pub fn block(&self, key: &str) -> Option<BlockView> {
        let at = self
            .applied
            .iter()
            .find(|a| matches!(&a.entry, ThreadEntry::Block { key: k, .. } if k == key))?;
        match at.view.as_ref()? {
            Err((error, missing)) => Some(BlockView::Failed {
                error: error.clone(),
                missing: missing.clone(),
            }),
            Ok(()) => {
                let ids: Vec<&String> = self
                    .owner
                    .iter()
                    .filter(|(id, owner)| owner == key && self.processor.surfaces.contains_key(id))
                    .map(|(id, _)| id)
                    .collect();
                let superseded =
                    ids.is_empty() && at.drew.iter().any(|id| self.owner_of(id).is_some());
                Some(BlockView::Drawn {
                    surfaces: ids
                        .iter()
                        .map(|id| SurfaceView {
                            id: (*id).clone(),
                            answered: self.answered.contains(*id),
                            sending: self.sending.contains(*id),
                        })
                        .collect(),
                    superseded,
                    removed: ids.is_empty() && !superseded && !at.drew.is_empty(),
                })
            }
        }
    }

    /// A surface, to draw.
    pub fn surface(&self, id: &str) -> Option<&Surface> {
        self.processor.surfaces.get(id)
    }

    /// A surface, to change its data (what the user types or picks).
    pub fn surface_mut(&mut self, id: &str) -> Option<&mut Surface> {
        self.processor.surfaces.get_mut(id)
    }

    /// Marks a click on `id` as on its way (true) or failed (false), until the thread shows it.
    pub fn set_sending(&mut self, id: &str, sending: bool) {
        if sending {
            self.sending.insert(id.to_string());
        } else {
            self.sending.remove(id);
        }
        self.version += 1;
    }

    /// Changes each time what the blocks show may have.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// The surfaces a block's `surface("<id>", update=true)` lines name.
fn updated_ids(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("surface(") {
        let after = &rest[at + "surface(".len()..];
        rest = after;
        let s = after.trim_start();
        let Some(s) = s.strip_prefix('"') else {
            continue;
        };
        let Some(end) = s.find(['"', '\\']) else {
            continue;
        };
        if end == 0 || s.as_bytes()[end] != b'"' {
            continue;
        }
        let id = &s[..end];
        let tail = s[end + 1..].trim_start();
        let Some(tail) = tail.strip_prefix(',') else {
            continue;
        };
        let Some(tail) = tail.trim_start().strip_prefix("update") else {
            continue;
        };
        let Some(tail) = tail.trim_start().strip_prefix('=') else {
            continue;
        };
        let Some(tail) = tail.trim_start().strip_prefix("true") else {
            continue;
        };
        if tail.trim_start().starts_with(')') {
            out.push(id.to_string());
        }
    }
    out
}

/// What checking a reply found: the surfaces its blocks draw, or the first error and which block it's in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CheckResult {
    Ok {
        ok: bool,
        blocks: usize,
        surfaces: Vec<String>,
    },
    Failed {
        ok: bool,
        block: usize,
        error: String,
    },
}

/// Why a reply with `<a2ui>` in it and no block the board draws fails.
pub const NOT_A_BLOCK: &str = "The <a2ui> tag isn't a block the board draws: it must start a line of its own, outside a code fence, with </a2ui> on a line of its own after the Express. As it is, the user sees it as text.";

/// Checks a reply's `<a2ui>` blocks as the board would draw them, in order (`check`). `before` is the thread's
/// earlier blocks' sources, in order. A reply with no `<a2ui>` at all is checked as one block's Express.
pub fn check(text: &str, mut surfaces: ThreadSurfaces, before: &[String]) -> CheckResult {
    let blocks: Vec<(String, bool)> = if text.contains("<a2ui>") {
        segments(text)
            .into_iter()
            .filter_map(|s| match s {
                Segment::A2ui { source, closed, .. } => Some((source, closed)),
                Segment::Markdown { .. } => None,
            })
            .collect()
    } else {
        vec![(text.to_string(), true)]
    };
    if blocks.is_empty() {
        return CheckResult::Failed {
            ok: false,
            block: 1,
            error: NOT_A_BLOCK.into(),
        };
    }
    if let Some(i) = blocks.iter().position(|(_, closed)| !closed) {
        return CheckResult::Failed {
            ok: false,
            block: i + 1,
            error: "The block has no closing </a2ui> line.".into(),
        };
    }
    let mut entries: Vec<ThreadEntry> = before
        .iter()
        .enumerate()
        .map(|(i, source)| ThreadEntry::Block {
            key: format!("earlier-{i}"),
            source: source.clone(),
        })
        .collect();
    entries.extend(
        blocks
            .iter()
            .enumerate()
            .map(|(i, (source, _))| ThreadEntry::Block {
                key: format!("block-{i}"),
                source: source.clone(),
            }),
    );
    surfaces.sync(&entries);
    let mut drawn: Vec<String> = Vec::new();
    for i in 0..blocks.len() {
        match surfaces.block(&format!("block-{i}")) {
            None => continue,
            Some(BlockView::Failed { error, .. }) => {
                return CheckResult::Failed {
                    ok: false,
                    block: i + 1,
                    error,
                };
            }
            Some(BlockView::Drawn {
                surfaces: views, ..
            }) => {
                for v in views {
                    if !drawn.contains(&v.id) {
                        drawn.push(v.id);
                    }
                }
            }
        }
    }
    CheckResult::Ok {
        ok: true,
        blocks: blocks.len(),
        surfaces: drawn,
    }
}

/// Checks a reply against the board's catalogs, with its macros (what `a2ui_check` answers).
pub fn board_check(text: &str, before: &[String]) -> CheckResult {
    check(text, ThreadSurfaces::board(), before)
}
