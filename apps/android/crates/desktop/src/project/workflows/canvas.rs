//! The canvas of a workflow (apps/web/src/components/settings/workflows/Canvas.tsx). Rune's node graph draws it and says
//! what was done on it; the workflow's own graph is what counts, and the canvas is made anew from it after each change.

use std::rc::Rc;

use huntaway_client::logic::workflow::edit::Area;
use huntaway_client::logic::workflow::said::value_label;
use huntaway_client::logic::workflow::shape::{HEAD, IN_Y, PORT, WIDTH};
use huntaway_client::logic::workflow::{Graph, Node};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, LineCap, Path, Shape, Tx, canvas, col, el, row, spacer, text};
use rune_kit::node_graph::{
    GraphEdge, GraphNode, GraphNodeId, GridStyle, NodeGraph, NodeGraphChange, NodeGraphState, PortEndpoint, PortRenderCtx, PortShape, PortSpec, PortStyle,
    PortTone, WheelMode,
};

use super::{Editor, line_id};
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, settings};

const KEY: &str = "workflow/canvas";
const SNAP: f32 = 10.0;
/// How far from a way in a line can be let go of, on the screen.
const REACH: f32 = 26.0;
const ZOOM: f32 = 1.25;

pub fn mark(kind: &str) -> (&'static Icon, Color) {
    match kind {
        "trigger" => (&icons::PLAY, theme::green()),
        "column" => (&icons::COLUMNS_3, theme::green()),
        "condition" => (&icons::GIT_FORK, theme::amber()),
        "agent" => (&icons::BOT, theme::accent()),
        "send_to_task" => (&icons::SEND, theme::sky()),
        "open_pr" => (&icons::GIT_PULL_REQUEST, theme::teal()),
        "split" => (&icons::SPLIT, theme::pink()),
        "text" => (&icons::TYPE, theme::amber()),
        "task" => (&icons::CLIPBOARD_LIST, theme::amber()),
        "project_prompt" => (&icons::SCROLL_TEXT, theme::amber()),
        "compose" => (&icons::BRACES, theme::amber()),
        "join" => (&icons::ROWS_3, theme::amber()),
        _ => (&icons::TOGGLE_LEFT, theme::amber()),
    }
}

pub fn empty() -> NodeGraphState {
    let mut state = NodeGraphState::new().with_snap_grid(SNAP).with_allow_cycles(true).with_wheel_mode(WheelMode::Zoom);
    state.set_port_snap_radius_in(rune_kit::node_graph::HitSpace::Screen, REACH);
    state
}

/// The middle of all steps, on the grid.
pub fn middle(g: &Graph) -> (f64, f64) {
    let ends = |all: &[(f64, f64)]| {
        let (least, most) = all.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (from, to)| (a.min(*from), b.max(*to)));
        if least.is_finite() { ((least + most) / 2.0 / f64::from(SNAP)).round() * f64::from(SNAP) } else { 0.0 }
    };
    let x: Vec<_> = g.nodes.iter().map(|n| (n.x, n.x + WIDTH)).collect();
    let y: Vec<_> = g.nodes.iter().map(|n| (n.y, n.y + n.height())).collect();
    (ends(&x), ends(&y))
}

/// Ports are drawn by whether anything goes through them, which is said by their tone.
fn tone(value: bool, used: bool) -> PortTone {
    match (value, used) {
        (false, false) => PortTone::Neutral,
        (false, true) => PortTone::Accent,
        (true, false) => PortTone::Info,
        (true, true) => PortTone::Warning,
    }
}

fn node_of(g: &Graph, n: &Node, (mx, my): (f64, f64)) -> GraphNode {
    let height = n.height();
    let at = |y: f64| (y / height) as f32;
    let leaves = |value: bool, port: &str| tone(value, g.edges.iter().any(|e| e.input.is_some() == value && e.from == n.id && e.port == port));
    let ways = n.ports().into_iter().map(|p| PortSpec::output(format!("way:{p}"), n.port_said(&p)).offset(at(n.port_y(&p))).tone(leaves(false, &p)));
    let outs = n.outs().iter().map(|k| PortSpec::output(format!("value:{k}"), value_label(k)).offset(at(n.out_y(k))).tone(leaves(true, k)));
    let ins = n.ins().into_iter().map(|k| {
        let used = g.wire(&n.id, &k).is_some();
        PortSpec::input(format!("in:{k}"), value_label(&k)).offset(at(n.in_y(&k))).tone(tone(true, used))
    });
    let begins = n.kind == "trigger" || n.is_value();
    let into = (!begins).then(|| PortSpec::input("in", "run").offset(at(IN_Y)));
    let made = GraphNode::new(n.id.as_str(), n.title(), [(n.x - mx) as f32, (n.y - my) as f32]).size(WIDTH as f32, height as f32);
    made.ports(into.into_iter().chain(ways).chain(outs).chain(ins).collect::<Vec<_>>())
}

impl Editor {
    /// Makes the canvas be of the graph again. What is picked stays picked.
    pub(super) fn mirror(&mut self) {
        let (steps, lines) = (self.canvas.selected_nodes().clone(), self.canvas.selected_edges().clone());
        let had: Vec<GraphNodeId> = self.canvas.nodes().iter().map(|n| n.id.clone()).collect();
        self.canvas.remove_nodes(&had);
        for n in &self.graph.nodes {
            self.canvas.add_node(node_of(&self.graph, n, self.middle));
        }
        for e in self.graph.edges.iter().filter(|e| self.graph.node(&e.from).is_some() && self.graph.node(&e.to).is_some()) {
            let (from, to, tone) = match &e.input {
                Some(k) => (format!("value:{}", e.port), format!("in:{k}"), PortTone::Warning),
                None => (format!("way:{}", e.port), "in".to_owned(), PortTone::Neutral),
            };
            let ends = (PortEndpoint::new(e.from.as_str(), from), PortEndpoint::new(e.to.as_str(), to));
            self.canvas.add_edge(GraphEdge::new(line_id(e), ends.0, ends.1).tone(tone));
        }
        for id in &steps {
            self.canvas.select_node(id, true);
        }
        for id in &lines {
            self.canvas.select_edge(id, true);
        }
    }

    /// False until the canvas was drawn: it has no size before.
    pub(super) fn fit(&mut self, tx: &mut Tx) -> bool {
        let known = self.canvas.camera().geom().viewport.iter().all(|side| *side > 1.0);
        if known {
            self.canvas.fit_graph(tx);
        }
        known
    }

    /// The part of the graph that is seen.
    pub(super) fn seen(&self) -> Area {
        let size = self.canvas.camera().geom().viewport;
        let ([left, top], [right, bottom]) = (self.canvas.screen_to_world([0.0, 0.0]), self.canvas.screen_to_world(size));
        let (mx, my) = self.middle;
        Area { left: f64::from(left) + mx, top: f64::from(top) + my, width: f64::from(right - left), height: f64::from(bottom - top) }
    }

    /// How large the canvas is drawn, 1 being as it is.
    pub fn scale(&self) -> f32 {
        self.canvas.scale()
    }

    fn arrange(&mut self, tx: &mut Tx) {
        self.finish();
        self.change(Graph::arrange);
        self.canvas.fit_graph(tx);
    }

    /// Joins two steps as a line was drawn between them, or says why that can't be.
    fn join(&mut self, from: &PortEndpoint, to: &PortEndpoint) {
        self.error = None;
        let (a, b) = (from.node.as_str().to_owned(), to.node.as_str().to_owned());
        let into = to.port.as_str().strip_prefix("in:").map(str::to_owned);
        let mut graph = (*self.graph).clone();
        let made = match from.port.as_str().split_once(':') {
            Some(("way", port)) => graph.connect(&a, port, &b),
            Some((_, k)) => {
                let ins = graph.node(&b).map(Node::ins).unwrap_or_default();
                // Where there is only one, that is the one that is meant.
                match into.or_else(|| Some(ins).filter(|all| all.len() == 1).map(|mut all| all.remove(0))) {
                    Some(input) => graph.put(&a, k, &b, &input),
                    None => Err("Drop the value on one of the step's inputs (the diamonds on its left).".into()),
                }
            }
            None => Ok(()),
        };
        match made {
            Ok(()) => self.graph = Rc::new(graph),
            Err(why) => self.error = Some(why),
        }
        self.mirror();
    }

    fn did(&mut self, change: NodeGraphChange) {
        match change {
            NodeGraphChange::MoveNodes { moves, .. } => {
                let ((mx, my), graph) = (self.middle, Rc::make_mut(&mut self.graph));
                for m in moves {
                    if let Some(n) = graph.nodes.iter_mut().find(|n| n.id == m.id.as_str()) {
                        (n.x, n.y) = (f64::from(m.to[0]).round() + mx, f64::from(m.to[1]).round() + my);
                    }
                }
            }
            NodeGraphChange::Connect { edge } => self.join(&edge.from, &edge.to),
            NodeGraphChange::RemoveNodes { ids, .. } => {
                for id in &ids {
                    self.remove(id.as_str());
                }
                self.mirror();
                // What has to stay is still what is picked.
                for id in &ids {
                    self.canvas.select_node(id, true);
                }
                self.follow();
            }
            NodeGraphChange::RemoveEdges { ids } => ids.iter().for_each(|id| self.cut(id.as_str())),
            NodeGraphChange::SelectionChanged { .. } => self.follow(),
            NodeGraphChange::Reparent { .. } => {}
        }
    }
}

/// A way in or out: a dot for a run, a diamond for a value.
fn port(port: &PortSpec, ctx: PortRenderCtx) -> El {
    let (value, used) = match port.tone {
        PortTone::Accent => (false, true),
        PortTone::Info => (true, false),
        PortTone::Warning => (true, true),
        _ => (false, false),
    };
    let ink = if value { theme::amber() } else { theme::accent() };
    let fill = if used || ctx.connecting_source { ink } else { theme::raised() };
    let edge = match (value, used || ctx.connecting_source || ctx.keyboard_target) {
        (_, true) => ink,
        (true, false) => ink.alpha(0.7),
        (false, false) => theme::line_strong(),
    };
    let size = ctx.radius * 2.0;
    if !value {
        return el().size(size, size).radius(ctx.radius).fill(fill).border(1.0, edge);
    }
    let (c, r) = (ctx.radius, ctx.radius - 0.75);
    let points = vec![[c, c - r], [c + r, c], [c, c + r], [c - r, c]];
    let shape = Shape::new().fill_path(&Path::new().polygon(points.clone()), fill).stroke_with(points, true, 1.0, LineCap::Round, edge);
    canvas(shape).size(size, size)
}

const SMALL: TextStyle = TextStyle::new(11.0, 400.0).lh(14.0);

/// A line of a card, beside a way in or out.
fn beside(key: String, y: f64) -> El {
    row().key(key).absolute(0.0, (y - PORT / 2.0) as f32).w(WIDTH as f32).h(PORT as f32).px(9.0).gap(6.0).items_center()
}

fn card(g: &Graph, n: &Node, selected: bool) -> El {
    let (glyph, ink) = mark(&n.kind);
    let small = |said: String, ink: Color| text(said).font(SMALL).color(ink).nowrap().unselectable();
    let all = (n.said("join") == "all").then(|| small("all inputs".into(), theme::faint()));
    let title = text(n.title()).font(TextStyle::new(12.5, 500.0).lh(17.0)).color(theme::fg()).w(0.0).grow(1.0).truncate().unselectable();
    let head = col()
        .key("head")
        .w_full()
        .h((HEAD - 6.0) as f32)
        .px(10.0)
        .pt(6.0)
        .gap(2.0)
        .child(row().w_full().items_center().gap(6.0).child(ui::icon(glyph, 12.0, ink)).child(title).children(all))
        .child(small(n.about(g), theme::faint()).w_full().truncate());
    let value = theme::amber_ink();
    let ways = n.ports().into_iter().map(|p| beside(format!("way/{p}"), n.port_y(&p)).justify_end().child(small(n.port_said(&p), theme::muted())));
    let outs = n.outs().iter().map(|k| beside(format!("out/{k}"), n.out_y(k)).justify_end().child(small(value_label(k).to_owned(), value)));
    let ins = n.ins().into_iter().map(|k| {
        let from = match g.wire(&n.id, &k) {
            Some(w) => format!("← {} · {}", g.node(&w.from).map_or_else(|| w.from.clone(), Node::title), value_label(&w.port)),
            None => n.own_text(&k).to_owned(),
        };
        beside(format!("in/{k}"), n.in_y(&k)).child(small(value_label(&k).to_owned(), value)).child(small(from, theme::faint()).w(0.0).grow(1.0).truncate())
    });
    el().radius(6.0)
        .fill(theme::panel())
        .border(if selected { 1.5 } else { 1.0 }, if selected { theme::accent() } else { theme::line_strong() })
        .shadow(1.0, 4.0, Color::BLACK.alpha(0.2))
        .child(head)
        .children(ways)
        .children(outs)
        .children(ins)
}

fn tools(ed: &Editor) -> El {
    let small = |key: &str, title: &str, about: &str| ui::button(format!("{KEY}/{key}"), title, Kind::Ghost, Look::default()).h(24.0).help(about.to_owned());
    let zoom = |s: &mut State, by: f32, tx: &mut Tx| {
        let canvas = &mut s.workflow.canvas;
        canvas.camera_mut().zoom_by(by, tx);
        canvas.sync_live_shapes();
    };
    let percent = ui::tap(format!("{KEY}/percent"), "Back to 100%")
        .center()
        .w(44.0)
        .h(24.0)
        .help("Back to 100%")
        .child(text(format!("{}%", (ed.canvas.scale() * 100.0).round())).font(type_::SMALL).color(theme::muted()))
        .on_press(move |s: &mut State, tx: &mut Tx| zoom(s, 1.0 / s.workflow.canvas.scale(), tx));
    row()
        .key("tools")
        .pin(None, None, Some(8.0), Some(8.0))
        .items_center()
        .gap(2.0)
        .padding(2.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .child(small("out", "−", "Zoom out").on_press(move |s: &mut State, tx: &mut Tx| zoom(s, 1.0 / ZOOM, tx)))
        .child(percent)
        .child(small("in", "+", "Zoom in").on_press(move |s: &mut State, tx: &mut Tx| zoom(s, ZOOM, tx)))
        .child(small("fit", "Fit", "Fit the whole workflow in view").on_press(|s: &mut State, tx: &mut Tx| _ = s.workflow.fit(tx)))
        .child(
            small("arrange", "Arrange", "Lay the nodes out in columns along the way a run goes, so few wires cross")
                .on_press(|s: &mut State, tx: &mut Tx| s.workflow.arrange(tx)),
        )
}

/// X removes what is picked, as Delete does.
fn on_key(s: &mut State, k: &KeyEvent, _: &mut Tx) -> bool {
    let plain = !k.mods.shift && !k.mods.alt && !k.mods.ctrl && !k.mods.cmd;
    let cuts = plain && matches!(&k.key, Key::Text(t) if t.eq_ignore_ascii_case("x"));
    if cuts {
        s.workflow.remove_picked();
    }
    cuts
}

pub fn view(ed: &Editor, [w, h]: [f32; 2]) -> El {
    let graph = ed.graph.clone();
    let made = NodeGraph::new(|s: &mut State| &mut s.workflow.canvas)
        .key(KEY)
        .label("Workflow")
        .grid(GridStyle::Dots { spacing: 20.0 })
        .min_scale(0.25)
        .max_scale(2.0)
        .padding(30.0)
        .wheel_mode(WheelMode::Zoom)
        .focusable_edges(true)
        .show_edge_labels(false)
        .edge_width(1.75)
        .with_look(|look| {
            (look.pane_fill, look.edge, look.warning) = (theme::bg(), theme::faint(), theme::amber());
            (look.edge_selected, look.focus_ring, look.accent) = (theme::accent(), theme::accent(), theme::accent());
            (look.grid, look.edge_hover, look.port_hit_size) = (theme::line(), theme::muted(), 18.0);
        })
        .port_style_for(|_, p| match p.tone {
            PortTone::Info | PortTone::Warning => PortStyle::new().with_shape(PortShape::Diamond).with_radius(6.5),
            _ => PortStyle::new().with_radius(6.0),
        })
        .port_view(|p, ctx, _| port(p, ctx))
        .node_view(move |n, ctx, _| graph.node(n.id.as_str()).map_or_else(el, |n| card(&graph, n, ctx.selected)))
        .on_change(|s: &mut State, change, _: &mut Tx| s.workflow.did(change))
        .build(&ed.canvas, [w, h], &ui::kit());
    let none = ed.graph.nodes.is_empty().then(|| {
        let said = settings::faint("Add a step to begin.").key("none");
        col().key("nothing").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert().center().child(row().child(spacer()).child(said.w(140.0)).child(spacer()))
    });
    let frame = col().key("frame").w(w).h(h).radius(6.0).border(1.0, theme::line()).clip_rounded(6.0);
    frame.child(made).children(none).child(tools(ed)).on_key_preview(on_key)
}
