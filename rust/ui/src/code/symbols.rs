//! The Code tab's side panel (apps/web/src/components/code/SymbolPanel.tsx): where the name clicked is defined and
//! used (`git.symbol`, found by search), or the file's outline (the names it defines, huntaway-shared's `outline`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, Hsla, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role, text_node};
use huntaway_editor::TextInput;
use huntaway_protocol::rpc::git::{GitSymbol, GitSymbolHit};
use huntaway_shared::symbols::OutlineEntry;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::loading::Loaded;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};

use super::tree::base_name;

pub type OnOpen = Rc<dyn Fn(&str, usize, &mut Window, &mut App)>;
pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// The panel's head: its title and the close button.
fn head(title: AnyElement, close_title: &'static str, on_close: OnClose) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::line())
        .px(px(12.))
        .py(px(8.))
        .child(div().min_w_0().flex_1().child(title))
        .child(
            IconButton::new("panel-close", Icon::X, 14.)
                .title(close_title)
                .on_click(move |_, w, cx| on_close(w, cx)),
        )
}

/// `SymbolPanel`: the definitions and references of `name`.
pub fn symbol_panel(
    name: &str,
    result: Loaded<Rc<GitSymbol>>,
    at: Option<(&str, Option<usize>)>,
    on_open: OnOpen,
    on_close: OnClose,
) -> AnyElement {
    let body: AnyElement = match result {
        Loaded::Waiting => div()
            .px(px(12.))
            .py(px(8.))
            .text_color(theme::faint())
            .child(huntaway_a11y::text("Searching…"))
            .into_any_element(),
        other => other.render(|r| {
            let (defs, refs): (Vec<&GitSymbolHit>, Vec<&GitSymbolHit>) =
                r.hits.iter().partition(|x| x.definition);
            div()
                .child(section("Definitions", &defs, &r.name, at, "No definition found.", &on_open))
                .child(section("References", &refs, &r.name, at, "No other uses.", &on_open))
                .when(r.truncated, |d| {
                    d.child(
                        div()
                            .px(px(12.))
                            .pt(px(8.))
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Only the first 1,000 lines are shown.")),
                    )
                })
                .child(
                    div()
                        .px(px(12.))
                        .pt(px(12.))
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Found by searching for the name as a word, so a definition is a line that looks like one.")),
                )
                .into_any_element()
        }),
    };
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .flex_1()
        .child(head(
            div()
                .truncate()
                .mono()
                .text_px(12.5)
                .text_color(theme::fg())
                .child(huntaway_a11y::text(name.to_string()))
                .into_any_element(),
            "Close (Esc)",
            on_close,
        ))
        .child(
            div()
                .id("symbol-hits")
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .pb(px(12.))
                .text_px(12.)
                .line_height(px(18.))
                .child(body),
        )
        .a11y(Node::new(Role::Generic).name("Symbol"))
        .into_any_element()
}

fn section(
    title: &'static str,
    hits: &[&GitSymbolHit],
    name: &str,
    at: Option<(&str, Option<usize>)>,
    empty: &'static str,
    on_open: &OnOpen,
) -> impl IntoElement {
    // By file, in the order they came.
    let mut files: Vec<(&str, Vec<&GitSymbolHit>)> = Vec::new();
    for x in hits {
        match files.iter_mut().find(|(p, _)| *p == x.path) {
            Some((_, list)) => list.push(x),
            None => files.push((&x.path, vec![x])),
        }
    }
    div()
        .pt(px(8.))
        .child(
            div()
                .flex()
                .gap(px(4.))
                .px(px(12.))
                .pb(px(4.))
                .text_px(11.)
                .text_color(theme::faint())
                .child(
                    div()
                        .semibold()
                        .child(title.to_uppercase())
                        .a11y(text_node(title)),
                )
                .child(huntaway_a11y::text(hits.len().to_string()))
                .a11y(Node::new(Role::Heading(3))),
        )
        .when(files.is_empty(), |d| {
            d.child(
                div()
                    .px(px(12.))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(empty)),
            )
        })
        .children(files.into_iter().map(|(path, list)| {
            let dir = &path[..path.len() - base_name(path).len()];
            div()
                .pb(px(4.))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_baseline()
                        .gap(px(6.))
                        .px(px(12.))
                        .pt(px(4.))
                        .child(huntaway_a11y::open(
                            Node::new(Role::Generic).title(path.to_string()),
                        ))
                        .child(
                            div()
                                .flex_none()
                                .text_color(theme::muted())
                                .child(huntaway_a11y::text(base_name(path).to_string())),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_px(11.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(dir.to_string())),
                        ),
                )
                .children(list.into_iter().map(|x| {
                    let on = at.is_some_and(|(p, l)| p == x.path && l == Some(x.line as usize));
                    let (p, l, open) = (x.path.clone(), x.line as usize, on_open.clone());
                    div()
                        .id(SharedString::from(format!("hit:{}:{}", x.path, x.line)))
                        .flex()
                        .w_full()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(2.))
                        .mono()
                        .text_px(11.5)
                        .when(on, |d| {
                            d.bg(alpha(theme::accent(), 0.2)).text_color(theme::fg())
                        })
                        .when(!on, |d| {
                            d.text_color(theme::muted())
                                .hover(|s| s.bg(theme::raised()).text_color(theme::fg()))
                        })
                        .on_click(move |_, w, cx| open(&p, l, w, cx))
                        .child(
                            div()
                                .flex_none()
                                .w(px(4. * 6.9))
                                .flex()
                                .justify_end()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(x.line.to_string())),
                        )
                        .child(hit_text(
                            x,
                            name,
                            if on {
                                theme::fg().into()
                            } else {
                                theme::muted().into()
                            },
                        ))
                        .a11y(Node::new(Role::Button))
                }))
        }))
}

/// A hit's line without its indent, the name marked.
fn hit_text(hit: &GitSymbolHit, name: &str, color: Hsla) -> impl IntoElement {
    let text = hit.text.trim_start();
    let indent = hit.text.chars().count() - text.chars().count();
    let col = hit.column - indent as i64;
    let base = div().min_w_0().truncate();
    if hit.column < 0 || col < 0 {
        return base.child(huntaway_a11y::text(text.to_string()));
    }
    // `column` is in characters.
    let start = text
        .char_indices()
        .nth(col as usize)
        .map_or(text.len(), |(i, _)| i);
    let end = (start + name.len()).min(text.len());
    let marked: Hsla = alpha(tw::amber_400(), 0.2);
    let run = |len: usize, bg: Option<Hsla>| gpui::TextRun {
        len,
        font: gpui::font(theme::MONO),
        color: if bg.is_some() {
            theme::fg().into()
        } else {
            color
        },
        background_color: bg,
        underline: None,
        strikethrough: None,
    };
    let runs = vec![
        run(start, None),
        run(end - start, Some(marked)),
        run(text.len() - end, None),
    ]
    .into_iter()
    .filter(|r| r.len > 0)
    .collect();
    base.child(huntaway_a11y::styled(
        gpui::StyledText::new(text.to_string()).with_runs(runs),
    ))
}

/// `OutlinePanel`: the names the file defines, indented as they are in it, filtered by `filter`'s text.
pub fn outline_panel(
    entries: &[OutlineEntry],
    loading: bool,
    filter: &Entity<TextInput>,
    query: &str,
    line: Option<usize>,
    on_line: super::OnNumber,
    on_close: OnClose,
) -> AnyElement {
    let q = query.trim().to_lowercase();
    let shown: Vec<&OutlineEntry> = entries
        .iter()
        .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
        .collect();
    let mut steps: Vec<usize> = entries.iter().map(|e| e.depth).collect();
    steps.sort_unstable();
    steps.dedup();
    let body: AnyElement = if loading {
        huntaway_widgets::loading::spinner(13., theme::fg())
    } else if shown.is_empty() {
        div()
            .px(px(12.))
            .text_color(theme::faint())
            .child(if entries.is_empty() {
                "No symbols found."
            } else {
                "None match."
            })
            .into_any_element()
    } else {
        div()
            .children(shown.into_iter().map(|e| {
                let on = line == Some(e.line);
                let step = if q.is_empty() {
                    steps.iter().position(|&d| d == e.depth).unwrap_or(0)
                } else {
                    0
                };
                let (l, f) = (e.line, on_line.clone());
                div()
                    .id(("outline", e.line))
                    .flex()
                    .w_full()
                    .items_baseline()
                    .gap(px(8.))
                    .py(px(2.))
                    .pr(px(12.))
                    .pl(px(12. + step as f32 * 12.))
                    .mono()
                    .text_px(11.5)
                    .when(on, |d| {
                        d.bg(alpha(theme::accent(), 0.2)).text_color(theme::fg())
                    })
                    .when(!on, |d| {
                        d.text_color(theme::muted())
                            .hover(|s| s.bg(theme::raised()).text_color(theme::fg()))
                    })
                    .on_click(move |_, w, cx| f(l, w, cx))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(huntaway_a11y::text(e.name.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_px(10.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(e.line.to_string())),
                    )
            }))
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .flex_1()
        .child(head(
            div()
                .text_px(12.)
                .text_color(theme::fg())
                .child(huntaway_a11y::text("Symbols in this file"))
                .into_any_element(),
            "Close",
            on_close,
        ))
        .child(div().px(px(8.)).pt(px(8.)).child(filter.clone()))
        .child(
            div()
                .id("outline-list")
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .py(px(8.))
                .text_px(12.)
                .child(body),
        )
        .into_any_element()
}
