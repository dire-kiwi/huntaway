//! Picking tasks by drawing round them (apps/web/src/lasso.ts and board/Lasso.tsx). The web draws with the right button
//! held; Rune tells only of drags of the left one, so here it is Ctrl and the left button, from beside the cards.

use std::collections::HashMap;

use huntaway_client::logic::board::status_label;
use rune::{Drag, El, Phase, Shape, StrokeStyle, Tx, canvas};

use crate::state::{State, TaskRef};
use crate::theme;

/// `[x, y, w, h]`, in the window's points.
type Rect = [f32; 4];
type Point = [f32; 2];

/// A drag that goes no further is a click.
const LEAST: f32 = 6.0;
/// The path has a point only every so far.
const STEP: f32 = 3.0;

#[derive(Default)]
pub struct Lasso {
    path: Vec<Point>,
    /// Where the board stands, for the path that is drawn over it.
    corner: Point,
    /// What was picked before: more is added to it with Shift.
    base: Vec<TaskRef>,
    /// Where the tasks were as it began. Nothing scrolls under a held button.
    tasks: Vec<(TaskRef, Rect)>,
    /// The parts that scroll, by their keys: what is scrolled out of them isn't seen.
    rooms: HashMap<String, Rect>,
}

fn inside([x, y]: Point, poly: &[Point]) -> bool {
    let mut within = false;
    let mut b = poly[poly.len() - 1];
    for &a in poly {
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            within = !within;
        }
        b = a;
    }
    within
}

fn crosses(a: Point, b: Point, c: Point, d: Point) -> bool {
    let turn = |o: Point, p: Point, q: Point| (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0]);
    turn(c, d, a) * turn(c, d, b) < 0.0 && turn(a, b, c) * turn(a, b, d) < 0.0
}

/// Whether what `path` goes round, or the path itself, touches `rect`.
fn touches(path: &[Point], [x, y, w, h]: Rect) -> bool {
    let (r, b) = (x + w, y + h);
    let holds = |p: &Point| p[0] >= x && p[0] <= r && p[1] >= y && p[1] <= b;
    if path.len() < 3 {
        return path.iter().any(holds);
    }
    let corners = [[x, y], [r, y], [r, b], [x, b]];
    let cuts = |leg: &[Point]| holds(&leg[0]) || holds(&leg[1]) || (0..4).any(|i| crosses(leg[0], leg[1], corners[i], corners[(i + 1) % 4]));
    inside([x + w / 2.0, y + h / 2.0], path) || path.windows(2).any(cuts)
}

/// The part of `rect` that is in `room`.
fn clipped([x, y, w, h]: Rect, room: Option<&Rect>) -> Option<Rect> {
    let Some([left, top, wide, high]) = room else { return Some([x, y, w, h]) };
    let (l, t) = (x.max(*left), y.max(*top));
    let (r, b) = ((x + w).min(left + wide), (y + h).min(top + high));
    (l < r && t < b).then_some([l, t, r - l, b - t])
}

fn begin(s: &mut State, d: &Drag, tx: &mut Tx) {
    let base = if tx.mods().shift { s.kanban.picked.clone() } else { Vec::new() };
    let corner = [d.window[0] - d.x, d.window[1] - d.y];
    s.kanban.lasso = Some(Lasso { path: vec![d.window], corner, base, ..Lasso::default() });
    let all = s.scope().map_or_else(Vec::new, |scope| scope.tasks(&s.board));
    let all: Vec<_> = all.iter().map(|t| (TaskRef::of(t), status_label(t.status))).collect();
    let columns = huntaway_client::logic::kanban::COLUMNS.iter().map(|c| format!("cards/{}", status_label(*c)));
    for room in columns.chain(["board/lanes", "board/list", "board/graph"].map(String::from)) {
        tx.read_layout(room.clone(), move |s: &mut State, rect, _| {
            if let (Some(l), Some(rect)) = (&mut s.kanban.lasso, rect) {
                l.rooms.insert(room, rect);
            }
        });
    }
    for (t, column) in all {
        for kind in ["card", "node"] {
            let t = t.clone();
            tx.read_layout(format!("{kind}/{}/{}", t.host, t.id), move |s: &mut State, rect, _| {
                let Some(l) = &mut s.kanban.lasso else { return };
                let room = l.rooms.get(&format!("cards/{column}")).or_else(|| l.rooms.values().next());
                if let Some(rect) = rect.and_then(|rect| clipped(rect, room)) {
                    l.tasks.push((t, rect));
                }
            });
        }
    }
}

fn pick(s: &mut State) {
    let Some(l) = &s.kanban.lasso else { return };
    let mut picked = l.base.clone();
    let hit = l.tasks.iter().filter(|(_, rect)| touches(&l.path, *rect)).map(|(t, _)| t);
    for t in hit {
        if !picked.contains(t) {
            picked.push(t.clone());
        }
    }
    s.kanban.picked = picked;
}

pub fn drag(s: &mut State, d: &mut Drag, tx: &mut Tx) {
    match d.phase {
        Phase::Down if tx.mods().cmd => begin(s, d, tx),
        Phase::Down => {}
        Phase::Move => {
            let Some(l) = &mut s.kanban.lasso else { return };
            let far = l.path.last().is_none_or(|p| (d.window[0] - p[0]).hypot(d.window[1] - p[1]) >= STEP);
            if far {
                l.path.push(d.window);
                if d.dx.hypot(d.dy) >= LEAST || l.path.len() > 3 {
                    pick(s);
                }
            }
        }
        Phase::Up => {
            let Some(l) = s.kanban.lasso.take() else { return };
            if d.cancelled() {
                s.kanban.picked = l.base;
            }
        }
    }
}

/// The path so far, over the board.
pub fn view(s: &State) -> Option<El> {
    let l = s.kanban.lasso.as_ref().filter(|l| l.path.len() > 1)?;
    let points: Vec<Point> = l.path.iter().map(|p| [p[0] - l.corner[0], p[1] - l.corner[1]]).collect();
    let ink = theme::accent();
    let path = rune::Path::new().polygon(points.clone());
    let shape = Shape::new().fill_path(&path, ink.alpha(0.08)).stroke_styled(points, true, 1.5, StrokeStyle::new().with_dash_array([5.0, 4.0]), ink);
    Some(canvas(shape).key("lasso").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert().a11y_hidden())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: Rect = [10.0, 10.0, 20.0, 10.0];

    #[test]
    fn a_path_picks_what_it_goes_round_or_through() {
        let round = [[0.0, 0.0], [50.0, 0.0], [50.0, 50.0], [0.0, 50.0]];
        assert!(touches(&round, BOX));
        assert!(!touches(&round, [60.0, 10.0, 20.0, 10.0]));
        let through = [[0.0, 15.0], [40.0, 15.0], [40.0, 16.0]];
        assert!(touches(&through, BOX), "it cuts it with no point of its own in it");
        assert!(touches(&[[12.0, 12.0]], BOX));
        assert!(!touches(&[[0.0, 0.0], [5.0, 5.0]], BOX));
    }

    #[test]
    fn what_is_scrolled_away_is_not_there() {
        assert_eq!(clipped(BOX, None), Some(BOX));
        assert_eq!(clipped(BOX, Some(&[0.0, 0.0, 20.0, 15.0])), Some([10.0, 10.0, 10.0, 5.0]));
        assert_eq!(clipped(BOX, Some(&[0.0, 30.0, 100.0, 100.0])), None);
    }
}
