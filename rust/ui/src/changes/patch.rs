//! The diffs as the Changes tab shows them (git/Patches.tsx's `PatchView` and DiffLines.tsx): the branch's head, a
//! summary of the files, and each file under a header that folds it away, its hunks' lines unified or side by side,
//! highlighted once it's scrolled near, with the comments for the agent under their lines. All of it is one virtual
//! list ([`Item`]s, `gpui::list`), the header of the file at the top drawn over it as CSS's `sticky` does.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Hsla, IntoElement, MouseButton, ParentElement, ScrollEvent, SharedString,
    Styled, StyledText, TextRun, WeakEntity, Window, div, font, list, prelude::*, px, relative,
    rgb,
};
use huntaway_a11y::{A11yExt as _, Node, Role, text_node};
use huntaway_markdown::highlight::{self, Run};
use huntaway_markdown::inline::Breaks;
use huntaway_markdown::select::{Area, untabbed};
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};

use super::comments::{Comment, LinePos, comment_lines, is_under, line_range};
use super::diffs::{FileDiff, highlightable, sides_of};
use super::text::{DiffText, block_of, raw_lines};
use super::{ChangesView, FileRuns, Parsed, Sel};
use crate::code::file_view::{ch, styled_line};
use crate::thread::text::{Look, frac_text};

/// A row of a file's diff: a hunk's header (`line` None) or one of its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiffRow {
    pub hunk: usize,
    pub line: Option<usize>,
}

/// A row of the split layout: a hunk's header, or a line on either side (context is on both).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitRow {
    Head(usize),
    Pair(Option<usize>, Option<usize>),
}

/// What's drawn of a file's diff, worked out once per diff.
pub(crate) struct FileLayout {
    pub rows: Vec<DiffRow>,
    pub pairs: Vec<SplitRow>,
    /// The digits of its largest line number.
    pub width: usize,
    /// Its longest line, in columns.
    pub columns: usize,
}

pub(crate) fn layout_of(f: &FileDiff) -> FileLayout {
    let rows: Vec<DiffRow> = f
        .hunks
        .iter()
        .enumerate()
        .flat_map(|(hunk, h)| {
            std::iter::once(DiffRow { hunk, line: None }).chain((0..h.lines.len()).map(move |l| {
                DiffRow {
                    hunk,
                    line: Some(l),
                }
            }))
        })
        .collect();
    let mut pairs = Vec::new();
    let (mut dels, mut adds): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    let flush = |pairs: &mut Vec<SplitRow>, dels: &mut Vec<usize>, adds: &mut Vec<usize>| {
        for k in 0..dels.len().max(adds.len()) {
            pairs.push(SplitRow::Pair(dels.get(k).copied(), adds.get(k).copied()));
        }
        dels.clear();
        adds.clear();
    };
    for (i, r) in rows.iter().enumerate() {
        let Some(l) = r.line else {
            flush(&mut pairs, &mut dels, &mut adds);
            pairs.push(SplitRow::Head(i));
            continue;
        };
        match f.hunks[r.hunk].lines[l].kind {
            '-' => {
                // Removals after additions start the next pair of runs.
                if !adds.is_empty() {
                    flush(&mut pairs, &mut dels, &mut adds);
                }
                dels.push(i)
            }
            '+' => adds.push(i),
            _ => {
                flush(&mut pairs, &mut dels, &mut adds);
                pairs.push(SplitRow::Pair(Some(i), Some(i)));
            }
        }
    }
    flush(&mut pairs, &mut dels, &mut adds);
    let width = f
        .hunks
        .iter()
        .map(|h| (h.old_start + h.old_count).max(h.new_start + h.new_count))
        .max()
        .unwrap_or(0)
        .to_string()
        .len();
    let columns = f
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .map(|l| l.text.chars().count())
        .max()
        .unwrap_or(0);
    FileLayout {
        rows,
        pairs,
        width,
        columns,
    }
}

/// An item of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    /// The scroller's padding (`py-1.5`).
    Top,
    Bottom,
    /// `Diff unavailable: …`.
    Unavailable(String),
    /// A new file the diff hasn't the contents of.
    Unread(String),
    /// Where the branch's changes are from, and its commits (`BranchHead`).
    Head,
    Empty,
    /// The files changed, with their counts.
    Summary,
    /// A file's header, by its place among the files shown.
    File(usize),
    /// The `py-0.5` above and below a file's lines.
    Pad(usize),
    Hunk(usize, usize),
    Line(usize, usize),
    Pair(usize, usize),
    /// The comments under a row.
    Comments(usize, usize),
    /// A binary file, a conflict's diff, or one with no hunks, as it is.
    Raw(usize),
}

impl Item {
    fn file(&self) -> Option<usize> {
        match *self {
            Item::File(k)
            | Item::Pad(k)
            | Item::Hunk(k, _)
            | Item::Line(k, _)
            | Item::Pair(k, _)
            | Item::Comments(k, _)
            | Item::Raw(k) => Some(k),
            _ => None,
        }
    }
}

/// `+`, `-` and context lines' colours (`LINE_BG`, `LINE_FG`, `MARK_FG`).
fn line_bg(kind: char) -> Option<Hsla> {
    match kind {
        '+' => Some(alpha(tw::emerald_500(), 0.09)),
        '-' => Some(alpha(tw::red_500(), 0.09)),
        _ => None,
    }
}
fn line_fg(kind: char) -> Hsla {
    match kind {
        '+' => tw::emerald_300().into(),
        '-' => tw::red_300().into(),
        _ => rgb(0xb4b4c4).into(),
    }
}
fn mark_fg(kind: char) -> Hsla {
    match kind {
        '+' => tw::emerald_400().into(),
        '-' => tw::red_400().into(),
        _ => theme::faint().into(),
    }
}

/// A line's colour in a diff shown as it is.
fn raw_color(l: &str) -> Hsla {
    if l.starts_with("++") || l.starts_with("+ ") || l.starts_with(" +") {
        tw::emerald_300().into()
    } else if l.starts_with("--") || l.starts_with("- ") || l.starts_with(" -") {
        tw::red_300().into()
    } else if l.starts_with("@@") {
        theme::accent().into()
    } else {
        rgb(0xb4b4c4).into()
    }
}

/// Diffs this big start folded.
fn big(f: &FileDiff) -> bool {
    f.adds + f.dels > 1500
}

/// What a file's header says (`fileLabel`).
fn file_label(f: &FileDiff) -> String {
    match (&f.old_path, &f.new_path) {
        (Some(o), Some(n)) if o != n => format!("{o} → {n}"),
        (None, _) => format!("{} (new)", f.path),
        (_, None) => format!("{} (deleted)", f.path),
        _ => f.path.clone(),
    }
}

const ROW_H: f32 = 18.;

impl ChangesView {
    /// The shown file `k`'s index in the parsed files.
    fn file_at(&self, k: usize) -> Option<usize> {
        self.shown.get(k).copied()
    }

    pub(super) fn is_folded(&self, k: usize, f: &FileDiff) -> bool {
        self.folded
            .get(&format!("{k}:{}", f.path))
            .copied()
            .unwrap_or_else(|| big(f))
    }

    /// The comments and drafts under each row of the shown files.
    fn under(&self, parsed: &Parsed) -> HashMap<(usize, usize), Vec<Comment>> {
        let source = self.source();
        let editing: Vec<&str> = self
            .review
            .drafts
            .iter()
            .filter_map(|d| d.of.as_deref())
            .collect();
        let items: Vec<&Comment> = self
            .review
            .comments
            .iter()
            .filter(|c| !editing.contains(&c.id.as_str()))
            .chain(&self.review.drafts)
            .filter(|c| c.lines.where_ == source.key)
            .collect();
        let mut m: HashMap<(usize, usize), Vec<Comment>> = HashMap::new();
        for (k, &i) in self.shown.iter().enumerate() {
            let f = &parsed.files[i];
            let layout = &parsed.layouts[i];
            for c in items.iter().filter(|c| c.lines.path == f.path) {
                let row = layout.rows.iter().position(|r| {
                    r.line.is_some_and(|l| {
                        let l = &f.hunks[r.hunk].lines[l];
                        is_under(&c.lines, &source.key, &f.path, l.kind, l.old, l.new)
                    })
                });
                if let Some(row) = row {
                    m.entry((k, row)).or_default().push((*c).clone());
                }
            }
        }
        m
    }

    /// The list's items for the diff as it is now.
    fn build_items(
        &mut self,
        parsed: &Parsed,
        file_ix: Option<usize>,
        unread_at: Option<&str>,
    ) -> Vec<Item> {
        let mut out = vec![Item::Top];
        if !parsed.diff.available {
            out.push(Item::Unavailable(
                parsed.diff.reason.clone().unwrap_or_default(),
            ));
            out.push(Item::Bottom);
            self.shown.clear();
            return out;
        }
        if let Some(p) = unread_at {
            out.push(Item::Unread(p.to_string()));
            out.push(Item::Bottom);
            self.shown.clear();
            return out;
        }
        let shown: Vec<usize> = match file_ix {
            Some(i) => vec![i],
            None => (0..parsed.files.len()).collect(),
        };
        if self.shown != shown {
            self.sel = None;
            self.shown = shown.clone();
        }
        if file_ix.is_none() {
            out.push(Item::Head);
        }
        if shown.is_empty() {
            out.push(Item::Empty);
        }
        if shown.len() > 1 {
            out.push(Item::Summary);
        }
        let under = self.under(parsed);
        for (k, &i) in shown.iter().enumerate() {
            let f = &parsed.files[i];
            out.push(Item::File(k));
            if self.is_folded(k, f) {
                continue;
            }
            out.push(Item::Pad(k));
            if f.binary || f.combined || f.hunks.is_empty() {
                out.push(Item::Raw(k));
            } else if self.split {
                for (p, pair) in parsed.layouts[i].pairs.iter().enumerate() {
                    match *pair {
                        SplitRow::Head(row) => out.push(Item::Hunk(k, row)),
                        SplitRow::Pair(l, r) => {
                            out.push(Item::Pair(k, p));
                            for row in [l, r.filter(|r| Some(*r) != l)].into_iter().flatten() {
                                if under.contains_key(&(k, row)) {
                                    out.push(Item::Comments(k, row));
                                }
                            }
                        }
                    }
                }
            } else {
                for (row, r) in parsed.layouts[i].rows.iter().enumerate() {
                    if r.line.is_none() {
                        out.push(Item::Hunk(k, row));
                    } else {
                        out.push(Item::Line(k, row));
                        if under.contains_key(&(k, row)) {
                            out.push(Item::Comments(k, row));
                        }
                    }
                }
            }
            out.push(Item::Pad(k));
        }
        out.push(Item::Bottom);
        self.under_rows = under;
        out
    }

    /// The list's items set to `items`, the ones that didn't change kept (and measured) where they are.
    fn sync_items(&mut self, items: Vec<Item>) {
        if *self.items == items {
            return;
        }
        let old = &self.items;
        let prefix = old.iter().zip(&items).take_while(|(a, b)| a == b).count();
        let max_suffix = old.len().min(items.len()) - prefix;
        let suffix = old
            .iter()
            .rev()
            .zip(items.iter().rev())
            .take(max_suffix)
            .take_while(|(a, b)| a == b)
            .count();
        self.list
            .splice(prefix..old.len() - suffix, items.len() - prefix - suffix);
        self.items = Rc::new(items);
    }

    // Picking lines and commenting on them.

    fn on_line(&mut self, k: usize, row: usize, shift: bool, cx: &mut Context<Self>) {
        if shift {
            self.sel = Some(match self.sel {
                Some(s) if s.file == k => Sel { cursor: row, ..s },
                _ => Sel {
                    file: k,
                    anchor: row,
                    cursor: row,
                },
            });
        } else {
            self.dragging = true;
            self.sel = Some(Sel {
                file: k,
                anchor: row,
                cursor: row,
            });
        }
        cx.notify();
    }

    fn on_hover_row(&mut self, k: usize, row: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered = Some((k, row));
            if self.dragging
                && let Some(s) = self.sel.as_mut()
                && s.file == k
            {
                s.cursor = row;
            }
        } else if self.hovered == Some((k, row)) {
            self.hovered = None;
        }
        cx.notify();
    }

    fn chosen(&self, k: usize, row: usize) -> bool {
        self.sel.is_some_and(|s| {
            s.file == k && row >= s.anchor.min(s.cursor) && row <= s.anchor.max(s.cursor)
        })
    }

    pub(super) fn comment_on(&mut self, k: usize, from: usize, to: usize, cx: &mut Context<Self>) {
        let (Some(parsed), Some(i)) = (self.parsed.clone(), self.file_at(k)) else {
            return;
        };
        let f = &parsed.files[i];
        let picked: Vec<LinePos> = parsed.layouts[i].rows
            [from.min(to)..=from.max(to).min(parsed.layouts[i].rows.len() - 1)]
            .iter()
            .filter_map(|r| r.line.map(|line| LinePos { hunk: r.hunk, line }))
            .collect();
        let source = self.source();
        if let Some(lines) = comment_lines(f, &source, &picked) {
            let mut id = String::new();
            self.edit_review(cx, |r| id = r.open_draft(lines));
            self.focus_draft = Some(id);
        }
        self.sel = None;
        cx.notify();
    }

    /// What the page asked (`super::Asked`), done once the diff has come.
    pub(super) fn apply_asked(&mut self, cx: &mut Context<Self>) {
        let Some(parsed) = self.parsed.clone() else {
            return;
        };
        let Some(mut asked) = self.asked.take() else {
            return;
        };
        if let Some((path, line, note)) = asked.comment.take() {
            let at = self.shown.iter().enumerate().find_map(|(k, &i)| {
                let f = &parsed.files[i];
                (f.path == path)
                    .then(|| {
                        parsed.layouts[i].rows.iter().position(|r| {
                            r.line.is_some_and(|l| {
                                let l = &f.hunks[r.hunk].lines[l];
                                l.kind != '-' && l.new == Some(line)
                            })
                        })
                    })?
                    .map(|row| (k, row))
            });
            if let Some((k, row)) = at {
                self.comment_on(k, row, row, cx);
                if let Some(id) = self.focus_draft.take() {
                    self.edit_review(cx, |r| {
                        r.set_draft_note(&id, &note);
                        r.save_draft(&id);
                    });
                }
            }
        }
        if let Some(y) = asked.scroll.take() {
            self.scroll_to_px(y);
        }
    }

    /// The list scrolled `y` pixels down, by the heights its items have (or will have, for those not drawn yet).
    fn scroll_to_px(&mut self, y: f32) {
        let Some(parsed) = self.parsed.clone() else {
            return;
        };
        let line = |n: usize| n as f32 * ROW_H;
        let mut at = 0.;
        for (ix, item) in self.items.iter().enumerate() {
            let h = match item {
                Item::Top | Item::Bottom => 6.,
                Item::Pad(_) => 2.,
                Item::File(_) => 20.,
                Item::Hunk(..) | Item::Line(..) => ROW_H,
                Item::Head => {
                    let commits = parsed
                        .diff
                        .commits
                        .as_deref()
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                        .map_or(0., |c| 4. + line(c.lines().count()));
                    line(1) + commits + 8.
                }
                Item::Summary => line(self.shown.len() + 1) + 8.,
                _ => self
                    .list
                    .bounds_for_item(ix)
                    .map_or(ROW_H, |b| f32::from(b.size.height)),
            };
            if at + h > y {
                self.list.scroll_to(gpui::ListOffset {
                    item_ix: ix,
                    offset_in_item: px(y - at),
                });
                return;
            }
            at += h;
        }
    }

    // Highlighting.

    fn highlight(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.runs.contains_key(&i) {
            return;
        }
        let Some(parsed) = self.parsed.clone() else {
            return;
        };
        let f = &parsed.files[i];
        let Some(lang) = highlightable(f) else {
            self.runs.insert(i, None);
            return;
        };
        self.runs.insert(i, None);
        let sides = sides_of(f);
        let diff = parsed.diff.clone();
        let work = cx.background_executor().spawn(async move {
            let texts: Vec<Option<Vec<Vec<Run>>>> = sides
                .texts
                .iter()
                .map(|t| {
                    if t.is_empty() {
                        Some(vec![])
                    } else {
                        highlight::highlight(&lang, t)
                    }
                })
                .collect();
            let runs: FileRuns = sides
                .at
                .iter()
                .map(|lines| {
                    lines
                        .iter()
                        .map(|&(t, l)| {
                            texts
                                .get(t)
                                .and_then(|x| x.as_ref())
                                .and_then(|x| x.get(l).cloned())
                        })
                        .collect()
                })
                .collect();
            runs
        });
        self.highlighting.push(cx.spawn(async move |this, cx| {
            let runs = work.await;
            this.update(cx, |v, cx| {
                if v.parsed
                    .as_ref()
                    .is_some_and(|p| Rc::ptr_eq(&p.diff, &diff))
                {
                    v.runs.insert(i, Some(Rc::new(runs)));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The pane under the bar: the list, the file's header over it, scrolled sideways by hand (unified lines don't
    /// wrap).
    pub(super) fn diff_pane(
        &mut self,
        parsed: Option<&Rc<Parsed>>,
        file_ix: Option<usize>,
        unread_at: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(parsed) = parsed else {
            return div().min_h_0().flex_1().bg(theme::bg()).into_any_element();
        };
        let items = self.build_items(parsed, file_ix, unread_at);
        self.sync_items(items);
        let this = cx.entity().downgrade();
        let text = match &self.text {
            Some(t) if t.is_of(&self.items, parsed, &self.shown) => t.clone(),
            _ => Rc::new(DiffText {
                items: self.items.clone(),
                parsed: parsed.clone(),
                shown: self.shown.clone(),
            }),
        };
        self.text = Some(text.clone());
        let area = Area::new(format!("changes:{}", cx.entity_id()), text).scroller();
        self.area = Some(area.clone());
        let ch = ch(window, 12.);
        // Off a jump once its comment is in the list.
        if let Some(j) = self.jump.take() {
            let at = self.items.iter().position(|it| match it {
                Item::Comments(k, row) => self
                    .under_rows
                    .get(&(*k, *row))
                    .is_some_and(|cs| cs.iter().any(|c| c.id == j || c.of.as_deref() == Some(&j))),
                _ => false,
            });
            if let Some(ix) = at {
                self.list.scroll_to_reveal_item(ix);
            }
        }

        let w = this.clone();
        let body = list(self.list.clone(), move |ix, window, cx| {
            let Some(e) = w.upgrade() else {
                return div().into_any_element();
            };
            let (el, want) = e.read(cx).render_item(ix, ch, &w);
            // DiffLines' `data-diff`: round each of a file's rows here (the list draws them one by one).
            let path = e.read(cx).diff_path(ix);
            let el = match path {
                Some(p) => div()
                    .child(el)
                    .a11y(Node::new(Role::Generic).attr("data-diff", p))
                    .into_any_element(),
                None => el,
            };
            if let Some(i) = want {
                window.defer(cx, move |_, cx| e.update(cx, |v, cx| v.highlight(i, cx)));
            }
            // The scroller's `font-mono text-[12px] leading-[18px]`: a list item doesn't inherit the list's text style.
            div()
                .w_full()
                .font_family(theme::MONO)
                .text_size(px(12.))
                .line_height(px(ROW_H))
                .text_color(theme::fg())
                .child(el)
                .into_any_element()
        })
        .size_full()
        .font_family(theme::MONO)
        .text_size(px(12.))
        .line_height(px(ROW_H));

        // The header of the file at the top, kept there (`sticky`).
        let top = self.list.logical_scroll_top();
        let sticky = self.items.get(top.item_ix).and_then(|it| {
            let k = it.file()?;
            if matches!(it, Item::File(_)) && top.offset_in_item <= px(0.) {
                return None;
            }
            let last = self
                .items
                .iter()
                .rposition(|x| x.file() == Some(k))
                .unwrap_or(top.item_ix);
            let list_top = self.pane.get()?.origin.y;
            let bottom = self
                .list
                .bounds_for_item(last)
                .map_or(f32::MAX, |b| f32::from(b.bottom() - list_top));
            Some((k, bottom.min(20.) - 20.))
        });
        let head = sticky.and_then(|(k, y)| {
            let i = self.file_at(k)?;
            Some(
                div()
                    .absolute()
                    .left(px(if self.bare { 8. } else { 0. }))
                    .right(px(if self.bare { 8. } else { 0. }))
                    .top(px(y))
                    // What's under it isn't selected through it.
                    .block_mouse_except_scroll()
                    .font_family(theme::MONO)
                    .text_size(px(12.))
                    .line_height(px(ROW_H))
                    .child(self.file_head(k, &parsed.files[i], &this)),
            )
        });

        let max_x = if self.split {
            0.
        } else {
            let widest = self
                .shown
                .iter()
                .map(|&i| {
                    (parsed.layouts[i].columns + 2 * parsed.layouts[i].width + 5) as f32 * ch + 12.
                })
                .fold(0., f32::max);
            let pane = self.pane.get().map_or(0., |b| f32::from(b.size.width));
            (widest - pane).max(0.)
        };
        self.scroll_x = self.scroll_x.min(max_x);
        let w = this.clone();
        div()
            .id("diff-pane")
            .relative()
            .min_h_0()
            .flex_1()
            .bg(theme::bg())
            .overflow_hidden()
            .when(self.bare, |d| d.px(px(8.)))
            .child(self.pane.measure())
            .on_scroll(move |e: &ScrollEvent, window, cx| {
                let d = e.delta.pixel_delta(window.line_height());
                if f32::from(d.x).abs() > f32::from(d.y).abs() {
                    w.update(cx, |v, cx| {
                        v.scroll_x = (v.scroll_x - f32::from(d.x)).clamp(0., max_x);
                        cx.notify();
                    })
                    .ok();
                }
            })
            .child(area.wrap(body))
            .children(head)
            .into_any_element()
    }

    /// The path of the file whose diff item `ix` is a row of (its hunks' heads and lines, and the comments under them).
    fn diff_path(&self, ix: usize) -> Option<SharedString> {
        let k = match self.items.get(ix)? {
            Item::Hunk(k, _) | Item::Line(k, _) | Item::Pair(k, _) | Item::Comments(k, _) => *k,
            _ => return None,
        };
        let i = self.file_at(k)?;
        Some(self.parsed.as_ref()?.files.get(i)?.path.clone().into())
    }

    /// A file's header (`data-file-head`): folds it on a click, and opens it in the Code tab.
    fn file_head(&self, k: usize, f: &FileDiff, this: &WeakEntity<Self>) -> AnyElement {
        let fold = self.is_folded(k, f);
        let key = format!("{k}:{}", f.path);
        let (w, w2) = (this.clone(), this.clone());
        let file = f.clone();
        div()
            .id(SharedString::from(format!("file-head:{key}")))
            .w_full()
            .flex()
            .gap(px(8.))
            .h(px(20.))
            .border_y_1()
            .border_color(theme::line())
            .bg(theme::panel_2())
            .px(px(6.))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                let key = key.clone();
                w.update(cx, |v, cx| {
                    v.folded.insert(key, !fold);
                    cx.notify();
                })
                .ok();
            })
            .child(div().flex_none().text_color(theme::faint()).child(if fold {
                "▶"
            } else {
                "▼"
            }))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(file_label(f))),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(tw::emerald_400())
                    .child(huntaway_a11y::text(format!("+{}", f.adds))),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(format!("−{}", f.dels))),
            )
            .when(f.new_path.is_some() && !self.bare, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("open:{}", f.path)))
                        .flex_none()
                        .flex()
                        .items_center()
                        .tooltip(huntaway_widgets::tooltip::text("Open in the Code tab"))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            w2.update(cx, |v, cx| v.open_in_code(&file, window, cx))
                                .ok();
                        })
                        .child(icon(Icon::FileCode, 12., theme::faint()))
                        .a11y(
                            Node::new(Role::Button)
                                .title("Open in the Code tab")
                                .name(format!("Open {} in the Code tab", f.path)),
                        ),
                )
            })
            .into_any_element()
    }

    /// Item `ix`, and a file (by its index in the parsed files) to highlight now that it's in view.
    fn render_item(
        &self,
        ix: usize,
        ch: f32,
        this: &WeakEntity<Self>,
    ) -> (AnyElement, Option<usize>) {
        let (Some(item), Some(parsed)) = (self.items.get(ix), self.parsed.as_ref()) else {
            return (div().into_any_element(), None);
        };
        let px6 = |d: gpui::Div| d.px(px(6.));
        let el = match item {
            // The compare view's diff is in a `p-2`, the Changes tab's scroller a `py-1.5`.
            Item::Top | Item::Bottom => div()
                .h(px(if self.bare { 8. } else { 6. }))
                .into_any_element(),
            Item::Unavailable(reason) => px6(div())
                .text_px(12.)
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(format!("Diff unavailable: {reason}")))
                .into_any_element(),
            Item::Unread(path) => {
                let (w, p) = (this.clone(), path.clone());
                px6(div())
                    .font_family(theme::SANS)
                    .text_px(13.)
                    .line_height(px(19.5))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("A new file. Its contents aren't in the diff, which reads only the first 50 new files and its first 2 MB:"))
                    .child(
                        div()
                            .id("open-unread")
                            .text_color(theme::accent())
                            .hover(|s| s.underline())
                            .on_click(move |_, window, cx| {
                                w.update(cx, |v, cx| v.open_path(&p, None, window, cx)).ok();
                            })
                            .child(huntaway_a11y::text("open it in the Code tab to see it.")),
                    )
                    .into_any_element()
            }
            Item::Empty => px6(div())
                .text_color(theme::faint())
                .child(huntaway_a11y::text("No changes yet."))
                .into_any_element(),
            Item::Head => {
                let d = &parsed.diff;
                let base = d.base.clone().flatten().unwrap_or_default();
                px6(div())
                    .pb(px(8.))
                    .when_some(d.merge_base.clone().flatten(), |el, mb| {
                        el.child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                            format!(
                                "From {} on {base}{}",
                                &mb[..mb.len().min(8)],
                                match &d.branch {
                                    Some(b) =>
                                        format!(": the commits on {b} (the task has no worktree)"),
                                    None => ", with uncommitted changes".into(),
                                }
                            ),
                        )))
                    })
                    .when_some(
                        d.commits
                            .as_deref()
                            .map(str::trim)
                            .filter(|c| !c.is_empty()),
                        |el, c| {
                            el.child(
                                div()
                                    .mt(px(4.))
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(c.to_string())),
                            )
                        },
                    )
                    .when(parsed.cut, |el| {
                        el.child(div().mt(px(4.)).text_color(tw::amber_300()).child(
                            huntaway_a11y::text("The diff is too big to show all of it."),
                        ))
                    })
                    .into_any_element()
            }
            Item::Summary => {
                let files: Vec<&FileDiff> = self.shown.iter().map(|&i| &parsed.files[i]).collect();
                let (adds, dels) = files
                    .iter()
                    .fold((0, 0), |(a, d), f| (a + f.adds, d + f.dels));
                px6(div())
                    .pb(px(8.))
                    .child(
                        div()
                            .flex()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!(
                                "{} files changed, ",
                                files.len()
                            )))
                            .child(
                                div()
                                    .text_color(tw::emerald_400())
                                    .child(huntaway_a11y::text(format!("+{adds}"))),
                            )
                            .child(huntaway_a11y::text(" "))
                            .child(
                                div()
                                    .text_color(tw::red_400())
                                    .child(huntaway_a11y::text(format!("−{dels}"))),
                            ),
                    )
                    .children(files.iter().enumerate().map(|(k, f)| {
                        let w = this.clone();
                        div()
                            .id(("summary", k))
                            .flex()
                            .gap(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(white(0.05)))
                            .on_click(move |_, _, cx| {
                                w.update(cx, |v, cx| {
                                    if let Some(at) =
                                        v.items.iter().position(|x| *x == Item::File(k))
                                    {
                                        v.list.scroll_to(gpui::ListOffset {
                                            item_ix: at,
                                            offset_in_item: px(0.),
                                        });
                                        cx.notify();
                                    }
                                })
                                .ok();
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(file_label(f))),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(tw::emerald_400())
                                    .child(huntaway_a11y::text(format!("+{}", f.adds))),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(6. * ch))
                                    .text_color(tw::red_400())
                                    .child(huntaway_a11y::text(format!("−{}", f.dels))),
                            )
                    }))
                    .into_any_element()
            }
            Item::File(k) => match self.file_at(*k) {
                // Patches.tsx's `data-file` round a file's header and lines: on its header here.
                Some(i) => self
                    .file_head(*k, &parsed.files[i], this)
                    .a11y(Node::new(Role::Generic).attr("data-file", parsed.files[i].path.clone()))
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Item::Pad(_) => div().h(px(2.)).into_any_element(),
            Item::Raw(k) => {
                let Some(i) = self.file_at(*k) else {
                    return (div().into_any_element(), None);
                };
                let f = &parsed.files[i];
                if f.binary {
                    px6(div())
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("Binary file"))
                        .into_any_element()
                } else {
                    // All of it one text, a run a line in its colour.
                    let lines: Vec<_> = raw_lines(f).iter().map(|l| untabbed(l)).collect();
                    let runs = lines
                        .iter()
                        .enumerate()
                        .map(|(n, l)| TextRun {
                            len: l.len() + usize::from(n + 1 < lines.len()),
                            font: font(theme::MONO),
                            color: raw_color(l),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        })
                        .filter(|r| r.len > 0)
                        .collect();
                    px6(div())
                        .whitespace_nowrap()
                        .when(f.combined, |d| {
                            d.child(div().mb(px(4.)).text_color(tw::amber_300()).child(
                                huntaway_a11y::text("A conflict: resolve it in the file, then stage it from the files panel."),
                            ))
                        })
                        .child(self.line(block_of(ix, 0), &lines.join("\n"), runs))
                        .into_any_element()
                }
            }
            Item::Hunk(k, row) => {
                let Some(i) = self.file_at(*k) else {
                    return (div().into_any_element(), None);
                };
                let f = &parsed.files[i];
                let h = &f.hunks[parsed.layouts[i].rows[*row].hunk];
                let text = h.header();
                let runs = vec![
                    TextRun {
                        len: text.len(),
                        font: font(theme::MONO),
                        color: alpha(theme::accent(), 0.9),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    },
                    TextRun {
                        len: h.heading.len(),
                        font: font(theme::MONO),
                        color: theme::faint().into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    },
                ]
                .into_iter()
                .filter(|r| r.len > 0)
                .collect::<Vec<_>>();
                div()
                    .flex()
                    .items_center()
                    .h(px(ROW_H))
                    .bg(alpha(theme::accent(), 0.06))
                    .px(px(6.))
                    .when(!self.split, |d| {
                        d.ml(px(-self.scroll_x)).min_w(relative(1.))
                    })
                    .child(
                        div()
                            .whitespace_nowrap()
                            .when(self.split, |d| d.min_w_0().truncate())
                            .child(self.line(
                                block_of(ix, 0),
                                &format!("{text}{}", h.heading),
                                runs,
                            )),
                    )
                    .a11y(Node::new(Role::Generic).attr("data-i", row.to_string()))
                    .into_any_element()
            }
            Item::Line(k, row) => {
                let Some(i) = self.file_at(*k) else {
                    return (div().into_any_element(), None);
                };
                let want = (!self.runs.contains_key(&i)).then_some(i);
                let el = self.cell(parsed, ix, *k, i, Some(*row), Nums::Both, ch, this);
                return (
                    div().ml(px(-self.scroll_x)).child(el).into_any_element(),
                    want,
                );
            }
            Item::Pair(k, p) => {
                let Some(i) = self.file_at(*k) else {
                    return (div().into_any_element(), None);
                };
                let want = (!self.runs.contains_key(&i)).then_some(i);
                let SplitRow::Pair(l, r) = parsed.layouts[i].pairs[*p] else {
                    return (div().into_any_element(), None);
                };
                return (
                    div()
                        .flex()
                        .child(self.cell(parsed, ix, *k, i, l, Nums::Old, ch, this))
                        .child(self.cell(parsed, ix, *k, i, r, Nums::New, ch, this))
                        .a11y(Node::new(Role::Generic).attr("class", "flex"))
                        .into_any_element(),
                    want,
                );
            }
            Item::Comments(k, row) => {
                let cs = self
                    .under_rows
                    .get(&(*k, *row))
                    .cloned()
                    .unwrap_or_default();
                div()
                    .font_family(theme::SANS)
                    .children(cs.iter().map(|c| self.comment_box(c, this)))
                    .into_any_element()
            }
        };
        (el, None)
    }

    /// The text of block `block` of the diff, that can be selected: `text` as it's drawn (its tabs as spaces).
    fn line(&self, block: usize, text: &str, runs: Vec<TextRun>) -> AnyElement {
        let text = StyledText::new(text.to_owned()).with_runs(runs);
        match &self.area {
            Some(a) => a.line(block, text).into_any_element(),
            None => huntaway_a11y::styled(text).into_any_element(),
        }
    }

    /// A line of the diff: the whole row (unified), or its side of one (split); item `ix`'s, of the list.
    #[allow(clippy::too_many_arguments)]
    fn cell(
        &self,
        parsed: &Parsed,
        ix: usize,
        k: usize,
        i: usize,
        row: Option<usize>,
        nums: Nums,
        ch: f32,
        this: &WeakEntity<Self>,
    ) -> AnyElement {
        let split = self.split;
        let layout = &parsed.layouts[i];
        let f = &parsed.files[i];
        let line = row.and_then(|r| {
            let d = layout.rows.get(r)?;
            Some(&f.hunks[d.hunk].lines[d.line?])
        });
        let (Some(row), Some(l)) = (row, line) else {
            return div()
                .bg(white(0.015))
                .w(relative(0.5))
                .self_stretch()
                .border_r_1()
                .border_color(alpha(theme::line(), 0.5))
                .when(nums == Nums::New, |d| d.border_r_0())
                .a11y(Node::new(Role::Generic).attr("class", "w-1/2"))
                .into_any_element();
        };
        let width = layout.width;
        let on = self.chosen(k, row);
        let runs: Option<&Vec<Run>> = self
            .runs
            .get(&i)
            .and_then(|r| r.as_ref())
            .and_then(|r| r.get(layout.rows[row].hunk))
            .and_then(|h| h.get(layout.rows[row].line?))
            .and_then(|l| l.as_ref());
        let plain: Hsla = if on {
            theme::fg().into()
        } else if runs.is_some() {
            crate::code::file_view::color(highlight::DEFAULT_FG)
        } else {
            line_fg(l.kind)
        };
        let bare = self.bare;
        let num = |n: Option<u32>, w: usize, side: &'static str| {
            let this = this.clone();
            div()
                .id(SharedString::from(format!("n{side}{k}:{row}")))
                .flex_none()
                .flex()
                .justify_end()
                .w(px(w as f32 * ch))
                .pr(px(ch))
                .text_color(alpha(theme::faint(), 0.7))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                // Lines are picked by their numbers only where they can be commented on.
                .when(!bare, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(theme::muted()))
                        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                            window.prevent_default();
                            let shift = e.modifiers.shift;
                            // A line picked brings the keys to the view (Changes.tsx focuses it on a press outside a field).
                            this.update(cx, |v, cx| {
                                window.focus(&v.focus, cx);
                                v.on_line(k, row, shift, cx)
                            })
                            .ok();
                        })
                })
                .child(n.map(|n| n.to_string()).unwrap_or_default())
                .a11y(text_node(n.map(|n| n.to_string()).unwrap_or_default()))
        };
        let text = if l.text.is_empty() {
            StyledText::new(" ")
        } else {
            let (t, r) = styled_line(&l.text, runs.map(Vec::as_slice), None, plain);
            StyledText::new(t).with_runs(r)
        };
        let block = block_of(ix, usize::from(nums == Nums::New));
        let commentable = self.hovered == Some((k, row));
        let button_left = match nums {
            Nums::Both => (2 * width + 3) as f32 * ch,
            _ => (width + 1) as f32 * ch,
        };
        let w_hover = this.clone();
        let w_button = this.clone();
        let chosen_here = on;
        let sel = self.sel;
        let spans = crate::code::spans::code_spans(&l.text, runs.map(Vec::as_slice), ch);
        let mut text_el = div()
            .relative()
            .text_color(plain)
            .pr(px(12.))
            .child(match &self.area {
                Some(a) => a.line(block, text).silent().into_any_element(),
                None => text.into_any_element(),
            })
            .child(spans);
        if split {
            text_el = text_el.min_w_0().flex_1();
        } else {
            text_el = text_el.whitespace_nowrap().flex_none();
        }
        div()
            .id(SharedString::from(format!("{}{k}:{row}", nums.tag())))
            .relative()
            .flex()
            .min_h(px(ROW_H))
            .when(split, |d| {
                d.w(relative(0.5))
                    .min_w_0()
                    .border_r_1()
                    .border_color(alpha(theme::line(), 0.5))
                    .when(nums == Nums::New, |d| d.border_r_0())
            })
            .when(!split, |d| d.min_w(relative(1.)).whitespace_nowrap())
            .map(|d| {
                if on {
                    d.bg(alpha(theme::accent(), 0.3))
                } else if let Some(bg) = line_bg(l.kind) {
                    d.bg(bg)
                } else {
                    d
                }
            })
            .when(!bare, |d| {
                d.on_hover(move |h, _, cx| {
                    let h = *h;
                    w_hover
                        .update(cx, |v, cx| v.on_hover_row(k, row, h, cx))
                        .ok();
                })
            })
            .when(nums != Nums::New, |d| {
                d.child(num(
                    if l.kind == '+' { None } else { l.old },
                    if nums == Nums::Both {
                        width + 2
                    } else {
                        width + 1
                    },
                    "o",
                ))
            })
            .when(nums != Nums::Old, |d| {
                d.child(num(
                    if l.kind == '-' { None } else { l.new },
                    width + 1,
                    "n",
                ))
            })
            .child(
                div()
                    .flex_none()
                    .w(px(2. * ch))
                    .flex()
                    .justify_center()
                    .text_color(mark_fg(l.kind))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .child(huntaway_a11y::text(l.kind.to_string())),
            )
            .child(
                text_el
                    .when(l.no_eol, |d| {
                        d.child(
                            div()
                                .ml(px(8.))
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("⏎̸ no newline at end")),
                        )
                    })
                    .a11y(Node::new(Role::Text)),
            )
            .when(commentable, |d| {
                d.child(
                    div()
                        .id("comment-button")
                        .absolute()
                        .top_0()
                        .left(px(button_left))
                        .h(px(18.))
                        .w(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .bg(theme::accent_strong())
                        .hover(|s| s.bg(theme::accent()))
                        .tooltip(huntaway_widgets::tooltip::text("Comment for the agent (n)"))
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, _, cx| {
                            w_button
                                .update(cx, |v, cx| match sel {
                                    Some(s) if chosen_here => {
                                        v.comment_on(s.file, s.anchor, s.cursor, cx)
                                    }
                                    _ => v.comment_on(k, row, row, cx),
                                })
                                .ok();
                        })
                        .child(icon(Icon::MessageSquarePlus, 12., gpui::white()))
                        .a11y(Node::new(Role::Button).title("Comment for the agent (n)")),
                )
            })
            .a11y(
                Node::new(Role::Generic)
                    .attr("data-i", row.to_string())
                    .attr("data-line", nums.attr())
                    .attr(
                        "class",
                        if split {
                            "flex w-1/2 min-w-0"
                        } else {
                            "flex whitespace-pre"
                        },
                    ),
            )
            .into_any_element()
    }

    /// A comment under its lines, or a draft of one being written (`CommentBox`).
    fn comment_box(&self, c: &Comment, this: &WeakEntity<Self>) -> AnyElement {
        let draft = self.review.drafts.iter().find(|d| d.id == c.id);
        let wide = !self.split;
        let inner: AnyElement = match draft {
            Some(d) => {
                let (w1, w2, id1, id2) = (this.clone(), this.clone(), d.id.clone(), d.id.clone());
                let of = d.of.is_some();
                let empty = d.note.trim().is_empty();
                div()
                    .max_w(px(672.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(alpha(theme::accent(), 0.45))
                    .bg(theme::panel_2())
                    .p(px(8.))
                    .child(
                        div()
                            .mb(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_px(11.)
                            .line_height(px(16.5))
                            .text_color(theme::faint())
                            .child(icon(Icon::MessageSquarePlus, 11., theme::accent()))
                            .child(huntaway_a11y::text(format!(
                                "{} {}",
                                if of {
                                    "Change the comment on"
                                } else {
                                    "Comment for the agent on"
                                },
                                line_range(&d.lines)
                            ))),
                    )
                    .children(self.drafts.get(&d.id).cloned())
                    .child(
                        div()
                            .mt(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .mr_auto()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!(
                                        "Enter to {} · Shift+Enter for a new line · Esc to leave it",
                                        if of { "save" } else { "add" }
                                    ))),
                            )
                            .child(
                                Button::new(SharedString::from(format!("drop:{id1}")))
                                    .small()
                                    .label(if of { "Cancel" } else { "Discard" })
                                    .on_click(move |_, window, cx| {
                                        w1.update(cx, |v, cx| {
                                            v.edit_review(cx, |r| r.drop_draft(&id1));
                                            window.focus(&v.focus, cx);
                                        })
                                        .ok();
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(format!("save:{id2}")))
                                    .small()
                                    .primary()
                                    .disabled(empty)
                                    .label(if of { "Save" } else { "Add comment" })
                                    .on_click(move |_, window, cx| {
                                        w2.update(cx, |v, cx| v.save_draft(&id2, window, cx)).ok();
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            None => {
                let (w1, w2, id1, id2) = (this.clone(), this.clone(), c.id.clone(), c.id.clone());
                div()
                    .max_w(px(672.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::line_strong())
                    .bg(theme::panel_2())
                    .px(px(10.))
                    .py(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_px(11.)
                            .line_height(px(16.5))
                            .text_color(theme::faint())
                            .child(icon(Icon::MessageSquare, 11., theme::accent()))
                            .child(huntaway_a11y::text(format!(
                                "Comment for the agent on {}, not sent yet",
                                line_range(&c.lines)
                            )))
                            .child(
                                div()
                                    .ml_auto()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("edit:{id1}")))
                                            .hover(|s| s.text_color(theme::fg()))
                                            .on_click(move |_, _, cx| {
                                                w1.update(cx, |v, cx| {
                                                    let mut d = None;
                                                    v.edit_review(cx, |r| d = r.edit_comment(&id1));
                                                    v.focus_draft = d;
                                                })
                                                .ok();
                                            })
                                            .child(huntaway_a11y::text("Edit")),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("delete:{id2}")))
                                            .hover(|s| s.text_color(tw::red_300()))
                                            .on_click(move |_, _, cx| {
                                                w2.update(cx, |v, cx| {
                                                    v.edit_review(cx, |r| {
                                                        r.remove_comments(std::slice::from_ref(
                                                            &id2,
                                                        ))
                                                    })
                                                })
                                                .ok();
                                            })
                                            .child(huntaway_a11y::text("Delete")),
                                    ),
                            ),
                    )
                    .child(
                        div().mt(px(2.)).child(
                            frac_text(
                                c.note.clone(),
                                Look::new(theme::SANS, 12.5, 18.75, theme::fg())
                                    .breaks(Breaks::Always),
                            )
                            .selectable(format!("note:{}", c.id)),
                        ),
                    )
                    .into_any_element()
            }
        };
        let pane = self.pane.get().map_or(0., |b| f32::from(b.size.width));
        div()
            .px(px(8.))
            .py(px(4.))
            .when(wide && pane > 0., |d| d.w(px(pane)))
            .child(inner)
            .into_any_element()
    }
}

/// Which line numbers a cell shows: both (unified), or its side's (split).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nums {
    Both,
    Old,
    New,
}

impl Nums {
    /// DiffLines' `data-line`.
    fn attr(self) -> &'static str {
        match self {
            Nums::Both => "both",
            Nums::Old => "old",
            Nums::New => "new",
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Nums::Both => "b",
            Nums::Old => "o",
            Nums::New => "n",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::diffs::parse_diff;
    use super::*;

    #[test]
    fn split_rows_pair_removals_with_additions() {
        let f = &parse_diff(
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,4 +1,4 @@\n one\n-two\n-three\n+TWO\n four\n+five\n",
        )[0];
        let l = layout_of(f);
        assert_eq!(
            l.pairs,
            [
                SplitRow::Head(0),
                SplitRow::Pair(Some(1), Some(1)),
                SplitRow::Pair(Some(2), Some(4)),
                SplitRow::Pair(Some(3), None),
                SplitRow::Pair(Some(5), Some(5)),
                SplitRow::Pair(None, Some(6)),
            ]
        );
        assert_eq!(l.width, 1);
    }
}
