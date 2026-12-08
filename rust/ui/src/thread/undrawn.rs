//! The rows the thread's list doesn't draw, in the web build's accessibility mirror.

use std::collections::HashMap;

use gpui::{ListState, px};
use huntaway_a11y::{Node, Role};

use super::model::Row;
use super::rows::folded_says;
use super::{Entry, ThreadView, cards, column_node, tools};

impl ThreadView {
    /// The mirror's nodes of the rows the list doesn't draw (scrolled far out of view), each at its place in the
    /// scrolled column with its text, as the React page has every loaded row in its DOM: a check finds them, and
    /// scrolls to one before a click. Those below the screen are where the list measured them; those above, spread
    /// over the height above it by the heights they had when drawn. (A question asked while the thread is scrolled up
    /// stays below the screen, as in React's.)
    pub(super) fn undrawn_rows(
        &self,
        state: &ListState,
        quizzes: HashMap<String, cards::QuizSummary>,
    ) -> huntaway_a11y::Hook {
        let state = state.clone();
        let entries = self.entries.clone();
        let cwd = self.cwd.clone();
        let heights = self.heights.clone();
        let older = if self.thread.loading {
            "Loading earlier messages\u{2026}"
        } else if self.older_failed {
            "Couldn't load earlier messages. Try again"
        } else {
            "Load earlier messages"
        };
        let why = self.thread.failed.clone().unwrap_or_default();
        let (running, open) = (self.running(), self.open.clone());
        let this = self.entity.clone();
        huntaway_a11y::hook(move |window, cx| {
            let viewport = state.viewport_bounds();
            if viewport.size.height <= px(0.) {
                return;
            }
            let drawn = huntaway_a11y::recorded_keys();
            let first = state.logical_scroll_top();
            let mut heights = heights.borrow_mut();
            let mut at: Vec<Option<gpui::Bounds<gpui::Pixels>>> = vec![None; entries.len()];
            let mut below = viewport.top() - first.offset_in_item;
            for (ix, e) in entries.iter().enumerate().skip(first.item_ix) {
                // One put in below the screen isn't measured until it's scrolled near: it's after the one above it.
                let b = match state.bounds_for_item(ix) {
                    Some(b) => {
                        heights.insert(e.key().to_owned(), f32::from(b.size.height));
                        b
                    }
                    None => gpui::Bounds::new(
                        gpui::point(viewport.left(), below),
                        gpui::size(
                            viewport.size.width,
                            px(heights.get(e.key()).copied().unwrap_or(40.)),
                        ),
                    ),
                };
                below = b.bottom();
                at[ix] = Some(b);
            }
            // Above the screen, from the top of the row it's scrolled into up, at the heights they had when drawn
            // (scaled to the height the list has above it).
            let above = (-f32::from(state.scroll_px_offset_for_scrollbar().y)
                - f32::from(first.offset_in_item))
            .max(0.);
            let guess: Vec<f32> = entries
                .iter()
                .take(first.item_ix)
                .map(|e| heights.get(e.key()).copied().unwrap_or(40.))
                .collect();
            let sum: f32 = guess.iter().sum();
            let scale = if sum > 0. { above / sum } else { 0. };
            let mut y = f32::from(viewport.top()) - f32::from(first.offset_in_item);
            for (ix, h) in guess.iter().enumerate().rev() {
                let h = h * scale;
                y -= h;
                at[ix] = Some(gpui::Bounds::new(
                    gpui::point(viewport.left(), px(y)),
                    gpui::size(viewport.size.width, px(h.max(1.))),
                ));
            }
            // The column's rows first (after those drawn, so in the same column), then the loader and the notice.
            let mut order: Vec<usize> = (0..entries.len()).collect();
            order.sort_by_key(|&ix| !entries[ix].in_column());
            for ix in order {
                let (e, Some(b)) = (&entries[ix], at[ix]) else {
                    continue;
                };
                // A quiz card is its group (`Question N`) with its pill's words, its hint and its mark's feedback
                // (`quiz-hint`, `quiz-marked`).
                let quiz = quizzes.get(e.key());
                let texts = |parts: Vec<String>| -> Vec<Node> {
                    parts
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .map(huntaway_a11y::text_node)
                        .collect()
                };
                let (key, parts) = match e {
                    Entry::Older => ("older".to_owned(), texts(vec![older.to_owned()])),
                    Entry::Notice(_) => ("notice".to_owned(), texts(vec![why.clone()])),
                    Entry::Folded(what, t) => {
                        let (says, ended) = folded_says(t, running);
                        let opened = open.contains(what);
                        let button = Node::new(Role::Button)
                            .attr("data-folded-turn", "")
                            .expanded(opened)
                            .text(format!("{says}{}", ended.unwrap_or_default()));
                        (format!("row:{}", e.key()), vec![button])
                    }
                    _ => match quiz {
                        Some(q) => {
                            let marker = |id: &str, text: &str| {
                                Node::new(Role::Generic)
                                    .attr("data-testid", id.to_owned())
                                    .text(text.to_owned())
                            };
                            let mut parts = texts(q.said.iter().cloned().collect());
                            parts.extend(q.hint.as_deref().map(|h| marker("quiz-hint", h)));
                            parts.extend(q.feedback.as_deref().map(|f| marker("quiz-marked", f)));
                            (format!("row:{}", e.key()), parts)
                        }
                        None => (
                            format!("row:{}", e.key()),
                            texts(entry_text(e, cwd.as_deref())),
                        ),
                    },
                };
                if (parts.is_empty() && quiz.is_none()) || drawn.contains(key.as_str()) {
                    continue;
                }
                // A question waiting for its answer has its fields and buttons wherever the thread is scrolled: it's
                // laid out as the list would, at its place.
                if quiz.is_some_and(|q| q.open) {
                    let card = this.update(cx, |v, cx| v.render_entry(ix, window, cx));
                    if let Ok(mut card) = card {
                        let mask = gpui::ContentMask { bounds: viewport };
                        window.with_content_mask(Some(mask), |window| {
                            let width = gpui::AvailableSpace::Definite(viewport.size.width);
                            let size = gpui::size(width, gpui::AvailableSpace::MinContent);
                            card.layout_as_root(size, window, cx);
                            card.prepaint_at(b.origin, window, cx);
                        });
                    }
                    continue;
                }
                let mut node = Node::new(Role::Generic).key(key);
                if let Some(q) = quiz {
                    node = Node::new(Role::Group)
                        .name(q.label.clone())
                        .key(node.key.clone().unwrap_or_default());
                }
                // In the column the drawn rows are in (recorded just before these), which puts its rows in the order
                // they're shown: the thread's, as React's one column has them (a check's first card is the first).
                if e.in_column() {
                    node = node.in_group(column_node());
                }
                huntaway_a11y::leaf_with(node, b, parts, window);
            }
        })
    }
}

/// What a row the list doesn't draw says, as the runs of text the drawn row's nodes have (so a check reads the same
/// text either way), for its node in the mirror ([`ThreadView::undrawn_rows`]).
fn entry_text(entry: &Entry, cwd: Option<&str>) -> Vec<String> {
    match entry {
        Entry::Row(_, row) => match &**row {
            // Its text, and the names of the files attached to it (a picture's thumbnail has none).
            Row::User { text, .. } => {
                let (body, files) = crate::composer::model::split_attachments(text);
                let names = files.into_iter().map(|f| f.name);
                std::iter::once(body)
                    .chain(names.filter(|n| !crate::composer::model::is_image(n)))
                    .collect()
            }
            Row::Text { text, .. } | Row::Event { text, .. } => {
                vec![text.clone()]
            }
            Row::Tools { calls, .. } => calls
                .iter()
                .flat_map(|c| {
                    let m = tools::tool_meta(&c.name, &c.input, cwd);
                    let summary = m.summary.split_whitespace().collect::<Vec<_>>().join(" ");
                    [m.label, summary]
                })
                .collect(),
            _ => vec![],
        },
        _ => vec![],
    }
}
