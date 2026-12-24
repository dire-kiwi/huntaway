//! How the board's tasks hang together, drawn (apps/web/src/components/board/GraphView.tsx).

use std::sync::Arc;

use huntaway_client::logic::badges::plural;
use huntaway_client::logic::board::background_idle;
use huntaway_client::logic::graph::{Frame, Graph, Link, NODE};
use huntaway_client::logic::query::labels;
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, LineCap, Path, Shape, StrokeStyle, canvas, col, el, row, spacer, text};

use crate::board::{Seen, movable};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui;

const PAD: f32 = 24.0;

fn line(kind: Link) -> (Color, StrokeStyle) {
    let dashed = |dashes: [f32; 2]| StrokeStyle::new().with_dash_array(dashes);
    match kind {
        Link::Created => (theme::line_strong(), StrokeStyle::new()),
        Link::Depends => (theme::status(Status::NeedsAttention).alpha(0.55), dashed([5.0, 4.0])),
        Link::Merges => (theme::status(Status::Done).alpha(0.55), StrokeStyle::new()),
        Link::Stacked => (theme::status(Status::InReview).alpha(0.6), dashed([8.0, 3.0])),
    }
}

fn legend() -> El {
    let one = |kind: Link| {
        let (ink, style) = line(kind);
        let sample = canvas(Shape::new().stroke_styled(vec![[0.0, 3.0], [28.0, 3.0]], false, 1.5, style, ink)).size(28.0, 6.0).a11y_hidden();
        row().items_center().gap(6.0).child(sample).child(text(kind.legend()).font(type_::FAINT).color(theme::faint()))
    };
    let frame = row()
        .items_center()
        .gap(6.0)
        .child(el().size(20.0, 12.0).radius(3.0).border(1.0, theme::accent().alpha(0.4)))
        .child(text("one prompt, several agents").font(type_::FAINT).color(theme::faint()));
    row().key("legend").w_full().flex_wrap().items_center().gap(16.0).px(PAD).pt(16.0).children(Link::ALL.map(one)).child(frame)
}

/// The lines and the frames, behind the tasks.
fn lines(graph: &Graph) -> El {
    let mut shape = Shape::new();
    for Frame { x, y, w, h, .. } in &graph.frames {
        let (x, y, r, b) = (PAD + x, PAD + y, PAD + x + w, PAD + y + h);
        shape = shape.rounded_rect_corners([x, y, *w, *h], [8.0; 4], theme::accent().alpha(0.04));
        let style = StrokeStyle::new().with_dash_array([4.0, 3.0]);
        shape = shape.stroke_styled(vec![[x, y], [r, y], [r, b], [x, b]], true, 1.0, style.clone(), theme::accent().alpha(0.35));
    }
    for (from, to, kind) in &graph.edges {
        let (a, b) = (&graph.nodes[*from], &graph.nodes[*to]);
        let (x1, y1) = (PAD + a.x + NODE.0, PAD + a.y + NODE.1 / 2.0);
        let (x2, y2) = (PAD + b.x - 2.0, PAD + b.y + NODE.1 / 2.0);
        let bend = ((x2 - x1) / 2.0).max(30.0);
        let (ink, style) = line(*kind);
        let path = Path::new().move_to([x1, y1]).cubic_to([x1 + bend, y1], [x2 - bend, y2], [x2, y2]);
        shape = shape.stroke_path_styled(&path, 1.5, &style.with_cap(LineCap::Butt), ink);
        shape = shape.fill(vec![[x2 - 7.0, y2 - 4.0], [x2, y2], [x2 - 7.0, y2 + 4.0]], ink);
    }
    canvas(shape).a11y_hidden()
}

fn node(s: &State, t: &Arc<Task>, ghost: bool, width: f32) -> El {
    let open = s.open.as_ref() == Some(&TaskRef::of(t));
    let small = |said: String, ink: Color| text(said).font(type_::FAINT).color(ink);
    let made = s.relations().progress(t).filter(|p| p.total > 0).map(|p| small(format!("{}/{}", p.done, p.total), theme::faint()));
    let scratch = (t.task_type.as_deref() == Some("scratch")).then(|| small("scratch".into(), theme::accent()));
    let named = labels(t).into_iter().map(|l| small(l.label().to_lowercase(), theme::accent()));
    let runs = (t.running && !background_idle(t)).then(|| ui::dot(6.0, theme::status(Status::InProgress)));
    let top = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::status_icon(t.status, 12.0))
        .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
        .children(scratch)
        .children(named)
        .children(made)
        .child(spacer())
        .children(runs);
    let title = text(t.title.clone()).font(TextStyle::new(12.5, 400.0).lh(16.0)).color(if t.status == Status::Done { theme::muted() } else { theme::fg() });
    let edge = if open {
        theme::accent().alpha(0.6)
    } else if t.status == Status::NeedsAttention {
        theme::status(t.status).alpha(0.4)
    } else {
        theme::line()
    };
    let help = if ghost { format!("{} (not on this board)", t.title) } else { t.title.clone() };
    let body = ui::tap(format!("node/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title))
        .items_stretch()
        .size(width, NODE.1)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(if open { theme::raised() } else { theme::panel2() })
        .border(1.0, edge)
        .hover_fill(theme::raised())
        .help(help)
        .child(el().w(3.0).h_full().fill(theme::status(t.status)))
        .child(col().w(0.0).grow(1.0).px(9.0).py(6.0).gap(2.0).child(top).child(title.w_full().max_lines(2)));
    if ghost {
        let to = TaskRef::of(t);
        body.opacity(0.55).on_press(move |s: &mut State| s.open_task(to.clone()))
    } else {
        movable(body, t, width)
    }
}

pub fn view(s: &State, seen: &Seen, width: f32) -> El {
    let shown: Vec<_> = seen.shown.all().cloned().collect();
    let graph = Graph::new(&s.board, &shown);
    let nothing = graph.nodes.is_empty().then(|| {
        let why = "No task on this board was created by another, waits for another, or was made from the same prompt as another, so there's nothing to link.";
        row().key("nothing").w_full().px(PAD).pt(PAD).child(text(why).font(type_::SMALL).color(theme::faint()).w_full().wrap())
    });
    let drawn = (!graph.nodes.is_empty()).then(|| {
        let (w, h) = (graph.size.0 + 2.0 * PAD, graph.size.1 + 2.0 * PAD);
        let frames = graph.frames.iter().map(|f| {
            let said = format!("one prompt · {}", plural(f.tasks, "agent"));
            text(said).font(TextStyle::new(10.5, 400.0)).color(theme::faint()).absolute(PAD + f.x + 8.0, PAD + f.y + 2.0)
        });
        let nodes = graph.nodes.iter().map(|n| node(s, &n.task, n.ghost, NODE.0).absolute(PAD + n.x, PAD + n.y));
        let sheet = el().size(w, h).child(lines(&graph).size(w, h).absolute(0.0, 0.0)).children(frames).children(nodes);
        row().key("graph").w_full().scroll_x().child(sheet)
    });
    let alone = (!graph.alone.is_empty()).then(|| {
        let each = {
            let room = width - 2.0 * PAD;
            let across = ((room + 8.0) / (NODE.0 + 8.0)).floor().max(1.0);
            ((room - 8.0 * (across - 1.0)) / across).floor()
        };
        let head = row()
            .gap(6.0)
            .child(text("Not linked to other tasks").role("heading").font(TextStyle::new(12.0, 500.0)).color(theme::muted()))
            .child(text(graph.alone.len().to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()));
        let cards = row().w_full().flex_wrap().gap(8.0).children(graph.alone.iter().map(|t| node(s, t, false, each)));
        col().key("alone").w_full().px(PAD).pt(8.0).pb(PAD).gap(8.0).child(head).child(cards)
    });
    let drawn_legend = drawn.is_some().then(legend);
    ui::scroller("board/graph").grow(1.0).children(nothing).children(drawn_legend).children(drawn).children(alone)
}
