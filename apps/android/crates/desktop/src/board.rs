//! The board of columns (apps/web/src/components/board): its header, the cards, and what moving one does.

use std::f32::consts::FRAC_PI_2;
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::logic::board::{agent_waiting, status_label, unread_in_review};
use huntaway_client::logic::kanban::{self, Columns, QUEUE, Scope, drop_position, duration, search, time_ago};
use huntaway_client::logic::thread::held_todos;
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Align, Cx, DragAutoScroll, El, Key, KeyEvent, PayloadHover, PayloadHoverPhase, PointerPress, Side, TextEdit, Tx, col, el, memo, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::badges::{self, Asked as Said};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, new_task, sidebar};

pub const HEADER: f32 = 48.0;
const GAP: f32 = 12.0;
const EDGE: f32 = 16.0;
const COLUMN: f32 = 240.0;
const STRIP: f32 = 40.0;
/// How many of what a search finds are listed.
const HITS: usize = 12;

#[derive(Default)]
pub struct Ui {
    pub error: Option<String>,
    /// Moves to Done that wait for the host to say whether the task's work is merged, and then to be asked about
    /// ([`Over::Unmerged`]): the last one of each task.
    pub unmerged: Vec<Asked>,
    /// Where the card that is dragged would go: a column, and the card it would stand before.
    drop: Option<(Status, Option<String>)>,
    backlog: bool,
    pub search: TextEdit,
    /// Which of what the search found Enter opens.
    hit: usize,
}

impl Ui {
    /// The board shows another project's tasks.
    pub fn left(&mut self) {
        *self = Self { backlog: self.backlog, unmerged: std::mem::take(&mut self.unmerged), ..Self::default() };
    }

    pub fn leave_search(&mut self) {
        (self.search, self.hit) = (TextEdit::default(), 0);
    }
}

/// A card on its way to a column.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub task: TaskRef,
    pub to: Status,
    /// The card it goes before; the column's end without one.
    pub before: Option<String>,
    /// How a done task ended.
    pub resolution: Option<&'static str>,
    /// Even with its todos open.
    pub anyway: bool,
}

impl Move {
    pub fn to(task: TaskRef, to: Status) -> Self {
        Self { task, to, before: None, resolution: None, anyway: false }
    }
}

/// A move to Done that is held up for the task's unmerged work.
#[derive(Clone, Debug)]
pub struct Asked {
    pub to: Move,
    /// Where the task was. Once it is elsewhere, the move is overtaken.
    pub from: Status,
    /// The host has said that there is some.
    pub unmerged: bool,
    call: Rc<()>,
}

impl Asked {
    pub fn new(to: Move, from: Status) -> Self {
        Self { to, from, unmerged: false, call: Rc::new(()) }
    }
}

impl PartialEq for Asked {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.call, &other.call)
    }
}

/// How a task ends, and what that is called.
const ENDS: [(&str, &str); 3] = [("done", "Done"), ("not_done", "Not done"), ("wont_fix", "Won't fix")];

/// The cards of the board's scope, as its columns have them.
fn columns(s: &State) -> Columns {
    Columns::new(s.scope().map_or_else(Vec::new, |scope| scope.tasks(&s.board)), s.now)
}

/// The column `m` goes to without the moved card, and the place it would take there.
fn place(s: &State, m: &Move) -> (Vec<Arc<Task>>, usize) {
    let column: Vec<_> = columns(s).of(m.to).iter().filter(|t| TaskRef::of(t) != m.task).cloned().collect();
    let at = m.before.as_ref().and_then(|id| column.iter().position(|t| t.id == *id)).unwrap_or(column.len());
    (column, at)
}

/// Moves a card, after asking about what the move would leave undone.
pub fn start(s: &mut State, m: Move) {
    s.over = None;
    let Some(task) = s.task(&m.task).cloned() else { return };
    let stays = task.status == m.to;
    if m.before.as_ref() == Some(&task.id) || (stays && m.resolution.is_some_and(|r| task.resolution.as_deref() == Some(r))) {
        return;
    }
    if stays && m.resolution.is_none() {
        let (column, at) = place(s, &m);
        let (position, moves) = drop_position(&column, at);
        let between =
            |a: Option<&Arc<Task>>, b: Option<&Arc<Task>>| a.is_none_or(|a| a.position < task.position) && b.is_none_or(|b| task.position < b.position);
        if position == task.position && moves.is_empty() || between(at.checked_sub(1).and_then(|i| column.get(i)), column.get(at)) {
            return;
        }
    }
    s.kanban.unmerged.retain(|asked| asked.to.task != m.task);
    if !m.anyway && !held_todos(&task, m.to).is_empty() {
        s.over = Some(Over::Held(m));
        return;
    }
    let could_merge = m.resolution.is_none_or(|r| r == "done") && task.kind == "task" && task.project_id.is_some() && task.task_type.is_none();
    match s.client.clone().filter(|_| m.to == Status::Done && !stays && could_merge) {
        None => go(s, &m),
        Some(client) => {
            let answer = client.call(&task.host_id, "tasks.unmerged", json!({ "id": task.id }));
            let asked = Asked::new(m, task.status);
            s.kanban.unmerged.push(asked.clone());
            s.when(answer, move |s, answer, _| {
                // The task was moved again since: that move is what counts.
                let Some(at) = s.kanban.unmerged.iter().position(|a| *a == asked) else { return };
                // A host that can't say doesn't hold the move up.
                if answer.is_ok_and(|a| a["unmerged"] == true) {
                    s.kanban.unmerged[at].unmerged = true;
                    return;
                }
                s.kanban.unmerged.remove(at);
                if s.task(&asked.to.task).is_some_and(|t| t.status != asked.to.to) {
                    go(s, &asked.to);
                }
            });
        }
    }
}

/// Makes the move that nothing holds up any more.
fn go(s: &mut State, m: &Move) {
    let Some(task) = s.task(&m.task).cloned() else { return };
    let mut patch = json!({ "status": m.to });
    if task.status != m.to || m.resolution.is_none() {
        let (column, at) = place(s, m);
        let (position, moves) = drop_position(&column, at);
        patch["position"] = position.into();
        for (neighbour, position) in moves {
            // Each on its own host: a profile's columns have tasks of several.
            s.update_task(&TaskRef::of(&neighbour), json!({ "position": position }));
        }
    }
    if let Some(how) = m.resolution {
        patch["resolution"] = how.into();
    }
    if m.anyway {
        patch["todos_override"] = true.into();
    }
    s.kanban.error = None;
    let starts = kanban::starts_agent(&task, m.to, s.host(&task.host_id));
    let Some(client) = s.client.clone() else { return };
    let moved = client.update_task(&task.host_id, &task.id, patch);
    s.when(moved, move |s, answer, _| match answer {
        Err(why) => s.kanban.error = Some(why.text),
        Ok(_) if starts => call(s, &task.host_id, "tasks.send", json!({ "id": task.id, "text": "" })),
        Ok(_) => {}
    });
}

/// A call whose refusal is said over the board.
fn call(s: &mut State, host: &str, method: &str, payload: Value) {
    let Some(client) = s.client.clone() else { return };
    s.when(client.call(host, method, payload), |s, answer, _| {
        if let Err(why) = answer {
            s.kanban.error = Some(why.text);
        }
    });
}

pub fn view(s: &State, width: f32, cx: &mut Cx<State>) -> El {
    let columns = columns(s);
    let error = s.kanban.error.as_ref().map(|why| ui::error_bar("board/error", why, |s| s.kanban.error = None));
    let body = match s.scope() {
        None if s.board.loaded => col().w_full().grow(1.0).center().child(ui::prose("This board has no profile yet.").w(280.0)),
        None => col().w_full().grow(1.0).center().child(ui::spinner(22.0, theme::accent())),
        Some(_) => kanban_view(s, &columns, width, cx).key("board/columns"),
    };
    col().w(width).h_full().fill(theme::bg()).child(header(s, &columns, width)).child(ui::line()).children(error).child(body)
}

fn header(s: &State, columns: &Columns, width: f32) -> El {
    let title = match s.scope() {
        Some(Scope::Project { host, id }) => s.board.projects.iter().find(|p| p.host_id == host && p.id == id).map(|p| {
            let path = text(p.repo_path.clone()).font(TextStyle::new(11.5, 400.0).mono()).color(theme::faint()).shrink().truncate_head();
            (sidebar::key_chip(p), p.name.clone(), path)
        }),
        Some(Scope::Profile(name)) => {
            let of = |p: &&huntaway_client::model::Profile| p.name == name;
            let count =
                s.board.profiles.iter().filter(of).flat_map(|f| s.board.projects.iter().filter(|p| p.host_id == f.host_id && p.profile_id == f.id)).count();
            let said = text(format!("{count} project{}", if count == 1 { "" } else { "s" })).font(TextStyle::new(12.0, 400.0)).color(theme::faint());
            Some((sidebar::avatar(&name, true), name, said))
        }
        None => None,
    };
    let title = title.map(|(mark, name, more)| {
        let name = text(name).role("heading").font(type_::TITLE).color(theme::fg()).truncate();
        row().key("title").w(0.0).grow(1.0).items_center().gap(10.0).child(mark).child(name).children((width > 760.0).then_some(more))
    });
    let ready = columns.of(QUEUE).len();
    let over = s.kanban.drop.as_ref().is_some_and(|(to, _)| *to == QUEUE);
    let queue = ui::tap("board/queue", format!("Ready for merge, {ready}"))
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .fill(if over { theme::accent().alpha(0.1) } else { theme::panel() })
        .border(1.0, if over { theme::accent().alpha(0.6) } else { theme::line() })
        .hover(theme::hover())
        .child(ui::status_icon(QUEUE, 13.0))
        .child(text("Ready for merge").font(type_::BUTTON).color(theme::muted()))
        .child(text(ready.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
        .on_press(|s: &mut State| s.over = if s.over == Some(Over::Queue) { None } else { Some(Over::Queue) });
    let find = ui::input("board/search", "Search tasks", "Search tasks", &s.kanban.search)
        .single_line()
        .font(TextStyle::new(12.5, 400.0))
        .min_h(28.0)
        .h(28.0)
        .pt(7.0)
        .pb(3.0)
        .pl(28.0)
        .radius(6.0)
        .fill(theme::panel())
        .on_edit(|s: &mut State| &mut s.kanban.search)
        .on_input_change(|s: &mut State, _: &mut Tx| s.kanban.hit = 0)
        .on_submit(|s: &mut State, tx: &mut Tx| open_hit(s, s.kanban.hit, tx));
    let find = el().w(192.0).on_key_preview(search_key).child(find).child(el().absolute(8.0, 7.5).child(ui::icon(&icons::SEARCH, 13.0, theme::faint())));
    let new = ui::button("board/new", "New task", Kind::Primary, Look { icon: Some(&icons::PLUS), ..Look::default() })
        .on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, Status::Todo, tx));
    row()
        .key("board/header")
        .w_full()
        .h(HEADER)
        .items_center()
        .gap(6.0)
        .px(20.0)
        .children(title.or_else(|| Some(spacer().key("title"))))
        .child(target(queue, QUEUE, None))
        .child(find)
        .child(new)
}

fn hits(s: &State) -> Vec<Arc<Task>> {
    s.scope().map_or_else(Vec::new, |scope| search(&s.board, &scope, &s.kanban.search.text, s.now))
}

/// The arrows go through what the search found, and Escape leaves it.
fn search_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let last = hits(s).len().min(HITS).saturating_sub(1);
    match k.key {
        Key::Down => s.kanban.hit = (s.kanban.hit + 1).min(last),
        Key::Up => s.kanban.hit = s.kanban.hit.saturating_sub(1),
        Key::Escape => {
            s.kanban.leave_search();
            tx.blur();
        }
        _ => return false,
    }
    true
}

fn open_hit(s: &mut State, at: usize, tx: &mut Tx) {
    if let Some(t) = hits(s).get(at) {
        let t = TaskRef::of(t);
        tx.blur();
        s.open_task(t);
    }
}

/// What the search found, under its field.
pub fn found(s: &State) -> Option<El> {
    if s.kanban.search.text.trim().is_empty() {
        return None;
    }
    let found = hits(s);
    let more = found.len().saturating_sub(HITS);
    let line = |(i, t): (usize, &Arc<Task>)| {
        let on = i == s.kanban.hit;
        ui::tap(format!("hit/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title))
            .a11y_selected(on)
            .w_full()
            .gap(8.0)
            .px(8.0)
            .h(30.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { rune::Color::TRANSPARENT })
            .hover(theme::hover())
            .child(ui::status_icon(t.status, 13.0))
            .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
            .child(text(t.title.clone()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .on_press(move |s: &mut State, tx: &mut Tx| open_hit(s, i, tx))
    };
    let small = |said: String| text(said).font(type_::SMALL).color(theme::faint()).px(8.0).py(6.0);
    let body = ui::popover("board/found", "board/search", Side::Bottom, Align::End, 420.0)
        .role("listbox")
        .label("Tasks found")
        .children(found.iter().take(HITS).enumerate().map(line))
        .children(found.is_empty().then(|| small("No task matches.".into()).key("none")))
        .children((more > 0).then(|| small(format!("{more} more")).key("more")));
    Some(body)
}

/// Takes the cards that are dropped on `e`: before the card `before`, or at the end of the column.
fn target(e: El, to: Status, before: Option<(String, Option<String>)>) -> El {
    let at = before.clone();
    e.accepts_payload(|_: &State, p| p.is::<TaskRef>())
        .on_payload_hover(move |s: &mut State, h: &PayloadHover, _: &mut Tx| {
            let now = match (h.phase(), h.point()) {
                (PayloadHoverPhase::Leave, _) | (_, None) => None,
                (_, Some(p)) => Some((to, side(&at, p.y, p.h))),
            };
            if s.kanban.drop != now {
                s.kanban.drop = now;
            }
        })
        .on_payload_drop_as(move |s: &mut State, t: &TaskRef, p, _: &mut Tx| {
            s.kanban.drop = None;
            start(s, Move { before: side(&before, p.y, p.h), ..Move::to(t.clone(), to) });
        })
}

/// The card a drop at `y` of a card `h` high goes before: this one from its upper half, the next one from its lower.
fn side(card: &Option<(String, Option<String>)>, y: f32, h: f32) -> Option<String> {
    let (this, next) = card.as_ref()?;
    if y < h / 2.0 { Some(this.clone()) } else { next.clone() }
}

fn as_strip(status: Status, count: usize, backlog_open: bool) -> bool {
    match status {
        Status::Backlog => !backlog_open,
        Status::Todo | Status::NeedsAttention => count == 0,
        _ => false,
    }
}

fn kanban_view(s: &State, columns: &Columns, width: f32, cx: &mut Cx<State>) -> El {
    let strip = |status| as_strip(status, columns.of(status).len(), s.kanban.backlog);
    let strips = kanban::COLUMNS.into_iter().filter(|c| strip(*c)).count() as f32;
    let wide = kanban::COLUMNS.len() as f32 - strips;
    let room = width - 2.0 * EDGE - GAP * (wide + strips - 1.0) - STRIP * strips;
    let each = (room / wide).floor().max(COLUMN);
    let _ = cx;
    let all = kanban::COLUMNS.into_iter().map(|status| {
        let cards = columns.of(status);
        let over = s.kanban.drop.as_ref().is_some_and(|(to, _)| *to == status);
        let shape = col()
            .key(format!("column/{}", status_label(status)))
            .role("group")
            .label(status_label(status))
            .h_full()
            .radius(12.0)
            .fill(if over { theme::tint(theme::panel(), theme::accent(), 0.03) } else { theme::column() })
            .border(1.0, if over { theme::accent().alpha(0.4) } else { theme::line().alpha(0.7) });
        if strip(status) {
            return target(shape.w(STRIP).child(strip_view(status, cards.len())), status, None);
        }
        let archived = if status == Status::Done { columns.archived } else { 0 };
        target(shape.w(each).child(column_head(status, cards.len())).child(cards_view(s, status, cards, archived, each)), status, None)
    });
    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll_x()
        .scroll_x_wheel(true)
        .scroll_drag_auto_scroll(DragAutoScroll::new(48.0, 900.0))
        .child(row().h_full().gap(GAP).padding(EDGE).children(all))
}

fn column_head(status: Status, count: usize) -> El {
    let label = status_label(status);
    let adds = matches!(status, Status::Backlog | Status::Todo).then(|| {
        ui::icon_button(format!("column/{label}/new"), &format!("New task in {label}"), &icons::PLUS, 24.0)
            .on_press(move |s: &mut State, tx: &mut Tx| new_task::open(s, status, tx))
    });
    let folds = (status == Status::Backlog)
        .then(|| ui::icon_button("column/fold", "Collapse the backlog", &icons::CHEVRON_LEFT, 24.0).on_press(|s: &mut State| s.kanban.backlog = false));
    row()
        .key("head")
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .pt(8.0)
        .h(38.0)
        .child(ui::status_icon(status, 14.0))
        .child(text(label).role("heading").font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
        .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
        .child(spacer())
        .children(adds)
        .children(folds)
}

/// A column that is folded, or has nothing in it: as narrow as its name on its side.
fn strip_view(status: Status, count: usize) -> El {
    let label = status_label(status);
    let (title, glyph) = match status {
        Status::Backlog => (format!("Show the backlog ({count})"), Some(&icons::CHEVRON_RIGHT)),
        Status::Todo => (format!("{label} is empty. New task in {label}"), Some(&icons::PLUS)),
        _ => (format!("{label}: nothing here"), None),
    };
    let name = text(label).font(TextStyle::new(12.5, 500.0)).color(theme::muted());
    let name = row().center().size(18.0, 120.0).child(el().w(120.0).rotate(FRAC_PI_2).child(name));
    let shape = if glyph.is_some() { ui::tap(format!("column/{label}/open"), title.clone()).hover(theme::hover()) } else { row() };
    let body = col()
        .items_center()
        .gap(8.0)
        .pt(12.0)
        .w_full()
        .children(glyph.map(|g| ui::icon(g, 14.0, theme::faint())))
        .child(ui::status_icon(status, 14.0))
        .child(text(count.to_string()).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
        .child(name);
    let shape = shape.w_full().h_full().items_start().radius(12.0).help(title).child(body);
    match status {
        Status::Backlog => shape.on_press(|s: &mut State| s.kanban.backlog = true),
        Status::Todo => shape.on_press(|s: &mut State, tx: &mut Tx| new_task::open(s, Status::Todo, tx)),
        _ => shape,
    }
}

fn drop_line(status: Status) -> El {
    el().w_full().h(2.0).radius(1.0).fill(theme::status(status))
}

fn cards_view(s: &State, status: Status, cards: &[Arc<Task>], archived: usize, width: f32) -> El {
    let cards: Rc<[Arc<Task>]> = cards.into();
    let count = cards.len();
    let keys = cards.clone();
    let before = s.kanban.drop.as_ref().filter(|(to, _)| *to == status).map(|(_, before)| before.clone());
    let end = before == Some(None);
    let list = col().key("cards").w_full().growth(rune::el::GrowthSpec::default()).virtual_rows(
        count,
        84.0,
        move |_: &State, i| format!("{}/{}", keys[i].host_id, keys[i].id).into(),
        move |s: &State, i| {
            let t = &cards[i];
            let here = before.as_ref().is_some_and(|b| b.as_ref() == Some(&t.id));
            let after = end && i + 1 == count;
            let next = cards.get(i + 1).map(|t| t.id.clone());
            let line = |on: bool| on.then(|| drop_line(status));
            let slot = col()
                .w_full()
                .px(8.0)
                .pb(8.0)
                .children(line(here).map(|l| l.key("before").mb(8.0)))
                .child(card(s, t, width - 16.0))
                .children(line(after).map(|l| l.key("after").mt(8.0)));
            target(slot, status, Some((t.id.clone(), next)))
        },
    );
    let nothing = (count == 0).then(|| {
        let said = match status {
            Status::InProgress => "Drop a task here to start its agent",
            QUEUE => "Drop a task here to have its agent merge it",
            _ => "No tasks",
        };
        col()
            .key("empty")
            .w_full()
            .px(8.0)
            .children(end.then(|| drop_line(status)))
            .child(text(said).font(type_::SMALL).color(theme::faint()).align(Align::Center).w_full().wrap().px(8.0).py(24.0))
    });
    let old = (archived > 0).then(|| {
        row()
            .key("archived")
            .w_full()
            .center()
            .gap(6.0)
            .py(6.0)
            .help("Tasks done for two days or more are in the web board's list view")
            .child(ui::icon(&icons::ARCHIVE, 12.0, theme::faint()))
            .child(text(format!("{archived} archived")).font(TextStyle::new(12.0, 400.0)).color(theme::faint()))
    });
    ui::scroller(format!("cards/{}", status_label(status)))
        .grow(1.0)
        .pt(4.0)
        .scroll_drag_auto_scroll(DragAutoScroll::new(36.0, 700.0))
        .children((count > 0).then_some(list))
        .children(nothing)
        .children(old)
}

fn card(s: &State, t: &Arc<Task>, width: f32) -> El {
    let who = TaskRef::of(t);
    let open = s.open.as_ref() == Some(&who);
    let when = said_when(t, s.now);
    let agent = s.agent_of(t);
    let asked = Said::of(s, t);
    let copied = s.copied.as_ref().is_some_and(|(t, _)| *t == who);
    // What says how long something has yet to go says another thing each minute.
    let minute = if t.remind_at.is_some() || t.limit_reset_at.is_some() { s.now / 60_000 } else { 0 };
    let of = (s.boards, s.board.revision, &when, open, theme::dark(), width.to_bits(), minute, asked.key(), copied);
    memo(format!("card/{}/{}", t.host_id, t.id), of, || card_view(s, t, &when, agent, &asked, [open, copied], width))
}

/// How long its agent has run, or how long ago anything happened.
fn said_when(t: &Task, now: i64) -> String {
    let since = t.run_started_at.as_deref().filter(|_| t.running).and_then(huntaway_client::logic::board::epoch_ms);
    match since {
        Some(since) => duration(now - since),
        None => time_ago(&t.last_activity_at, now),
    }
}

fn card_view(s: &State, t: &Arc<Task>, when: &str, agent: &str, asked: &Said, [open, copied]: [bool; 2], width: f32) -> El {
    let unread = unread_in_review(t);
    let review = theme::status(Status::InReview);
    let (fill, edge) = match t.status {
        Status::NeedsAttention => (theme::panel2(), theme::status(t.status).alpha(0.35)),
        _ if unread => (theme::tint(theme::column(), review, 0.1), review.alpha(0.8)),
        _ if t.review.as_ref().is_some_and(|r| r.state == "running") => (theme::panel2(), review.alpha(0.4)),
        _ => (theme::panel2(), theme::line()),
    };
    let fresh = unread.then(|| ui::dot(8.0, review).role("img").label("New in review").help("New in review: not opened since it came here"));
    let relations = s.relations();
    let wide = badges::is_wide(width - 26.0);
    let at = format!("card/{}/{}", t.host_id, t.id);
    let marks = huntaway_client::logic::badges::badges(&s.board, &relations, t, s.now, &s.zone);
    // What doesn't fit beside the state is cut off, the last first.
    let marks = row().w(0.0).grow(1.0).items_center().gap(8.0).clip_rounded(0.0).children(marks.iter().map(|b| badges::badge(&at, t, b, wide)));
    let top = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            row()
                .items_center()
                .gap(4.0)
                .children(fresh)
                .child(ui::icon(icons::agent(agent), 11.0, theme::muted()))
                .child(text(t.key.clone()).font(type_::KEY).color(theme::faint())),
        )
        .child(marks)
        .child(badges::state(s, t, when, wide));
    let wont = t.status == Status::Done && t.resolution.as_deref() == Some("wont_fix");
    let title = text(t.title.clone()).font(type_::BODY).color(if wont { theme::muted() } else { theme::fg() }).w_full().wrap();
    let reason = t.attention_reason.as_ref().filter(|_| t.status == Status::NeedsAttention).map(|why| reason(why, 3));
    let wait = agent_waiting(t).and_then(|w| {
        let pr = w.pull_request.as_ref().map(|pr| format!("watching #{}", pr.number));
        let said: Vec<String> = w.reason.clone().filter(|r| !r.is_empty()).into_iter().chain(pr).collect();
        (!said.is_empty()).then(|| said.join(" · "))
    });
    let wait = wait.map(|said| {
        row()
            .w_full()
            .gap(5.0)
            .child(el().pt(3.0).child(ui::icon(&icons::HOURGLASS, 11.0, theme::muted())))
            .child(text(said).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).max_lines(2))
    });
    let body = ui::tap(format!("card/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title))
        .items_stretch()
        .w(width)
        .padding(12.0)
        .radius(8.0)
        .fill(if open { theme::raised() } else { fill })
        .border(1.0, if open { theme::accent().alpha(0.6) } else { edge })
        .hover_fill(theme::raised())
        .hover_border(if open { theme::accent().alpha(0.6) } else { theme::line_strong() })
        .child(
            col()
                .grow(1.0)
                .w(0.0)
                .gap(4.0)
                .child(top)
                .child(title)
                .children(reason.map(|e| e.mt(4.0)))
                .children(wait)
                .children((!t.todos.is_empty()).then(|| todos(t, 5).mt(4.0)))
                .children(foot(t, &at, asked, copied).map(|e| e.mt(4.0))),
        );
    let made = relations.progress(t).filter(|p| p.total > 0);
    let bar = made.map(|p| badges::progress(p.done, p.total, width - 2.0).pin(Some(0.0), None, None, Some(0.0)));
    movable(body.clip_rounded(8.0).children(bar), t, width)
}

/// What stands for a task and can be opened, have its menu, and be dragged to a column.
fn movable(e: El, t: &Arc<Task>, width: f32) -> El {
    let (opens, menu, ghost) = (TaskRef::of(t), TaskRef::of(t), t.clone());
    e.on_press(move |s: &mut State| s.open_task(opens.clone()))
        .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| {
            s.over = Some(Over::CardMenu(menu.clone(), [p.x, p.y]));
        })
        .drag_payload(TaskRef::of(t))
        .drag_preview(move |_: &State| ghost_of(&ghost, width))
        .drag_preview_opacity(0.92)
        .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.kanban.drop = None)
}

/// What is under the pointer while a card is dragged.
fn ghost_of(t: &Task, width: f32) -> El {
    col()
        .w(width)
        .padding(12.0)
        .gap(4.0)
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::line_strong())
        .shadow(8.0, 24.0, rune::Color::BLACK.alpha(0.4))
        .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
        .child(text(t.title.clone()).font(type_::BODY).color(theme::fg()).w_full().wrap())
}

/// Why a task needs a person.
pub fn reason(why: &str, lines: usize) -> El {
    let said = text(why.to_owned()).font(type_::SMALL).color(theme::amber_ink()).w_full();
    let said = if lines == 0 { said.wrap().selectable(true) } else { said.max_lines(lines) };
    col().w_full().px(8.0).py(6.0).radius(6.0).fill(theme::status(Status::NeedsAttention).alpha(0.08)).child(said)
}

/// The agent's todo list, its first `most`.
pub fn todos(t: &Task, most: usize) -> El {
    let more = t.todos.len().saturating_sub(most);
    let lines = t.todos.iter().take(most).map(|todo| {
        let (mark, ink) = match todo.status.as_str() {
            "completed" => ("✓", theme::faint()),
            "in_progress" => ("◐", theme::fg()),
            _ => ("○", theme::muted()),
        };
        let said = text(todo.text.clone()).font(type_::SMALL).color(ink).w(0.0).grow(1.0).truncate();
        let said = if todo.status == "completed" { said.strike(0, todo.text.len(), None) } else { said };
        row().w_full().gap(6.0).child(text(mark).font(type_::SMALL).color(ink).w(10.0)).child(said)
    });
    let more = (more > 0).then(|| text(format!("({more} more item{})", if more == 1 { "" } else { "s" })).font(type_::SMALL).color(theme::faint()));
    col().role("list").label("Todo list").w_full().children(lines).children(more)
}

/// The number a pull request has in its address, as `#12`.
pub fn pr_label(url: &str) -> String {
    url.trim_end_matches('/').rsplit('/').next().filter(|n| n.parse::<u64>().is_ok()).map_or_else(|| "PR".to_owned(), |n| format!("#{n}"))
}

/// What the checks of its pull request came to, in a word and its colour.
pub fn checks(t: &Task) -> Option<(&'static str, rune::Color)> {
    match t.pr_checks.as_ref()?.outcome.as_str() {
        "passed" => Some(("Checks passed", theme::green())),
        "failed" => Some(("Checks failed", theme::red())),
        "pending" => Some(("Checks running", theme::amber())),
        _ => None,
    }
}

pub fn cost(usd: f64) -> Option<String> {
    (usd > 0.0).then(|| format!("${usd:.2}"))
}

fn foot(t: &Task, at: &str, asked: &Said, copied: bool) -> Option<El> {
    let made = badges::artifacts(at, t, asked, copied);
    let spent = cost(t.cost_usd).map(|c| text(c).font(type_::FAINT).color(theme::faint()));
    (!made.is_empty() || spent.is_some())
        .then(|| row().w_full().items_center().gap(8.0).child(row().w(0.0).grow(1.0).items_center().gap(8.0).clip_rounded(0.0).children(made)).children(spent))
}

/// What is ready for merge, under its button.
pub fn queue(s: &State) -> El {
    let columns = columns(s);
    let cards = columns.of(QUEUE);
    let line = |t: &Arc<Task>| {
        let e = ui::tap(format!("queue/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title))
            .w_full()
            .gap(8.0)
            .px(8.0)
            .py(6.0)
            .radius(6.0)
            .hover(theme::hover())
            .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
            .child(text(t.title.clone()).font(type_::BODY).color(theme::fg()).w(0.0).grow(1.0).wrap());
        // It covers columns that the task may be on its way to.
        movable(e, t, COLUMN - 16.0).on_payload_drag_start(|s: &mut State, _, _: &mut Tx| s.over = None)
    };
    let none = cards.is_empty().then(|| {
        text("Drop a task here to have its agent merge it").font(type_::SMALL).color(theme::faint()).align(Align::Center).w_full().wrap().px(8.0).py(20.0)
    });
    ui::popover("queue", "board/queue", Side::Bottom, Align::Start, 290.0)
        .role("dialog")
        .label("Ready for merge")
        .child(
            row()
                .w_full()
                .px(8.0)
                .py(4.0)
                .child(text("Ready for merge").font(TextStyle::new(12.5, 500.0)).color(theme::fg()))
                .child(spacer())
                .child(text("top merges first").font(type_::FAINT).color(theme::faint())),
        )
        .children(cards.iter().map(line))
        .children(none)
}

/// A card's menu: where it can go, and its star.
pub fn card_menu(s: &State, t: &TaskRef, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let closes = |s: &mut State, _: &mut Tx| {
        if matches!(s.over, Some(Over::CardMenu(..))) {
            s.over = None;
        }
    };
    let mut menu = Menu::new("card-menu").label(format!("{} {}", task.key, task.title)).at(x, y).open(true).min_width(200.0).on_close_tx(closes);
    let from = if task.status == QUEUE { "board/queue".to_owned() } else { format!("card/{}/{}", t.host, t.id) };
    menu = menu.focus_return(from).group_label(format!("Move {} to", task.key));
    for status in kanban::COLUMNS.into_iter().filter(|c| *c != Status::Done).flat_map(|c| if c == Status::InReview { vec![c, QUEUE] } else { vec![c] }) {
        let to = Move::to(t.clone(), status);
        let item = MenuItem::new(status_label(status))
            .key(format!("move/{}", status_label(status)))
            .lead(ui::status_icon(status, 13.0))
            .checked(task.status == status);
        menu = menu.item(item.on_select_tx(move |s: &mut State, _: &mut Tx| {
            s.over = None;
            if s.task(&to.task).is_some_and(|t| t.status != to.to) {
                start(s, to.clone());
            }
        }));
    }
    menu = menu.separator().group_label("Complete as");
    for (how, label) in ENDS {
        let to = Move { resolution: Some(how), ..Move::to(t.clone(), Status::Done) };
        let on = task.status == Status::Done && task.resolution.as_deref().unwrap_or("done") == how;
        let item = MenuItem::new(label).key(format!("end/{how}")).lead(ui::status_icon(Status::Done, 13.0)).checked(on);
        menu = menu.item(item.on_select_tx(move |s: &mut State, _: &mut Tx| start(s, to.clone())));
    }
    let (starred, who) = (task.starred, t.clone());
    let star = MenuItem::new(if starred { "Remove star" } else { "Star" }).key("star").icon(&icons::STAR);
    menu.separator()
        .item(star.on_select_tx(move |s: &mut State, _: &mut Tx| {
            s.over = None;
            s.update_task(&who, json!({ "starred": !starred }));
        }))
        .build_overlay(&ui::kit(), layer);
}

fn named(task: &Task) -> String {
    format!("{} {}", task.key, task.title)
}

/// The buttons of a question. A key that is pressed as it comes up answers with `first`: whether to go on.
fn asks(key: &str, go: &str, first: bool, act: impl Fn(&mut State) + 'static) -> El {
    let focus = |button: El, on: bool| if on { button.autofocus() } else { button };
    let cancel = ui::button(format!("{key}/cancel"), "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over);
    let go = ui::button(format!("{key}/go"), go, Kind::Primary, Look::default()).on_press(move |s: &mut State| act(s));
    row().w_full().justify_end().gap(8.0).child(focus(cancel, !first)).child(focus(go, first))
}

/// Asks whether to move a task whose agent has todos left.
pub fn held(s: &State, m: &Move) -> Option<El> {
    let task = s.task(&m.task)?;
    let left = held_todos(task, m.to);
    let one = left.len() == 1;
    let these = if one { "This item isn't".to_owned() } else { format!("These {} items aren't", left.len()) };
    let ends = if one { "it, or drop it from its list if it no longer applies" } else { "them, or drop them from its list if they no longer apply" };
    let items = left.iter().map(|t| {
        let (mark, ink) = if t.status == "in_progress" { ("◐", theme::fg()) } else { ("○", theme::muted()) };
        row()
            .w_full()
            .gap(8.0)
            .child(text(mark).font(type_::BODY).color(ink))
            .child(text(t.text.clone()).font(type_::BODY).color(theme::fg()).w(0.0).grow(1.0).wrap())
    });
    let body = vec![
        ui::prose(format!("{} stays In progress until its agent's todo list is complete. {these} done:", named(task))),
        col().w_full().gap(4.0).children(items),
        ui::prose(format!("Its agent can finish {ends}. You can move it to {} anyway.", status_label(m.to))),
    ];
    let to = Move { anyway: true, ..m.clone() };
    Some(ui::dialog("held", "The todo list isn't complete", 448.0, body, asks("held", "Move anyway", true, move |s| start(s, to.clone())), State::close_over))
}

/// Asks whether to call a task done whose branch isn't merged. It comes by itself, once the host has said so, so a key
/// meant for something else mustn't say yes.
pub fn unmerged(s: &State, m: &Move) -> Option<El> {
    let task = s.task(&m.task)?;
    let base = task.base_branch.clone().or_else(|| s.project_of(task)?.base_branch.clone()).unwrap_or_else(|| "its base branch".into());
    let pr = task.pr_url.as_ref().map_or_else(String::new, |url| format!(" (its pull request {} isn't merged)", pr_label(url)));
    let said = format!(
        "{} has work that isn't merged into {base}{pr}. Moving it to Done doesn't merge it: Ready for merge has its agent do that. Its branch and worktree are kept.",
        named(task)
    );
    let to = m.clone();
    let done = move |s: &mut State| {
        s.over = None;
        go(s, &to);
    };
    let body = vec![ui::prose(said)];
    Some(ui::dialog("unmerged", "Move to Done without merging?", 448.0, body, asks("unmerged", "Move to Done", false, done), State::close_over))
}
