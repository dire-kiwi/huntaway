//! The editor's right pane (settings/workflows/NodeInspector.tsx and the inspectors of each kind, fields.tsx,
//! CheckFields.tsx, and WorkflowEditor.tsx's EdgeInspector): the selected node's settings, the selected line's, or what
//! the canvas is for.

use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, SharedString, Styled,
    StyledText, TextRun, Window, div, font, prelude::*, px,
};
use huntaway_editor::InputStyle;
use huntaway_protocol::contracts::{
    COLUMN_ROUNDS, Status, WORKFLOW_MAX_WEIGHT, WORKFLOW_PATHS, WorkflowCheck, WorkflowDoneWhen,
    WorkflowGraph, WorkflowJoin, WorkflowNode, WorkflowOutput,
};
use huntaway_protocol::domain::workflow::{
    is_data_node, workflow_data_inputs, workflow_waits, workflow_wire,
};
use huntaway_widgets::controls::{Button, Field, Toggle};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::editor::{FieldStyle, Sel, WorkflowEditor};
use super::graph::{done_note, is_id, join_of, label_of, merge_note, node};
use super::text::{
    TEMPLATES, check_label, data_label, kind_style, kind_title, node_title, path_share, port_label,
    trim,
};
use crate::automations::draft::whole;
use crate::settings::parts::select_style;
use crate::task::model::STATUSES;
use huntaway_a11y::{A11yExt as _, Node, Role};

/// The labels a task can have (`LABELS`).
const LABELS: [&str; 3] = ["plan", "artifact", "diagram"];

/// `text-[11.5px] text-faint`: a note under the fields.
fn note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_px(11.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(text.into()))
}

/// A paragraph of runs: `(mono, text)`, the mono ones in the hint's `<code className="text-[11px]">`.
fn with_code(parts: &[(bool, &str)], color: impl Into<Hsla>) -> StyledText {
    let color = color.into();
    let text: String = parts.iter().map(|(_, t)| *t).collect();
    let runs = parts
        .iter()
        .map(|(m, t)| TextRun {
            len: t.len(),
            font: font(if *m { theme::MONO } else { theme::SANS }),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    StyledText::new(text).with_runs(runs)
}

/// The templates' hint, after `before`.
fn templates_hint(before: &'static str) -> StyledText {
    with_code(
        &[(false, before), (true, TEMPLATES), (false, ".")],
        theme::faint(),
    )
}

fn small_label(text: &'static str) -> gpui::Div {
    div()
        .text_tw_xs()
        .medium()
        .text_color(theme::muted())
        .child(huntaway_a11y::text(text))
}

fn text_area(_size: f32, rows: usize) -> InputStyle {
    // The `Textarea`'s own `text-[13px]` comes after a `text-[12.5px]` given it in Tailwind's CSS, so it wins.
    InputStyle {
        min_lines: rows,
        ..InputStyle::textarea()
    }
}

/// An `Input` given `h-7` (and, for an id, `font-mono text-[12px]`): the `Input`'s own `h-8` and `text-[13px]` come
/// later in Tailwind's CSS, so they win; only the mono stays.
fn small_input(mono: bool) -> InputStyle {
    let mut s = InputStyle::field();
    if mono {
        s.font_family = theme::MONO.into();
    }
    s
}

/// A number's `Input` (`type="number"`, named `name` where it has no label).
fn number_input(name: Option<String>) -> FieldStyle {
    let mut attrs: Vec<(SharedString, SharedString)> = vec![("type".into(), "number".into())];
    if let Some(n) = name {
        attrs.push(("aria-label".into(), n.into()));
    }
    FieldStyle {
        input: small_input(false),
        attrs,
    }
}

impl WorkflowEditor {
    /// The pane beside the canvas.
    pub(super) fn inspector_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body: Vec<AnyElement> = match self.sel.clone() {
            Sel::Node(id) if node(&self.graph, &id).is_some() => self.node_inspector(&id, window, cx),
            Sel::Edge(i) if i < self.graph.edges.len() => self.edge_inspector(i, cx),
            _ => vec![
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(div().child(huntaway_a11y::text("Click a step to change it.")))
                    .child(div().child(huntaway_a11y::text("A step runs once a step before it ends on an outcome connected to it, or once all of them have (all inputs). One whose inputs can't come is skipped.")))
                    .child(div().child(huntaway_a11y::text("A line into a column moves the task there, and the run goes on from that column once its work is done: what comes after a column is the next run's. Send to the task's agent ends the run too: the agent's work then goes on from In progress. After its rounds, its out of rounds outcome runs instead, or the task moves to Needs attention.")))
                    .into_any_element(),
            ],
        };
        div()
            .id("workflow-inspector")
            .w(px(320.))
            .flex_none()
            .max_h(px(super::editor::CANVAS_H))
            .overflow_y_scroll()
            .track_scroll(&self.inspector_scroll)
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(body)
            .a11y(
                Node::new(Role::Generic)
                    .attr("data-testid", "workflow-inspector")
                    .scroll_handle(&self.inspector_scroll),
            )
            .into_any_element()
    }

    fn edge_inspector(&mut self, i: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let g = &self.graph;
        let e = g.edges[i].clone();
        let from = node(g, &e.from);
        let title = |n: Option<&WorkflowNode>, id: &str| n.map_or(id.to_string(), node_title);
        let (a, b) = (title(from, &e.from), title(node(g, &e.to), &e.to));
        let bold = Hsla::from(theme::fg());
        let muted: Hsla = theme::muted().into();
        let run = |t: &str, strong: bool| TextRun {
            len: t.len(),
            font: if strong {
                gpui::Font {
                    weight: FontWeight::BOLD,
                    ..font(theme::SANS)
                }
            } else {
                font(theme::SANS)
            },
            color: if strong { bold } else { muted },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let parts: Vec<(String, bool)> = match &e.input {
            Some(input) => vec![
                (a, true),
                (format!("'s {} goes into ", data_label(&e.port)), false),
                (b, true),
                (format!("'s {}.", data_label(input)), false),
            ],
            None => vec![
                ("When ".into(), false),
                (a, true),
                (format!(" ends with {}, ", port_label(from, &e.port)), false),
                (b, true),
                (" runs.".into(), false),
            ],
        };
        let text: String = parts.iter().map(|(t, _)| t.as_str()).collect();
        let runs = parts.iter().map(|(t, s)| run(t, *s)).collect();
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_px(12.5)
                .child(
                    div()
                        .medium()
                        .child(huntaway_a11y::text(if e.input.is_some() {
                            "Wire"
                        } else {
                            "Connection"
                        })),
                )
                .child(div().child(huntaway_a11y::styled(StyledText::new(text).with_runs(runs))))
                .child(
                    div().flex().child(
                        Button::new("workflow-edge-remove")
                            .small()
                            .ghost()
                            .icon(Icon::Trash2, 12.)
                            .label("Remove")
                            .on_click(cx.listener(move |e, _, _, cx| {
                                e.remove_edge(i);
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
        ]
    }

    /// A text field of the selected node (`<id>:<key>`), `set` with its text.
    #[allow(clippy::too_many_arguments)]
    fn node_field(
        &mut self,
        id: &str,
        key: &str,
        value: &str,
        placeholder: &str,
        style: impl Into<FieldStyle>,
        area: bool,
        set: impl Fn(&mut Self, &str, String) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = id.to_string();
        let input = self.field_input(
            &format!("{id}:{key}"),
            value,
            placeholder,
            style,
            area,
            move |e, t| set(e, &owner, t),
            window,
            cx,
        );
        // A textarea sits on its line's baseline in Chromium (`TemplateField`'s `div.relative`), with the strut's
        // descent of the pane's 12.5px text under it: about 6px.
        if area {
            div().pb(px(6.)).child(input).into_any_element()
        } else {
            input.into_any_element()
        }
    }

    /// A text field that sets the node's string field `key`.
    #[allow(clippy::too_many_arguments)]
    fn text_field(
        &mut self,
        id: &str,
        key: &'static str,
        value: &str,
        placeholder: &str,
        style: InputStyle,
        area: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.node_field(
            id,
            key,
            value,
            placeholder,
            style,
            area,
            move |e, id, t| e.update(id, &[(key, Some(json!(t)))]),
            window,
            cx,
        )
    }

    /// A template's text field (`TemplateField`): a text field of the node's `key` that lists the `{{…}}` values it
    /// can use as one is typed.
    #[allow(clippy::too_many_arguments)]
    fn template_field(
        &mut self,
        id: &str,
        key: &'static str,
        value: &str,
        placeholder: &str,
        style: InputStyle,
        area: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fresh = !self.inputs.contains_key(&format!("{id}:{key}"));
        let field = self.text_field(id, key, value, placeholder, style, area, window, cx);
        if fresh && let Some(input) = self.inputs.get(&format!("{id}:{key}")).cloned() {
            let source = super::tools::template_source(self.template_values.clone());
            input.update(cx, |i, cx| i.set_completions(Some(source), cx));
        }
        field
    }

    /// An input's own field, or, when a value is wired into it, where the value comes from and a way to unwire it.
    fn wired(
        &self,
        id: &str,
        input: &str,
        field: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let g = &self.graph;
        let Some(w) = workflow_wire(&g.edges, id, input) else {
            return field;
        };
        let from = node(g, &w.from).map_or(w.from.clone(), node_title);
        let (to, input) = (id.to_string(), input.to_string());
        let testid = input.clone();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(4.))
            .border_1()
            .border_color(theme::alpha(tw::amber_400(), 0.4))
            .bg(theme::alpha(tw::amber_400(), 0.05))
            .px(px(8.))
            .py(px(6.))
            .text_px(12.)
            .text_color(theme::muted())
            .child(div().flex_none().size(px(8.)).bg(tw::amber_400()))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(huntaway_a11y::text(format!(
                        "From {from} · {}",
                        data_label(&w.port)
                    ))),
            )
            .child(
                Button::new(SharedString::from(format!("unwire-{to}-{input}")))
                    .small()
                    .ghost()
                    .title("Unwire it, to use its own text")
                    .icon(Icon::Unplug, 12.)
                    .on_click(cx.listener(move |e, _, _, cx| {
                        e.unwire(&to, &input);
                        cx.notify();
                    })),
            )
            .a11y(Node::new(Role::Generic).attr("data-testid", format!("wired-{testid}")))
            .into_any_element()
    }

    fn select_field(
        &self,
        key: String,
        value: &str,
        options: Vec<SelectOption>,
        on: impl Fn(&mut Self, &str) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        Select::new(SharedString::from(key), value.to_string(), options)
            .map(select_style)
            .on_change(move |v, _, cx| {
                let v = v.to_string();
                let _ = this.update(cx, |e, cx| {
                    on(e, &v);
                    cx.notify();
                });
            })
            .into_any_element()
    }

    fn toggle(
        &self,
        key: String,
        checked: bool,
        label: &'static str,
        on: impl Fn(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        Toggle::new(SharedString::from(key), checked, huntaway_a11y::text(label))
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |e, cx| {
                    on(e, v);
                    cx.notify();
                });
            })
            .into_any_element()
    }

    fn node_inspector(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(n) = node(&self.graph, id).cloned() else {
            return vec![];
        };
        let (glyph, tone) = kind_style(n.kind());
        let removable = self.removable(&n);
        let inputs = self.graph.edges.iter().filter(|e| e.to == id).count();
        let mut out: Vec<AnyElement> = Vec::new();
        let rid = id.to_string();
        out.push(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .medium()
                .text_color(tone)
                .child(icon(glyph, 12., tone))
                .child(div().text_color(theme::fg()).child(huntaway_a11y::text(
                    if matches!(n, WorkflowNode::Trigger(_)) {
                        "Start".to_string()
                    } else {
                        node_title(&n)
                    },
                )))
                .when(removable, |d| {
                    d.child(
                        div().ml_auto().child(
                            Button::new("workflow-node-remove")
                                .small()
                                .ghost()
                                .title("Remove this step")
                                .icon(Icon::Trash2, 12.)
                                .on_click(cx.listener(move |e, _, _, cx| {
                                    e.remove_node(&rid);
                                    cx.notify();
                                })),
                        ),
                    )
                })
                .into_any_element(),
        );
        // The id, renamed as the field is left.
        let fresh = !self.inputs.contains_key(&format!("{id}:id"));
        let id_input = self.typed_input(
            &format!("{id}:id"),
            id,
            "",
            small_input(true),
            false,
            |_, _| {},
            window,
            cx,
        );
        if fresh {
            let owner = id.to_string();
            cx.subscribe(
                &id_input,
                move |e: &mut Self, input, ev: &huntaway_editor::InputEvent, cx| {
                    let raw = input.read(cx).text();
                    if *ev == huntaway_editor::InputEvent::Changed {
                        let allowed = raw.replace(|c: char| !is_id(c), "");
                        input.update(cx, |i, cx| i.follow(&allowed, cx));
                    }
                    if *ev == huntaway_editor::InputEvent::Blurred {
                        if raw.is_empty() {
                            input.update(cx, |i, cx| i.set_text(&owner, cx));
                        } else {
                            e.rename(&owner, &raw);
                        }
                        cx.notify();
                    }
                },
            )
            .detach();
        }
        out.push(
            Field::new("Id")
                .hint(huntaway_a11y::text(
                    "How templates name its output, e.g. {{reviewer.text}}.",
                ))
                .child(id_input)
                .into_any_element(),
        );
        match &n {
            WorkflowNode::Trigger(_) => out.push(note("Where a run you start from the task's details begins. Without a start, a workflow run by hand begins at its column for the task's column. Runs of their own begin at the columns.").into_any_element()),
            WorkflowNode::Column(_) => out.extend(self.column_inspector(&n, window, cx)),
            WorkflowNode::Condition(c) => {
                out.extend(self.check_fields(id, "Checks whether", &WorkflowCheck::ALL, c.check, c.value.as_deref(), cx));
                if c.check == WorkflowCheck::Changed {
                    out.push(note("Yes when the task's branch or its agent's last run differ from the workflow's last finished run on it, and always when it's run by hand.").into_any_element());
                }
            }
            WorkflowNode::Agent(_) => out.extend(self.agent_inspector(&n, window, cx)),
            WorkflowNode::Split(_) => out.extend(self.split_inspector(&n, window, cx)),
            WorkflowNode::SendToTask(s) => {
                let field = self.template_field(id, "message", &s.message, "", text_area(12.5, 5), true, window, cx);
                out.push(Field::new("Message").hint(huntaway_a11y::styled(templates_hint("Blank sends the serious issues the verdict steps found. Templates: "))).child(self.wired(id, "message", field, cx)).into_any_element());
                let rounds = self.node_field(id, "max_rounds", &s.max_rounds.to_string(), "", number_input(None), false, |e, id, t| {
                    e.update(id, &[("max_rounds", Some(json!(whole(&t, 1, 20))))])
                }, window, cx);
                out.push(Field::new("Rounds").hint(huntaway_a11y::text("How many times in a row it sends before its out of rounds outcome runs (or, with nothing connected, the task moves to Needs attention).")).child(div().w(px(96.)).child(rounds)).into_any_element());
            }
            WorkflowNode::OpenPr(p) => {
                let title = self.template_field(id, "title", &p.title, "{{task.key}}: {{task.title}}", small_input(false), false, window, cx);
                out.push(Field::new("Title").hint(huntaway_a11y::styled(templates_hint("Blank is the task's key and title. Templates: "))).child(self.wired(id, "title", title, cx)).into_any_element());
                let body = self.template_field(id, "body", &p.body, "", text_area(12.5, 5), true, window, cx);
                out.push(Field::new("Body").hint(huntaway_a11y::text("Blank is the task's agent's last message (or else the task's description), written by the board, not an agent. An agent step before it can write one: {{<step id>.text}}, or wire its text in.")).child(self.wired(id, "body", body, cx)).into_any_element());
                let owner = id.to_string();
                out.push(self.toggle(format!("{id}:draft"), p.draft == Some(true), "Open it as a draft", move |e, v| e.update(&owner, &[("draft", v.then(|| json!(true)))]), cx));
                out.push(note("The board pushes the task's branch and opens its pull request into the branch it started from, as the project's GitHub account. Had one when the task has a pull request already; failed when its branch has no commits of its own, or GitHub refused.").into_any_element());
            }
            _ => out.extend(self.value_inspector(&n, window, cx)),
        }
        if !matches!(n, WorkflowNode::Trigger(_)) && inputs > 1 {
            let owner = id.to_string();
            let join = if join_of(&n) == Some(WorkflowJoin::All) {
                "all"
            } else {
                "any"
            };
            let select = self.select_field(
                format!("{id}:join"),
                join,
                vec![
                    SelectOption::new("any", "Any of its inputs arrives"),
                    SelectOption::new("all", "All of its inputs arrive"),
                ],
                move |e, v| e.update(&owner, &[("join", (v == "all").then(|| json!("all")))]),
                cx,
            );
            out.push(Field::new("Runs when").child(select).into_any_element());
        }
        if matches!(n, WorkflowNode::Trigger(_)) && !removable {
            out.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(icon(Icon::Flag, 11., theme::faint()))
                    .child(huntaway_a11y::text("A workflow needs a start or a column."))
                    .into_any_element(),
            );
        }
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .text_px(12.5)
                .children(out)
                .into_any_element(),
        ]
    }

    /// A check's fields, for a Check step and a Switch value.
    fn check_fields(
        &self,
        id: &str,
        label: &'static str,
        checks: &[WorkflowCheck],
        check: WorkflowCheck,
        value: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let owner = id.to_string();
        out.push(
            Field::new(label)
                .child(
                    self.select_field(
                        format!("{id}:check"),
                        check.as_str(),
                        checks
                            .iter()
                            .map(|c| SelectOption::new(c.as_str(), check_label(*c)))
                            .collect(),
                        move |e, v| {
                            if let Some(c) = WorkflowCheck::parse(v) {
                                let value = match c {
                                    WorkflowCheck::TaskType => Some(json!("code")),
                                    WorkflowCheck::Label => Some(json!(LABELS[0])),
                                    _ => None,
                                };
                                e.update(
                                    &owner,
                                    &[("check", Some(json!(c.as_str()))), ("value", value)],
                                );
                            }
                        },
                        cx,
                    ),
                )
                .into_any_element(),
        );
        let owner = id.to_string();
        if check == WorkflowCheck::TaskType {
            out.push(
                Field::new("Type")
                    .child(self.select_field(
                        format!("{id}:type"),
                        value.unwrap_or("code"),
                        vec![
                            SelectOption::new("code", "Code"),
                            SelectOption::new("scratch", "Scratch"),
                        ],
                        move |e, v| e.update(&owner, &[("value", Some(json!(v)))]),
                        cx,
                    ))
                    .into_any_element(),
            );
        } else if check == WorkflowCheck::Label {
            out.push(
                Field::new("Label")
                    .child(self.select_field(
                        format!("{id}:label"),
                        value.unwrap_or(LABELS[0]),
                        LABELS.iter().map(|l| SelectOption::new(*l, *l)).collect(),
                        move |e, v| e.update(&owner, &[("value", Some(json!(v)))]),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        out
    }

    fn column_inspector(
        &mut self,
        n: &WorkflowNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let WorkflowNode::Column(c) = n else {
            return vec![];
        };
        let g: WorkflowGraph = self.graph.clone();
        let id = c.id.clone();
        let taken: Vec<Status> = g
            .nodes
            .iter()
            .filter_map(|x| match x {
                WorkflowNode::Column(o) if o.id != c.id => Some(o.status),
                _ => None,
            })
            .collect();
        let promptless = matches!(c.status, Status::NeedsAttention | Status::Done);
        let merge = c.status == Status::ReadyForMerge;
        let note_text = if merge {
            merge_note(&g, &id)
        } else {
            done_note(&g, &id)
        };
        let waits = workflow_waits(n, &g.edges);
        let placed = g
            .edges
            .iter()
            .any(|e| e.input.is_some() && e.from == id && e.port == "next");
        let wired = workflow_wire(&g.edges, &id, "prompt").is_some();
        let own = trim(&c.prompt).to_string();
        let project = &self.project;
        let inherited = match c.status {
            Status::InProgress => project
                .start_prompt
                .as_deref()
                .map(trim)
                .unwrap_or("")
                .to_string(),
            Status::ReadyForMerge => project
                .merge_prompt
                .as_deref()
                .map(trim)
                .unwrap_or("")
                .to_string(),
            _ => String::new(),
        };
        let sent = if wired {
            None
        } else if !own.is_empty() {
            Some(own.clone())
        } else {
            Some(inherited)
        };
        let sent = sent.filter(|s| !s.is_empty());
        let board_default = !wired
            && sent.is_none()
            && matches!(c.status, Status::InProgress | Status::ReadyForMerge);

        let mut out: Vec<AnyElement> = Vec::new();
        let owner = id.clone();
        let options = STATUSES
            .iter()
            .map(|(s, l)| {
                let o = SelectOption::new(s.as_str(), *l);
                if taken.contains(s) { o.disabled() } else { o }
            })
            .collect();
        out.push(
            Field::new("Column")
                .hint(huntaway_a11y::text(
                    "A workflow has one step for each column.",
                ))
                .child(self.select_field(
                    format!("{id}:status"),
                    c.status.as_str(),
                    options,
                    move |e, v| {
                        let Some(status) = Status::parse(v) else {
                            return;
                        };
                        let none = matches!(status, Status::NeedsAttention | Status::Done);
                        let mut patch: Vec<(&str, Option<Value>)> =
                            vec![("status", Some(json!(v)))];
                        if none {
                            patch.push(("prompt", Some(json!(""))));
                        }
                        if none || status == Status::ReadyForMerge {
                            patch.push(("done_when", None));
                        }
                        e.update(&owner, &patch);
                    },
                    cx,
                ))
                .into_any_element(),
        );
        if !promptless {
            let (label, hint) = match c.status {
                Status::InProgress => (
                    "Start prompt",
                    "What the task's agent starts with, after the task's title and description. Blank is the project's start prompt.",
                ),
                Status::ReadyForMerge => (
                    "How to merge",
                    "The agent's merge instructions, in place of the project's. Blank is the project's.",
                ),
                _ => (
                    "Prompt",
                    "Sent to the task's agent when the task enters the column. Blank sends nothing, and what comes after runs at once.",
                ),
            };
            let field = self.template_field(
                &id,
                "prompt",
                &c.prompt,
                "",
                text_area(12.5, 5),
                true,
                window,
                cx,
            );
            out.push(
                Field::new(label)
                    .hint(huntaway_a11y::text(hint))
                    .child(self.wired(&id, "prompt", field, cx))
                    .into_any_element(),
            );
        }
        if waits && !merge {
            let owner = id.clone();
            out.push(
                Field::new("Done when")
                    .child(self.select_field(
                        format!("{id}:done_when"),
                        if c.done_when == Some(WorkflowDoneWhen::Finish) {
                            "finish"
                        } else {
                            "run_end"
                        },
                        vec![
                            SelectOption::new(
                                "run_end",
                                "The agent's turn ends (not asking you anything)",
                            ),
                            SelectOption::new("finish", "The agent says so, with finish_work"),
                        ],
                        move |e, v| {
                            e.update(
                                &owner,
                                &[("done_when", (v == "finish").then(|| json!("finish")))],
                            )
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        if c.status == Status::InProgress && g.edges.iter().any(|e| e.input.is_none() && e.to == id)
        {
            let rounds = self.node_field(
                &id,
                "max_rounds",
                &c.max_rounds.map(|r| r.to_string()).unwrap_or_default(),
                &COLUMN_ROUNDS.to_string(),
                number_input(None),
                false,
                |e, id, t| {
                    let v = if t.trim().is_empty() {
                        None
                    } else {
                        Some(json!(whole(&t, 1, 20)))
                    };
                    e.update(id, &[("max_rounds", v)])
                },
                window,
                cx,
            );
            out.push(
                Field::new("Rounds")
                    .hint(huntaway_a11y::text(format!("A line back into In progress gives the agent its work again. How many times in a row it can before the task moves to Needs attention instead ({COLUMN_ROUNDS} when blank).")))
                    .child(div().w(px(96.)).child(rounds))
                    .into_any_element(),
            );
        }
        if !waits && placed && !note_text.is_empty() {
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(small_label("What happens next, as its value gives it"))
                    .child(
                        div()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(theme::alpha(theme::line(), 0.7))
                            .bg(theme::alpha(theme::raised(), 0.4))
                            .p(px(8.))
                            .text_px(11.5)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(note_text.clone()))
                            .a11y(
                                Node::new(Role::Paragraph).attr("data-testid", "column-next-value"),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if waits && (wired || sent.is_some() || !note_text.is_empty() || board_default) {
            let mut preview = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme::alpha(theme::line(), 0.7))
                .bg(theme::alpha(theme::raised(), 0.4))
                .p(px(8.))
                .text_px(11.5)
                .text_color(theme::muted());
            if merge {
                preview = preview.child(div().text_color(theme::faint()).child(huntaway_a11y::text("The board's merge message first: which branch to merge into which, and that the task is merged.")));
            }
            if wired {
                preview = preview.child(
                    div()
                        .italic()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("The value wired into its prompt.")),
                );
            } else if let Some(s) = &sent {
                preview = preview.child(
                    div()
                        .when(own.is_empty(), |d| {
                            d.child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                                if merge {
                                    "The project's merge prompt:"
                                } else {
                                    "The project's start prompt:"
                                },
                            )))
                        })
                        .child(huntaway_a11y::text(s.clone())),
                );
            } else if board_default {
                preview = preview.child(div().italic().text_color(theme::faint()).child(
                    huntaway_a11y::text(if merge {
                        "The board's default merge prompt."
                    } else {
                        "The board's default start prompt."
                    }),
                ));
            }
            if merge {
                preview = preview.child(div().text_color(theme::faint()).child(
                    huntaway_a11y::text(if note_text.is_empty() {
                        "Then what to do if it can't merge, and to set the task to Done once it is."
                    } else {
                        "Then what to do if it can't merge, and how to say it's merged:"
                    }),
                ));
            }
            if !note_text.is_empty() {
                preview = preview.child(
                    div()
                        .when(placed, |d| {
                            d.child(
                                div().text_color(theme::faint()).child(huntaway_a11y::text(
                                    "What happens next, where it's wired:",
                                )),
                            )
                        })
                        .child(huntaway_a11y::text(note_text.clone()))
                        .a11y(Node::new(Role::Paragraph).attr("data-testid", "column-done-note")),
                );
            }
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(small_label("What the agent is sent"))
                    .child(preview)
                    .a11y(Node::new(Role::Generic).attr("data-testid", "column-prompt-preview"))
                    .into_any_element(),
            );
        }
        let tail = if merge {
            if !note_text.is_empty() {
                "Its done comes once the agent says the task is merged (with finish_work), and the line into Done moves it there."
            } else {
                "Its done comes once the task is merged: its agent sets it done. A line from its done into Done (directly, or after steps) has the workflow move it there instead, once the agent says it's merged."
            }
        } else if waits {
            if c.done_when == Some(WorkflowDoneWhen::Finish) {
                "Its done comes once the agent calls finish_work and ends its turn: a turn that ends without it, or with a question for you, leaves the task in Needs attention until the agent is done. Meanwhile the task stays in In progress rather than going to In review."
            } else {
                "Its done comes once the agent's turn ends: one that asks you something leaves the task in Needs attention until the agent is done. Meanwhile the task stays in In progress rather than going to In review: with nothing after done, it goes there then."
            }
        } else {
            "Its done comes as soon as a task moves here."
        };
        out.push(note(format!("{tail} A line into it moves the task here.")).into_any_element());
        out
    }

    fn agent_inspector(
        &mut self,
        n: &WorkflowNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let WorkflowNode::Agent(a) = n else {
            return vec![];
        };
        let id = a.id.clone();
        let mut out: Vec<AnyElement> = Vec::new();
        let name = self.text_field(
            &id,
            "name",
            &a.name,
            "",
            small_input(false),
            false,
            window,
            cx,
        );
        out.push(Field::new("Name").child(name).into_any_element());
        let owner = id.clone();
        out.push(
            Field::new("Output")
                .child(self.select_field(
                    format!("{id}:output"),
                    a.output.as_str(),
                    vec![
                        SelectOption::new("text", "Text: its last message"),
                        SelectOption::new(
                            "verdict",
                            "Verdict: pass, or the serious issues it found",
                        ),
                    ],
                    move |e, v| {
                        e.update(
                            &owner,
                            &[(
                                "output",
                                Some(json!(if v == "verdict" { "verdict" } else { "text" })),
                            )],
                        )
                    },
                    cx,
                ))
                .into_any_element(),
        );
        let tab = self.node_field(
            &id,
            "tab",
            a.tab.as_deref().unwrap_or(""),
            "No tab",
            small_input(false),
            false,
            |e, id, t| e.update(id, &[("tab", (!t.is_empty()).then(|| json!(t)))]),
            window,
            cx,
        );
        out.push(
            Field::new("Tab")
                .hint(huntaway_a11y::text(
                    "The task panel tab its output shows in. Steps can share one.",
                ))
                .child(tab)
                .into_any_element(),
        );
        // Who runs it: a config of the project's profile (or the task's), and its model and effort.
        let board = self.client.board().get();
        let mut configs = vec![SelectOption::new("", "The task's config")];
        for c in board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *self.project.host_id)
        {
            configs.push(SelectOption::new(c.id.clone(), c.name.clone()));
        }
        let owner = id.clone();
        let config = self.select_field(
            format!("{id}:config"),
            a.claude_config_id.as_deref().unwrap_or(""),
            configs,
            move |e, v| {
                e.update(
                    &owner,
                    &[("claude_config_id", (!v.is_empty()).then(|| json!(v)))],
                )
            },
            cx,
        );
        let model_placeholder = self
            .project
            .model
            .clone()
            .unwrap_or_else(|| "Default model".into());
        let model = self.node_field(
            &id,
            "model",
            a.model.as_deref().unwrap_or(""),
            &model_placeholder,
            small_input(false),
            false,
            |e, id, t| e.update(id, &[("model", (!t.is_empty()).then(|| json!(t)))]),
            window,
            cx,
        );
        let owner = id.clone();
        let effort = self.select_field(
            format!("{id}:effort"),
            a.effort.as_deref().unwrap_or(""),
            ["", "low", "medium", "high", "xhigh", "max"]
                .iter()
                .map(|e| SelectOption::new(*e, if e.is_empty() { "Default effort" } else { e }))
                .collect(),
            move |e, v| e.update(&owner, &[("effort", (!v.is_empty()).then(|| json!(v)))]),
            cx,
        );
        out.push(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(small_label("Agent"))
                .child(config)
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(model))
                        .child(div().w(px(130.)).child(effort)),
                )
                .into_any_element(),
        );
        let prompt = self.template_field(
            &id,
            "prompt",
            &a.prompt,
            "",
            text_area(12.5, 6),
            true,
            window,
            cx,
        );
        out.push(
            Field::new("Instructions")
                .hint(huntaway_a11y::styled(templates_hint("Blank is the review instructions for a verdict, or \"report on the work\" for text. Templates: ")))
                .child(self.wired(&id, "prompt", prompt, cx))
                .into_any_element(),
        );
        let (skills, off) = (
            a.skills.clone().unwrap_or_default(),
            a.disabled_mcp_servers.clone().unwrap_or_default(),
        );
        out.extend(self.step_tools(
            &id,
            a.claude_config_id.as_deref(),
            &skills,
            &off,
            window,
            cx,
        ));
        let owner = id.clone();
        out.push(self.toggle(
            format!("{id}:input_only"),
            a.input_only == Some(true),
            "Work only on what the steps before it wrote",
            move |e, v| e.update(&owner, &[("input_only", v.then(|| json!(true)))]),
            cx,
        ));
        let owner = id.clone();
        out.push(self.toggle(
            format!("{id}:keep"),
            a.keep_conversation == Some(true),
            "Keep its conversation from one run to the next",
            move |e, v| e.update(&owner, &[("keep_conversation", v.then(|| json!(true)))]),
            cx,
        ));
        out.push(
            note(format!(
                "It runs in a thread of its own on the task's worktree, with read-only tools, {}. It's given the output of the agent steps before it{}.",
                if a.keep_conversation == Some(true) {
                    "and each run goes on from the conversation it had the last time (a reviewer remembers what it found in the rounds before), while its agent, model and effort stay the same"
                } else {
                    "in a fresh conversation each run"
                },
                if a.input_only == Some(true) { ", and isn't told where the task's work is" } else { "" }
            ))
            .into_any_element(),
        );
        let _ = WorkflowOutput::Text;
        out
    }

    fn split_inspector(
        &mut self,
        n: &WorkflowNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let WorkflowNode::Split(s) = n else {
            return vec![];
        };
        let id = s.id.clone();
        let g = self.graph.clone();
        let target = |port: &str| {
            let to: Vec<String> = g
                .edges
                .iter()
                .filter(|e| e.input.is_none() && e.from == id && e.port == port)
                .map(|e| node(&g, &e.to).map_or("?".to_string(), node_title))
                .collect();
            if to.is_empty() {
                "Nothing connected".to_string()
            } else {
                to.join(", ")
            }
        };
        let total: f64 = s.weights.iter().sum();
        let mut paths = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(small_label("Paths"));
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, w) in s.weights.iter().enumerate() {
            let path = WORKFLOW_PATHS.get(i).copied().unwrap_or("");
            let letter = path.to_uppercase();
            let input = self.node_field(
                &id,
                &format!("weight{i}"),
                &super::steps::js_number(*w),
                "",
                number_input(Some(format!("Weight of path {letter}"))),
                false,
                move |e, id, t| {
                    let w = t
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .unwrap_or(0.)
                        .clamp(0., WORKFLOW_MAX_WEIGHT as f64);
                    if let Some(WorkflowNode::Split(s)) = node(&e.graph, id) {
                        let mut ws = s.weights.clone();
                        if i < ws.len() {
                            ws[i] = w;
                        }
                        e.update(id, &[("weights", Some(json!(ws)))]);
                    }
                },
                window,
                cx,
            );
            let owner = id.clone();
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_px(12.)
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .medium()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(letter.clone())),
                    )
                    .child(div().w(px(80.)).flex_none().child(input))
                    .child(
                        div()
                            .w(px(40.))
                            .flex_none()
                            .text_right()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!(
                                "{}%",
                                path_share(&s.weights, i)
                            ))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!("→ {}", target(path)))),
                    )
                    .when(s.weights.len() > 2, |d| {
                        d.child(
                            Button::new(SharedString::from(format!("{id}:remove-path-{i}")))
                                .small()
                                .ghost()
                                .title(format!("Remove path {letter}"))
                                .icon(Icon::Trash2, 12.)
                                .on_click(cx.listener(move |e, _, _, cx| {
                                    e.remove_split_path(&owner, i);
                                    e.inputs.retain(|k, _| !k.contains(':'));
                                    e.select(Sel::Node(owner.clone()));
                                    cx.notify();
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }
        paths = paths.children(rows);
        if s.weights.len() < WORKFLOW_PATHS.len() {
            let owner = id.clone();
            let mut ws = s.weights.clone();
            ws.push(50.);
            paths = paths.child(
                div().flex().child(
                    Button::new(SharedString::from(format!("{id}:add-path")))
                        .small()
                        .ghost()
                        .icon(Icon::Plus, 12.)
                        .label("Add a path")
                        .on_click(cx.listener(move |e, _, _, cx| {
                            e.update(&owner, &[("weights", Some(json!(ws)))]);
                            cx.notify();
                        })),
                ),
            );
        }
        if total <= 0. {
            paths = paths.child(
                div()
                    .text_px(11.5)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text("Give a path a weight above 0.")),
            );
        }
        let owner = id.clone();
        vec![
            paths
                .a11y(Node::new(Role::Generic).attr("data-testid", "split-paths"))
                .into_any_element(),
            self.toggle(format!("{id}:each_run"), s.each_run == Some(true), "Pick again each run", move |e, v| e.update(&owner, &[("each_run", v.then(|| json!(true)))]), cx),
            note(format!(
                "A run takes one of its paths at random, each as likely as its weight says (out of all of them), to compare two reviewers on the same kind of work, say. {} Its path value (and {{{{{id}.path}}}}) is the path it took: A, B…",
                if s.each_run == Some(true) {
                    "Each run picks again."
                } else {
                    "A task keeps the path it took the first time, so the same reviewer sees all of its rounds."
                }
            ))
            .into_any_element(),
        ]
    }

    fn value_inspector(
        &mut self,
        n: &WorkflowNode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = n.id().to_string();
        let inputs = workflow_data_inputs(n);
        let uses = self
            .graph
            .edges
            .iter()
            .filter(|e| e.input.is_some() && e.from == id)
            .count();
        let mut out: Vec<AnyElement> = Vec::new();
        let name = self.node_field(
            &id,
            "label",
            label_of(n).unwrap_or(""),
            &kind_title(n),
            small_input(false),
            false,
            |e, id, t| e.update(id, &[("label", (!t.is_empty()).then(|| json!(t)))]),
            window,
            cx,
        );
        out.push(
            Field::new("Name")
                .hint(huntaway_a11y::text(
                    "What the canvas and the wires from it call it.",
                ))
                .child(name)
                .into_any_element(),
        );
        match n {
            WorkflowNode::Text(t) => {
                let f = self.template_field(&id, "text", &t.text, "", text_area(12.5, 6), true, window, cx);
                out.push(Field::new("Text").hint(huntaway_a11y::styled(templates_hint("Templates: "))).child(f).into_any_element());
            }
            WorkflowNode::Task(_) => out.push(note("The task's title, description, key, branch, commit, pull request and labels, as values.").into_any_element()),
            WorkflowNode::ProjectPrompt(p) => {
                let owner = id.clone();
                out.push(
                    Field::new("Prompt")
                        .hint(huntaway_a11y::text("The project's own, from its Prompts settings, or the board's if it has none."))
                        .child(self.select_field(
                            format!("{id}:which"),
                            p.which.as_str(),
                            vec![
                                SelectOption::new("start", "Starting a task"),
                                SelectOption::new("review", "Reviewing its changes"),
                                SelectOption::new("merge", "Merging it"),
                            ],
                            move |e, v| e.update(&owner, &[("which", Some(json!(v)))]),
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            WorkflowNode::Compose(c) => {
                let mono = InputStyle {
                    font_family: theme::MONO.into(),
                    ..text_area(12., 6)
                };
                let f = self.template_field(&id, "template", &c.template, "", mono, true, window, cx);
                out.push(
                    Field::new("Template")
                        .hint(huntaway_a11y::styled(with_code(
                            &[
                                (false, "Each "),
                                (true, "{{name}}"),
                                (false, " without a dot is an input to wire a value into; unwired, it's the template's own value (such as "),
                                (true, "{{issues}}"),
                                (false, ") or left as it is. Templates: "),
                                (true, TEMPLATES),
                                (false, "."),
                            ],
                            theme::faint(),
                        )))
                        .child(f)
                        .into_any_element(),
                );
            }
            WorkflowNode::Join(j) => {
                let count = self.node_field(&id, "count", &j.count.to_string(), "", number_input(None), false, |e, id, t| {
                    e.update(id, &[("count", Some(json!(whole(&t, 1, 8))))])
                }, window, cx);
                out.push(Field::new("Inputs").child(div().w(px(96.)).child(count)).into_any_element());
                let sep = self.node_field(&id, "separator", &j.separator.replace('\n', "\\n"), "", small_input(true), false, |e, id, t| {
                    e.update(id, &[("separator", Some(json!(t.replace("\\n", "\n"))))])
                }, window, cx);
                out.push(Field::new("Between them").hint(huntaway_a11y::text("\\n is a new line. The inputs without text are left out.")).child(sep).into_any_element());
            }
            WorkflowNode::Switch(s) => out.extend(self.check_fields(
                &id,
                "Gives its yes input when",
                &[WorkflowCheck::HasPr, WorkflowCheck::TaskType, WorkflowCheck::Label],
                s.check,
                s.value.as_deref(),
                cx,
            )),
            _ => {}
        }
        if !inputs.is_empty() {
            let mut rows = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(small_label("Inputs"));
            for k in &inputs {
                let nothing = div()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("Nothing wired"))
                    .into_any_element();
                rows = rows.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(
                            div()
                                .w(px(56.))
                                .flex_none()
                                .mono()
                                .text_px(11.5)
                                .child(huntaway_a11y::text(data_label(k).to_string())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(self.wired(&id, k, nothing, cx)),
                        ),
                );
            }
            out.push(rows.into_any_element());
        }
        out.push(
            note(format!(
                "A value is read when the step it goes into runs: a step's output is from its run, or the workflow's last run on the task that ran it. {}",
                if uses > 0 {
                    format!("It goes into {uses} input{}.", if uses == 1 { "" } else { "s" })
                } else {
                    "Wire it into an input to use it.".into()
                }
            ))
            .into_any_element(),
        );
        let _ = is_data_node(n);
        out
    }
}
