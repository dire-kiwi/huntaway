//! A button that opens a list to pick one of, with a search: the web app's `<select>`, for lists of any length.

use std::rc::Rc;

use huntaway_client::logic::details::{dependable, held, targets};
use huntaway_client::model::Task;
use rune::{Align, Color, El, Key, KeyEvent, Side, TextEdit, Tx, col, row, text};
use serde_json::{Value, json};

use crate::state::{State, TaskRef, Top};
use crate::theme::{self, type_};
use crate::{details, icons, ui};

/// How many lines are drawn: a search narrows a longer list.
const MOST: usize = 100;

/// What is picked.
#[derive(Clone)]
pub enum Pick {
    /// One of a form's own.
    Of(Choice),
    /// Another task that this one waits for.
    DependsOn(TaskRef),
    /// The task whose branch this one's work goes into.
    MergesInto(TaskRef),
    /// Which of the tasks that went to one that is gone takes its place.
    Heir(details::Gone),
    /// The login its agent runs with.
    Config(TaskRef),
}

type Then = Rc<dyn Fn(&mut State, &str)>;

/// The choices of a field of a form, by an id and what each is called.
#[derive(Clone)]
pub struct Choice {
    pub key: String,
    pub lines: Rc<Vec<(String, String)>>,
    pub now: String,
    pub then: Then,
}

pub struct Line {
    pub id: String,
    pub label: String,
    pub lead: Option<El>,
    pub on: bool,
}

/// What is searched for, and the line that Enter picks.
#[derive(Default)]
pub struct Ui {
    pub q: TextEdit,
    at: usize,
}

impl Pick {
    /// The key of the button that opens it.
    fn key(&self) -> &str {
        match self {
            Self::Of(choice) => &choice.key,
            Self::DependsOn(_) => "pick/depends",
            Self::MergesInto(_) => "pick/into",
            Self::Heir(_) => "pick/heir",
            Self::Config(_) => "pick/config",
        }
    }

    pub fn task(&self) -> Option<&TaskRef> {
        match self {
            Self::DependsOn(t) | Self::MergesInto(t) | Self::Config(t) => Some(t),
            Self::Heir(_) | Self::Of(_) => None,
        }
    }

    fn lines(&self, s: &State) -> Vec<Line> {
        let of = |t: &Task, on: bool| Line { id: t.id.clone(), label: format!("{} {}", t.key, t.title), lead: Some(ui::status_icon(t.status, 13.0)), on };
        let plain = |id: &str, label: String, on: bool| Line { id: id.into(), label, lead: None, on };
        match self {
            Self::Of(choice) => choice.lines.iter().map(|(id, label)| plain(id, label.clone(), *id == choice.now)).collect(),
            Self::DependsOn(t) => s.task(t).map_or_else(Vec::new, |t| dependable(&s.board, t).iter().map(|t| of(t, false)).collect()),
            Self::MergesInto(t) => {
                let Some(task) = s.task(t) else { return Vec::new() };
                let now = task.merges_into.as_deref();
                let none = plain("", format!("None ({})", details::base_of(s, task, "base branch")), now.is_none());
                std::iter::once(none).chain(targets(&s.board, task).iter().map(|t| of(t, now == Some(&t.id)))).collect()
            }
            Self::Heir(gone) => {
                let held = held(&s.board, &s.relations(), &gone.host, &gone.id, gone.stacked, "");
                held.map_or_else(Vec::new, |h| h.tasks.iter().map(|t| of(t, s.task.heir.as_ref() == Some(&t.id))).collect())
            }
            Self::Config(t) => {
                let Some(task) = s.task(t) else { return Vec::new() };
                details::configs(s, task).into_iter().map(|c| plain(&c.id, c.name.clone(), Some(&c.id) == task.claude_config_id.as_ref())).collect()
            }
        }
    }

    fn choose(&self, s: &mut State, id: &str) {
        match self {
            Self::Of(choice) => (choice.then)(s, id),
            Self::DependsOn(t) => {
                let Some(task) = s.task(t) else { return };
                let all: Vec<&str> = task.depends_on.iter().map(String::as_str).chain([id]).collect();
                let patch = json!({ "depends_on": all });
                s.update_task(t, patch);
            }
            Self::MergesInto(t) => {
                let to = if id.is_empty() { Value::Null } else { id.into() };
                s.update_task(t, json!({ "merges_into": to }));
            }
            Self::Heir(_) => s.task.heir = Some(id.to_owned()),
            Self::Config(t) => s.update_task(t, json!({ "claude_config_id": id })),
        }
    }
}

/// The lines that have every word of the search.
fn found(s: &State, pick: &Pick) -> Vec<Line> {
    let said = s.pick.q.text.to_lowercase();
    let words: Vec<&str> = said.split_whitespace().collect();
    let mut all = pick.lines(s);
    all.retain(|l| {
        let label = l.label.to_lowercase();
        words.iter().all(|w| label.contains(w))
    });
    all
}

/// The button: `label` says what is picked with it, `now` what is.
pub fn button(pick: Pick, label: &str, now: &str, help: &str) -> El {
    opener(pick, label, now).w(0.0).grow(1.0).help(help)
}

/// A field that shows what is picked, and opens the list.
pub fn opener(pick: Pick, label: &str, now: &str) -> El {
    ui::tap(pick.key(), format!("{label}: {now}"))
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .fill(theme::panel())
        .border(1.0, theme::line())
        .hover(theme::hover())
        .child(text(now.to_owned()).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).truncate())
        .child(ui::icon(&icons::CHEVRON_DOWN, 11.0, theme::faint()))
        .on_press(move |s: &mut State, tx: &mut Tx| open_list(s, pick.clone(), tx))
}

/// Opens the list, at what is picked.
pub fn open_list(s: &mut State, pick: Pick, tx: &mut Tx) {
    let all = pick.lines(s);
    s.pick = Ui { at: all.iter().position(|l| l.on).unwrap_or(0), ..Ui::default() };
    tx.focus_when_shown(if searched(&pick, all.len()) { SEARCH } else { LIST }, true);
    s.top.push(Top::Pick(pick));
}

const SEARCH: &str = "pick/search";
const LIST: &str = "pick";
/// A form's list is searched once it has more lines than this.
const FEW: usize = 8;

fn searched(pick: &Pick, count: usize) -> bool {
    count > FEW || !matches!(pick, Pick::Of(_))
}

fn open(s: &State) -> Option<&Pick> {
    if let Some(Top::Pick(pick)) = s.top.last() { Some(pick) } else { None }
}

fn take(s: &mut State, at: usize, tx: &mut Tx) {
    let Some(pick) = open(s).cloned() else { return };
    if let Some(line) = found(s, &pick).into_iter().nth(at) {
        s.close_top(tx);
        pick.choose(s, &line.id);
    }
}

fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(pick) = open(s) else { return false };
    let count = found(s, pick).len().clamp(1, MOST);
    match k.key {
        Key::Down => s.pick.at = (s.pick.at + 1) % count,
        Key::Up => s.pick.at = (s.pick.at + count - 1) % count,
        Key::Enter => take(s, s.pick.at, tx),
        _ => return false,
    }
    true
}

pub fn view(s: &State, pick: &Pick) -> El {
    let all = found(s, pick);
    let more = all.len().saturating_sub(MOST);
    let none = all.is_empty();
    let line = |(i, l): (usize, Line)| {
        let on = i == s.pick.at;
        ui::tap(format!("pick/{}", l.id), l.label.clone())
            .role("option")
            .a11y_selected(l.on)
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .children(l.lead)
            .child(text(l.label).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .children(l.on.then(|| ui::icon(&icons::CHECK, 12.0, theme::accent())))
            .on_press(move |s: &mut State, tx: &mut Tx| take(s, i, tx))
    };
    let small = |said: String| text(said).font(type_::SMALL).color(theme::faint()).px(8.0).py(6.0);
    let search = ui::input(SEARCH, "Search", "Search", &s.pick.q)
        .single_line()
        .on_edit(|s: &mut State| &mut s.pick.q)
        .on_input_change(|s: &mut State, _: &mut Tx| s.pick.at = 0);
    let search = searched(pick, pick.lines(s).len()).then(|| row().key("search").w_full().child(search));
    ui::popover(LIST, pick.key(), Side::Bottom, Align::Start, 340.0)
        .role("dialog")
        .label("Pick one")
        .modal_tx(true, State::close_top)
        .focusable(true)
        .no_focus_ring()
        .on_key_preview(on_key)
        .children(search)
        .child(ui::scroller("pick/list").role("listbox").label("Choices").max_h(320.0).children(all.into_iter().take(MOST).enumerate().map(line)))
        .children(none.then(|| col().key("pick/none").child(small("Nothing by that name".into()))))
        .children((more > 0).then(|| col().key("pick/more").child(small(format!("{more} more: type to narrow the list")))))
}
