//! Where things are on the editor's canvas (settings/workflows/geometry.ts), in the graph's own coordinates: a node's
//! size and rows, where its sockets are, the curves of the lines between them, and what a knife line crosses.

use huntaway_protocol::contracts::{WorkflowEdge, WorkflowGraph, WorkflowNode};
use huntaway_protocol::domain::workflow::{
    workflow_data_inputs, workflow_data_outputs, workflow_ports,
};

use super::graph::{node, pos};

pub const NODE_W: f32 = 180.;
const HEAD: f32 = 46.;
pub const PORT_H: f32 = 18.;
pub const IN_Y: f32 = 15.;
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 2.;

/// A node's outcomes on the canvas: a send's `sent` isn't one to connect (the run ends there).
pub fn ports_of(n: &WorkflowNode) -> Vec<&'static str> {
    if matches!(n, WorkflowNode::SendToTask(_)) {
        vec!["exhausted"]
    } else {
        workflow_ports(n).to_vec()
    }
}

pub fn outs_of(n: &WorkflowNode) -> &'static [&'static str] {
    workflow_data_outputs(n)
}

pub fn ins_of(n: &WorkflowNode) -> Vec<String> {
    workflow_data_inputs(n)
}

/// A node's height: its head, then its outcomes and values on the right, then its inputs on the left.
pub fn node_h(n: &WorkflowNode) -> f32 {
    HEAD + (ports_of(n).len() + outs_of(n).len() + ins_of(n).len()) as f32 * PORT_H + 6.
}

pub fn port_y(i: usize) -> f32 {
    HEAD + i as f32 * PORT_H + PORT_H / 2.
}

pub fn out_y(n: &WorkflowNode, k: &str) -> f32 {
    port_y(ports_of(n).len() + outs_of(n).iter().position(|o| *o == k).unwrap_or(0))
}

pub fn in_y(n: &WorkflowNode, k: &str) -> f32 {
    port_y(
        ports_of(n).len() + outs_of(n).len() + ins_of(n).iter().position(|i| i == k).unwrap_or(0),
    )
}

/// Where an outcome's socket is.
pub fn port_pos(n: &WorkflowNode, port: &str) -> (f32, f32) {
    let (x, y) = pos(n);
    let i = ports_of(n).iter().position(|p| *p == port).unwrap_or(0);
    (x + NODE_W, y + port_y(i))
}

/// Where a value's socket is.
pub fn out_pos(n: &WorkflowNode, k: &str) -> (f32, f32) {
    let (x, y) = pos(n);
    (x + NODE_W, y + out_y(n, k))
}

/// Where an edge's curve starts and ends.
pub fn edge_ends(g: &WorkflowGraph, e: &WorkflowEdge) -> Option<(f32, f32, f32, f32)> {
    let a = node(g, &e.from)?;
    let b = node(g, &e.to)?;
    let (x1, y1) = match &e.input {
        Some(_) => out_pos(a, &e.port),
        None => port_pos(a, &e.port),
    };
    let (bx, by) = pos(b);
    let y2 = by
        + match &e.input {
            Some(i) => in_y(b, i),
            None => IN_Y,
        };
    Some((x1, y1, bx, y2))
}

/// The canvas layer's size: the graph's extent, at least 1000 × 420.
pub fn extent(g: &WorkflowGraph) -> (f32, f32) {
    let w = g
        .nodes
        .iter()
        .map(|n| pos(n).0 + NODE_W + 80.)
        .fold(1000f32, f32::max);
    let h = g
        .nodes
        .iter()
        .map(|n| pos(n).1 + node_h(n) + 60.)
        .fold(420f32, f32::max);
    (w, h)
}

/// The curve's control points: `edgePath`'s `M x1 y1 C x1+dx y1, x2-dx y2, x2 y2`.
pub fn bend(x1: f32, x2: f32) -> f32 {
    40f32.max((x2 - x1).abs() / 2.)
}

/// Points along the curve, to tell whether a cut crosses it.
pub fn edge_points(x1: f32, y1: f32, x2: f32, y2: f32) -> Vec<(f32, f32)> {
    let dx = bend(x1, x2);
    let (ax, bx, cx, ex) = (x1, x1 + dx, x2 - dx, x2);
    (0..=24)
        .map(|i| {
            let t = i as f32 / 24.;
            let u = 1. - t;
            let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
            (
                w0 * ax + w1 * bx + w2 * cx + w3 * ex,
                (w0 + w1) * y1 + (w2 + w3) * y2,
            )
        })
        .collect()
}

fn crosses(a: (f32, f32), b: (f32, f32), c: (f32, f32), d: (f32, f32)) -> bool {
    let side = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    side(c, d, a) * side(c, d, b) < 0. && side(a, b, c) * side(a, b, d) < 0.
}

/// Whether a knife line drawn through `cut` crosses a curve through `curve`.
pub fn cut_crosses(cut: &[(f32, f32)], curve: &[(f32, f32)]) -> bool {
    cut.windows(2)
        .any(|c| curve.windows(2).any(|k| crosses(c[0], c[1], k[0], k[1])))
}

/// Where the canvas is looking: its offset on screen, and its zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub k: f32,
}

impl View {
    /// The view a graph opens at: its top left corner in it.
    pub fn of(g: &WorkflowGraph) -> Self {
        let out = |c: Vec<f32>| {
            let min = c.iter().copied().fold(f32::INFINITY, f32::min);
            if !c.is_empty() && min < 0. {
                20. - min
            } else {
                0.
            }
        };
        View {
            x: out(g.nodes.iter().map(|n| pos(n).0).collect()),
            y: out(g.nodes.iter().map(|n| pos(n).1).collect()),
            k: 1.,
        }
    }

    /// Zoomed to `k`, keeping the viewport's point (`px`, `py`) where it is.
    pub fn zoomed(self, k: f32, px: f32, py: f32) -> Self {
        let nk = k.clamp(MIN_ZOOM, MAX_ZOOM);
        View {
            k: nk,
            x: px - (px - self.x) * nk / self.k,
            y: py - (py - self.y) * nk / self.k,
        }
    }

    /// The whole graph in a viewport of `w` × `h`.
    pub fn fit(g: &WorkflowGraph, w: f32, h: f32) -> Self {
        if g.nodes.is_empty() {
            return View {
                x: 0.,
                y: 0.,
                k: 1.,
            };
        }
        let min_x = g
            .nodes
            .iter()
            .map(|n| pos(n).0)
            .fold(f32::INFINITY, f32::min);
        let min_y = g
            .nodes
            .iter()
            .map(|n| pos(n).1)
            .fold(f32::INFINITY, f32::min);
        let max_x = g
            .nodes
            .iter()
            .map(|n| pos(n).0 + NODE_W)
            .fold(f32::NEG_INFINITY, f32::max);
        let max_y = g
            .nodes
            .iter()
            .map(|n| pos(n).1 + node_h(n))
            .fold(f32::NEG_INFINITY, f32::max);
        let k = ((w - 60.) / (max_x - min_x))
            .min((h - 60.) / (max_y - min_y))
            .clamp(MIN_ZOOM, 1.);
        View {
            k,
            x: (w - (max_x - min_x) * k) / 2. - min_x * k,
            y: (h - (max_y - min_y) * k) / 2. - min_y * k,
        }
    }
}

/// Where a new node of height `h` goes: the first place in view (`area`, in the graph's coordinates) clear of the
/// others, or else below them all.
pub fn free_spot(g: &WorkflowGraph, h: f32, area: (f32, f32, f32, f32)) -> (f32, f32) {
    let (left, top, width, height) = area;
    let right = left + width - NODE_W - 20.;
    let bottom = top + height - h - 20.;
    let clear = |x: f32, y: f32| {
        g.nodes.iter().all(|n| {
            let (nx, ny) = pos(n);
            x + NODE_W + 20. <= nx
                || nx + NODE_W + 20. <= x
                || y + h + 20. <= ny
                || ny + node_h(n) + 20. <= y
        })
    };
    let mut y = ((top + 20.) / 10.).ceil() * 10.;
    while y <= bottom {
        let mut x = ((left + 20.) / 10.).ceil() * 10.;
        while x <= right {
            if clear(x, y) {
                return (x, y);
            }
            x += 40.;
        }
        y += 30.;
    }
    let below = g
        .nodes
        .iter()
        .map(|n| pos(n).1 + node_h(n))
        .fold(0f32, f32::max);
    (20., below + 30.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_crosses_a_curve_it_goes_through() {
        let curve = edge_points(0., 0., 200., 100.);
        assert!(cut_crosses(&[(100., -50.), (100., 150.)], &curve));
        assert!(!cut_crosses(&[(300., -50.), (300., 150.)], &curve));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let v = View {
            x: 10.,
            y: 20.,
            k: 1.,
        }
        .zoomed(2., 110., 120.);
        assert_eq!(
            v,
            View {
                x: -90.,
                y: -80.,
                k: 2.
            }
        );
        assert_eq!(
            View {
                x: 0.,
                y: 0.,
                k: 1.
            }
            .zoomed(9., 0., 0.)
            .k,
            MAX_ZOOM
        );
    }
}
