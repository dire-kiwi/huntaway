//! Lays steps out in columns along the way a run goes (`arrange` of apps/web/src/components/settings/workflows/graph.ts).

use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use super::shape::WIDTH;
use super::{Edge, Graph, Node};

const COLUMNS: [&str; 7] = ["backlog", "todo", "in_progress", "in_review", "ready_for_merge", "needs_attention", "done"];
const GAP: (f64, f64) = (90.0, 30.0);
const EDGE: f64 = 20.0;

fn rank(n: &Node) -> usize {
    match n.kind.as_str() {
        "trigger" => 0,
        "column" => COLUMNS.iter().position(|c| *c == n.said("status")).unwrap_or(COLUMNS.len()) + 1,
        _ => COLUMNS.len() + 2,
    }
}

fn by_start(a: &Node, b: &Node) -> Ordering {
    rank(a).cmp(&rank(b)).then(a.x.total_cmp(&b.x)).then(a.y.total_cmp(&b.y))
}

/// The steps by their number, and the lines between them.
struct Lines<'a> {
    nodes: &'a [Node],
    /// From, to, and which line it is.
    flow: Vec<(usize, usize, &'a Edge)>,
    wires: Vec<(usize, usize, &'a Edge)>,
}

impl<'a> Lines<'a> {
    fn of(g: &'a Graph) -> Self {
        let by_id: HashMap<&str, usize> = g.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
        let ends = |e: &'a Edge| Some((*by_id.get(e.from.as_str())?, *by_id.get(e.to.as_str())?, e)).filter(|(a, b, _)| a != b);
        let (wires, flow): (Vec<_>, Vec<_>) = g.edges.iter().filter_map(ends).partition(|(_, _, e)| e.input.is_some());
        let flow = flow.into_iter().filter(|(a, b, _)| !g.nodes[*a].is_value() && !g.nodes[*b].is_value()).collect();
        Self { nodes: &g.nodes, flow, wires }
    }

    /// Takes out the lines that go back to where a run has been.
    fn cut_loops(&mut self) {
        let into: HashSet<usize> = self.flow.iter().map(|(_, to, _)| *to).collect();
        let mut all: Vec<usize> = (0..self.nodes.len()).filter(|i| !self.nodes[*i].is_value()).collect();
        all.sort_by(|a, b| into.contains(a).cmp(&into.contains(b)).then_with(|| by_start(&self.nodes[*a], &self.nodes[*b])));
        let mut open: HashMap<usize, bool> = HashMap::new();
        let mut back = HashSet::new();
        for from in all {
            // Each on the way, with how many of its lines were gone along.
            let mut way: Vec<(usize, usize)> = Vec::new();
            if let Entry::Vacant(new) = open.entry(from) {
                new.insert(true);
                way.push((from, 0));
            }
            while let Some((id, done)) = way.last_mut() {
                let next = self.flow.iter().enumerate().filter(|(_, l)| l.0 == *id).nth(*done);
                *done += 1;
                match next {
                    None => {
                        open.insert(*id, false);
                        way.pop();
                    }
                    Some((k, (_, to, _))) => match open.get(to) {
                        Some(true) => _ = back.insert(k),
                        Some(false) => {}
                        None => {
                            open.insert(*to, true);
                            way.push((*to, 0));
                        }
                    },
                }
            }
        }
        let mut k = 0;
        self.flow.retain(|_| {
            k += 1;
            !back.contains(&(k - 1))
        });
    }

    /// The column of each: a step's is after all that come before it, a value's before all that use it.
    fn columns(&self) -> Vec<i64> {
        let mut col = vec![0i64; self.nodes.len()];
        // Without loops, each round settles at least one more.
        for _ in 0..self.nodes.len() {
            for (from, to, _) in &self.flow {
                col[*to] = col[*to].max(col[*from] + 1);
            }
        }
        let is_value = |i: usize| self.nodes[i].is_value();
        for _ in 0..self.nodes.len() {
            for i in (0..self.nodes.len()).filter(|i| is_value(*i)) {
                col[i] = self.wires.iter().filter(|(from, _, _)| *from == i).map(|(_, to, _)| col[*to] - 1).min().unwrap_or(0);
            }
        }
        col
    }
}

fn round_to_ten(y: f64) -> f64 {
    (y / 10.0 + 0.5).floor() * 10.0
}

struct Sweep<'a> {
    nodes: &'a [Node],
    ends: Vec<(usize, usize, &'a Edge)>,
    y: Vec<f64>,
}

impl Sweep<'_> {
    /// Where step `i` would be for its lines to be level.
    fn level(&self, i: usize, from_left: bool) -> Option<f64> {
        let at = |(from, to, e): &(usize, usize, &Edge)| {
            let off = self.nodes[*from].leaves_y(e) - self.nodes[*to].to_y(e);
            match from_left {
                true if *to == i => Some(self.y[*from] + off),
                false if *from == i => Some(self.y[*to] - off),
                _ => None,
            }
        };
        let ys: Vec<f64> = self.ends.iter().filter_map(at).collect();
        (!ys.is_empty()).then(|| ys.iter().sum::<f64>() / ys.len() as f64)
    }

    fn column(&mut self, col: &mut [usize], from_left: bool) {
        let wanted: HashMap<usize, f64> = col.iter().map(|i| (*i, self.level(*i, from_left).unwrap_or(self.y[*i]))).collect();
        col.sort_by(|a, b| wanted[a].total_cmp(&wanted[b]));
        let mut next = EDGE;
        for i in col {
            self.y[*i] = round_to_ten(wanted[i]).max(next);
            next = self.y[*i] + self.nodes[*i].height() + GAP.1;
        }
    }
}

impl Graph {
    /// The same steps, placed so that few lines cross.
    pub fn arrange(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let mut lines = Lines::of(self);
        lines.cut_loops();
        let col = lines.columns();
        let least = col.iter().min().copied().unwrap_or_default();
        let mut columns: Vec<Vec<usize>> = Vec::new();
        for (i, c) in col.iter().enumerate() {
            let c = (c - least) as usize;
            columns.resize_with(columns.len().max(c + 1), Vec::new);
            columns[c].push(i);
        }
        let ends = lines.flow.iter().chain(&lines.wires).copied().collect();
        let mut sweep = Sweep { nodes: &self.nodes, ends, y: vec![EDGE; self.nodes.len()] };
        for c in &mut columns {
            c.sort_by(|a, b| self.nodes[*a].y.total_cmp(&self.nodes[*b].y).then(self.nodes[*a].x.total_cmp(&self.nodes[*b].x)));
            let mut y = EDGE;
            for i in c {
                sweep.y[*i] = y;
                y += self.nodes[*i].height() + GAP.1;
            }
        }
        let mut filled: Vec<&mut Vec<usize>> = columns.iter_mut().filter(|c| !c.is_empty()).collect();
        let last = filled.len() - 1;
        for _ in 0..8 {
            filled[1..].iter_mut().for_each(|c| sweep.column(c, true));
            filled[..last].iter_mut().rev().for_each(|c| sweep.column(c, false));
        }
        filled[1..].iter_mut().for_each(|c| sweep.column(c, true));
        let y = sweep.y;
        let top = y.iter().copied().fold(f64::INFINITY, f64::min);
        for (i, n) in self.nodes.iter_mut().enumerate() {
            n.x = EDGE + (col[i] - least) as f64 * (WIDTH + GAP.0);
            n.y = y[i] - top + EDGE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::presets::{PRESETS, Source};
    use super::*;

    fn apart(g: &Graph) -> bool {
        let clear = |a: &Node, b: &Node| a.x + WIDTH <= b.x || b.x + WIDTH <= a.x || a.y + a.height() <= b.y || b.y + b.height() <= a.y;
        g.nodes.iter().enumerate().all(|(i, a)| g.nodes[i + 1..].iter().all(|b| clear(a, b)))
    }

    #[test]
    fn a_run_goes_from_left_to_right() {
        let p = Source { auto_review: true, auto_summary: true, ..Source::default() };
        for preset in &PRESETS {
            let mut g = (preset.graph)(&p);
            g.arrange();
            assert!(apart(&g), "{}", preset.name);
            for e in &g.edges {
                assert!(g.node(&e.from).unwrap().x < g.node(&e.to).unwrap().x, "{e:?} of {}", preset.name);
            }
            let was = g.clone();
            g.arrange();
            assert_eq!(g, was, "{} is arranged already", preset.name);
        }
    }

    #[test]
    fn a_way_back_doesnt_put_a_column_last() {
        let mut g = (PRESETS[1].graph)(&Source::default());
        g.connect("summary", "done", "work").unwrap();
        g.arrange();
        assert_eq!(g.node("work").unwrap().x, 20.0);
        assert!(apart(&g));
    }

    #[test]
    fn a_value_is_left_of_what_uses_it() {
        let mut g = (PRESETS[5].graph)(&Source::default());
        let area = super::super::edit::Area { left: 0.0, top: 0.0, width: 900.0, height: 400.0 };
        let text = g.add(&super::super::edit::VALUES[0], area);
        g.put(&text, "text", "start", "prompt").unwrap();
        g.arrange();
        assert_eq!((g.node(&text).unwrap().x, g.node("start").unwrap().x), (20.0, 290.0));
    }
}
