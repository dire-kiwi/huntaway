//! A task's thread (apps/web/src/components/task/thread): a list held at its foot that mounts only what shows. A line is
//! built once for each version of what it draws, so a reply streaming in costs its own line and no other.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::ThreadView;
use huntaway_client::logic::agents::{Subagent, subagents};
use huntaway_client::logic::badges::wait_title;
use huntaway_client::logic::board::{agent_waiting, background_idle};
use huntaway_client::logic::fold::{Turn, finished_turns, fold};
use huntaway_client::logic::links::{kept_image, kept_page};
use huntaway_client::logic::message::{Attached, Segment, clicks_of, segments, split_attachments};
use huntaway_client::logic::rows::{Rows, same_thread};
use huntaway_client::logic::thread::{meta, tool_name};
use huntaway_client::logic::time::Zone;
use huntaway_client::logic::timeline::{Line, draws, lines_of, message_id, number, timeline};
use huntaway_client::logic::turns::{Turns, has_turns};
use huntaway_client::model::{AgentWait, Item, Status, Task};
use rune::tok::TextStyle;
use rune::{Cx, El, GrowthSpec, ScrollSpec, Tx, col, el, memo, row, text};

use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{agents, attach, cards, icons, interactive, markdown, requests, review, rewind, tools};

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

type Agents = (Arc<ThreadView>, bool, Rc<Vec<Subagent>>);

#[derive(Default)]
pub struct Ui {
    /// The one task whose thread is open, and what is folded open in it.
    of: Option<TaskRef>,
    opened: HashSet<String>,
    /// The subagent whose thread is read in place of the task's.
    viewing: Option<String>,
    away: bool,
    /// The lines last drawn, of the task's thread and of its subagents' by their ids.
    lines: RefCell<HashMap<Option<String>, Rc<Shown>>>,
    agents: RefCell<Option<Agents>>,
}

/// The lines of a thread as it was last drawn, and the thread.
pub struct Shown {
    task: TaskRef,
    of: Arc<ThreadView>,
    /// The turns whose steps show, where finished ones are folded.
    turns: Option<HashSet<String>>,
    pub rows: Rows<Line>,
}

/// A learning subject's thread, whose turns are always folded.
fn learning(task: &Task) -> bool {
    task.task_type.as_deref() == Some("learning")
}

impl Ui {
    /// The lines of `parent`'s thread, or of the task's own.
    pub fn lines(&self, s: &State, t: &TaskRef, view: &Arc<ThreadView>, parent: Option<&str>) -> Rc<Shown> {
        let learns = s.task(t).is_some_and(|task| learning(task));
        let turns = (learns || s.experiment("fold_turns")).then(|| {
            let of_turn = |id: &String| id.strip_prefix("turn:").map(str::to_owned);
            self.opened.iter().filter(|_| self.of.as_ref() == Some(t)).filter_map(of_turn).collect()
        });
        let mut kept = self.lines.borrow_mut();
        kept.retain(|_, k| k.task == *t);
        let at = parent.map(str::to_owned);
        let was = kept.get(&at);
        if let Some(was) = was.filter(|w| w.turns == turns && same_thread(&w.of, view)) {
            return was.clone();
        }
        let lines = lines_of(&view.items, &view.requests, parent);
        let lines = match &turns {
            Some(opened) => fold(lines, learns, opened),
            None => lines,
        };
        let shown = Rc::new(Shown { task: t.clone(), of: view.clone(), turns, rows: Rows::next(lines, was.map(|w| &w.rows)) });
        kept.insert(at, shown.clone());
        shown
    }

    /// The thread's subagents.
    pub fn subagents(&self, view: &Arc<ThreadView>, running: bool) -> Rc<Vec<Subagent>> {
        let mut kept = self.agents.borrow_mut();
        if let Some((_, _, all)) = kept.as_ref().filter(|(of, ran, _)| *ran == running && Arc::ptr_eq(of, view)) {
            return all.clone();
        }
        kept.insert((view.clone(), running, Rc::new(subagents(view, running)))).2.clone()
    }

    pub fn open(&self, t: &TaskRef, id: &str) -> bool {
        self.of.as_ref() == Some(t) && self.opened.contains(id)
    }

    /// What `t` has open, with nothing left of another task's.
    fn on(&mut self, t: &TaskRef) -> &mut Self {
        if self.of.as_ref() != Some(t) {
            *self = Self { of: Some(t.clone()), ..Self::default() };
        }
        self
    }

    pub fn viewing(&self, t: &TaskRef) -> Option<&str> {
        self.viewing.as_deref().filter(|_| self.of.as_ref() == Some(t))
    }

    pub fn view(&mut self, t: &TaskRef, id: Option<String>) {
        let ui = self.on(t);
        (ui.viewing, ui.away) = (id, false);
    }

    /// The task was left: it opens on its own thread.
    pub fn left(&mut self) {
        self.viewing = None;
    }

    /// What is folded open of `line`, as a number that changes with it.
    fn folds(&self, t: &TaskRef, line: &Line) -> u64 {
        let on = |id: &str| u64::from(self.open(t, id));
        match line {
            Line::Tools(calls) => calls.iter().fold(on(&format!("{}/all", line.key())), |sum, c| sum.wrapping_mul(31).wrapping_add(on(&c.id) + 1)),
            // The clicks in it, each with what it sent the agent.
            Line::User(it) if it.text.contains("a2ui-action") => (0..64).fold(0, |sum, i| sum << 1 | on(&format!("{}#{i}", it.id))),
            _ => on(line.key()),
        }
    }
}

/// Folds a line of the thread open or shut.
pub fn toggle(s: &mut State, t: &TaskRef, id: &str) {
    let ui = s.thread.on(t);
    if !ui.opened.remove(id) {
        ui.opened.insert(id.to_owned());
    }
}

/// Unfolds subagents of the task's thread, the outermost first, with the turn and the calls that one is among. Says
/// which line of the thread it is in.
pub fn unfold(s: &mut State, t: &TaskRef, outer: &str, all: impl IntoIterator<Item = String>) -> Option<String> {
    let view = s.threads.get(t)?;
    let lines = timeline(&view.items, &view.requests);
    let at = lines.iter().find(|l| matches!(l, Line::Tools(calls) if calls.iter().any(|c| c.id == outer)))?.key().to_owned();
    let learns = s.task(t).is_some_and(|task| learning(task));
    let turn = finished_turns(&lines, learns).into_iter().find(|turn| turn.folded.contains(&at)).map(|turn| turn.key);
    s.thread.on(t).opened.extend(all.into_iter().chain([format!("{at}/all")]).chain(turn));
    Some(at)
}

/// What the list draws after the thread's lines.
#[derive(Clone, PartialEq)]
enum Tail {
    None,
    Preview,
    Working,
    /// The agent waits, for this.
    Waiting(Arc<AgentWait>),
}

pub fn list_key(t: &TaskRef) -> String {
    format!("thread/{}/{}", t.host, t.id)
}

/// The list's key while `agent`'s thread is read in it.
fn key_of(t: &TaskRef, agent: Option<&Subagent>) -> String {
    agent.map_or_else(|| list_key(t), |a| format!("{}/{}", list_key(t), a.id))
}

/// What is said in the lines beside them: a line is drawn again when it changes.
struct Beside {
    task: Arc<Task>,
    agents: Rc<Vec<Subagent>>,
    turns: Option<Rc<Turns>>,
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
    let agent = agents::viewed(s, t);
    let shown = s.thread.lines(s, t, view, agent.as_ref().map(|a| a.id.as_str()));
    let writing = view.preview.as_deref().is_some_and(|p| !p.is_empty());
    let tail = match () {
        () if agent.is_some() => Tail::None,
        () if writing => Tail::Preview,
        () if !task.running || background_idle(task) => Tail::None,
        () => match agent_waiting(task) {
            Some(w) => Tail::Waiting(Arc::new(w.clone())),
            None => Tail::Working,
        },
    };
    let inner = width.min(COLUMN) - 2.0 * SIDE;
    if agent.is_none() && shown.rows.rows.is_empty() && !view.older && tail == Tail::None {
        return middle(ui::prose(nothing(task)).align(rune::Align::Center).w(420.0));
    }
    let list = key_of(t, agent.as_ref());
    let bar = agent.as_ref().map(|a| agents::bar(s, t, a));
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
        .child(lines(s, t, task, shown, view, tail, agent, inner).py(16.0));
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
    fill().children(bar).child(col().w_full().grow(1.0).min_h(0.0).child(body).children(jump))
}

#[expect(clippy::too_many_arguments, reason = "what the list draws, each used once")]
fn lines(s: &State, t: &TaskRef, task: &Arc<Task>, shown: Rc<Shown>, view: &Arc<ThreadView>, tail: Tail, agent: Option<Subagent>, width: f32) -> El {
    // A subagent's thread starts with what it was asked and ends with what came of it.
    let first = usize::from(view.older || agent.is_some());
    let last = shown.rows.rows.len();
    let count = first + last + usize::from(tail != Tail::None || agent.is_some());
    let (keys, view, t) = (shown.clone(), view.clone(), t.clone());
    let turns = has_turns(task).then(|| rewind::turns(s, &t)).and_then(|got| got.is().cloned());
    let beside = Beside { task: task.clone(), agents: agents::of(s, &t), turns };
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
                None => col().w_full().gap(16.0).children(view.older.then(|| earlier(&t, view.loading_older))).children(agent.as_ref().map(agents::opening)),
                Some(i) if i < last => one(s, &t, &beside, &shown.rows.rows[i], width),
                Some(_) => match (&tail, &agent) {
                    (_, Some(a)) => col().w_full().children(agents::ending(a, agents::spoke(&shown.rows.rows), width)),
                    (Tail::Preview, _) => col().w_full().busy(true).child(markdown::view(view.preview.as_deref().unwrap_or_default(), width, true)),
                    (Tail::Waiting(why), _) => waits(why, &s.zone),
                    _ => at_work("Working…"),
                },
            };
            let row = row().w_full().justify_center().py(8.0).child(el().w(width).child(e.w_full()));
            if i < first { row.no_scroll_anchor() } else { row }
        },
    )
}

/// The lines of a subagent, as they show among its caller's. What it asks is asked in the task's own thread.
pub fn inside(s: &State, t: &TaskRef, a: &Subagent, width: f32) -> (Vec<El>, bool) {
    let (Some(view), Some(task)) = (s.threads.get(t), s.task(t)) else { return (Vec::new(), false) };
    let shown = s.thread.lines(s, t, view, Some(&a.id));
    let beside = Beside { task: task.clone(), agents: agents::of(s, t), turns: None };
    let rows = shown.rows.rows.iter().filter(|(l, _)| !matches!(l, Line::Request(_)));
    (rows.map(|one_of| one(s, t, &beside, one_of, width)).collect(), agents::spoke(&shown.rows.rows))
}

fn one(s: &State, t: &TaskRef, beside: &Beside, (line, version): &(Line, u64), width: f32) -> El {
    let key = line.key();
    let form = match line {
        Line::Request(r) => requests::version(s, t, r),
        Line::Suggestions(it) => cards::suggestions_version(s, t, it),
        Line::User(it) => attach::version(s, &t.host, &split_attachments(&it.text).1),
        Line::Text(it) => interactive::version(s, t, &it.text),
        Line::Made(it) => attach::version(s, &t.host, &made(it).into_iter().collect::<Vec<_>>()),
        _ => 0,
    };
    let tree = matches!(line, Line::Tools(_) | Line::Made(_)).then_some(beside.task.worktree_path.as_deref()).flatten();
    let folds = s.thread.folds(t, line);
    let id = format!("{}/{}/{key}", t.host, t.id);
    let calls = match line {
        Line::Tools(calls) => calls.as_slice(),
        Line::Made(call) => std::slice::from_ref(call),
        _ => &[],
    };
    let started: Vec<&Subagent> = beside.agents.iter().filter(|a| calls.iter().any(|c| c.id == a.id)).collect();
    let mark = if let Line::User(it) = line { going_back(t, beside, it) } else { None };
    let running = matches!(line, Line::Turn(_)) && beside.task.running;
    let mut more = DefaultHasher::new();
    (&started, mark.as_ref().map(|(said, _)| *said), running).hash(&mut more);
    markdown::version().hash(&mut more);
    let draw = || match line {
        Line::User(it) => bubble(s, t, it, mark.map(|(_, e)| e)),
        Line::Text(it) => said(s, t, it, width),
        Line::Thinking(it) => thinking(t, it, s.thread.open(t, key)),
        Line::Tools(calls) => {
            let all = s.thread.open(t, &format!("{key}/all"));
            let own = |id: &str| started.iter().find(|a| a.id == id).map(|a| agents::line(s, t, a, width));
            tools::group(t, key, calls, tree, all, |id| s.thread.open(t, id), own)
        }
        Line::Made(call) => match made(call) {
            Some(f) if draws(&tool_name(call)) => page(t, call, f),
            Some(f) => picture(s, t, call, &f, width),
            // As any other call, while it runs and when it failed.
            None => tools::group(t, key, std::slice::from_ref(call), tree, true, |id| s.thread.open(t, id), |_| None),
        },
        Line::Notice(it) => notice(t, it, s.thread.open(t, key)),
        Line::Suggestions(it) => cards::suggestions(s, t, it),
        Line::Report(it) => report(s, t, it, width),
        Line::Compact(it, end) => compact(t, it, end.as_deref(), s.thread.open(t, key), width),
        Line::TurnEnd(it) => turn_end(it),
        Line::Request(r) => requests::card(s, t, r, width),
        Line::Turn(turn) => turn_line(t, turn, running, s.thread.open(t, key)),
    };
    // A subagent that is open has lines of its own, which change without their group's.
    if started.iter().any(|a| s.thread.open(t, &a.id)) {
        return col().key(id).w_full().child(draw());
    }
    memo(id, (version, folds, form, tree, more.finish(), theme::look(), width.to_bits()), draw)
}

/// The way back to before a message, or that it was gone back over.
fn going_back(t: &TaskRef, beside: &Beside, it: &Item) -> Option<(&'static str, El)> {
    let id = message_id(&it.id)? as i64;
    let turn = beside.turns.as_ref()?.turns.iter().find(|turn| turn.message_id == Some(id))?;
    if turn.stale {
        let said = text("rewound").font(TextStyle::new(11.0, 400.0)).color(theme::faint()).help("A rewind went back to before this message");
        return Some(("rewound", said));
    }
    let who = t.clone();
    turn.rewind.ok.then(|| {
        let button = ui::icon_button(format!("rewind/{id}"), "Rewind to here", &icons::HISTORY, 24.0)
            .help("Rewind to here: put the files back to how they were before this message")
            .on_press(move |s: &mut State| rewind::open(s, &who, Some(id)));
        ("back", button)
    })
}

/// A finished turn's steps in one line.
fn turn_line(t: &TaskRef, turn: &Turn, running: bool, open: bool) -> El {
    let (said, bad) = turn.said(running);
    let label = bad.iter().fold(said.clone(), |all, bad| format!("{all} · {bad}"));
    let font = TextStyle::new(12.5, 400.0);
    let dot = |ink, help: &str| ui::dot(6.0, ink).help(help.to_owned());
    let ended = bad.map(|bad| text(format!("· {bad}")).font(font).color(if turn.interrupted() { theme::faint() } else { theme::red() }));
    let inside: Vec<El> = turn
        .waited
        .then(|| dot(theme::amber(), "A step waited for approval"))
        .into_iter()
        .chain(turn.failed.then(|| dot(theme::red(), "A step failed or was refused")))
        .chain([text(said).font(font).color(theme::faint())])
        .chain(ended)
        .collect();
    row().w_full().child(unfolds(t, &turn.key, &label, open, inside).help(if open { "Fold the steps" } else { "Show the steps" }))
}

fn earlier(t: &TaskRef, busy: bool) -> El {
    let t = t.clone();
    let title = if busy { "Loading earlier messages…" } else { "Load earlier messages" };
    let button = ui::button("thread/older", title, Kind::Ghost, Look { busy, ..Look::default() }).on_press(move |s: &mut State| s.older(&t));
    row().w_full().justify_center().child(button)
}

/// What the agent waits for, with the pull request it watches.
fn waits(w: &AgentWait, zone: &Zone) -> El {
    let reason = w.reason.as_deref().filter(|r| !r.is_empty());
    let said = reason.map_or_else(|| if w.pull_request.is_some() { "Waiting".to_owned() } else { "Waiting…".to_owned() }, |r| format!("Waiting: {r}"));
    let font = TextStyle::new(12.5, 400.0);
    let watched = w.pull_request.as_ref().map(|pr| {
        let url = pr.url.clone();
        let label = format!("watching #{}", pr.number);
        let link = ui::tap("wait/pr", label.clone()).key("wait/pr").gap(4.0).hover_brightness(1.4).help(pr.url.clone());
        link.child(text("·").font(font).color(theme::muted()))
            .child(ui::icon(&icons::GIT_PULL_REQUEST, 11.0, theme::muted()))
            .child(text(label).font(font).color(theme::muted()))
            .on_press(move |_: &mut State, tx: &mut Tx| {
                let _opened = tx.open_url(&url);
            })
    });
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::icon(&icons::HOURGLASS, 12.0, theme::muted()))
        .child(text(said).font(font).color(theme::muted()).shrink().truncate().help(wait_title(w, zone)))
        .children(watched)
}

pub fn at_work(said: &str) -> El {
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::dot(6.0, theme::status(Status::InProgress)))
        .child(text(said.to_owned()).font(TextStyle::new(12.5, 400.0)).color(theme::muted()).w(0.0).grow(1.0).truncate())
}

fn bubble(s: &State, t: &TaskRef, it: &Item, mark: Option<El>) -> El {
    let auto = it.metadata.get("auto") == Some(&serde_json::Value::Bool(true));
    let (said, files) = split_attachments(&it.text);
    let (clicks, said) = clicks_of(&said).unwrap_or_else(|| (Vec::new(), said));
    let clicked = clicks.iter().enumerate().map(|(i, click)| {
        let id = format!("{}#{i}", it.id);
        interactive::click(t, &id, click, s.thread.open(t, &id))
    });
    let words = (!said.trim().is_empty()).then(|| {
        let words = text(said).key("said").font(if auto { type_::BUBBLE.italic() } else { type_::BUBBLE });
        words.color(if auto { theme::muted() } else { theme::fg() }).wrap_anywhere().selectable(true)
    });
    let shape = col()
        .gap(8.0)
        .max_w_frac(0.85)
        .shrink()
        .px(14.0)
        .py(8.0)
        .corners([16.0, 16.0, 6.0, 16.0])
        .fill(if auto { rune::Color::TRANSPARENT } else { theme::raised() })
        .border(1.0, if auto { theme::line() } else { theme::line_strong() })
        .children(clicked)
        .children(words)
        .children(attach::list(s, &t.host, &files));
    let shape = if it.steered { shape.help("Sent while the agent was working; it read it here") } else { shape };
    row().w_full().justify_end().items_center().gap(8.0).children(mark).child(shape)
}

fn said(s: &State, t: &TaskRef, it: &Item, width: f32) -> El {
    let parts = segments(&it.text).into_iter().map(|part| match part {
        Segment::Markdown { text, offset } => markdown::view(&text, width, false).key(format!("md@{offset}")),
        Segment::Block { source, closed, offset } => interactive::block(s, t, &it.id, &source, closed, offset, width),
    });
    col().w_full().children(parts)
}

/// The file that a call made, once it has.
fn made(call: &Item) -> Option<Attached> {
    let answer = call.result.as_ref().filter(|_| !matches!(call.status.as_str(), "failed" | "denied"))?;
    if draws(&tool_name(call)) { kept_page(&answer.content) } else { kept_image(&answer.content) }
}

fn titled(call: &Item, or: &str) -> String {
    tools::input(call)["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(or).to_owned()
}

/// How high a picture in the thread is.
const PICTURE: f32 = 288.0;

fn picture(s: &State, t: &TaskRef, call: &Item, f: &Attached, width: f32) -> El {
    let title = titled(call, "Generated image");
    let said = text(title.clone()).key("title").font(type_::SMALL).color(theme::faint()).w_full().truncate();
    col().w_full().items_start().gap(4.0).child(attach::made(s, &t.host, f, &title, (width, PICTURE))).child(said)
}

/// A page that an agent drew. Rune draws none, so it is opened in the browser.
fn page(t: &TaskRef, call: &Item, f: Attached) -> El {
    let title = titled(call, "Page");
    let ((host, file, named), (from, saves)) = ((t.host.clone(), f.clone(), title.clone()), (t.host.clone(), f));
    let look = Look { icon: Some(&icons::EXTERNAL_LINK), ..Look::default() };
    let opens = ui::button(format!("page/{}/open", call.id), "Open in the browser", Kind::Secondary, look);
    let save = ui::icon_button(format!("page/{}/save", call.id), "Download the page", &icons::DOWNLOAD, 26.0);
    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(14.0)
        .py(10.0)
        .radius(8.0)
        .fill(theme::panel().alpha(0.6))
        .border(1.0, theme::line())
        .child(ui::icon(&icons::PANEL_TOP, 15.0, theme::muted()))
        .child(text(title).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
        .child(save.on_press(move |s: &mut State, tx: &mut Tx| attach::save_as(s, &from, &saves, tx)))
        .child(opens.on_press(move |s: &mut State| attach::open_page(s, &host, &file, named.clone())))
}

/// A line that folds open to more: its button.
fn unfolds(t: &TaskRef, id: &str, label: &str, open: bool, inside: Vec<El>) -> El {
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
    folded(t, &it.id, "Thinking", &icons::BRAIN, &it.text, open)
}

/// Words that fold away under what they are.
pub fn folded(t: &TaskRef, id: &str, what: &str, glyph: &'static rune::Icon, words: &str, open: bool) -> El {
    let label = text(what.to_owned()).font(TextStyle::new(12.5, 400.0)).color(theme::faint());
    let head = unfolds(t, id, what, open, vec![ui::icon(glyph, 13.0, theme::faint()), label]);
    let body = open.then(|| {
        let said = text(words.trim().to_owned()).font(TextStyle::new(12.5, 400.0).lh(19.0)).color(theme::muted()).w_full().wrap().selectable(true);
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
    let head = unfolds(t, &it.id, &it.text, open, vec![mark, words]).max_w_full();
    col().w_full().items_start().child(head).children(open.then(|| tools::code(detail, failed).key("detail").mt(6.0)))
}

fn report(s: &State, t: &TaskRef, it: &Item, width: f32) -> El {
    let of = |key, or| meta(it, key).unwrap_or(or);
    let outcome = of("outcome", "reported");
    let edge = match outcome {
        "failed" => theme::red().alpha(0.3),
        "asked" => theme::status(Status::NeedsAttention).alpha(0.4),
        _ => theme::line(),
    };
    let says = if outcome == "asked" { "is waiting for you" } else { outcome };
    let title = text(format!("Routine {} {says}", of("automation", "?"))).font(type_::SMALL).color(theme::muted()).shrink().truncate();
    let own = meta(it, "task_id").map(|id| TaskRef { host: t.host.clone(), id: id.to_owned() });
    let own = own.map(|to| {
        let key = meta(it, "key").map(str::to_owned).or_else(|| Some(s.task(&to)?.key.clone())).unwrap_or_default();
        let words = text(key.clone()).font(type_::KEY).color(theme::faint());
        let go = ui::tap(format!("report/{}", it.id), key).hover_brightness(1.4).help("Open its thread").child(words);
        go.on_press(move |s: &mut State| s.open_task(to.clone()))
    });
    let head = row().w_full().items_center().gap(6.0).child(ui::icon(&icons::REPEAT, 12.0, theme::faint())).child(title).children(own);
    let said = of("text", &it.text);
    let body = if outcome == "reported" {
        markdown::view(said, width - 28.0, false)
    } else {
        text(said.to_owned()).font(type_::SMALL).color(theme::muted()).w_full().wrap()
    };
    col().w_full().gap(4.0).px(14.0).py(10.0).radius(8.0).border(1.0, edge).child(head).child(body)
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
    col().w_full().child(ruled(unfolds(t, &it.id, what, open, vec![mark, words]))).children(body)
}
