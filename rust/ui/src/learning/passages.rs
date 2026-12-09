//! The passages of a guide's page its open questions are about (GuideView.tsx's `useAskedMarks` and `onClick`): each is
//! marked in the block its question is under, the pointed-at one stronger, and a click on one points at its question and
//! scrolls it into view.

use std::ops::Range;

use gpui::{Bounds, Context, Entity, Pixels, Point, ScrollHandle, point, px};
use huntaway_markdown::Markdown;
use huntaway_markdown::block::PassageMark;
use huntaway_protocol::contracts::GuideComment;
use huntaway_widgets::theme::{self, alpha};

use super::guide::GuideView;
use super::text::{Block, block_of, find, squash};

/// A part of a marked passage: its question, and where it is in which text.
pub struct Asked {
    comment: String,
    md: Entity<Markdown>,
    block: usize,
    range: Range<usize>,
}

/// Where `quote` is in `texts` (a run of the page's paragraphs), looked for after its first `skip` characters that
/// aren't white space (the blocks before its own), else in them all: a range of each paragraph it's in.
fn passage(texts: &[String], quote: &str, before: &str, skip: usize) -> Vec<(usize, Range<usize>)> {
    let all = texts.concat();
    let from = all
        .char_indices()
        .filter(|(_, c)| !c.is_whitespace())
        .nth(skip)
        .map_or(all.len(), |(i, _)| i);
    let found = find(&all[from..], quote, before)
        .map(|r| r.start + from..r.end + from)
        .or_else(|| find(&all, quote, before));
    let Some(found) = found else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut at = 0;
    for (i, text) in texts.iter().enumerate() {
        let (start, end) = (found.start.max(at), found.end.min(at + text.len()));
        if start < end {
            out.push((i, start - at..end - at));
        }
        at += text.len();
    }
    out
}

/// Marks the passages asked about in `md`, the page's blocks `run`, and says where they are.
pub fn mark(
    md: &Entity<Markdown>,
    blocks: &[Block],
    run: Range<usize>,
    comments: &[GuideComment],
    active: Option<&str>,
    cx: &mut Context<GuideView>,
) -> Vec<Asked> {
    let mut asked = Vec::new();
    md.update(cx, |m, cx| {
        let mut texts = None;
        let mut marks = Vec::new();
        for c in comments {
            if c.resolved || c.anchor.file.is_some() {
                continue;
            }
            let Some(block) = block_of(blocks, c).filter(|b| run.contains(b)) else {
                continue;
            };
            let skip = blocks[run.start..block]
                .iter()
                .map(|b| squash(&b.text).chars().count())
                .sum();
            let texts = texts.get_or_insert_with(|| m.texts());
            let before = c.anchor.before.as_deref().unwrap_or_default();
            let on = active == Some(c.id.as_str());
            for (block, range) in passage(texts, &c.quote, before, skip) {
                marks.push(PassageMark {
                    block,
                    range: range.clone(),
                    color: alpha(theme::accent(), if on { 0.48 } else { 0.24 }),
                    name: if on {
                        "guide-asked-active"
                    } else {
                        "guide-asked"
                    }
                    .into(),
                });
                asked.push(Asked {
                    comment: c.id.clone(),
                    md: md.clone(),
                    block,
                    range,
                });
            }
        }
        m.set_marks(marks, cx);
    });
    asked
}

/// The question whose passage is at `at`, the first asked of several.
pub fn at(asked: &[Asked], at: Point<Pixels>, cx: &gpui::App) -> Option<String> {
    asked
        .iter()
        .find(|a| {
            let md = a.md.read(cx);
            md.block(a.block).is_some_and(|(b, _)| b.contains(&at))
                && md.pos_at(at).is_some_and(|p| {
                    p.block == a.block && a.range.start <= p.offset && p.offset <= a.range.end
                })
        })
        .map(|a| a.comment.clone())
}

/// Scrolls `handle` as little as shows `it`: to its top, for one that doesn't fit (`scrollIntoView({block: "nearest"})`).
pub fn show(handle: &ScrollHandle, it: Bounds<Pixels>) {
    let view = handle.bounds();
    let (above, below) = (it.top() - view.top(), it.bottom() - view.bottom());
    let by = if above < px(0.) && below < px(0.) {
        above.max(below)
    } else if above > px(0.) && below > px(0.) {
        above.min(below)
    } else {
        return;
    };
    let offset = handle.offset();
    let y = (offset.y - by).min(px(0.)).max(-handle.max_offset().y);
    handle.set_offset(point(offset.x, y));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_passage_is_found_in_its_own_block_and_across_its_paragraphs() {
        let texts: Vec<String> = ["A state runs.", "one state", "two  states", "A state"]
            .map(str::to_owned)
            .into();
        assert_eq!(passage(&texts, "state", "", 0), [(0, 2..7)]);
        // After the first block's eleven characters.
        assert_eq!(passage(&texts, "state", "", 11), [(1, 4..9)]);
        // Two items of a list, and white space that differs.
        assert_eq!(
            passage(&texts, "state\ntwo states", "one ", 11),
            [(1, 4..9), (2, 0..11)]
        );
        // Not after there: the first of it all.
        assert_eq!(passage(&texts, "runs", "", 11), [(0, 8..12)]);
        assert_eq!(passage(&texts, "gone", "", 0), []);
    }
}
