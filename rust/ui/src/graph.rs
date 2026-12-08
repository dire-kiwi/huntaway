//! The board's graph view (board/GraphView.tsx): the board's tasks as a map of how they came about and what waits on
//! what. A task its agent created follows its creator, a task that depends on another follows it, and a task that
//! merges into or lands after another follows it; tasks made together from one prompt are boxed together. Tasks with
//! no links are left in a grid underneath.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, Bounds, Entity, Hsla, IntoElement, ParentElement, PathBuilder, Pixels,
    SharedString, Styled, Window, canvas, div, point, prelude::*, px,
};
use huntaway_protocol::domain::{Status as WireStatus, TaskType};
use huntaway_widgets::status::{running_dot, status_icon};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Status, focus, tooltip};

use crate::board::card::CardEnv;
use crate::extras::Extras;
use crate::stacks::{T, stacked_below_id, status_of};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    Created,
    Depends,
    Merges,
    Stacked,
}

const EDGE_KINDS: [EdgeKind; 4] = [
    EdgeKind::Created,
    EdgeKind::Depends,
    EdgeKind::Merges,
    EdgeKind::Stacked,
];

impl EdgeKind {
    /// Waiting on a task says the most, then merging into it, then landing after it.
    fn rank(self) -> u8 {
        match self {
            EdgeKind::Depends => 0,
            EdgeKind::Merges => 1,
            EdgeKind::Stacked => 2,
            EdgeKind::Created => 3,
        }
    }

    fn color(self) -> Hsla {
        match self {
            EdgeKind::Created => theme::line_strong().into(),
            EdgeKind::Depends => alpha(theme::status(Status::NeedsAttention), 0.55),
            EdgeKind::Merges => alpha(theme::status(Status::Done), 0.55),
            EdgeKind::Stacked => alpha(theme::status(Status::InReview), 0.6),
        }
    }

    /// Its name in the React view's marker ids (`arrow-depends`).
    fn id(self) -> &'static str {
        match self {
            EdgeKind::Created => "created",
            EdgeKind::Depends => "depends",
            EdgeKind::Merges => "merges",
            EdgeKind::Stacked => "stacked",
        }
    }

    fn dash(self) -> Option<[f32; 2]> {
        match self {
            EdgeKind::Depends => Some([5., 4.]),
            EdgeKind::Stacked => Some([8., 3.]),
            _ => None,
        }
    }

    fn legend(self) -> &'static str {
        match self {
            EdgeKind::Created => "created",
            EdgeKind::Depends => "waits for (merged first)",
            EdgeKind::Merges => "merges into",
            EdgeKind::Stacked => "lands after (or stacked on, on GitHub)",
        }
    }
}

/// The legend's last item.
const ONE_PROMPT: &str = "one prompt, several agents";

/// Flex items of widths `bases` in `room`: shrunk in proportion to their bases (`flex-shrink: 1`), none below its
/// `mins` (a frozen item's share goes to the others), as CSS's flexbox resolves them.
fn flex_shrink(bases: &[f32], mins: &[f32], room: f32) -> Vec<f32> {
    let mut w = bases.to_vec();
    let mut frozen = vec![false; w.len()];
    loop {
        let over: f32 = w.iter().sum::<f32>() - room;
        if over <= 0.01 {
            return w;
        }
        let free: f32 = (0..w.len()).filter(|&i| !frozen[i]).map(|i| bases[i]).sum();
        if free <= 0. {
            return w;
        }
        let mut clamped = false;
        let open: Vec<usize> = (0..w.len()).filter(|&i| !frozen[i]).collect();
        for &i in &open {
            let next = w[i] - over * bases[i] / free;
            if next <= mins[i] {
                w[i] = mins[i];
                frozen[i] = true;
                clamped = true;
            }
        }
        if !clamped {
            for &i in &open {
                w[i] -= over * bases[i] / free;
            }
            return w;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

#[derive(Clone, Debug)]
pub struct Placed {
    pub task: T,
    /// Not on the board (another board's, or filtered out), shown for the link to it.
    pub ghost: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FanoutBox {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub n: usize,
}

pub const NODE_W: f32 = 232.;
pub const NODE_H: f32 = 66.;
const GAP_X: f32 = 72.;
const GAP_Y: f32 = 14.;
const COMPONENT_GAP: f32 = 40.;
const PAD: f32 = 24.;

pub struct Layout {
    pub placed: Vec<Placed>,
    pub edges: Vec<Edge>,
    pub boxes: Vec<FanoutBox>,
    pub width: f32,
    pub height: f32,
    pub unlinked: Vec<T>,
}

fn millis(iso: &str) -> i64 {
    crate::data::parse_time(iso).unwrap_or(0)
}

/// Lays out each group of linked tasks left to right, a column per generation, and stacks the groups (`layout`).
pub fn layout(shown: &[T], all: &indexmap::IndexMap<String, T>) -> Layout {
    let mut order: Vec<String> = Vec::new();
    let mut nodes: HashMap<String, (T, bool)> = HashMap::new();
    for t in shown {
        if nodes.insert(t.id.clone(), (t.clone(), false)).is_none() {
            order.push(t.id.clone());
        }
    }
    let mut links: Vec<Edge> = Vec::new();
    let mut add_link = |nodes: &mut HashMap<String, (T, bool)>,
                        order: &mut Vec<String>,
                        from: &str,
                        to: &str,
                        kind: EdgeKind| {
        if !nodes.contains_key(from) {
            let Some(t) = all.get(from) else { return };
            nodes.insert(from.to_string(), (t.clone(), true));
            order.push(from.to_string());
        }
        match links.iter_mut().find(|e| e.from == from && e.to == to) {
            Some(had) if kind.rank() < had.kind.rank() => had.kind = kind,
            Some(_) => {}
            None => links.push(Edge {
                from: from.into(),
                to: to.into(),
                kind,
            }),
        }
    };
    for t in shown {
        if let Some(by) = &t.created_by {
            add_link(&mut nodes, &mut order, by, &t.id, EdgeKind::Created);
        }
        for d in &t.depends_on {
            add_link(&mut nodes, &mut order, d, &t.id, EdgeKind::Depends);
        }
        if let Some(into) = t.merges_into.as_deref().and_then(|i| all.get(i)) {
            if !nodes.contains_key(&into.id) {
                nodes.insert(into.id.clone(), (into.clone(), true));
                order.push(into.id.clone());
            }
            add_link(&mut nodes, &mut order, &t.id, &into.id, EdgeKind::Merges);
        }
        if let Some(below) = stacked_below_id(t).and_then(|b| all.get(b)) {
            add_link(&mut nodes, &mut order, &below.id, &t.id, EdgeKind::Stacked);
        }
    }
    // Without the links a longer way round already makes (A → C when A → B → C).
    let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in &links {
        out.entry(&e.from).or_default().push(&e.to);
    }
    let reaches = |from: &str, to: &str, skip: &str| {
        let mut seen = HashSet::new();
        let mut stack: Vec<&str> = out
            .get(from)
            .map(|v| v.iter().copied().filter(|n| *n != skip).collect())
            .unwrap_or_default();
        while let Some(n) = stack.pop() {
            if n == to {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            stack.extend(out.get(n).into_iter().flatten().copied());
        }
        false
    };
    let edges: Vec<Edge> = links
        .iter()
        .filter(|e| !reaches(&e.from, &e.to, &e.to))
        .cloned()
        .collect();

    // Groups of linked tasks (made together from one prompt counts as linked).
    let mut parent: HashMap<String, String> = HashMap::new();
    fn find(parent: &mut HashMap<String, String>, a: &str) -> String {
        let p = parent.get(a).cloned().unwrap_or_else(|| a.to_string());
        if p == a {
            return p;
        }
        let r = find(parent, &p);
        parent.insert(a.to_string(), r.clone());
        r
    }
    let union = |parent: &mut HashMap<String, String>, a: &str, b: &str| {
        let (ra, rb) = (find(parent, a), find(parent, b));
        parent.insert(ra, rb);
    };
    for e in &edges {
        union(&mut parent, &e.from, &e.to);
    }
    let fanout_of = |id: &str| -> String {
        nodes
            .get(id)
            .and_then(|(t, _)| t.fanout_id.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let mut fanouts: Vec<(String, Vec<String>)> = Vec::new();
    for id in &order {
        if let Some(f) = &nodes[id].0.fanout_id {
            match fanouts.iter_mut().find(|(k, _)| k == f) {
                Some((_, ids)) => ids.push(id.clone()),
                None => fanouts.push((f.clone(), vec![id.clone()])),
            }
        }
    }
    for (_, ids) in &fanouts {
        for id in &ids[1..] {
            union(&mut parent, &ids[0], id);
        }
    }
    let mut linked: Vec<String> = Vec::new();
    let mut is_linked = HashSet::new();
    for id in edges
        .iter()
        .flat_map(|e| [e.from.clone(), e.to.clone()])
        .chain(
            fanouts
                .iter()
                .filter(|(_, ids)| ids.len() > 1)
                .flat_map(|(_, ids)| ids.clone()),
        )
    {
        if is_linked.insert(id.clone()) {
            linked.push(id);
        }
    }

    // A task's column: one past the furthest of what leads to it.
    let mut into: HashMap<&str, Vec<&Edge>> = HashMap::new();
    for e in &edges {
        into.entry(&e.to).or_default().push(e);
    }
    let mut layer: HashMap<String, usize> = HashMap::new();
    fn depth(
        id: &str,
        seen: &mut HashSet<String>,
        into: &HashMap<&str, Vec<&Edge>>,
        layer: &mut HashMap<String, usize>,
    ) -> usize {
        if let Some(d) = layer.get(id) {
            return *d;
        }
        if !seen.insert(id.to_string()) {
            return 0;
        }
        let d = into
            .get(id)
            .into_iter()
            .flatten()
            .map(|e| depth(&e.from, seen, into, layer) as i64)
            .max()
            .unwrap_or(-1)
            + 1;
        layer.insert(id.to_string(), d as usize);
        d as usize
    }
    let mut depth_of = |id: &str| depth(id, &mut HashSet::new(), &into, &mut layer);

    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for id in &linked {
        let root = find(&mut parent, id);
        match groups.iter_mut().find(|(r, _)| *r == root) {
            Some((_, ids)) => ids.push(id.clone()),
            None => groups.push((root, vec![id.clone()])),
        }
    }
    let created = |id: &str| -> String {
        nodes
            .get(id)
            .map(|(t, _)| t.created_at.clone())
            .unwrap_or_default()
    };
    let newest = |ids: &[String]| ids.iter().map(|i| millis(&created(i))).max().unwrap_or(0);
    // The biggest groups first, then the most recent.
    groups.sort_by(|(_, a), (_, b)| b.len().cmp(&a.len()).then(newest(b).cmp(&newest(a))));

    let mut placed = Vec::new();
    let mut top = 0.;
    let mut width: f32 = 0.;
    for (_, ids) in &groups {
        let mut cols: Vec<Vec<String>> = Vec::new();
        for id in ids {
            let d = depth_of(id);
            if cols.len() <= d {
                cols.resize(d + 1, vec![]);
            }
            cols[d].push(id.clone());
        }
        let mut y: HashMap<String, f32> = HashMap::new();
        for (c, col) in cols.iter().enumerate() {
            let want = |y: &HashMap<String, f32>, id: &str| -> f32 {
                let from: Vec<f32> = into
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter_map(|e| y.get(&e.from).copied())
                    .collect();
                if from.is_empty() {
                    -1.
                } else {
                    from.iter().sum::<f32>() / from.len() as f32
                }
            };
            // Tasks from one prompt stay side by side: they go where the first of them wants to.
            let mut group_want: HashMap<String, f32> = HashMap::new();
            for id in col {
                let w = want(&y, id);
                let g = group_want.entry(fanout_of(id)).or_insert(f32::INFINITY);
                *g = g.min(w);
            }
            let want_of = |id: &str| {
                group_want
                    .get(&fanout_of(id))
                    .copied()
                    .unwrap_or(f32::INFINITY)
            };
            let mut sorted = col.clone();
            sorted.sort_by(|a, b| {
                want_of(a)
                    .total_cmp(&want_of(b))
                    .then_with(|| fanout_of(a).cmp(&fanout_of(b)))
                    .then_with(|| created(a).cmp(&created(b)))
            });
            let mut next: f32 = 0.;
            for id in sorted {
                let at = if c == 0 {
                    next
                } else {
                    next.max(want(&y, &id).max(0.))
                };
                y.insert(id, at);
                next = at + NODE_H + GAP_Y;
            }
        }
        let height = y.values().copied().fold(0., f32::max) + NODE_H;
        for id in ids {
            let (t, ghost) = &nodes[id];
            placed.push(Placed {
                task: t.clone(),
                ghost: *ghost,
                x: depth_of(id) as f32 * (NODE_W + GAP_X),
                y: top + y.get(id).copied().unwrap_or(0.),
            });
        }
        width = width.max(cols.len() as f32 * (NODE_W + GAP_X) - GAP_X);
        top += height + COMPONENT_GAP;
    }
    // A box around each set of tasks from one prompt.
    let at: HashMap<&str, &Placed> = placed.iter().map(|p| (p.task.id.as_str(), p)).collect();
    let mut boxes = Vec::new();
    for (_, ids) in &fanouts {
        let ps: Vec<&&Placed> = ids.iter().filter_map(|id| at.get(id.as_str())).collect();
        if ps.len() < 2 {
            continue;
        }
        let x0 = ps.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
        let y0 = ps.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let x1 = ps.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
        let y1 = ps.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        boxes.push(FanoutBox {
            x: x0 - 8.,
            y: y0 - 18.,
            w: x1 - x0 + NODE_W + 16.,
            h: y1 - y0 + NODE_H + 26.,
            n: ps.len(),
        });
    }
    let edges = edges
        .into_iter()
        .filter(|e| at.contains_key(e.from.as_str()) && at.contains_key(e.to.as_str()))
        .collect();
    let unlinked = shown
        .iter()
        .filter(|t| !is_linked.contains(&t.id))
        .cloned()
        .collect();
    Layout {
        placed,
        edges,
        boxes,
        width,
        height: (top - COMPONENT_GAP).max(0.),
        unlinked,
    }
}

/// A task as the graph shows it (`Node`): its status in its left border, its key and labels, its title. A click opens
/// it, a right-click its card's menu (Ctrl and a right-click pick it, as a card's do), and one on the board is
/// `data-task` (`useSelectable`).
///
/// `place` puts it where it goes, at its size.
fn node(
    task: &T,
    key: String,
    ghost: bool,
    env: &CardEnv,
    place: impl FnOnce(gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> + 'static,
) -> impl IntoElement {
    let (id, task, env) = (
        SharedString::from(format!("graph-stop-{}", task.id)),
        task.clone(),
        env.clone(),
    );
    focus::stop(id, move |focus, window, _| {
        place(drawn_node(&task, key, ghost, &env, &focus, window)).into_any_element()
    })
}

fn drawn_node(
    task: &T,
    key: String,
    ghost: bool,
    env: &CardEnv,
    focus: &gpui::FocusHandle,
    window: &Window,
) -> gpui::Stateful<gpui::Div> {
    let picked = !ghost && env.picked.contains(&task.id);
    let open = env.open.as_deref() == Some(task.id.as_str());
    let title = if ghost {
        format!("{} (not on this board)", task.title)
    } else {
        task.title.clone()
    };
    let a11y = if ghost {
        huntaway_a11y::Node::new(huntaway_a11y::Role::Button).key(format!("ghost:{}", task.id))
    } else {
        let mut n = crate::board::card::task_node(task, picked);
        n.role = huntaway_a11y::Role::Button;
        n
    };
    let a11y = crate::board::card::opens(a11y.title(title.clone()), focus, open);
    let progress = env.progress.get(&task.id).filter(|p| p.total > 0);
    let (app, view) = (env.app.clone(), env.view.clone());
    let id = task.id.clone();
    let on_open = {
        let id = id.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            app.update(cx, |a, cx| a.open_task(&id, cx));
        }
    };
    let on_press = {
        let (view, id) = (view.clone(), id.clone());
        crate::parts::Places::long_press(move |at, window, cx| {
            view.update(cx, |b, cx| b.open_card_menu(&id, at, window, cx));
        })
    };
    let on_menu = move |e: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
        // Ctrl + right-click is the lasso's.
        if e.modifiers.control {
            return;
        }
        cx.stop_propagation();
        view.update(cx, |b, cx| b.open_card_menu(&id, e.position, window, cx));
    };
    let st = status_of(task);
    let mut tags: Vec<&'static str> = Vec::new();
    if task.task_type == Some(TaskType::Scratch) {
        tags.push("scratch");
    }
    for l in &task.labels {
        tags.push(
            match serde_json::to_value(l)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .as_deref()
            {
                Some("plan") => "plan",
                Some("artifact") => "artifact",
                Some("diagram") => "diagram",
                _ => "label",
            },
        );
    }
    let working = task.running && !task.background_work.as_ref().is_some_and(|b| b.idle);
    div()
        .id(SharedString::from(format!("graph-node-{}", task.id)))
        .child(huntaway_a11y::open(a11y))
        .when(!ghost, |d| {
            d.child(env.places.measure(format!("card:{}", task.id)))
        })
        .track_focus(focus)
        .tooltip(tooltip::text(title))
        .on_click(on_open)
        // One that isn't on this board has no menu here.
        .when(!ghost, |d| {
            d.on_mouse_down(gpui::MouseButton::Right, on_menu)
                .child(on_press)
        })
        .relative()
        .flex()
        .flex_col()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_l_0()
        .border_color(if ghost {
            theme::line().into()
        } else if task.status == WireStatus::NeedsAttention {
            alpha(theme::status(Status::NeedsAttention), 0.4)
        } else {
            theme::line().into()
        })
        .when(ghost, |d| d.border_dashed().opacity(0.55))
        .map(|d| {
            if open {
                d.bg(theme::raised())
            } else {
                d.bg(theme::panel_2())
            }
        })
        .pl(px(13.))
        .pr(px(10.))
        .py(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::raised()).border_color(theme::line_strong()))
        // The left border, in the status's colour: GPUI gives a box one border colour and paints it over what's in the box,
        // so it's the first 3px of a box with the same corners, where the box has no border.
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(-1.))
                .bottom(px(-1.))
                .w(px(3.))
                .overflow_hidden()
                .child(
                    div()
                        .w(px(12.))
                        .h_full()
                        .rounded_l(px(6.))
                        .bg(theme::status(st)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_px(11.)
                .line_height(px(16.5))
                .text_color(theme::faint())
                .child(status_icon(st, 12))
                .child(div().mono().child(huntaway_a11y::text(key)))
                .children(tags.into_iter().map(|t| {
                    div()
                        .text_color(theme::accent())
                        .child(huntaway_a11y::text(t))
                }))
                .children(progress.map(|p| huntaway_a11y::text(format!("{}/{}", p.done, p.total))))
                .when(working, |d| d.child(div().ml_auto().child(running_dot()))),
        )
        .child(
            div()
                .text_px(12.5)
                .line_height(px(17.1875))
                .line_clamp(2)
                .text_color(if task.status == WireStatus::Done {
                    theme::muted()
                } else {
                    theme::fg()
                })
                .child(huntaway_a11y::text(task.title.clone())),
        )
        .when(open, |d| d.child(ring(alpha(theme::accent(), 0.6), 1.)))
        .when(focus::visible(focus, window), |d| {
            d.child(ring(theme::accent().into(), 1.))
        })
        .when(picked, |d| d.child(ring(theme::accent().into(), 2.)))
}

/// A ring inside a node's edge (`ring-1`, and `[data-selected]`'s outline).
fn ring(color: Hsla, width: f32) -> gpui::Div {
    div()
        .absolute()
        .top(px(-1.))
        .bottom(px(-1.))
        .left(px(-3.))
        .right(px(-1.))
        .rounded(px(6.))
        .border(px(width))
        .border_color(color)
}

/// Each edge as a node of the mirror, as the React view's `<path marker-end="url(#arrow-<kind>)">` (its box the
/// curve's).
fn edge_nodes(bounds: Bounds<Pixels>, edges: &[(EdgeKind, f32, f32, f32, f32)], window: &Window) {
    if !huntaway_a11y::enabled() {
        return;
    }
    let o = bounds.origin;
    for (i, &(kind, x1, y1, x2, y2)) in edges.iter().enumerate() {
        let (l, t) = (x1.min(x2), y1.min(y2));
        let b = Bounds::new(
            o + point(px(l), px(t)),
            gpui::size(px((x1 - x2).abs()), px((y1 - y2).abs().max(1.))),
        );
        let node = huntaway_a11y::Node::new(huntaway_a11y::Role::Path)
            .key(format!("edge:{i}"))
            .attr("marker-end", format!("url(#arrow-{})", kind.id()));
        huntaway_a11y::leaf(node, b, window);
    }
}

fn paint_edges(
    bounds: Bounds<Pixels>,
    edges: Vec<(EdgeKind, f32, f32, f32, f32)>,
    window: &mut Window,
) {
    let o = bounds.origin;
    for (kind, x1, y1, x2, y2) in edges {
        let bend = 30f32.max((x2 - x1) / 2.);
        let mut b = PathBuilder::stroke(px(1.5));
        if let Some([on, off]) = kind.dash() {
            b = b.dash_array(&[px(on), px(off)]);
        }
        b.move_to(o + point(px(x1), px(y1)));
        b.cubic_bezier_to(
            o + point(px(x2), px(y2)),
            o + point(px(x1 + bend), px(y1)),
            o + point(px(x2 - bend), px(y2)),
        );
        if let Ok(path) = b.build() {
            window.paint_path(path, kind.color());
        }
        // The arrow (an 8×8 marker at 7/8 of the stroke's width a unit, its point a unit past the end).
        let k = 7. * 1.5 / 8.;
        let mut a = PathBuilder::fill();
        a.move_to(o + point(px(x2 - 7. * k), px(y2 - 4. * k)));
        a.line_to(o + point(px(x2 + k), px(y2)));
        a.line_to(o + point(px(x2 - 7. * k), px(y2 + 4. * k)));
        a.close();
        if let Ok(path) = a.build() {
            window.paint_path(path, kind.color());
        }
    }
}

/// The board's graph view of `tasks` (`GraphView`): `width` is the space it's drawn in, for the grid of the tasks
/// with no links.
pub fn graph_view(
    this: &Entity<Extras>,
    tasks: &[T],
    env: &CardEnv,
    width: Pixels,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let e = this.read(cx);
    let l = layout(tasks, &e.board.tasks);
    let key = |t: &T| e.key_of(t);
    // Where the view is narrower than the legend (a phone), its items shrink as Chromium's flex items do, each to no
    // less than its longest word, their words wrapping.
    let mut labels: Vec<&'static str> = EDGE_KINDS.iter().map(|k| k.legend()).collect();
    labels.push(ONE_PROMPT);
    let measure = |t: &str| {
        f32::from(huntaway_widgets::text::text_width(
            window,
            t,
            theme::SANS,
            11.,
            gpui::FontWeight::NORMAL,
        ))
    };
    let marks = [28., 28., 28., 28., 20.];
    let bases: Vec<f32> = labels
        .iter()
        .zip(marks)
        .map(|(t, m)| m + 6. + measure(t))
        .collect();
    let mins: Vec<f32> = labels
        .iter()
        .zip(marks)
        .map(|(t, m)| m + 6. + t.split(' ').map(measure).fold(0., f32::max))
        .collect();
    let room = f32::from(width) - 48. - 16. * (labels.len() as f32 - 1.);
    let widths = flex_shrink(&bases, &mins, room);
    // The words get a pixel more than their box: GPUI wraps a line a hair wider than Chromium measures it.
    let label = |i: usize| {
        let w = widths[i] - marks[i] - 6.;
        div()
            .w(px(w))
            .child(div().w(px(w + 1.)).child(huntaway_a11y::text(labels[i])))
    };
    let legend = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .px(px(24.))
        .pt(px(16.))
        .text_px(11.)
        // Chromium's 16.5, which puts the map on the half pixel below.
        .line_height(px(17.))
        .text_color(theme::faint())
        .children(EDGE_KINDS.iter().enumerate().map(|(i, &k)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            let y = b.origin.y + px(3.);
                            let mut p = PathBuilder::stroke(px(1.5));
                            if let Some([on, off]) = k.dash() {
                                p = p.dash_array(&[px(on), px(off)]);
                            }
                            p.move_to(point(b.origin.x, y));
                            p.line_to(point(b.origin.x + px(28.), y));
                            if let Ok(path) = p.build() {
                                window.paint_path(path, k.color());
                            }
                        },
                    )
                    .flex_none()
                    .w(px(28.))
                    .h(px(6.)),
                )
                .child(label(i))
        }))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .flex_none()
                        .w(px(20.))
                        .h(px(12.))
                        .rounded(px(4.))
                        .border_1()
                        .border_dashed()
                        .border_color(alpha(theme::accent(), 0.4)),
                )
                .child(label(EDGE_KINDS.len())),
        );
    let edges: Vec<(EdgeKind, f32, f32, f32, f32)> = {
        let at: HashMap<&str, &Placed> = l.placed.iter().map(|p| (p.task.id.as_str(), p)).collect();
        l.edges
            .iter()
            .filter_map(|e| {
                let (a, b) = (at.get(e.from.as_str())?, at.get(e.to.as_str())?);
                Some((
                    e.kind,
                    PAD + a.x + NODE_W,
                    PAD + a.y + NODE_H / 2.,
                    PAD + b.x - 2.,
                    PAD + b.y + NODE_H / 2.,
                ))
            })
            .collect()
    };
    let map = div()
        .relative()
        .flex_none()
        .w(px(l.width + 2. * PAD))
        .h(px(l.height + 2. * PAD))
        .children(l.boxes.iter().map(|b| {
            div()
                .absolute()
                .left(px(PAD + b.x))
                .top(px(PAD + b.y))
                .w(px(b.w))
                .h(px(b.h))
                .rounded(px(8.))
                .border_1()
                .border_dashed()
                .border_color(alpha(theme::accent(), 0.35))
                .bg(alpha(theme::accent(), 0.04))
                .child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .top(px(1.))
                        .text_px(10.5)
                        .line_height(px(14.))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!("one prompt · {} agents", b.n))),
                )
        }))
        .child(
            canvas(
                {
                    let edges = edges.clone();
                    move |b, window, _| edge_nodes(b, &edges, window)
                },
                move |b, _, window, _| paint_edges(b, edges, window),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .children(l.placed.iter().map(|p| {
            let (x, y) = (p.x, p.y);
            node(&p.task, key(&p.task), p.ghost, env, move |d| {
                d.absolute()
                    .left(px(PAD + x))
                    .top(px(PAD + y))
                    .w(px(NODE_W))
                    .h(px(NODE_H))
            })
        }));
    // The grid: as many columns of at least NODE_W as fit, 8px apart (`repeat(auto-fill, minmax(232px, 1fr))`).
    let inner = (f32::from(width) - 48.).max(NODE_W);
    let cols = (((inner + 8.) / (NODE_W + 8.)).floor() as usize).max(1);
    let col_w = (inner - 8. * (cols as f32 - 1.)) / cols as f32;
    let unlinked = l.unlinked.clone();
    div()
        .id("graph-view")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .when(!l.placed.is_empty(), |d| d.child(legend).child(div().flex().child(map)))
        .when(l.placed.is_empty(), |d| {
            d.child(
                div()
                    .px(px(24.))
                    .pt(px(24.))
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No task on this board was created by another, waits for another, or was made from the same prompt as another, so there's nothing to link.")),
            )
        })
        .when(!unlinked.is_empty(), |d| {
            d.child(
                div()
                    .flex_none()
                    .px(px(24.))
                    .pt(px(8.))
                    .pb(px(24.))
                    .child(
                        div()
                            .mb(px(8.))
                            .flex()
                            .gap(px(4.))
                            .text_px(12.)
                            .line_height(px(18.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("Not linked to other tasks"))
                            .child(div().text_color(theme::faint()).child(unlinked.len().to_string())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .children(unlinked.iter().map(|t| node(t, key(t), false, env, move |d| d.w(px(col_w)).h(px(NODE_H))))),
                    ),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extras::tests::task;
    use indexmap::IndexMap;

    #[test]
    fn lays_out_links_in_columns_and_leaves_the_rest() {
        let mut c = task("c", 3, "todo", Some("b"));
        let b = task("b", 2, "todo", Some("a"));
        let a = task("a", 1, "todo", None);
        let mut d = task("d", 4, "todo", None);
        std::sync::Arc::make_mut(&mut d.item).depends_on = vec!["a".into()];
        std::sync::Arc::make_mut(&mut c.item).depends_on = vec!["a".into()];
        let x = task("x", 5, "todo", None);
        let shown = vec![a, b, c, d, x];
        let all: IndexMap<String, T> = shown.iter().map(|t| (t.id.clone(), t.clone())).collect();
        let l = layout(&shown, &all);
        let col = |id: &str| l.placed.iter().find(|p| p.task.id == id).unwrap().x;
        assert_eq!(col("a"), 0.);
        assert_eq!(col("b"), NODE_W + GAP_X);
        assert_eq!(col("d"), NODE_W + GAP_X);
        assert_eq!(col("c"), 2. * (NODE_W + GAP_X));
        // a → c waits, but a → b → c already gets there: the shorter one goes.
        assert!(!l.edges.iter().any(|e| e.from == "a" && e.to == "c"));
        assert_eq!(
            l.unlinked.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["x"]
        );
    }
}
