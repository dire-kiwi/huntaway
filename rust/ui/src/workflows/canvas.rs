//! The editor's canvas (settings/workflows/Canvas.tsx and CanvasNode.tsx): the graph's lines and nodes, panned and
//! zoomed by the view, with the zoom's controls. GPUI has no CSS transform over a subtree, so everything on it is laid
//! out in the graph's coordinates times the zoom, text sizes included; the lines, the dotted background and the
//! diamond sockets (which would be rotated squares) are painted.

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, ScrollDelta, ScrollEvent,
    SharedString, Styled, Window, canvas, div, point, prelude::*, px, size,
};
use huntaway_protocol::contracts::{WorkflowJoin, WorkflowNode};
use huntaway_protocol::domain::workflow::{is_data_node, workflow_wire};
use huntaway_widgets::controls::Button;
use huntaway_widgets::icon;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};

use super::editor::{CANVAS_H, Gesture, Sel, WorkflowEditor};
use super::geometry::{
    IN_Y, NODE_W, PORT_H, bend, edge_ends, edge_points, extent, in_y, ins_of, node_h, out_pos,
    out_y, outs_of, port_pos, port_y, ports_of,
};
use super::graph::{join_of, node, pos};
use super::layout::arrange;
use super::text::{data_label, kind_style, node_text, node_title, own_text, port_label, port_name};
use huntaway_a11y::{A11yExt as _, Node, Role};

/// A painted curve: from, to (window coordinates), colour, width, dashes.
struct Curve {
    a: (f32, f32),
    b: (f32, f32),
    color: Hsla,
    width: f32,
    dash: Option<[f32; 2]>,
}

/// A painted diamond socket: its centre, half-diagonal, border width and whether it's filled.
struct Diamond {
    c: (f32, f32),
    r: f32,
    border: f32,
    on: bool,
}

/// An icon of `size` at zoom `k`: drawn at its own size and scaled on the GPU (as Chromium scales a transformed
/// subtree), where an icon rasterized at the small size fills its strokes in; laid out at the zoomed size.
fn zoomed_icon(glyph: huntaway_widgets::Icon, size: f32, k: f32, color: Hsla) -> gpui::Div {
    let off = (size * k - size) / 2.;
    div().relative().flex_none().size(px(size * k)).child(
        icon(glyph, size, color)
            .absolute()
            .left(px(off))
            .top(px(off))
            .with_transformation(gpui::Transformation::scale(size_of(k))),
    )
}

fn size_of(k: f32) -> gpui::Size<f32> {
    gpui::Size {
        width: k,
        height: k,
    }
}

/// The box round `pts`: min x, min y, max x, max y.
fn bounds_of(pts: &[(f32, f32)]) -> [f32; 4] {
    pts.iter().fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |[a, b, c, d], (x, y)| [a.min(*x), b.min(*y), c.max(*x), d.max(*y)],
    )
}

fn amber_text() -> Hsla {
    theme::alpha(tw::amber_200(), 0.8)
}

fn paint_curve(c: &Curve, window: &mut Window) {
    let dx = bend(c.a.0, c.b.0);
    let mut b = PathBuilder::stroke(px(c.width));
    if let Some([on, off]) = c.dash {
        b = b.dash_array(&[px(on), px(off)]);
    }
    b.move_to(point(px(c.a.0), px(c.a.1)));
    b.cubic_bezier_to(
        point(px(c.b.0), px(c.b.1)),
        point(px(c.a.0 + dx), px(c.a.1)),
        point(px(c.b.0 - dx), px(c.b.1)),
    );
    if let Ok(path) = b.build() {
        window.paint_path(path, c.color);
    }
}

fn paint_diamond(d: &Diamond, window: &mut Window) {
    let (x, y) = d.c;
    let poly = |r: f32| {
        let mut p = PathBuilder::fill();
        p.move_to(point(px(x), px(y - r)));
        p.line_to(point(px(x + r), px(y)));
        p.line_to(point(px(x), px(y + r)));
        p.line_to(point(px(x - r), px(y)));
        p.close();
        p.build().ok()
    };
    let border: Hsla = if d.on {
        tw::amber_400().into()
    } else {
        theme::alpha(tw::amber_400(), 0.7)
    };
    if let Some(p) = poly(d.r) {
        window.paint_path(p, border);
    }
    let inner: Hsla = if d.on {
        tw::amber_400().into()
    } else {
        theme::raised().into()
    };
    // The border is `border` wide across the square's sides: √2 times that along the diagonal.
    if let Some(p) = poly((d.r - d.border * std::f32::consts::SQRT_2).max(0.)) {
        window.paint_path(p, inner);
    }
}

impl WorkflowEditor {
    /// The canvas: its dotted background and lines, its nodes, and the zoom's controls.
    pub(super) fn canvas_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scrolled = self.canvas_scroll.offset();
        if scrolled != gpui::Point::default() {
            self.view.x += f32::from(scrolled.x);
            self.view.y += f32::from(scrolled.y);
            self.canvas_scroll.set_offset(gpui::Point::default());
        }
        let v = self.view;
        let k = v.k;
        let cell = self.viewport.clone();
        // Window coordinates are the canvas's origin plus these; the paint closures add the origin.
        let at = move |x: f32, y: f32| (v.x + x * k, v.y + y * k);
        let g = &self.graph;

        let mut curves: Vec<Curve> = Vec::new();
        // Each line's `data-edge` and the box round its curve (in the viewport's pixels): the mirror's node of it.
        let mut edge_boxes: Vec<(String, [f32; 4])> = Vec::new();
        for (i, e) in g.edges.iter().enumerate() {
            let Some((x1, y1, x2, y2)) = edge_ends(g, e) else {
                continue;
            };
            let data = e.input.is_some();
            let pts: Vec<(f32, f32)> = edge_points(x1, y1, x2, y2)
                .into_iter()
                .map(|(x, y)| at(x, y))
                .collect();
            edge_boxes.push((
                match &e.input {
                    Some(input) => format!("{}.{}->{}.{input}", e.from, e.port, e.to),
                    None => format!("{}.{}->{}", e.from, e.port, e.to),
                },
                bounds_of(&pts),
            ));
            let on = self.sel == Sel::Edge(i);
            curves.push(Curve {
                a: at(x1, y1),
                b: at(x2, y2),
                color: if on {
                    theme::accent().into()
                } else if data {
                    theme::alpha(tw::amber_400(), 0.7)
                } else {
                    theme::line_strong().into()
                },
                width: (if on {
                    2.5
                } else if data {
                    1.5
                } else {
                    1.75
                }) * k,
                dash: None,
            });
        }
        let mut cut: Option<Vec<(f32, f32)>> = None;
        match &self.gesture {
            Some(Gesture::Link {
                from,
                port,
                data,
                x,
                y,
            }) => {
                if let Some(f) = node(g, from) {
                    let (x1, y1) = if *data {
                        out_pos(f, port)
                    } else {
                        port_pos(f, port)
                    };
                    curves.push(Curve {
                        a: at(x1, y1),
                        b: at(*x, *y),
                        color: if *data {
                            tw::amber_400().into()
                        } else {
                            theme::accent().into()
                        },
                        width: 1.75 * k,
                        dash: Some([4. * k, 3. * k]),
                    });
                }
            }
            Some(Gesture::Cut { pts }) => {
                cut = Some(pts.iter().map(|(x, y)| at(*x, *y)).collect());
            }
            _ => {}
        }

        let mut diamonds: Vec<Diamond> = Vec::new();
        let mut nodes: Vec<AnyElement> = Vec::new();
        for n in &g.nodes {
            let (x, y) = pos(n);
            for o in outs_of(n) {
                let linked = g
                    .edges
                    .iter()
                    .any(|e| e.input.is_some() && e.from == n.id() && e.port == *o);
                diamonds.push(Diamond {
                    c: at(x + NODE_W, y + out_y(n, o)),
                    r: 5. * std::f32::consts::SQRT_2 * k,
                    border: k,
                    on: linked,
                });
            }
            for i in ins_of(n) {
                diamonds.push(Diamond {
                    c: at(x, y + in_y(n, &i)),
                    r: 5. * std::f32::consts::SQRT_2 * k,
                    border: k,
                    on: workflow_wire(&g.edges, n.id(), &i).is_some(),
                });
            }
            nodes.push(self.node_view(n, cx));
        }

        let me = cx.entity().downgrade();
        let (ext_w, ext_h) = extent(g);
        let _ = (ext_w, ext_h);
        // React's `translate(x, y) scale(k)` on the canvas's inner box.
        let transform = format!(
            "transform: translate({}px, {}px) scale({}); transform-origin: 0 0",
            v.x, v.y, k
        );
        let cut_box = cut.as_ref().filter(|p| p.len() > 1).map(|p| bounds_of(p));
        let background = canvas(
            move |b: Bounds<Pixels>, window, _| {
                cell.set(Some(b));
                if huntaway_a11y::enabled() {
                    let o = b.origin;
                    // At least a pixel across, as a straight line's box is none.
                    let rect = |r: [f32; 4]| {
                        let (w, h) = ((r[2] - r[0]).max(1.), (r[3] - r[1]).max(1.));
                        let (cx_, cy_) = ((r[0] + r[2]) / 2., (r[1] + r[3]) / 2.);
                        Bounds::new(
                            point(o.x + px(cx_ - w / 2.), o.y + px(cy_ - h / 2.)),
                            size(px(w), px(h)),
                        )
                    };
                    huntaway_a11y::leaf(
                        Node::new(Role::Generic)
                            .key("workflow-canvas")
                            .attr("data-testid", "workflow-canvas")
                            .attr("style", transform.clone()),
                        b,
                        window,
                    );
                    for (edge, r) in &edge_boxes {
                        huntaway_a11y::leaf(
                            Node::new(Role::Generic)
                                .key(format!("edge:{edge}"))
                                .attr("data-edge", edge.clone()),
                            rect(*r),
                            window,
                        );
                    }
                    if let Some(r) = cut_box {
                        huntaway_a11y::leaf(
                            Node::new(Role::Generic)
                                .key("workflow-cut")
                                .attr("data-testid", "workflow-cut"),
                            rect(r),
                            window,
                        );
                    }
                }
                b
            },
            move |_, b, window, _| {
                let o = (f32::from(b.origin.x), f32::from(b.origin.y));
                // `radial-gradient(circle, rgba(255,255,255,0.06) 1px, transparent 1px)` at `20k` a tile, from the view's
                // offset.
                let tile = 20. * k;
                let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                let dot: Hsla = theme::white(0.06);
                let mut ty = v.y.rem_euclid(tile) - tile;
                while ty < h {
                    let mut tx = v.x.rem_euclid(tile) - tile;
                    while tx < w {
                        let (cx_, cy_) = (o.0 + tx + tile / 2., o.1 + ty + tile / 2.);
                        window.paint_quad(
                            gpui::fill(
                                Bounds::new(
                                    point(px(cx_ - 1.), px(cy_ - 1.)),
                                    size(px(2.), px(2.)),
                                ),
                                dot,
                            )
                            .corner_radii(px(1.)),
                        );
                        tx += tile;
                    }
                    ty += tile;
                }
                for c in &curves {
                    paint_curve(
                        &Curve {
                            a: (c.a.0 + o.0, c.a.1 + o.1),
                            b: (c.b.0 + o.0, c.b.1 + o.1),
                            color: c.color,
                            width: c.width,
                            dash: c.dash,
                        },
                        window,
                    );
                }
                if let Some(pts) = &cut
                    && pts.len() > 1
                {
                    let mut p = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                    p.move_to(point(px(pts[0].0 + o.0), px(pts[0].1 + o.1)));
                    for q in &pts[1..] {
                        p.line_to(point(px(q.0 + o.0), px(q.1 + o.1)));
                    }
                    if let Ok(path) = p.build() {
                        window.paint_path(path, tw::red_400());
                    }
                }
                // While a gesture goes on, the pointer's moves and its release anywhere in the window are its. Listened
                // for in every frame: a press and its release can both come before the frame the press starts.
                let moved = me.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |ed, cx| ed.gesture_move(e.position, cx));
                    }
                });
                let up = me.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = up.update(cx, |ed, cx| ed.gesture_up(e.position, cx));
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let sockets = canvas(
            |b: Bounds<Pixels>, _, _| b,
            move |_, b, window, _| {
                let o = (f32::from(b.origin.x), f32::from(b.origin.y));
                for d in &diamonds {
                    paint_diamond(
                        &Diamond {
                            c: (d.c.0 + o.0, d.c.1 + o.1),
                            r: d.r,
                            border: d.border,
                            on: d.on,
                        },
                        window,
                    );
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let zoom = (k * 100.).round() as i64;
        let controls = div()
            .absolute()
            .right(px(8.))
            .bottom(px(8.))
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::alpha(theme::panel(), 0.9))
            .p(px(2.))
            .text_px(11.5)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("workflow-zoom-out")
                    .small()
                    .ghost()
                    .title("Zoom out")
                    .label("−")
                    .on_click(cx.listener(|e, _, _, cx| {
                        let k = e.view.k / 1.25;
                        e.zoom_to(k, None);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("workflow-zoom")
                    .w(px(44.))
                    .text_center()
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
                    .cursor_pointer()
                    .tooltip(huntaway_widgets::tooltip::text("Back to 100%"))
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.zoom_to(1., None);
                        cx.notify();
                    }))
                    .child(format!("{zoom}%"))
                    .a11y(
                        Node::new(Role::Button)
                            .text(format!("{zoom}%"))
                            .title("Back to 100%")
                            .attr("data-testid", "workflow-zoom"),
                    ),
            )
            .child(
                Button::new("workflow-zoom-in")
                    .small()
                    .ghost()
                    .title("Zoom in")
                    .label("+")
                    .on_click(cx.listener(|e, _, _, cx| {
                        let k = e.view.k * 1.25;
                        e.zoom_to(k, None);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("workflow-fit")
                    .small()
                    .ghost()
                    .title("Fit the whole workflow in view")
                    .label("Fit")
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.fit();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("workflow-arrange")
                    .small()
                    .ghost()
                    .title(
                        "Lay the nodes out in columns along the way a run goes, so few wires cross",
                    )
                    .label("Arrange")
                    .on_click(cx.listener(|e, _, _, cx| {
                        e.graph = arrange(&e.graph);
                        e.fit();
                        cx.notify();
                    })),
            );

        let cursor_pan = matches!(self.gesture, Some(Gesture::Pan { .. }));
        let cursor_cut = matches!(self.gesture, Some(Gesture::Cut { .. }));
        div()
            .id("workflow-viewport")
            .track_focus(&self.focus)
            .relative()
            .h(px(CANVAS_H))
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .map(|d| {
                if cursor_pan {
                    d.cursor_grabbing()
                } else if cursor_cut {
                    d.cursor_crosshair()
                } else {
                    d.cursor_default()
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|e, ev: &MouseDownEvent, window, cx| {
                    window.focus(&e.focus, cx);
                    let (x, y) = e.at(ev.position);
                    if let Some(i) = e.edge_at(x, y) {
                        e.select(Sel::Edge(i));
                    } else {
                        e.select(Sel::None);
                        e.gesture = Some(Gesture::Pan {
                            sx: f32::from(ev.position.x),
                            sy: f32::from(ev.position.y),
                            ox: e.view.x,
                            oy: e.view.y,
                        });
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|e, ev: &MouseDownEvent, _, cx| {
                    e.gesture = Some(Gesture::Pan {
                        sx: f32::from(ev.position.x),
                        sy: f32::from(ev.position.y),
                        ox: e.view.x,
                        oy: e.view.y,
                    });
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|e, ev: &MouseDownEvent, _, cx| {
                    // Right-drag cuts wires (Blender's knife), over nodes as well.
                    let p = e.at(ev.position);
                    e.gesture = Some(Gesture::Cut { pts: vec![p] });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|e, ev: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let Some(b) = e.viewport.get() else { return };
                // The DOM's wheel: positive deltaY scrolls down, and zooms out.
                let step = match ev.delta {
                    ScrollDelta::Pixels(p) => -f32::from(p.y),
                    ScrollDelta::Lines(l) => -l.y * 16.,
                };
                let at = (
                    f32::from(ev.position.x - b.origin.x),
                    f32::from(ev.position.y - b.origin.y),
                );
                let k = e.view.k * (-step * 0.0015).exp();
                e.zoom_to(k, Some(at));
                cx.notify();
            }))
            .child(background)
            .children(nodes)
            .child(sockets)
            .child(controls)
            .a11y(
                Node::new(Role::Generic)
                    .attr("data-testid", "workflow-viewport")
                    .scroll_handle(&self.canvas_scroll),
            )
            .into_any_element()
    }

    /// A node on the canvas (`CanvasNode`): its title, its outcomes and values on the right, its inputs on the left.
    fn node_view(&self, n: &WorkflowNode, cx: &mut Context<Self>) -> AnyElement {
        let k = self.view.k;
        let (x, y) = pos(n);
        let g = &self.graph;
        let (glyph, tone) = kind_style(n.kind());
        let on = self.sel == Sel::Node(n.id().to_string());
        let id = n.id().to_string();
        let text = node_text(n, Some(g));
        let s = |v: f32| px(v * k);

        // GPUI paints a box's border over its children, Chromium under them: the border is a box of its own, under
        // the node's content (`el`, in the node's padding box), which the sockets reach out of.
        let border = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(s(6.))
            .border(s(1.))
            .border_color(if on {
                theme::accent()
            } else {
                theme::line_strong()
            });
        let outer = div()
            .id(SharedString::from(format!("node-{id}")))
            .absolute()
            .left(px(self.view.x + x * k))
            .top(px(self.view.y + y * k))
            .w(s(NODE_W))
            .h(s(node_h(n)))
            .rounded(s(6.))
            .bg(theme::panel())
            .when(on, |d| {
                d.shadow(vec![theme::ring(
                    theme::alpha(theme::accent(), 0.2),
                    2. * k,
                )])
            })
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, {
                let id = id.clone();
                cx.listener(move |e, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&e.focus, cx);
                    e.select(Sel::Node(id.clone()));
                    let (px_, py_) = e.at(ev.position);
                    if let Some(n) = node(&e.graph, &id) {
                        let (nx, ny) = pos(n);
                        e.gesture = Some(Gesture::Move {
                            id: id.clone(),
                            dx: px_ - nx,
                            dy: py_ - ny,
                        });
                    }
                    cx.notify();
                })
            });
        let mut el = div()
            .absolute()
            .left(s(1.))
            .top(s(1.))
            .w(s(NODE_W - 2.))
            .h(s(node_h(n) - 2.));
        if !matches!(n, WorkflowNode::Trigger(_)) && !is_data_node(n) {
            el = el.child(
                div()
                    .absolute()
                    .left(s(-6.))
                    .top(s(IN_Y - 6.))
                    .size(s(12.))
                    .rounded_full()
                    .border(s(1.))
                    .border_color(theme::line_strong())
                    .bg(theme::raised()),
            );
        }
        el = el.child(
            div()
                .flex()
                .flex_col()
                .gap(s(2.))
                .px(s(10.))
                .pt(s(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(s(6.))
                        .text_px(12.5 * k)
                        .medium()
                        .text_color(tone)
                        .child(zoomed_icon(glyph, 12., k, tone))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(node_title(n))),
                        )
                        .when(join_of(n) == Some(WorkflowJoin::All), |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .flex_none()
                                    .text_px(10.5 * k)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text("all inputs")),
                            )
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_px(11. * k)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(text)),
                ),
        );
        for (i, p) in ports_of(n).into_iter().enumerate() {
            let linked = g.edges.iter().any(|e| e.from == n.id() && e.port == p);
            let (from, port) = (id.clone(), p.to_string());
            el = el.child(
                div()
                    .absolute()
                    .right_0()
                    .top(s(port_y(i) - PORT_H / 2.))
                    .h(s(PORT_H))
                    .flex()
                    .items_center()
                    .gap(s(6.))
                    .text_px(11. * k)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(port_label(Some(n), p)))
                    .child(
                        div()
                            .id(SharedString::from(format!("port-{id}-{p}")))
                            .flex_none()
                            .mr(s(-6.))
                            .size(s(12.))
                            .rounded_full()
                            .border(s(1.))
                            .cursor_crosshair()
                            .map(|d| {
                                if linked {
                                    d.border_color(theme::accent()).bg(theme::accent())
                                } else {
                                    d.border_color(theme::line_strong())
                                        .bg(theme::raised())
                                        .hover(|s| s.border_color(theme::accent()))
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let (x, y) = e.at(ev.position);
                                    e.gesture = Some(Gesture::Link {
                                        from: from.clone(),
                                        port: port.clone(),
                                        data: false,
                                        x,
                                        y,
                                    });
                                    cx.notify();
                                }),
                            )
                            .a11y(
                                Node::new(Role::Button)
                                    .name(format!("Connect {}: {}", node_title(n), port_name(p)))
                                    .attr("data-port", format!("{id}.{p}")),
                            ),
                    ),
            );
        }
        for o in outs_of(n) {
            let (from, port) = (id.clone(), o.to_string());
            el = el.child(
                div()
                    .absolute()
                    .right_0()
                    .top(s(out_y(n, o) - PORT_H / 2.))
                    .h(s(PORT_H))
                    .flex()
                    .items_center()
                    .gap(s(6.))
                    .text_px(11. * k)
                    .text_color(amber_text())
                    .child(huntaway_a11y::text(data_label(o).to_string()))
                    .child(
                        div()
                            .id(SharedString::from(format!("out-{id}-{o}")))
                            .flex_none()
                            .mr(s(-6.))
                            .size(s(10.))
                            .cursor_crosshair()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let (x, y) = e.at(ev.position);
                                    e.gesture = Some(Gesture::Link {
                                        from: from.clone(),
                                        port: port.clone(),
                                        data: true,
                                        x,
                                        y,
                                    });
                                    cx.notify();
                                }),
                            )
                            .a11y(
                                Node::new(Role::Button)
                                    .name(format!("Wire {}: {}", node_title(n), data_label(o)))
                                    .attr("data-output", format!("{id}.{o}")),
                            ),
                    ),
            );
        }
        for i in ins_of(n) {
            let w = workflow_wire(&g.edges, n.id(), &i);
            let what = match w {
                Some(w) => format!(
                    "← {} · {}",
                    node(g, &w.from).map_or_else(|| node_title(n), node_title),
                    data_label(&w.port)
                ),
                None => own_text(n, &i),
            };
            el = el.child(
                div()
                    .absolute()
                    .left_0()
                    .w_full()
                    .top(s(in_y(n, &i) - PORT_H / 2.))
                    .h(s(PORT_H))
                    .flex()
                    .items_center()
                    .gap(s(6.))
                    .pr(s(8.))
                    .text_px(11. * k)
                    .text_color(amber_text())
                    .child(div().flex_none().ml(s(-6.)).size(s(10.)))
                    .child(
                        div()
                            .flex_none()
                            .child(huntaway_a11y::text(data_label(&i).to_string())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(what)),
                    )
                    .a11y(Node::new(Role::Generic).attr("data-input", format!("{id}.{i}"))),
            );
        }
        outer
            .child(border)
            .child(el)
            .a11y(
                Node::new(Role::Generic)
                    .key(format!("node:{id}"))
                    .attr("data-node", id.clone()),
            )
            .into_any_element()
    }
}
