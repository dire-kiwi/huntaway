//! The diffs' text, for selecting and copying it (huntaway-markdown's `select`): every line of the files shown, drawn or
//! not, without its number and its mark (DiffLines.tsx's are `select-none`).

use std::borrow::Cow;
use std::rc::Rc;

use huntaway_markdown::select::Lines;

use super::Parsed;
use super::diffs::FileDiff;
use super::patch::{Item, SplitRow};

/// Two blocks for each of the list's items: the second, a split row's right side.
pub(crate) struct DiffText {
    pub items: Rc<Vec<Item>>,
    pub parsed: Rc<Parsed>,
    pub shown: Vec<usize>,
}

/// The block of side `side` (0 or 1) of item `ix`.
pub(crate) fn block_of(ix: usize, side: usize) -> usize {
    ix * 2 + side
}

/// A conflict's diff, or the header of a file with no hunks: its lines as they are.
pub(crate) fn raw_lines(f: &FileDiff) -> &[String] {
    match f {
        f if f.binary => &[],
        f if f.combined => &f.raw,
        f => f.header.get(1..).unwrap_or_default(),
    }
}

impl DiffText {
    /// Whether it's the text of these.
    pub fn is_of(&self, items: &Rc<Vec<Item>>, parsed: &Rc<Parsed>, shown: &[usize]) -> bool {
        Rc::ptr_eq(&self.items, items) && Rc::ptr_eq(&self.parsed, parsed) && self.shown == shown
    }

    /// The block's text; `None` for an item with none to select (a file's header, a comment, a side with no line).
    fn get(&self, block: usize) -> Option<Cow<'_, str>> {
        let side = block % 2;
        let file = |k: usize| {
            let i = *self.shown.get(k)?;
            Some((self.parsed.files.get(i)?, self.parsed.layouts.get(i)?))
        };
        let line = |k: usize, row: usize| {
            let (f, layout) = file(k)?;
            let r = layout.rows.get(row)?;
            Some(Cow::Borrowed(
                f.hunks.get(r.hunk)?.lines.get(r.line?)?.text.as_str(),
            ))
        };
        match (self.items.get(block / 2)?, side) {
            (Item::Hunk(k, row), 0) => {
                let (f, layout) = file(*k)?;
                let h = f.hunks.get(layout.rows.get(*row)?.hunk)?;
                Some(Cow::Owned(format!("{}{}", h.header(), h.heading)))
            }
            (Item::Line(k, row), 0) => line(*k, *row),
            (Item::Pair(k, p), side) => match file(*k)?.1.pairs.get(*p)? {
                SplitRow::Pair(old, new) => line(*k, if side == 0 { *old } else { *new }?),
                SplitRow::Head(_) => None,
            },
            (Item::Raw(k), 0) => {
                let lines = raw_lines(file(*k)?.0);
                (!lines.is_empty()).then(|| Cow::Owned(lines.join("\n")))
            }
            _ => None,
        }
    }
}

impl Lines for DiffText {
    fn count(&self) -> usize {
        self.items.len() * 2
    }
    fn text(&self, block: usize) -> Cow<'_, str> {
        self.get(block).unwrap_or_default()
    }
    fn sep(&self, block: usize) -> &'static str {
        if self.get(block).is_some() { "\n" } else { "" }
    }
}
