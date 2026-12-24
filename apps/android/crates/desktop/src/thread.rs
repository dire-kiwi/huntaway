//! A task's thread (apps/web/src/components/task/thread): a list held at its foot that mounts only what shows. A line is
//! built once for each version of what it draws, so a reply streaming in costs its own line and no other.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::ThreadView;
use huntaway_client::logic::board::{agent_waiting, background_idle};
use huntaway_client::logic::message::{Segment, segments, user_text};
use huntaway_client::logic::rows::{Rows, same_thread};
use huntaway_client::logic::thread::meta;
use huntaway_client::logic::timeline::{Line, number, timeline};
use huntaway_client::model::{Item, Status, Task};
use rune::tok::TextStyle;
use rune::{Cx, El, GrowthSpec, ScrollSpec, Tx, col, el, memo, row, text};

use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown, requests, review, tools};

/// The width of a thread's column with its margins: the composer is as wide, and what is said a margin narrower.
pub const COLUMN: f32 = 768.0;
const SIDE: f32 = 20.0;
/// How far up the thread the way back to its foot shows, and how near its top older messages load.
const AWAY: f32 = 400.0;
const NEAR_TOP: f32 = 800.0;

/// What stands in the place of a thread nothing was said in yet.
fn nothing(t: &Task) -> &'static str {
    match (review::kind(t), t.task_type.as_deref()) {
        (Some(review::Of::Review), _) => "No review has run yet.",
        (Some(review::Of::Summary), _) => "No summary has been written yet.",
        (Some(review::Of::Step), _) => "This step hasn't run yet.",
        (None, Some("assistant")) => {
            "This is your assistant: one conversation that lasts, outside every project. Ask it anything; it hands code work to project tasks."
        }
        (None, Some("pens")) => {
            "This thread keeps your pens: the tabs over the profile's board. Tell it what you're working on, or what to park, and it puts those tasks in \
             pens, makes, renames and orders them, and hides the ones you're not on."
        }
        (None, Some("pen")) => {
            "This is the pen's own thread: one conversation that lasts, about the tasks in this pen. Its agent can say how they're going, add tasks to the \
             pen, start or chase them, and keep notes on what the pen is for."
        }
        (None, Some("stack")) => {
            "This is the stack's own thread: one conversation that lasts, about the stack as a whole. Ask it to restack the levels onto each other, push \
             them or put their pull requests right; the levels' agents hand it that work too."
        }
        _ => "No agent has worked on this yet. Press Start or send instructions below; the task description is included automatically.",
    }
}

#[derive(Default)]
pub struct Ui {
    /// The one task whose thread is open, and what is folded open in it.
    of: Option<TaskRef>,
    opened: HashSet<String>,
    away: bool,
    lines: RefCell<Option<Rc<Shown>>>,
}

/// The lines of a thread as it was last drawn, and the thread.
struct Shown {
    task: TaskRef,
    of: Arc<ThreadView>,
    rows: Rows<Line>,
}

impl Ui {
    fn lines(&self, t: &TaskRef, view: &Arc<ThreadView>) -> Rc<Shown> {
        let mut kept = self.lines.borrow_mut();
        let was = kept.as_ref().filter(|k| k.task == *t);
        if let Some(was) = was.filter(|w| same_thread(&w.of, view)) {
            return was.clone();
        }
        let rows = Rows::next(timeline(&view.items, &view.requests), was.map(|w| &w.rows));
        kept.insert(Rc::new(Shown { task: t.clone(), of: view.clone(), rows })).clone()
    }

    fn open(&self, t: &TaskRef, id: &str) -> bool {
        self.of.as_ref() == Some(t) && self.opened.contains(id)
    }

    /// What is folded open of `line`, as a number that changes with it.
    fn folds(&self, t: &TaskRef, line: &Line) -> u64 {
        let on = |id: &str| u64::from(self.open(t, id));
        match line {
            Line::Tools(calls) => calls.iter().fold(on(&format!("{}/all", line.key())), |sum, c| sum.wrapping_mul(31).wrapping_add(on(&c.id) + 1)),
            _ => on(line.key()),
        }
    }
}

/// Folds a line of the thread open or shut.
pub fn toggle(s: &mut State, t: &TaskRef, id: &str) {
    let ui = &mut s.thread;
    if ui.of.as_ref() != Some(t) {
        (ui.of, ui.opened) = (Some(t.clone()), HashSet::new());
    }
    if !ui.opened.remove(id) {
        ui.opened.insert(id.to_owned());
    }
}

/// What the list draws after the thread's lines.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Tail {
    None,
    Preview,
    Working,
    /// The agent waits, for this.
    Waiting(String),
}

pub fn list_key(t: &TaskRef) -> String {
    format!("thread/{}/{}", t.host, t.id)
}

pub fn view(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32, _: &mut Cx<State>) -> El {
    let fill = || col().key("thread").w_full().grow(1.0).min_h(0.0);
    let middle = |e: El| fill().center().px(32.0).child(e);
    let Some(view) = s.threads.get(t) else { return middle(ui::spinner(20.0, theme::accent())) };
    if let Some(why) = &view.failed {
        return middle(ui::error_text(why).w(360.0));
    }
    if !view.loaded {
        return middle(ui::spinner(20.0, theme::accent()));
    }
    let shown = s.thread.lines(t, view);
    let writing = view.preview.as_deref().is_some_and(|p| !p.is_empty());
    let tail = match () {
        () if writing => Tail::Preview,
        () if !task.running || background_idle(task) => Tail::None,
        () => match agent_waiting(task) {
            Some(w) => Tail::Waiting(w.reason.clone().unwrap_or_else(|| "something it started".into())),
            None => Tail::Working,
        },
    };
    let inner = width.min(COLUMN) - 2.0 * SIDE;
    if shown.rows.rows.is_empty() && !view.older && tail == Tail::None {
        return middle(ui::prose(nothing(task)).align(rune::Align::Center).w(420.0));
    }
    let list = list_key(t);
    let near = t.clone();
    let body = ui::scroller(list.clone())
        .grow(1.0)
        .role("log")
        .label("Thread")
        .scroll(ScrollSpec { stick_bottom: true })
        .selection_group(true)
        .on_scroll_tail_gap(AWAY, |s: &mut State, far| s.thread.away = far)
        .on_near_top_if(NEAR_TOP, move |s: &mut State, top| {
            if top {
                s.older(&near);
            }
            false
        })
        .child(lines(t, task, shown, view, tail, inner).py(16.0));
    let jump = s.thread.away.then(|| {
        ui::tap("thread/latest", "Jump to the latest")
            .key("thread/latest")
            .center()
            .pin(None, None, Some(12.0), Some(20.0))
            .size(32.0, 32.0)
            .radius(16.0)
            .fill(theme::raised())
            .border(1.0, theme::line_strong())
            .hover(theme::hover())
            .shadow(4.0, 12.0, rune::Color::BLACK.alpha(0.3))
            .help("Jump to the latest")
            .child(ui::icon(&icons::ARROW_DOWN, 15.0, theme::fg()))
            .on_press(move |_: &mut State, tx: &mut Tx| tx.scroll_to_bottom(list.clone()))
    });
    fill().child(body).children(jump)
}

fn lines(t: &TaskRef, task: &Arc<Task>, shown: Rc<Shown>, view: &Arc<ThreadView>, tail: Tail, width: f32) -> El {
    let first = usize::from(view.older);
    let last = shown.rows.rows.len();
    let count = first + last + usize::from(tail != Tail::None);
    let (keys, view, t, task) = (shown.clone(), view.clone(), t.clone(), task.clone());
    let tail_key = if tail == Tail::Preview { "preview" } else { "working" };
    col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
        count,
        64.0,
        move |_: &State, i| match i.checked_sub(first) {
            None => "older".into(),
            Some(i) if i < last => keys.rows.rows[i].0.key().to_owned().into(),
            Some(_) => tail_key.into(),
        },
        move |s: &State, i| {
            let e = match i.checked_sub(first) {
                None => earlier(&t, view.loading_older),
                Some(i) if i < last => one(s, &t, &task, &shown.rows.rows[i], width),
                Some(_) => match &tail {
                    Tail::Preview => col().w_full().busy(true).child(markdown::view(view.preview.as_deref().unwrap_or_default(), width, true)),
                    Tail::Waiting(why) => at_work(&format!("Waiting: {why}")),
                    _ => at_work("Working…"),
                },
            };
            let row = row().w_full().justify_center().py(8.0).child(el().w(width).child(e.w_full()));
            if i < first { row.no_scroll_anchor() } else { row }
        },
    )
}

fn one(s: &State, t: &TaskRef, task: &Task, (line, version): &(Line, u64), width: f32) -> El {
    let key = line.key();
    let form = if let Line::Request(r) = line { requests::version(s, t, r) } else { 0 };
    let tree = matches!(line, Line::Tools(_)).then_some(task.worktree_path.as_deref()).flatten();
    let folds = s.thread.folds(t, line);
    let id = format!("{}/{}/{key}", t.host, t.id);
    memo(id, (version, folds, form, tree, theme::dark(), width.to_bits()), || match line {
        Line::User(it) => bubble(it),
        Line::Text(it) => said(&it.text, width),
        Line::Thinking(it) => thinking(t, it, s.thread.open(t, key)),
        Line::Tools(calls) => {
            let all = s.thread.open(t, &format!("{key}/all"));
            tools::group(t, key, calls, tree, all, |id| s.thread.open(t, id))
        }
        Line::Notice(it) => notice(t, it, s.thread.open(t, key)),
        Line::Report(it) => report(it, width),
        Line::Compact(it, end) => compact(t, it, end.as_deref(), s.thread.open(t, key), width),
        Line::TurnEnd(it) => turn_end(it),
        Line::Request(r) => requests::card(s, t, r, width),
    })
}

fn earlier(t: &TaskRef, busy: bool) -> El {
    let t = t.clone();
    let title = if busy { "Loading earlier messages…" } else { "Load earlier messages" };
    let button = ui::button("thread/older", title, Kind::Ghost, Look { busy, ..Look::default() }).on_press(move |s: &mut State| s.older(&t));
    row().w_full().justify_center().child(button)
}

fn at_work(said: &str) -> El {
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::dot(6.0, theme::status(Status::InProgress)))
        .child(text(said.to_owned()).font(TextStyle::new(12.5, 400.0)).color(theme::muted()).w(0.0).grow(1.0).truncate())
}

fn bubble(it: &Item) -> El {
    let auto = it.metadata.get("auto") == Some(&serde_json::Value::Bool(true));
    let words = text(user_text(&it.text)).font(if auto { type_::BUBBLE.italic() } else { type_::BUBBLE });
    let words = words.color(if auto { theme::muted() } else { theme::fg() }).wrap_anywhere().selectable(true).shrink();
    let shape = row()
        .max_w_frac(0.85)
        .shrink()
        .px(14.0)
        .py(8.0)
        .corners([16.0, 16.0, 6.0, 16.0])
        .fill(if auto { rune::Color::TRANSPARENT } else { theme::raised() })
        .border(1.0, if auto { theme::line() } else { theme::line_strong() })
        .child(words);
    let shape = if it.steered { shape.help("Sent while the agent was working; it read it here") } else { shape };
    row().w_full().justify_end().child(shape)
}

fn said(reply: &str, width: f32) -> El {
    let parts = segments(reply).into_iter().map(|part| match part {
        Segment::Markdown { text, offset } => markdown::view(text, width, false).key(format!("md@{offset}")),
        Segment::A2ui { offset, .. } => text("An interactive reply: open the task on the board in a browser to use it.")
            .key(format!("a2ui@{offset}"))
            .font(type_::SMALL.italic())
            .color(theme::faint())
            .w_full()
            .wrap()
            .py(4.0),
    });
    col().w_full().children(parts)
}

/// A line that folds open to more: its button.
fn fold(t: &TaskRef, id: &str, label: &str, open: bool, inside: Vec<El>) -> El {
    let (t, key) = (t.clone(), id.to_owned());
    ui::tap(format!("{id}/fold"), label)
        .expanded(open)
        .gap(6.0)
        .radius(4.0)
        .hover(theme::hover())
        .children(inside)
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 11.0, theme::faint()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.keep_on_screen(format!("{key}/fold"));
            toggle(s, &t, &key);
        })
}

fn thinking(t: &TaskRef, it: &Item, open: bool) -> El {
    let label = text("Thinking").font(TextStyle::new(12.5, 400.0)).color(theme::faint());
    let head = fold(t, &it.id, "Thinking", open, vec![ui::icon(&icons::BRAIN, 13.0, theme::faint()), label]);
    let body = open.then(|| {
        let said = text(it.text.trim().to_owned()).font(TextStyle::new(12.5, 400.0).lh(19.0)).color(theme::muted()).w_full().wrap().selectable(true);
        row().key("body").w_full().mt(6.0).gap(12.0).child(el().w(2.0).radius(1.0).fill(theme::line())).child(said.w(0.0).grow(1.0))
    });
    col().w_full().items_start().child(head).children(body)
}

fn notice(t: &TaskRef, it: &Item, open: bool) -> El {
    let failed = it.level == "error";
    let ink = match it.level.as_str() {
        "error" => theme::red(),
        "warn" | "warning" => theme::amber(),
        _ => theme::faint(),
    };
    let mark = if failed { ui::icon(&icons::CIRCLE_ALERT, 12.0, ink) } else { ui::dot(4.0, ink) };
    let mark = row().center().w(12.0).h(18.0).child(mark);
    let words = text(it.text.clone()).font(type_::SMALL).color(ink).shrink().wrap();
    let Some(detail) = it.detail.as_deref().filter(|d| !d.is_empty()) else {
        return row().w_full().gap(6.0).child(mark).child(words.selectable(true));
    };
    let head = fold(t, &it.id, &it.text, open, vec![mark, words]).max_w_full();
    col().w_full().items_start().child(head).children(open.then(|| tools::code(detail, failed).key("detail").mt(6.0)))
}

fn report(it: &Item, width: f32) -> El {
    let of = |key, or| meta(it, key).unwrap_or(or);
    let outcome = of("outcome", "reported");
    let edge = match outcome {
        "failed" => theme::red().alpha(0.3),
        "asked" => theme::status(Status::NeedsAttention).alpha(0.4),
        _ => theme::line(),
    };
    let says = if outcome == "asked" { "is waiting for you" } else { outcome };
    let title = text(format!("Routine {} {says}", of("automation", "?"))).font(type_::SMALL).color(theme::muted()).w_full().truncate();
    col().w_full().gap(4.0).px(14.0).py(10.0).radius(8.0).border(1.0, edge).child(title).child(markdown::view(of("text", &it.text), width - 28.0, false))
}

fn seconds(ms: Option<f64>) -> Option<String> {
    ms.map(|ms| format!("{:.1}s", ms / 1000.0))
}

fn price(it: &Item) -> Option<String> {
    number(it, "total_cost_usd").map(|usd| format!("${usd:.3}"))
}

/// Words in the middle of a line across the thread.
fn ruled(middle: El) -> El {
    let line = || el().w(0.0).grow(1.0).h(1.0).fill(theme::line());
    row().w_full().items_center().gap(8.0).child(line()).child(middle).child(line())
}

fn turn_end(it: &Item) -> El {
    let how = meta(it, "subtype").filter(|s| *s != "success");
    let bad = !it.interrupted && (!it.ok || how.is_some());
    let turns = number(it, "num_turns").map(|n| format!("{n} turn{}", if n == 1.0 { "" } else { "s" }));
    let what = match () {
        () if it.interrupted => "Interrupted".to_owned(),
        () if bad => format!("Ended: {}", how.unwrap_or("error")),
        () => "Turn complete".to_owned(),
    };
    let bits: Vec<String> = [Some(what), seconds(it.duration_ms), turns, price(it)].into_iter().flatten().collect();
    let ink = if bad { theme::red() } else { theme::faint() };
    let line = ruled(text(bits.join(" · ")).font(TextStyle::new(11.5, 400.0)).color(ink));
    let why = it.error.as_ref().filter(|_| bad).map(|why| ui::error_text(why).key("why").align(rune::Align::Center));
    col().w_full().gap(6.0).child(line).children(why)
}

fn compact(t: &TaskRef, it: &Item, end: Option<&Item>, open: bool, width: f32) -> El {
    let count = |n: f64| if n >= 1000.0 { format!("{:.0}k", n / 1000.0) } else { format!("{n}") };
    let before = it.tokens_before.or_else(|| number(it, "pre_tokens")).map(count);
    let after = number(it, "post_tokens").or_else(|| number(it, "tokens_after")).map(count);
    let tokens = before.map(|b| after.map_or_else(|| format!("{b} tokens"), |a| format!("{b} → {a} tokens")));
    let what = if it.trigger.as_deref() == Some("auto") { "Context full, conversation compacted" } else { "Conversation compacted" };
    let bits: Vec<String> = [Some(what.to_owned()), tokens, seconds(end.and_then(|e| e.duration_ms)), end.and_then(price)].into_iter().flatten().collect();
    let words = text(bits.join(" · ")).font(TextStyle::new(12.0, 400.0)).color(theme::faint());
    let mark = ui::icon(&icons::LAYERS, 12.0, theme::faint());
    let Some(kept) = it.summary.as_deref().filter(|k| !k.is_empty()) else {
        return ruled(row().items_center().gap(6.0).child(mark).child(words));
    };
    let body = open.then(|| {
        let said = markdown::view(kept, width - 24.0, false);
        col().key("kept").w_full().mt(8.0).px(12.0).py(8.0).radius(6.0).fill(theme::panel().alpha(0.6)).border(1.0, theme::line()).child(said)
    });
    col().w_full().child(ruled(fold(t, &it.id, what, open, vec![mark, words]))).children(body)
}
