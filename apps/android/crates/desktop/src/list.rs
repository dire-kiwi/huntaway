//! The board as one list: a section for each status, then the archive (apps/web/src/components/board/taskBoard/Views.tsx).

use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::logic::badges::badges;
use huntaway_client::logic::board::{status_label, unread_in_review};
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{El, Tx, col, el, memo, row, spacer, text};

use crate::badges::{self as marks, Asked};
use crate::board::{self, Seen};
use crate::controls::statuses;
use crate::pens::{self, Shows};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::{icons, new_task, ui};

/// A line of the list.
#[derive(Clone)]
enum Line {
    Head(Status, usize),
    /// The archive's, with how many are in it.
    Archive(usize),
    /// A pen's lane, with how many it has.
    Lane(String, String, usize),
    /// With its place in its section: first, last; and the task after it.
    Task(Arc<Task>, [bool; 2], Option<String>),
    Hint(&'static str, Option<Status>),
}

impl Line {
    fn key(&self) -> String {
        match self {
            Self::Head(status, _) => format!("head/{}", status_label(*status)),
            Self::Archive(_) => "head/archive".into(),
            Self::Lane(key, ..) => format!("lane/{key}"),
            Self::Task(t, ..) => format!("{}/{}", t.host_id, t.id),
            Self::Hint(_, status) => format!("hint/{}", status.map_or("none", status_label)),
        }
    }
}

fn section(tasks: &[Arc<Task>], lines: &mut Vec<Line>) {
    for (i, t) in tasks.iter().enumerate() {
        lines.push(Line::Task(t.clone(), [i == 0, i + 1 == tasks.len()], tasks.get(i + 1).map(|t| t.id.clone())));
    }
}

fn lines(s: &State, seen: &Seen) -> Vec<Line> {
    let mut lines = Vec::new();
    if let Shows::Lanes(lanes) = &seen.shows {
        for tab in lanes.iter().map(|i| &seen.tabs[*i]) {
            let of: Vec<_> = statuses().flat_map(|c| seen.shown.of(c)).filter(|t| tab.has(t)).cloned().collect();
            lines.push(Line::Lane(tab.key.clone(), tab.name.clone(), of.len()));
            if !pens::is_folded(s, &tab.key) {
                section(&of, &mut lines);
            }
        }
        if lanes.is_empty() {
            lines.push(Line::Hint(pens::no_lanes(s), None));
        }
        return lines;
    }
    for status in statuses().filter(|c| seen.query.shows_status(*c)) {
        let tasks = seen.shown.of(status);
        lines.push(Line::Head(status, tasks.len()));
        if status == Status::Backlog && !s.prefs.backlog {
            continue;
        }
        if tasks.is_empty() {
            lines.push(Line::Hint(if seen.all.of(status).is_empty() { "No tasks" } else { "No matching tasks" }, Some(status)));
        }
        section(tasks, &mut lines);
    }
    let old = &seen.shown.archived;
    if !old.is_empty() || !seen.all.archived.is_empty() && !seen.query.is_on() {
        lines.push(Line::Archive(old.len()));
        if s.prefs.archived {
            section(old, &mut lines);
        }
    }
    lines
}

pub fn view(s: &State, seen: &Seen, width: f32) -> El {
    let lines: Rc<[Line]> = lines(s, seen).into();
    let (keys, wide) = (lines.clone(), width - 48.0);
    let rows = col().w_full().px(24.0).py(16.0).growth(rune::el::GrowthSpec::default()).virtual_rows(
        lines.len(),
        44.0,
        move |_: &State, i| keys[i].key().into(),
        move |s: &State, i| line(s, &lines[i], wide),
    );
    ui::scroller("board/list").grow(1.0).scroll_drag_auto_scroll(rune::DragAutoScroll::new(36.0, 700.0)).child(rows)
}

fn head(key: String, name: &str, title: &str, count: usize, open: bool) -> El {
    let fold = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    ui::tap(key, name.to_owned())
        .a11y_selected(open)
        .h(34.0)
        .gap(8.0)
        .help(title.to_owned())
        .child(ui::icon(fold, 13.0, theme::faint()))
        .child(text(name.to_owned()).role("heading").font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
        .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
}

fn line(s: &State, line: &Line, width: f32) -> El {
    match line {
        Line::Head(status, count) => {
            let status = *status;
            let label = status_label(status);
            let folds = status == Status::Backlog;
            let shape = if folds {
                head(format!("list/{label}"), label, "Show or hide the backlog", *count, s.prefs.backlog)
                    .on_press(|s: &mut State| s.prefer(|p| p.backlog = !p.backlog))
            } else {
                row()
                    .h(34.0)
                    .items_center()
                    .gap(8.0)
                    .child(ui::status_icon(status, 14.0))
                    .child(text(label).role("heading").font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
                    .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
            };
            let adds = matches!(status, Status::Backlog | Status::Todo).then(|| {
                ui::icon_button(format!("list/{label}/new"), &format!("New task in {label}"), &icons::PLUS, 24.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| new_task::open(s, status, tx))
            });
            let over = s.kanban.is_over(status, None);
            let ink = if over { theme::accent().alpha(0.4) } else { rune::Color::TRANSPARENT };
            let shape = row().w_full().items_center().pt(10.0).child(shape).child(spacer()).children(adds).child(el().h(1.0).fill(ink));
            board::target(shape, status, None, None)
        }
        Line::Archive(count) => {
            let title = "Tasks done for two days move here";
            row().w_full().pt(10.0).child(
                head("list/archived".into(), "Archived", title, *count, s.prefs.archived).on_press(|s: &mut State| s.prefer(|p| p.archived = !p.archived)),
            )
        }
        Line::Lane(key, name, count) => {
            let to = key.clone();
            row().w_full().pt(10.0).child(
                head(format!("lane/{key}/fold"), name, "Show or hide the pen's tasks", *count, !pens::is_folded(s, key))
                    .on_press(move |s: &mut State| pens::fold(s, &to)),
            )
        }
        Line::Hint(said, status) => {
            let shape = crate::dialogs::hint(said).radius(8.0).border(1.0, theme::line());
            match status {
                Some(status) => board::target(shape, *status, None, None),
                None => shape,
            }
        }
        Line::Task(t, ends, next) => {
            let shape = task_row(s, t, *ends, width);
            let before = s.kanban.is_over(t.status, None) && s.kanban.goes_before(t);
            let shape = col().w_full().children(before.then(|| el().key("drop").w_full().h(2.0).fill(theme::status(t.status)))).child(shape);
            board::target(shape, t.status, None, Some((t.id.clone(), next.clone())))
        }
    }
}

fn task_row(s: &State, t: &Arc<Task>, ends: [bool; 2], width: f32) -> El {
    let who = TaskRef::of(t);
    let (open, picked) = (s.open.as_ref() == Some(&who), s.kanban.picked.contains(&who));
    let when = board::said_when(t, s.now);
    let asked = Asked::of(s, t);
    let copied = s.copied.as_ref().is_some_and(|(t, _)| *t == who);
    let minute = if t.remind_at.is_some() || t.limit_reset_at.is_some() { s.now / 60_000 } else { 0 };
    let of = (s.boards, s.board.revision, when.clone(), [open, picked, copied, ends[0], ends[1]], theme::look(), width.to_bits(), minute, asked.key());
    memo(format!("row/{}/{}", t.host_id, t.id), of, || el().w_full().child(row_view(s, t, &when, &asked, [open, picked, copied], ends, width)))
}

fn row_view(s: &State, t: &Arc<Task>, when: &str, asked: &Asked, [open, picked, copied]: [bool; 3], [first, last]: [bool; 2], width: f32) -> El {
    let at = format!("card/{}/{}", t.host_id, t.id);
    let unread = unread_in_review(t);
    let relations = s.relations();
    let all = badges(&s.board, &relations, t, s.now, &s.zone);
    let made = relations.progress(t).filter(|p| p.total > 0).map(|p| text(format!("{}/{}", p.done, p.total)).font(type_::FAINT).color(theme::faint()));
    let fresh =
        unread.then(|| ui::dot(8.0, theme::status(Status::InReview)).role("img").label("New in review").help("New in review: not opened since it came here"));
    let small = |said: String| text(said).font(type_::SMALL).color(theme::muted()).w_full().truncate();
    let why = t.attention_reason.as_ref().filter(|_| t.status == Status::NeedsAttention).map(|why| small(why.clone()).color(theme::amber_ink()));
    let spent = board::cost(t.cost_usd).map(|c| text(c).font(type_::FAINT).color(theme::faint()));
    // The title keeps the half of the row; what doesn't fit of the rest is cut off.
    let more = row()
        .max_w(width * 0.5)
        .items_center()
        .gap(12.0)
        .clip_rounded(0.0)
        .children(all.iter().map(|b| marks::badge(&at, t, b, width > 900.0)))
        .children(made)
        .children(marks::artifacts(&at, t, asked, copied))
        .child(ui::icon(icons::agent(s.agent_of(t)), 11.0, theme::muted()))
        .children(spent)
        .child(marks::state(s, t, when, true));
    let fill = if open {
        theme::raised()
    } else if unread {
        theme::tint(theme::bg(), theme::status(Status::InReview), 0.1)
    } else {
        theme::tint(theme::bg(), theme::panel(), 0.6)
    };
    let corner = |on: bool| if on { 8.0 } else { 0.0 };
    let body = ui::tap(at, format!("{} {}", t.key, t.title))
        .w(width)
        .items_start()
        .gap(12.0)
        .px(16.0)
        .py(10.0)
        .corners([corner(first), corner(first), corner(last), corner(last)])
        .fill(fill)
        .border(1.0, if open || picked { theme::accent().alpha(0.6) } else { theme::line() })
        .hover_fill(theme::raised())
        .child(row().items_center().gap(4.0).h(18.0).child(ui::status_icon(t.status, 14.0)).children(fresh))
        .child(text(t.key.clone()).font(TextStyle::new(11.5, 400.0).lh(18.0).mono()).color(theme::faint()).w(64.0).truncate())
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .gap(2.0)
                .child(text(t.title.clone()).font(type_::BODY).color(theme::fg()).w_full().truncate())
                .children(why)
                .children(board::wait_said(t).map(small)),
        )
        .child(more.h(18.0));
    // Its line and that of the row above are one.
    board::movable(if first { body } else { body.mt(-1.0) }, t, 320.0)
}
