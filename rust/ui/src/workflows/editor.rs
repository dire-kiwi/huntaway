//! The workflow editor (settings/workflows/WorkflowEditor.tsx with useGraph, useGesture, useCanvasView, useDeleteKey
//! and useSave): a dialog with the workflow's name and switch, the buttons that add steps and values, the canvas
//! ([`super::canvas`]) and the selected node's or line's settings ([`super::inspector`]), saved with
//! `workflows.create` or `.update`.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Point, Render, SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_editor::{InputEvent, InputStyle, TextArea, TextInput};
use huntaway_protocol::contracts::{Workflow, WorkflowEdge, WorkflowGraph, WorkflowNode};
use huntaway_protocol::domain::Project;
use huntaway_protocol::domain::workflow::is_data_node;
use huntaway_widgets::controls::{Button, Field, Toggle};
use huntaway_widgets::icon;
use huntaway_widgets::modal::{ConfirmModal, Modal};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::geometry::{
    NODE_W, PORT_H, View, cut_crosses, edge_ends, edge_points, free_spot, in_y, ins_of, node_h,
};
use super::graph::{
    after_merge, data_loop, fresh_id, make_node, node, pos, reaches, remove_path, rename_node,
    set_pos, update_node,
};
use super::presets::{NEW_NODES, NEW_VALUES, NewNode, new_body};
use super::same_graph;
use super::text::{kind_style, node_title};

type Callback = Rc<dyn Fn(&mut App)>;
/// Once it's saved: whether the project's board is to follow its workflows now.
/// Told once it's saved, and again with why if the project then couldn't be switched to its workflows.
type OnSaved = Rc<dyn Fn(Option<String>, &mut App)>;

/// A field's look, and what its accessibility node has besides its text (`type="number"`, an `aria-label`).
pub struct FieldStyle {
    pub input: InputStyle,
    pub attrs: Vec<(SharedString, SharedString)>,
}

impl From<InputStyle> for FieldStyle {
    fn from(input: InputStyle) -> Self {
        Self {
            input,
            attrs: Vec::new(),
        }
    }
}

/// Most nodes a workflow has.
const MAX_NODES: usize = 80;
/// The canvas's height (`h-[460px]`).
pub const CANVAS_H: f32 = 460.;

/// What the editor opens on: a workflow (none for a new one), the name and graph it starts with, and whether creating
/// it (on) switches the project to use workflows.
#[derive(Clone)]
pub struct Opened {
    pub workflow: Option<Workflow>,
    pub name: String,
    pub graph: WorkflowGraph,
    pub replaces_board: bool,
}

/// What's selected: a node, a line or wire (by its place in the graph's edges), or nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Sel {
    None,
    Node(String),
    Edge(usize),
}

/// What the pointer is doing on the canvas.
#[derive(Clone, Debug)]
pub enum Gesture {
    /// Moving node `id`, held at (`dx`, `dy`) from its corner.
    Move { id: String, dx: f32, dy: f32 },
    /// Drawing a line (or, `data`, a wire) from `from`'s `port`, its end at (`x`, `y`).
    Link {
        from: String,
        port: String,
        data: bool,
        x: f32,
        y: f32,
    },
    /// Dragging the canvas around (from where the pointer and the view were).
    Pan { sx: f32, sy: f32, ox: f32, oy: f32 },
    /// A right-drag drawing a knife line: the wires it crosses are cut.
    Cut { pts: Vec<(f32, f32)> },
}

pub struct WorkflowEditor {
    pub(super) client: Client,
    pub(super) project: HostItem<Project>,
    pub(super) opened: Opened,
    pub(super) name: String,
    pub(super) enabled: bool,
    pub(super) graph: WorkflowGraph,
    pub(super) sel: Sel,
    pub(super) view: View,
    pub(super) gesture: Option<Gesture>,
    pub(super) err: Option<String>,
    busy: bool,
    confirm: Option<Entity<ConfirmModal>>,
    /// The fields, by `name` or the selected node's `<id>:<field>` (made again for another node, as React's `key`).
    pub(super) inputs: HashMap<String, Entity<TextInput>>,
    /// The canvas as last laid out.
    pub(super) viewport: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) focus: FocusHandle,
    /// The project's skills and MCP servers, for an agent step to pick from (`agentTools.project`).
    pub(super) tools: huntaway_client::query::Query,
    /// The inspector's scroll.
    pub(super) inspector_scroll: gpui::ScrollHandle,
    /// What the accessibility mirror scrolled the canvas by (a check bringing a node into view, as a browser scrolls
    /// React's clipped canvas): taken as a pan as it's drawn. No element tracks it.
    pub(super) canvas_scroll: gpui::ScrollHandle,
    _tools_watch: gpui::Task<()>,
    /// The `{{…}}` values the selected node's templates complete (set as it renders).
    pub(super) template_values: Rc<std::cell::RefCell<Vec<(String, String)>>>,
    on_saved: OnSaved,
    on_close: Callback,
}

impl WorkflowEditor {
    pub fn new(
        client: Client,
        project: HostItem<Project>,
        opened: Opened,
        on_saved: OnSaved,
        on_close: Callback,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tools = client.query(
            &project.host_id,
            "agentTools.project",
            json!({"project_id": project.id}),
            huntaway_client::query::QueryOptions::default(),
        );
        let changes = tools.state.changes();
        let tools_watch = cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            let mut changes = changes;
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let sel = opened
            .graph
            .nodes
            .iter()
            .find(|n| matches!(n, WorkflowNode::Trigger(_) | WorkflowNode::Column(_)))
            .map_or(Sel::Node(String::new()), |n| Sel::Node(n.id().to_string()));
        Self {
            client,
            project,
            name: opened.name.clone(),
            enabled: opened.workflow.as_ref().is_none_or(|w| w.enabled),
            graph: opened.graph.clone(),
            view: View::of(&opened.graph),
            opened,
            sel,
            gesture: None,
            err: None,
            busy: false,
            confirm: None,
            inputs: HashMap::new(),
            viewport: Rc::new(Cell::new(None)),
            focus: cx.focus_handle(),
            tools,
            inspector_scroll: gpui::ScrollHandle::new(),
            canvas_scroll: gpui::ScrollHandle::new(),
            _tools_watch: tools_watch,
            template_values: Rc::default(),
            on_saved,
            on_close,
        }
    }

    // ---------- the graph's changes (useGraph) ----------

    pub(super) fn select(&mut self, sel: Sel) {
        if sel != self.sel {
            // The inspector's fields are the selected node's: made again for another.
            self.inputs.retain(|k, _| !k.contains(':'));
        }
        self.sel = sel;
    }

    pub(super) fn connect(&mut self, from: &str, port: &str, to: &str) {
        self.err = None;
        let g = &self.graph;
        let Some(target) = node(g, to) else { return };
        if to == from {
            return;
        }
        if matches!(target, WorkflowNode::Trigger(_)) {
            self.err = Some("Nothing goes into the start: it's where a run begins.".into());
            return;
        }
        if is_data_node(target) {
            self.err = Some(format!(
                "{} gives values: wire a value into one of its inputs instead.",
                node_title(target)
            ));
            return;
        }
        if let WorkflowNode::Column(c) = target
            && c.status == huntaway_protocol::contracts::Status::Done
            && !after_merge(g).iter().any(|m| m == from)
        {
            self.err = Some("Only Ready for merge's done, and the steps after it, go into Done: a task is done once it's merged.".into());
            return;
        }
        if g.edges
            .iter()
            .any(|e| e.from == from && e.port == port && e.to == to)
        {
            return;
        }
        if reaches(g, to, from) {
            self.err = Some("That would make a loop. To go round again, go through a column, or send to the task's agent: its next turn starts the workflow again.".into());
            return;
        }
        self.graph.edges.push(WorkflowEdge {
            from: from.into(),
            port: port.into(),
            to: to.into(),
            input: None,
        });
    }

    /// A data wire from `from`'s value `port` into `to`'s `input`, in place of the one there.
    pub(super) fn connect_data(&mut self, from: &str, port: &str, to: &str, input: &str) {
        self.err = None;
        if from == to && node(&self.graph, from).is_some_and(is_data_node) {
            return;
        }
        if data_loop(&self.graph, from, to) {
            self.err = Some("That would make the value depend on itself.".into());
            return;
        }
        self.graph
            .edges
            .retain(|e| !(e.to == to && e.input.as_deref() == Some(input)));
        self.graph.edges.push(WorkflowEdge {
            from: from.into(),
            port: port.into(),
            to: to.into(),
            input: Some(input.into()),
        });
    }

    pub(super) fn unwire(&mut self, to: &str, input: &str) {
        self.graph
            .edges
            .retain(|e| !(e.to == to && e.input.as_deref() == Some(input)));
    }

    fn add_node(&mut self, spec: &NewNode) {
        let id = fresh_id(&self.graph, spec.base);
        let Some(made) = make_node(new_body(spec, &self.graph), &id, 0., 0.) else {
            return;
        };
        let v = self.view;
        let (w, h) = self.viewport.get().map_or((800., CANVAS_H), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        });
        let (x, y) = free_spot(
            &self.graph,
            node_h(&made),
            (-v.x / v.k, -v.y / v.k, w / v.k, h / v.k),
        );
        let mut n = made;
        set_pos(&mut n, x as f64, y as f64);
        self.graph.nodes.push(n);
        self.select(Sel::Node(id));
    }

    pub(super) fn remove_node(&mut self, id: &str) {
        self.graph.nodes.retain(|n| n.id() != id);
        self.graph.edges.retain(|e| e.from != id && e.to != id);
        self.select(Sel::None);
    }

    pub(super) fn remove_edge(&mut self, i: usize) {
        if i < self.graph.edges.len() {
            self.graph.edges.remove(i);
        }
        self.select(Sel::None);
    }

    /// Whether a node can go: not the start a workflow can't do without (one with a column can).
    pub(super) fn removable(&self, n: &WorkflowNode) -> bool {
        !matches!(n, WorkflowNode::Trigger(_))
            || self
                .graph
                .nodes
                .iter()
                .any(|x| matches!(x, WorkflowNode::Column(_)))
    }

    pub(super) fn update(&mut self, id: &str, patch: &[(&str, Option<Value>)]) {
        update_node(&mut self.graph, id, patch);
    }

    pub(super) fn remove_split_path(&mut self, id: &str, i: usize) {
        remove_path(&mut self.graph, id, i);
    }

    pub(super) fn rename(&mut self, id: &str, raw: &str) {
        if let Some(next) = rename_node(&mut self.graph, id, raw) {
            self.select(Sel::Node(next));
        }
    }

    // ---------- the pointer (useGesture) ----------

    /// Where a window point is in the graph's coordinates.
    pub(super) fn at(&self, p: Point<Pixels>) -> (f32, f32) {
        let o = self.viewport.get().map_or(Point::default(), |b| b.origin);
        (
            (f32::from(p.x - o.x) - self.view.x) / self.view.k,
            (f32::from(p.y - o.y) - self.view.y) / self.view.k,
        )
    }

    pub(super) fn gesture_move(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.at(p);
        match self.gesture.clone() {
            Some(Gesture::Move { id, dx, dy }) => {
                let nx = ((x - dx) / 10.).round() * 10.;
                let ny = ((y - dy) / 10.).round() * 10.;
                for n in self.graph.nodes.iter_mut() {
                    if n.id() == id {
                        set_pos(n, nx as f64, ny as f64);
                    }
                }
            }
            Some(Gesture::Pan { sx, sy, ox, oy }) => {
                self.view.x = ox + f32::from(p.x) - sx;
                self.view.y = oy + f32::from(p.y) - sy;
            }
            Some(Gesture::Cut { mut pts }) => {
                pts.push((x, y));
                self.gesture = Some(Gesture::Cut { pts });
            }
            Some(Gesture::Link {
                from, port, data, ..
            }) => {
                self.gesture = Some(Gesture::Link {
                    from,
                    port,
                    data,
                    x,
                    y,
                })
            }
            None => return,
        }
        cx.notify();
    }

    /// The node under graph point (`x`, `y`), the topmost.
    fn node_at(&self, x: f32, y: f32) -> Option<&WorkflowNode> {
        self.graph.nodes.iter().rev().find(|n| {
            let (nx, ny) = pos(n);
            x >= nx && x <= nx + NODE_W && y >= ny && y <= ny + node_h(n)
        })
    }

    pub(super) fn gesture_up(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(g) = self.gesture.take() else { return };
        match g {
            Gesture::Cut { pts } if pts.len() > 1 => {
                let before = self.graph.edges.len();
                let graph = self.graph.clone();
                self.graph.edges.retain(|e| {
                    edge_ends(&graph, e).is_none_or(|(x1, y1, x2, y2)| {
                        !cut_crosses(&pts, &edge_points(x1, y1, x2, y2))
                    })
                });
                if self.graph.edges.len() != before {
                    self.select(Sel::None);
                }
            }
            Gesture::Link {
                from, port, data, ..
            } => {
                let (x, y) = self.at(p);
                let target = self.node_at(x, y).cloned();
                if data {
                    // A value goes into an input: the socket it's dropped on, or a node's only input.
                    if let Some(t) = target {
                        let ins = ins_of(&t);
                        let (_, ty) = pos(&t);
                        let on = ins
                            .iter()
                            .find(|k| (y - ty - in_y(&t, k)).abs() <= PORT_H / 2.)
                            .cloned();
                        let input = on.or_else(|| (ins.len() == 1).then(|| ins[0].clone()));
                        match input {
                                Some(i) => self.connect_data(&from, &port, t.id(), &i),
                                None => {
                                    self.err = Some("Drop the value on one of the step's inputs (the diamonds on its left).".into())
                                }
                            }
                    }
                } else if let Some(t) = target {
                    self.connect(&from, &port, t.id());
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The edge under graph point (`x`, `y`): within 6 of its curve (the 12-wide stroke React hits).
    pub(super) fn edge_at(&self, x: f32, y: f32) -> Option<usize> {
        let near = |a: (f32, f32), b: (f32, f32)| {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = dx * dx + dy * dy;
            let t = if len > 0. {
                (((x - a.0) * dx + (y - a.1) * dy) / len).clamp(0., 1.)
            } else {
                0.
            };
            let (px_, py_) = (a.0 + t * dx, a.1 + t * dy);
            ((x - px_).powi(2) + (y - py_).powi(2)).sqrt() <= 6.
        };
        (0..self.graph.edges.len()).rev().find(|&i| {
            edge_ends(&self.graph, &self.graph.edges[i]).is_some_and(|(x1, y1, x2, y2)| {
                edge_points(x1, y1, x2, y2)
                    .windows(2)
                    .any(|w| near(w[0], w[1]))
            })
        })
    }

    /// Zooms to `k`, keeping the viewport's point (`cx`, `cy`), by default its middle, where it is.
    pub(super) fn zoom_to(&mut self, k: f32, at: Option<(f32, f32)>) {
        let (w, h) = self.viewport.get().map_or((800., CANVAS_H), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        });
        let (px_, py_) = at.unwrap_or((w / 2., h / 2.));
        self.view = self.view.zoomed(k, px_, py_);
    }

    pub(super) fn fit(&mut self) {
        let (w, h) = self.viewport.get().map_or((800., CANVAS_H), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        });
        self.view = View::fit(&self.graph, w, h);
    }

    /// Delete, Backspace or X removes what's selected, as in Blender.
    fn on_key(&mut self, e: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        // Not while typing in a field: only with the canvas's own focus.
        if !self.focus.is_focused(window) {
            return;
        }
        let k = e.keystroke.key.as_str();
        let m = &e.keystroke.modifiers;
        if !matches!(k, "delete" | "backspace" | "x" | "X") || m.control || m.platform || m.alt {
            return;
        }
        match self.sel.clone() {
            Sel::Edge(i) => self.remove_edge(i),
            Sel::Node(id) => {
                if let Some(n) = node(&self.graph, &id).cloned()
                    && self.removable(&n)
                {
                    self.remove_node(&id);
                }
            }
            Sel::None => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---------- saving (useSave) ----------

    fn dirty(&self) -> bool {
        self.name != self.opened.name
            || !same_graph(&self.graph, &self.opened.graph)
            || self.enabled != self.opened.workflow.as_ref().is_none_or(|w| w.enabled)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.err = None;
        let name = super::text::trim(&self.name).to_string();
        if name.is_empty() {
            self.err = Some("Give it a name.".into());
            cx.notify();
            return;
        }
        let graph = serde_json::to_value(&self.graph).unwrap_or(Value::Null);
        let (method, payload) = match &self.opened.workflow {
            Some(w) => (
                "workflows.update",
                json!({"id": w.id, "patch": {"name": name, "graph": graph, "enabled": self.enabled}}),
            ),
            None => (
                "workflows.create",
                json!({"workflow": {"project_id": self.project.id, "name": name, "graph": graph, "enabled": self.enabled}}),
            ),
        };
        self.busy = true;
        cx.notify();
        let (client, host) = (self.client.clone(), self.project.host_id.to_string());
        let switch = self.opened.replaces_board
            && self.opened.workflow.is_none()
            && self.enabled
            && !self.project.use_workflows;
        let (id, on_saved) = (self.project.id.clone(), self.on_saved.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, method, payload).await;
            let saved = r.is_ok();
            let _ = this.update(cx, |e, cx| {
                e.busy = false;
                match r {
                    Ok(_) => (e.on_close)(cx),
                    Err(err) => e.err = Some(err.to_string()),
                }
                cx.notify();
            });
            if !saved {
                return;
            }
            cx.update(|cx| on_saved(None, cx));
            // The first workflow of the board's own steps takes its place (`switchToWorkflows`), with the editor and
            // Settings closed too.
            if switch {
                let patch = json!({"id": id, "patch": {"use_workflows": true}});
                if let Err(e) = client.mutate(&host, "projects.update", patch).await {
                    cx.update(|cx| on_saved(Some(e.to_string()), cx));
                }
            }
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.dirty() {
            (self.on_close)(cx);
            return;
        }
        let this = cx.entity().downgrade();
        let close = this.clone();
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Discard changes",
                vec!["Close the workflow without saving your changes?".into()],
                "Discard",
                move |_, cx| {
                    let _ = this.update(cx, |e, cx| (e.on_close)(cx));
                    cx.spawn(async move |_| Ok(()))
                },
                move |_, cx| {
                    let _ = close.update(cx, |e, cx| {
                        e.confirm = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }

    // ---------- fields ----------

    /// The input kept under `key`, showing the graph's `value` as a controlled input does, whatever set it (a column
    /// that sends no prompt clears its step's); `set` is called with its text as it changes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn field_input(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        style: impl Into<FieldStyle>,
        area: bool,
        set: impl Fn(&mut Self, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let input = self.typed_input(key, value, placeholder, style, area, set, window, cx);
        input.update(cx, |i, cx| i.follow(value, cx));
        input
    }

    /// The input kept under `key`, made showing `value`, whose text is a draft of its own (an id, a skill to add).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn typed_input(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        style: impl Into<FieldStyle>,
        area: bool,
        set: impl Fn(&mut Self, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(e) = self.inputs.get(key) {
            return e.clone();
        }
        let (value, placeholder) = (value.to_string(), placeholder.to_string());
        let FieldStyle {
            input: style,
            attrs,
        } = style.into();
        let e = cx.new(|cx| {
            let base = if area {
                TextArea::new(window, cx)
            } else {
                TextInput::new(window, cx)
            };
            let mut input = base
                .with_style(style)
                .with_text(&value)
                .with_placeholder(placeholder);
            for (k, v) in attrs {
                input = input.with_a11y_attr(k, v);
            }
            input.select(huntaway_editor::Selection::caret(0), cx);
            input
        });
        cx.observe(&e, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&e, move |this: &mut Self, input, ev: &InputEvent, cx| {
            if *ev == InputEvent::Changed {
                let text = input.read(cx).text();
                set(this, text);
                cx.notify();
            }
        })
        .detach();
        self.inputs.insert(key.to_string(), e.clone());
        e
    }

    fn add_row(
        &self,
        label: &'static str,
        specs: &'static [NewNode],
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let full = self.graph.nodes.len() >= MAX_NODES;
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(
            div()
                .text_px(12.)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(label)),
        );
        for (i, s) in specs.iter().enumerate() {
            let (glyph, tone) = kind_style(s.kind);
            row = row.child(
                Button::new(SharedString::from(format!("workflow-add-{label}-{i}")))
                    .small()
                    .ghost()
                    .disabled(full)
                    .child(icon(glyph, 12., tone))
                    .label(s.label)
                    .on_click(cx.listener(move |e, _, _, cx| {
                        e.add_node(&specs[i]);
                        cx.notify();
                    })),
            );
        }
        row.child(
            div()
                .ml_auto()
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(hint)),
        )
        .into_any_element()
    }
}

impl Render for WorkflowEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match &self.opened.workflow {
            Some(w) => format!("Edit {}", w.name),
            None => "New workflow".into(),
        };
        let name = self.field_input(
            "name",
            &self.name.clone(),
            "Review and summarise",
            InputStyle::field(),
            false,
            |e, t| e.name = t,
            window,
            cx,
        );
        if self.opened.workflow.is_none() && !self.inputs.contains_key("name-focused") {
            let n = name.clone();
            window.defer(cx, move |window, cx| {
                n.update(cx, |i, cx| i.focus(window, cx))
            });
            self.inputs.insert("name-focused".into(), name.clone());
        }
        let on = {
            let this = cx.entity().downgrade();
            Toggle::new("workflow-enabled", self.enabled, huntaway_a11y::text("On")).on_change(
                move |v, _, cx| {
                    let _ = this.update(cx, |e, cx| {
                        e.enabled = v;
                        cx.notify();
                    });
                },
            )
        };
        if let Sel::Node(id) = &self.sel {
            *self.template_values.borrow_mut() = super::tools::template_values(&self.graph, id);
        }
        let canvas = self.canvas_view(window, cx);
        let inspector = self.inspector_view(window, cx);
        let footer = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                Button::new("workflow-cancel")
                    .ghost()
                    .label("Cancel")
                    .on_click(cx.listener(|e, _, _, cx| e.close(cx))),
            )
            .child(
                Button::new("workflow-save")
                    .primary()
                    .disabled(self.busy)
                    .label(if self.opened.workflow.is_some() {
                        "Save"
                    } else {
                        "Create workflow"
                    })
                    .on_click(cx.listener(|e, _, _, cx| e.save(cx))),
            );
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(16.))
                    .child(
                        div()
                            .min_w(px(240.))
                            .flex_1()
                            .child(Field::new("Name").child(name)),
                    )
                    .child(div().pb(px(6.)).child(on)),
            )
            .child(self.add_row(
                "Add a step:",
                &NEW_NODES,
                "Drag from a step's outcome to another step to connect them. Right-drag across lines to cut them; Delete or X removes what's selected. Drag the background to pan, scroll to zoom.",
                cx,
            ))
            .child(self.add_row(
                "Add a value:",
                &NEW_VALUES,
                "Drag from a value (◆ on the right) to an input (◆ on the left) to build a prompt.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .min_h_0()
                    .gap(px(12.))
                    .child(canvas)
                    .child(inspector),
            )
            .children(self.err.clone().map(|e| {
                div()
                    .rounded(px(4.))
                    .bg(theme::alpha(tw::red_500(), 0.1))
                    .p(px(8.))
                    .text_px(12.)
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e))
            }))
            .child(footer);
        let dirty = self.dirty();
        let (close, submit) = (cx.entity().downgrade(), cx.entity().downgrade());
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|e, ev: &KeyDownEvent, window, cx| e.on_key(ev, window, cx)))
            .child(
                Modal::new(
                    "workflow-editor",
                    huntaway_a11y::text(title),
                    move |_, cx| {
                        let _ = close.update(cx, |e, cx| e.close(cx));
                    },
                )
                .max_width(1400.)
                .keep_on_backdrop(dirty)
                .on_submit(move |_, cx| {
                    let _ = submit.update(cx, |e, cx| e.save(cx));
                })
                .child(body),
            )
            .children(self.confirm.clone())
    }
}
