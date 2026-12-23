//! A task's thread (apps/mobile/src/components/thread.tsx): a list held at its foot that mounts only what shows. A row
//! is built once for each version of what it draws, so a reply streaming in costs its own row and no other.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::ThreadView;
use huntaway_client::logic::board::background_idle;
use huntaway_client::logic::message::{Segment, segments, user_text};
use huntaway_client::logic::pages::DocRef;
use huntaway_client::logic::thread::{Row, meta, short_tool_name, thread_rows, tool_name, tool_summary, tools_summary};
use huntaway_client::model::{Item, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, GrowthSpec, KeyboardDismissMode, ScrollSpec, Tx, col, el, memo, row, spacer, text};

use crate::screens::{markdown, requests};
use crate::state::{Screen, State, TaskRef};
use crate::theme::{self, radius, space, type_};
use crate::{icons, ui};

const SMALL: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
const SMALL_BOLD: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
/// How far up the thread the way back to its foot shows, and how near its top older messages load.
const AWAY: f32 = 500.0;
const NEAR_TOP: f32 = 400.0;

#[derive(Default)]
pub struct Ui {
    own: HashMap<TaskRef, Own>,
    /// The rows of each thread as it was last drawn.
    rows: RefCell<HashMap<TaskRef, Rc<Rows>>>,
}

#[derive(Default)]
struct Own {
    /// The tool runs that are folded open, by row key.
    opened: HashSet<String>,
    /// Scrolled well up from the newest.
    away: bool,
}

struct Rows {
    of: Arc<ThreadView>,
    /// Each row with the version it was last changed in.
    rows: Vec<(Row, u64)>,
    version: u64,
}

impl Rows {
    /// The rows of `view`. Those that draw what they drew in `was` keep their version.
    fn next(view: &Arc<ThreadView>, was: Option<&Rows>) -> Self {
        let version = was.map_or(0, |w| w.version + 1);
        let mut rows: Vec<(Row, u64)> = thread_rows(&view.items, &view.requests).into_iter().map(|r| (r, version)).collect();
        if let Some(was) = was {
            // Threads change at their foot, and grow at their top when older items load: what is in between is new.
            let keep = |(new, old): (&mut (Row, u64), &(Row, u64))| {
                let same = new.0.same(&old.0);
                if same {
                    new.1 = old.1;
                }
                same
            };
            let head = rows.iter_mut().zip(&was.rows).map(keep).take_while(|same| *same).count();
            let _tail = rows[head..].iter_mut().rev().zip(was.rows[head..].iter().rev()).map(keep).take_while(|same| *same).count();
        }
        Self { of: view.clone(), rows, version }
    }

    fn draws(&self, view: &ThreadView) -> bool {
        fn same<T>(a: &[Arc<T>], b: &[Arc<T>]) -> bool {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
        }
        same(&self.of.items, &view.items) && same(&self.of.requests, &view.requests)
    }
}

impl Ui {
    fn rows(&self, t: &TaskRef, view: &Arc<ThreadView>, shown: &HashMap<TaskRef, Arc<ThreadView>>) -> Rc<Rows> {
        let mut kept = self.rows.borrow_mut();
        kept.retain(|t, _| shown.contains_key(t));
        if let Some(rows) = kept.get(t)
            && rows.draws(view)
        {
            return rows.clone();
        }
        let rows = Rc::new(Rows::next(view, kept.get(t).map(Rc::as_ref)));
        kept.insert(t.clone(), rows.clone());
        rows
    }

    fn own(&mut self, t: &TaskRef) -> &mut Own {
        self.own.entry(t.clone()).or_default()
    }

    fn open(&self, t: &TaskRef, key: &str) -> bool {
        self.own.get(t).is_some_and(|o| o.opened.contains(key))
    }
}

/// Folds a tool run open or shut, by its row's key.
pub fn toggle(s: &mut State, t: &TaskRef, key: &str) {
    let opened = &mut s.thread.own(t).opened;
    if !opened.remove(key) {
        opened.insert(key.to_owned());
    }
}

/// What the list draws after the thread's rows.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tail {
    None,
    Preview,
    Working,
}

pub fn view(s: &State, t: &TaskRef, task: &Task, nothing: &str, cx: &mut Cx<State>) -> El {
    let fill = || col().w_full().grow(1.0).min_h(0.0);
    let Some(view) = s.threads.get(t) else { return fill().child(waiting()) };
    if let Some(why) = &view.failed {
        return fill().child(ui::empty(why, None, Some(icons::ALERT_CIRCLE_OUTLINE)));
    }
    if !view.loaded {
        return fill().child(waiting());
    }
    let rows = s.thread.rows(t, view, &s.threads);
    let writing = view.preview.as_deref().is_some_and(|p| !p.is_empty());
    let tail = if writing {
        Tail::Preview
    } else if task.running && !background_idle(task) && task.status != Status::NeedsAttention {
        Tail::Working
    } else {
        Tail::None
    };
    let list = format!("thread/{}/{}", t.host, t.id);
    let body = if rows.rows.is_empty() && !view.older {
        let title = if task.running { "The agent is starting…" } else { nothing };
        let foot = match tail {
            Tail::None => None,
            Tail::Preview => Some(preview(view.preview.as_deref().unwrap_or_default(), cx.window_size().0)),
            Tail::Working => Some(working()),
        };
        fill().child(col().w_full().grow(1.0).justify_center().child(ui::empty(title, None, Some(icons::CHATBUBBLES_OUTLINE)))).children(foot)
    } else {
        let (at, near) = (t.clone(), t.clone());
        fill()
            .key(list.clone())
            .role("log")
            .label("Thread")
            .scroll(ScrollSpec { stick_bottom: true })
            .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
            .on_scroll_tail_gap(AWAY, move |s: &mut State, far| s.thread.own(&at).away = far)
            .on_near_top_if(NEAR_TOP, move |s: &mut State, top| {
                if top {
                    older(s, &near);
                }
                false
            })
            // A short thread stands at the foot too.
            .child(spacer())
            .child(items(t, rows, view, tail, cx.window_size().0).py(space::SM))
    };
    let away = s.thread.own.get(t).is_some_and(|o| o.away);
    let jump = away.then(|| {
        ui::tap("thread/latest", "Jump to the latest")
            .center()
            .pin(None, None, Some(space::MD), Some(space::MD))
            .size(40.0, 40.0)
            .radius(radius::PILL)
            .fill(theme::raised())
            .border(1.0, theme::line_strong())
            .child(ui::icon(icons::ARROW_DOWN, 20.0, theme::fg()))
            .on_press(move |_: &mut State, tx: &mut Tx| tx.scroll_to_bottom(list.clone()))
    });
    fill().child(body).children(jump)
}

fn older(s: &State, t: &TaskRef) {
    if s.threads.get(t).is_some_and(|v| v.older && !v.loading_older) {
        s.older(t);
    }
}

fn items(t: &TaskRef, rows: Rc<Rows>, view: &Arc<ThreadView>, tail: Tail, width: f32) -> El {
    let first = usize::from(view.older);
    let shown = rows.rows.len();
    let count = first + shown + usize::from(tail != Tail::None);
    let version = (rows.version, view.older, tail);
    let (keys, view, t) = (rows.clone(), view.clone(), t.clone());
    col()
        .key("rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            80.0,
            move |_: &State, i| match i.checked_sub(first) {
                None => "older".into(),
                Some(i) if i < shown => keys.rows[i].0.key().into_owned().into(),
                Some(_) => if tail == Tail::Preview { "preview" } else { "working" }.into(),
            },
            move |s: &State, i| match i.checked_sub(first) {
                None => earlier(&t, view.loading_older),
                Some(i) if i < shown => one(s, &t, &rows.rows[i], width),
                Some(_) if tail == Tail::Preview => preview(view.preview.as_deref().unwrap_or_default(), width).streaming(true),
                Some(_) => working(),
            },
        )
        .virtual_rows_version(version)
}

fn one(s: &State, t: &TaskRef, (row, version): &(Row, u64), width: f32) -> El {
    let key = row.key();
    let open = matches!(row, Row::Tools(_)) && s.thread.open(t, &key);
    let form = if let Row::Request(r) = row { s.requests.version(&r.id) } else { 0 };
    let id = format!("{}/{}/{key}", t.host, t.id);
    memo(id, (version, open, form, width.to_bits()), || match row {
        Row::User(it) => bubble(it),
        Row::Text(it) => said(&it.text, width),
        Row::Tools(calls) => tools(t, &key, calls, open),
        Row::Doc(_, doc) => document(&key, doc),
        Row::Notice(it) => notice(it),
        Row::Report(it) => report(it, width),
        Row::Failed(it) => failed(it),
        Row::Request(r) => requests::card(s, t, r, width),
    })
}

fn waiting() -> El {
    row().key("thread/loading").w_full().justify_center().pt(32.0).child(ui::spinner(24.0, theme::accent()))
}

fn earlier(t: &TaskRef, busy: bool) -> El {
    let t = t.clone();
    let look = ui::Look { icon: Some(icons::ARROW_UP), small: true, busy, disabled: false };
    let button = ui::button("thread/older", "Earlier messages", ui::Kind::Ghost, look).on_press(move |s: &mut State| older(s, &t));
    col().w_full().padding(space::MD).no_scroll_anchor().child(button)
}

fn preview(said: &str, width: f32) -> El {
    col()
        .w_full()
        .px(space::LG)
        .py(6.0)
        .gap(4.0)
        .busy(true)
        .child(markdown::view(said, width - 2.0 * space::LG, true))
        .child(ui::spinner(18.0, theme::accent()))
}

fn working() -> El {
    row()
        .w_full()
        .items_center()
        .gap(space::SM)
        .px(space::LG)
        .py(space::SM)
        .child(ui::spinner(18.0, theme::blue()))
        .child(text("The agent is working…").font(type_::FAINT).color(theme::faint()))
}

fn bubble(it: &Item) -> El {
    let words = text(user_text(&it.text)).font(TextStyle::new(16.0, 400.0).lh(22.0)).color(theme::fg()).wrap_anywhere().selectable(true);
    let shape = el()
        .max_w_frac(0.86)
        .shrink()
        .mx(space::MD)
        .my(6.0)
        .px(14.0)
        .py(10.0)
        .corners([18.0, 18.0, 6.0, 18.0])
        .fill(theme::accent().alpha(0.22))
        .child(words.shrink());
    row().w_full().justify_end().child(shape)
}

fn said(reply: &str, width: f32) -> El {
    let parts = segments(reply).into_iter().map(|part| match part {
        Segment::Markdown { text, offset } => markdown::view(text, width - 2.0 * space::LG, false).key(format!("md@{offset}")),
        Segment::A2ui { offset, .. } => text("An interactive reply: open the task on the board in a browser to use it.")
            .key(format!("a2ui@{offset}"))
            .font(type_::FAINT.italic())
            .color(theme::faint())
            .w_full()
            .wrap()
            .py(4.0),
    });
    col().w_full().px(space::LG).py(6.0).children(parts)
}

fn tool_color(status: &str) -> Color {
    match status {
        "running" => theme::blue(),
        "completed" => theme::muted(),
        "failed" | "denied" => theme::red(),
        _ => theme::faint(),
    }
}

fn tool_line(call: &Item) -> El {
    row()
        .w_full()
        .items_center()
        .gap(space::SM)
        .py(3.0)
        .child(text(short_tool_name(&tool_name(call)).to_owned()).font(SMALL_BOLD).color(tool_color(&call.status)))
        .child(text(tool_summary(call)).font(SMALL).color(theme::faint()).grow(1.0).truncate())
}

fn tools(t: &TaskRef, key: &str, calls: &[Arc<Item>], open: bool) -> El {
    let summary = tools_summary(calls);
    let ink = |calm: Color| if summary.failed > 0 { theme::red() } else { calm };
    let mark = if summary.running { ui::spinner(16.0, theme::blue()) } else { ui::icon(icons::CONSTRUCT_OUTLINE, 15.0, ink(theme::faint())) };
    let shape = |e: El| e.mx(space::MD).my(3.0).radius(radius::SM).fill(theme::panel()).border(1.0, theme::line());
    let head = |e: El| e.items_center().gap(space::SM).min_h(40.0).px(space::MD).child(mark);
    if let [only] = calls {
        return col().w_full().child(shape(head(row())).child(tool_line(only).grow(1.0).shrink()));
    }
    let last = calls.last().filter(|_| !open).map_or_else(String::new, |c| format!("{} {}", short_tool_name(&tool_name(c)), tool_summary(c)));
    let (t, id) = (t.clone(), key.to_owned());
    let tap = head(ui::tap(format!("{key}/fold"), summary.label.clone()))
        .w_full()
        .expanded(open)
        .child(text(summary.label.clone()).font(SMALL_BOLD).color(ink(theme::muted())))
        .child(text(last).font(SMALL).color(theme::faint()).grow(1.0).truncate())
        .child(ui::icon(if open { icons::CHEVRON_UP } else { icons::CHEVRON_DOWN }, 14.0, theme::faint()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.keep_on_screen(format!("{id}/fold"));
            toggle(s, &t, &id);
        });
    let list = open.then(|| {
        col()
            .w_full()
            .child(el().w_full().h(1.0).fill(theme::line()))
            .child(col().w_full().px(space::MD).pt(6.0).pb(space::SM).children(calls.iter().map(|c| tool_line(c).key(c.id.clone()))))
    });
    col().w_full().child(shape(col().child(tap).children(list)))
}

fn document(key: &str, doc: &DocRef) -> El {
    let page = doc.page.clone();
    let what = doc.version.map_or_else(|| "Document".to_owned(), |v| format!("Document · version {v}"));
    let card = ui::tap(format!("{key}/open"), format!("Document {}", doc.slug))
        .role("link")
        .mx(space::MD)
        .my(4.0)
        .padding(space::MD)
        .gap(space::SM)
        .radius(radius::MD)
        .fill(theme::panel())
        .press_fill(theme::panel2())
        .border(1.0, theme::accent().alpha(0.5))
        .child(ui::icon(icons::DOCUMENT_TEXT, 22.0, theme::accent()))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(doc.slug.clone()).font(type_::TITLE).color(theme::fg()).truncate())
                .child(text(what).font(type_::FAINT).color(theme::faint())),
        )
        .child(ui::icon(icons::CHEVRON_FORWARD, 16.0, theme::faint()))
        .on_press(move |s: &mut State| s.open(Screen::Page(page.clone())));
    col().w_full().child(card)
}

fn notice(it: &Item) -> El {
    let ink = match it.level.as_str() {
        "error" => theme::red(),
        "warning" => theme::amber(),
        _ => theme::faint(),
    };
    text(it.text.clone()).font(type_::FAINT).color(ink).w_full().px(space::LG).py(4.0).max_lines(4)
}

fn report(it: &Item, width: f32) -> El {
    let of = |key, or| meta(it, key).unwrap_or(or);
    let title = format!("{} · {}", of("automation", "A routine"), of("outcome", "reported"));
    let words = markdown::view(of("text", &it.text), width - 4.0 * space::MD, false);
    col().w_full().child(ui::card().child(text(title).font(type_::LABEL).color(theme::muted()).truncate()).child(words))
}

fn failed(it: &Item) -> El {
    let why = it.error.as_deref().unwrap_or("The run failed.");
    let line = row()
        .w_full()
        .gap(space::SM)
        .child(ui::icon(icons::ALERT_CIRCLE, 18.0, theme::red()))
        .child(col().grow(1.0).shrink().child(ui::error_text(why).selectable(true)));
    col().w_full().child(ui::card().border(1.0, theme::red().alpha(0.5)).child(line))
}
