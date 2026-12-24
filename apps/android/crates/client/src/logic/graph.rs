//! Where the graph view puts each task, and the lines between them (apps/web/src/components/board/GraphView.tsx).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::relations::below_id;
use crate::Board;
use crate::model::Task;

pub const NODE: (f32, f32) = (232.0, 66.0);
const GAP: (f32, f32) = (72.0, 14.0);
/// Between tasks that nothing links.
const APART: f32 = 40.0;

/// Why two tasks are linked. Of several between the same two, the first of these is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Link {
    Depends,
    Merges,
    Stacked,
    Created,
}

impl Link {
    /// As the legend has them.
    pub const ALL: [Self; 4] = [Self::Created, Self::Depends, Self::Merges, Self::Stacked];

    pub fn legend(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Depends => "waits for (merged first)",
            Self::Merges => "merges into",
            Self::Stacked => "lands after (or stacked on, on GitHub)",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub task: Arc<Task>,
    /// It isn't among those shown, and is here for what links to it.
    pub ghost: bool,
    pub x: f32,
    pub y: f32,
}

/// Around those one prompt was given to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub tasks: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    /// By the places in `nodes` of the task it leaves and the one it goes to.
    pub edges: Vec<(usize, usize, Link)>,
    pub frames: Vec<Frame>,
    pub size: (f32, f32),
    /// Those shown that nothing links.
    pub alone: Vec<Arc<Task>>,
}

type Id = (String, String);

fn id(t: &Task) -> Id {
    (t.host_id.clone(), t.id.clone())
}

struct Links {
    /// In the order they came: those shown, then those they link to.
    tasks: Vec<(Arc<Task>, bool)>,
    at: HashMap<Id, usize>,
    all: BTreeMap<(usize, usize), Link>,
}

impl Links {
    /// The place of `t`'s neighbour `other`, which comes in as a ghost.
    fn place(&mut self, board: &Board, t: &Task, other: &str) -> Option<usize> {
        let key = (t.host_id.clone(), other.to_owned());
        if let Some(at) = self.at.get(&key) {
            return Some(*at);
        }
        self.tasks.push((board.tasks.get(&key)?.clone(), true));
        self.at.insert(key, self.tasks.len() - 1);
        Some(self.tasks.len() - 1)
    }

    fn link(&mut self, from: usize, to: usize, kind: Link) {
        let had = self.all.entry((from, to)).or_insert(kind);
        *had = kind.min(*had);
    }

    fn of(board: &Board, shown: &[Arc<Task>]) -> Self {
        let tasks: Vec<_> = shown.iter().map(|t| (t.clone(), false)).collect();
        let at = shown.iter().enumerate().map(|(i, t)| (id(t), i)).collect();
        let mut links = Self { tasks, at, all: BTreeMap::new() };
        for (i, t) in shown.iter().enumerate() {
            if let Some(by) = t.created_by.as_ref().and_then(|by| links.place(board, t, by)) {
                links.link(by, i, Link::Created);
            }
            for on in &t.depends_on {
                if let Some(on) = links.place(board, t, on) {
                    links.link(on, i, Link::Depends);
                }
            }
            if let Some(into) = t.merges_into.as_ref().and_then(|into| links.place(board, t, into)) {
                links.link(i, into, Link::Merges);
            }
            if let Some(below) = below_id(t).and_then(|below| links.place(board, t, below)) {
                links.link(below, i, Link::Stacked);
            }
        }
        links.drop_shortcuts();
        links
    }

    /// Leaves out a link where others go the same way through a task between.
    fn drop_shortcuts(&mut self) {
        let mut out: HashMap<usize, Vec<usize>> = HashMap::new();
        for (from, to) in self.all.keys() {
            out.entry(*from).or_default().push(*to);
        }
        let next = |n: usize| out.get(&n).map_or(&[][..], Vec::as_slice);
        let round = |from: usize, to: usize| {
            let mut seen = HashSet::new();
            let mut left: Vec<usize> = next(from).iter().copied().filter(|n| *n != to).collect();
            while let Some(n) = left.pop() {
                if n == to {
                    return true;
                }
                if seen.insert(n) {
                    left.extend(next(n));
                }
            }
            false
        };
        let short: Vec<_> = self.all.keys().copied().filter(|(from, to)| round(*from, *to)).collect();
        for link in short {
            self.all.remove(&link);
        }
    }
}

/// How many links lead to `n` at the most, one after another. A ring counts from where it was entered.
fn depth(n: usize, into: &HashMap<usize, Vec<usize>>, known: &mut HashMap<usize, usize>, on_the_way: &mut HashSet<usize>) -> usize {
    if let Some(d) = known.get(&n) {
        return *d;
    }
    if !on_the_way.insert(n) {
        return 0;
    }
    let from = into.get(&n).map_or(&[][..], Vec::as_slice);
    let d = from.iter().map(|f| depth(*f, into, known, on_the_way) + 1).max().unwrap_or(0);
    known.insert(n, d);
    d
}

impl Graph {
    pub fn new(board: &Board, shown: &[Arc<Task>]) -> Self {
        let links = Links::of(board, shown);
        let tasks = &links.tasks;
        let mut fanouts: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
        for (i, (t, _)) in tasks.iter().enumerate() {
            if let Some(f) = &t.fanout_id {
                fanouts.entry((&t.host_id, f)).or_default().push(i);
            }
        }
        fanouts.retain(|_, ids| ids.len() > 1);

        let mut near: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut into: HashMap<usize, Vec<usize>> = HashMap::new();
        for (from, to) in links.all.keys() {
            near.entry(*from).or_default().push(*to);
            near.entry(*to).or_default().push(*from);
            into.entry(*to).or_default().push(*from);
        }
        for ids in fanouts.values() {
            for pair in ids.windows(2) {
                near.entry(pair[0]).or_default().push(pair[1]);
                near.entry(pair[1]).or_default().push(pair[0]);
            }
        }
        let mut layer = HashMap::new();
        for n in 0..tasks.len() {
            depth(n, &into, &mut layer, &mut HashSet::new());
        }

        let mut groups = groups(tasks.len(), &near);
        let newest = |ids: &Vec<usize>| ids.iter().map(|i| tasks[*i].0.created_at.clone()).max();
        groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| newest(b).cmp(&newest(a))));

        let mut graph = Self::default();
        let mut place: HashMap<usize, usize> = HashMap::new();
        let mut top = 0.0_f32;
        for ids in groups {
            let y = rows(tasks, &ids, &layer, &into);
            let mut height = 0.0_f32;
            for i in ids {
                let x = layer[&i] as f32 * (NODE.0 + GAP.0);
                graph.size.0 = graph.size.0.max(x + NODE.0);
                height = height.max(y[&i] + NODE.1);
                place.insert(i, graph.nodes.len());
                graph.nodes.push(Node { task: tasks[i].0.clone(), ghost: tasks[i].1, x, y: top + y[&i] });
            }
            graph.size.1 = top + height;
            top += height + APART;
        }
        graph.edges = links.all.iter().filter_map(|((from, to), kind)| Some((*place.get(from)?, *place.get(to)?, *kind))).collect();
        for ids in fanouts.values() {
            let nodes = || ids.iter().map(|i| &graph.nodes[place[i]]);
            let (x0, y0) = nodes().fold((f32::MAX, f32::MAX), |(x, y), n| (x.min(n.x), y.min(n.y)));
            let (x1, y1) = nodes().fold((0.0_f32, 0.0_f32), |(x, y), n| (x.max(n.x), y.max(n.y)));
            graph.frames.push(Frame { x: x0 - 8.0, y: y0 - 18.0, w: x1 - x0 + NODE.0 + 16.0, h: y1 - y0 + NODE.1 + 26.0, tasks: ids.len() });
        }
        graph.alone = shown.iter().enumerate().filter(|(i, _)| !near.contains_key(i)).map(|(_, t)| t.clone()).collect();
        graph
    }
}

/// The tasks that hang together, those on their own left out.
fn groups(tasks: usize, near: &HashMap<usize, Vec<usize>>) -> Vec<Vec<usize>> {
    let mut seen = HashSet::new();
    let mut groups = Vec::new();
    for start in (0..tasks).filter(|n| near.contains_key(n)) {
        let (mut group, mut left) = (Vec::new(), vec![start]);
        while let Some(n) = left.pop() {
            if seen.insert(n) {
                group.push(n);
                left.extend(&near[&n]);
            }
        }
        if !group.is_empty() {
            group.sort_unstable();
            groups.push(group);
        }
    }
    groups
}

/// How far down each task of a group stands: beside what links to it, below the one before it, those of one prompt together.
fn rows(tasks: &[(Arc<Task>, bool)], ids: &[usize], layer: &HashMap<usize, usize>, into: &HashMap<usize, Vec<usize>>) -> HashMap<usize, f32> {
    let mut y: HashMap<usize, f32> = HashMap::new();
    let deepest = ids.iter().map(|i| layer[i]).max().unwrap_or(0);
    let prompt = |i: usize| tasks[i].0.fanout_id.clone().unwrap_or_else(|| tasks[i].0.id.clone());
    for at in 0..=deepest {
        let column: Vec<usize> = ids.iter().copied().filter(|i| layer[i] == at).collect();
        let want: HashMap<usize, f32> = column
            .iter()
            .map(|i| {
                let from: Vec<f32> = into.get(i).into_iter().flatten().filter_map(|f| y.get(f).copied()).collect();
                (*i, if from.is_empty() { -1.0 } else { from.iter().sum::<f32>() / from.len() as f32 })
            })
            .collect();
        let together = |i: usize| column.iter().filter(|o| prompt(**o) == prompt(i)).map(|o| want[o]).fold(f32::MAX, f32::min);
        let mut order = column.clone();
        order.sort_by(|a, b| {
            let made = |i: usize| &tasks[i].0.created_at;
            together(*a).total_cmp(&together(*b)).then_with(|| prompt(*a).cmp(&prompt(*b))).then_with(|| made(*a).cmp(made(*b)))
        });
        let mut next = 0.0_f32;
        for i in order {
            let here = if at == 0 { next } else { next.max(want[&i]) };
            y.insert(i, here);
            next = here + NODE.1 + GAP.1;
        }
    }
    y
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn board(tasks: &[(&str, Value)]) -> (Board, Vec<Arc<Task>>) {
        let task = |(id, more): &(&str, Value)| -> Arc<Task> {
            let mut v = json!({ "id": id, "host_id": "h", "kind": "task", "status": "todo", "created_at": format!("2026-01-0{}", id.len()) });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            Arc::new(serde_json::from_value(v).unwrap())
        };
        let all: Vec<_> = tasks.iter().map(task).collect();
        (Board { tasks: all.iter().map(|t| (id(t), t.clone())).collect(), ..Board::default() }, all)
    }

    fn at(g: &Graph, id: &str) -> (f32, f32) {
        g.nodes.iter().find(|n| n.task.id == id).map(|n| (n.x, n.y)).unwrap()
    }

    fn edges(g: &Graph) -> Vec<String> {
        let name = |i: usize| g.nodes[i].task.id.as_str();
        let mut all: Vec<_> = g.edges.iter().map(|(a, b, kind)| format!("{} {kind:?} {}", name(*a), name(*b))).collect();
        all.sort();
        all
    }

    #[test]
    fn links_go_left_to_right_and_the_long_way_round_only() {
        let (b, all) = board(&[
            ("a", json!({})),
            ("b", json!({ "created_by": "a", "depends_on": ["a"] })),
            ("c", json!({ "created_by": "a", "depends_on": ["b"] })),
            ("d", json!({ "merges_into": "c" })),
            ("e", json!({})),
        ]);
        let g = Graph::new(&b, &all);
        assert_eq!(edges(&g), ["a Depends b", "b Depends c", "d Merges c"]);
        assert_eq!((at(&g, "a").0, at(&g, "b").0, at(&g, "c").0, at(&g, "d").0), (0.0, 304.0, 608.0, 0.0));
        assert_eq!(at(&g, "d").1, 80.0, "below the other one of its column");
        assert_eq!((g.size, g.alone.len()), ((840.0, 146.0), 1));
    }

    #[test]
    fn what_links_to_a_task_that_is_not_shown_brings_it_in_as_a_ghost() {
        let (b, all) = board(&[("a", json!({})), ("b", json!({ "start_from": { "type": "task", "task_id": "a" }, "depends_on": ["gone"] }))]);
        let g = Graph::new(&b, &all[1..]);
        assert_eq!(edges(&g), ["a Stacked b"]);
        assert_eq!(g.nodes.iter().map(|n| (n.task.id.as_str(), n.ghost)).collect::<Vec<_>>(), [("b", false), ("a", true)]);
    }

    #[test]
    fn those_of_one_prompt_stand_together_in_a_frame_and_a_ring_ends() {
        let of = || json!({ "fanout_id": "f" });
        let (b, all) = board(&[("a", of()), ("bb", of()), ("x", json!({ "depends_on": ["y"] })), ("y", json!({ "depends_on": ["x"] }))]);
        let g = Graph::new(&b, &all);
        assert_eq!(g.frames.len(), 1);
        assert_eq!((g.frames[0].tasks, g.frames[0].w, g.frames[0].h), (2, 248.0, 172.0));
        assert_eq!(g.nodes.len(), 4);
        assert!(Graph::new(&b, &[]).nodes.is_empty());
    }
}
