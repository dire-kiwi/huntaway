//! What the board's header narrows, sorts and searches with, and how it is looked at
//! (apps/web/src/components/board/BoardControls.tsx).

use std::sync::Arc;

use huntaway_client::logic::board::status_label;
use huntaway_client::logic::kanban::{COLUMNS, QUEUE, Scope, is_archived, search};
use huntaway_client::logic::query::{Flag, Kind, Query, Sort, highlighted, kinds, snippet, toggle, words};
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, Key, KeyEvent, Side, Tx, col, el, row, text};

use crate::board::Seen;
use crate::prefs::View;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::{icons, ui};

/// From this width the header has the search, the filter and the sort; else they have a line of their own.
pub const WIDE: f32 = 1180.0;
/// From this width every control has its words.
pub const ROOMY: f32 = 1500.0;
/// How many of what a search finds are listed.
const HITS: usize = 20;

impl State {
    /// What the board that is shown is narrowed to.
    pub fn query(&self) -> Query {
        self.scope().and_then(|scope| self.kanban.queries.get(&scope).cloned()).unwrap_or_default()
    }

    fn narrow(&mut self, change: impl FnOnce(&mut Query)) {
        if let Some(scope) = self.scope() {
            change(self.kanban.queries.entry(scope).or_default());
            self.kanban.picked.clear();
        }
    }
}

/// Opens `what`, or closes it when it is open.
pub fn opens(what: Over) -> impl Fn(&mut State) {
    move |s| s.over = if s.over.as_ref() == Some(&what) { None } else { Some(what.clone()) }
}

pub fn query_controls(s: &State, q: &Query) -> Vec<El> {
    let narrowed = q.count();
    let filter = ui::control("board/filter", "Filter tasks", &icons::LIST_FILTER, Some("Filter".into()), narrowed > 0)
        .children((narrowed > 0).then(|| ui::tag(&narrowed.to_string(), theme::accent(), theme::accent().alpha(0.15))))
        .on_press(opens(Over::Filter));
    let sort = s.prefs.sort;
    let words = if sort == Sort::Manual { "Sort" } else { sort.label() };
    let sort = ui::control("board/sort", &format!("Sort by: {}", sort.label()), &icons::ARROW_UP_DOWN, Some(words.into()), sort != Sort::Manual)
        .on_press(opens(Over::Sort));
    vec![search_box(s), filter, sort]
}

pub fn view_toggle(s: &State, width: f32) -> El {
    const VIEWS: [(View, &str, &Icon, &str); 3] = [
        (View::Board, "Board", &icons::COLUMNS_3, "Tasks in a column for each status"),
        (View::List, "List", &icons::LIST, "Every task in one list, with the archived ones"),
        (View::Graph, "Graph", &icons::NETWORK, "Which task made, waits for or merges into which"),
    ];
    let one = |(view, label, glyph, title): (View, &str, &'static Icon, &str)| {
        let on = s.prefs.view == view;
        let ink = if on { theme::fg() } else { theme::muted() };
        let words = (width >= ROOMY || (width >= WIDE && on)).then(|| text(label.to_owned()).font(type_::BUTTON).color(ink));
        ui::tap(format!("view/{label}"), format!("{label} view"))
            .a11y_selected(on)
            .h(24.0)
            .px(6.0)
            .gap(4.0)
            .radius(4.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .help(title)
            .child(ui::icon(glyph, 13.0, ink))
            .children(words)
            .on_press(move |s: &mut State| {
                s.kanban.picked.clear();
                s.prefer(|p| p.view = view);
            })
    };
    row().key("views").role("group").label("View").items_center().padding(2.0).radius(6.0).border(1.0, theme::line()).children(VIEWS.map(one))
}

pub fn stacks_switch(s: &State, width: f32) -> El {
    let on = !s.prefs.spread;
    let title = if on { "Stacks are gathered into one card each: spread them all into their levels' cards" } else { "Gather each stack into one card" };
    let knob = row()
        .items_center()
        .size(24.0, 14.0)
        .px(2.0)
        .radius(7.0)
        .fill(if on { theme::accent() } else { theme::line_strong() })
        .child(ui::dot(10.0, Color::WHITE).ml(if on { 10.0 } else { 0.0 }));
    ui::control("board/stacks", title, &icons::LAYERS, (width >= ROOMY).then(|| "Stacks gathered".into()), on)
        .role("switch")
        .a11y_selected(on)
        .child(knob)
        .on_press(|s: &mut State| {
            s.prefer(|p| {
                p.spread = !p.spread;
                p.otherwise.clear();
            });
        })
}

/// What can be filtered by: what its tasks are, and their projects, as far as they differ.
struct Choices {
    kinds: Vec<Kind>,
    projects: Vec<(Option<(String, String)>, String)>,
}

fn choices(s: &State, seen: &Seen) -> Choices {
    let kinds: Vec<_> = Kind::ALL.into_iter().filter(|k| seen.all.all().any(|t| kinds(t).contains(k))).collect();
    let mut projects = Vec::new();
    if let Some(Scope::Profile(name)) = s.scope() {
        let of = |host: &str, id: &str| s.board.profiles.iter().any(|p| p.name == name && p.host_id == host && p.id == id);
        for p in s.board.projects.iter().filter(|p| of(&p.host_id, &p.profile_id)) {
            projects.push((Some((p.host_id.clone(), p.id.clone())), project_name(s, &p.host_id, &p.name)));
        }
        if seen.all.all().any(|t| t.project_id.is_none()) {
            projects.push((None, "No project".into()));
        }
    }
    Choices { kinds: if kinds.len() > 1 { kinds } else { Vec::new() }, projects: if projects.len() > 1 { projects } else { Vec::new() } }
}

fn project_name(s: &State, host: &str, name: &str) -> String {
    match s.host(host).filter(|_| s.board.hosts.len() > 1) {
        Some(host) => format!("{name} ({})", host.name),
        None => name.to_owned(),
    }
}

/// Every status as the filter and the list have them: the queue before what is done.
pub fn statuses() -> impl Iterator<Item = Status> {
    COLUMNS.into_iter().flat_map(|c| if c == Status::Done { vec![QUEUE, c] } else { vec![c] })
}

/// What to narrow the board to. It stays while things are picked.
pub fn filter_menu(s: &State, seen: &Seen) -> El {
    let (q, may) = (&seen.query, choices(s, seen));
    let mut lines = vec![ui::group("Status")];
    for status in statuses() {
        let label = status_label(status);
        let line = ui::check_line(format!("filter/{label}"), label, q.statuses.contains(&status), Some(ui::status_icon(status, 13.0)));
        lines.push(line.on_press(move |s: &mut State| s.narrow(|q| toggle(&mut q.statuses, status))));
    }
    if !may.kinds.is_empty() {
        lines.push(ui::group("Type"));
        lines.extend(may.kinds.iter().map(|kind| {
            let kind = *kind;
            ui::check_line(format!("filter/{}", kind.label()), kind.label(), q.kinds.contains(&kind), None)
                .on_press(move |s: &mut State| s.narrow(|q| toggle(&mut q.kinds, kind)))
        }));
    }
    if !may.projects.is_empty() {
        lines.push(ui::group("Project"));
        lines.extend(may.projects.into_iter().map(|(id, name)| {
            let key = id.as_ref().map_or_else(|| "none".to_owned(), |(host, id)| format!("{host}/{id}"));
            ui::check_line(format!("filter/project/{key}"), &name, q.projects.contains(&id), None)
                .on_press(move |s: &mut State| s.narrow(|q| toggle(&mut q.projects, id.clone())))
        }));
    }
    lines.push(ui::group("Only"));
    lines.extend(Flag::ALL.map(|flag| {
        ui::check_line(format!("filter/{}", flag.label()), flag.label(), q.flags.contains(&flag), None)
            .on_press(move |s: &mut State| s.narrow(|q| toggle(&mut q.flags, flag)))
    }));
    let clear = q.is_on().then(|| {
        ui::button("filter/clear", "Clear filters", ui::Kind::Ghost, ui::Look::default()).on_press(|s: &mut State| s.narrow(|q| *q = Query::default()))
    });
    ui::popover("filters", "board/filter", Side::Bottom, Align::Start, 240.0)
        .role("dialog")
        .label("Filter tasks")
        .modal_tx(true, State::close_over)
        .child(ui::scroller("filters/list").max_h(460.0).children(lines))
        .children(clear)
}

pub fn sort_menu(s: &State) -> El {
    let line = |sort: Sort| {
        ui::check_line(format!("sort/{}", sort.id()), sort.label(), s.prefs.sort == sort, None).role("radio").on_press(move |s: &mut State| {
            s.over = None;
            s.prefer(|p| p.sort = sort);
        })
    };
    ui::popover("sorts", "board/sort", Side::Bottom, Align::Start, 220.0)
        .role("dialog")
        .label("Sort by")
        .modal_tx(true, State::close_over)
        .child(ui::group("Sort by"))
        .children(Sort::ALL.map(line))
}

/// What the board is narrowed to, each part with a way out of it.
pub fn chips(s: &State, seen: &Seen) -> Option<El> {
    let q = &seen.query;
    if !q.is_on() {
        return None;
    }
    let chip = |label: String, lead: Option<El>, off: Box<dyn Fn(&mut Query)>| {
        ui::tap(format!("chip/{label}"), format!("Remove the filter {label}"))
            .h(22.0)
            .px(8.0)
            .gap(5.0)
            .radius(11.0)
            .fill(theme::raised())
            .border(1.0, theme::line())
            .hover(theme::hover())
            .children(lead)
            .child(text(label).font(type_::FAINT).color(theme::fg()))
            .child(ui::icon(&icons::X, 10.0, theme::faint()))
            .on_press(move |s: &mut State| s.narrow(|q| off(q)))
    };
    let mut all: Vec<El> = Vec::new();
    for status in statuses().filter(|status| q.statuses.contains(status)) {
        all.push(chip(status_label(status).into(), Some(ui::status_icon(status, 11.0)), Box::new(move |q| q.statuses.retain(|x| *x != status))));
    }
    for kind in q.kinds.iter().copied() {
        all.push(chip(kind.label().into(), None, Box::new(move |q| q.kinds.retain(|x| *x != kind))));
    }
    for id in q.projects.iter().cloned() {
        let found = id.as_ref().and_then(|(host, id)| s.board.projects.iter().find(|p| p.host_id == *host && p.id == *id));
        let name = found.map_or_else(|| "No project".to_owned(), |p| project_name(s, &p.host_id, &p.name));
        all.push(chip(name, None, Box::new(move |q| q.projects.retain(|x| *x != id))));
    }
    for flag in q.flags.iter().copied() {
        all.push(chip(flag.label().into(), None, Box::new(move |q| q.flags.retain(|x| *x != flag))));
    }
    let (kept, of) = (seen.shown.all().count(), seen.all.all().count());
    let clear = ui::tap("chips/clear", "Clear all")
        .px(6.0)
        .hover_brightness(1.4)
        .child(text("Clear all").font(type_::FAINT).color(theme::muted()))
        .on_press(|s: &mut State| s.narrow(|q| *q = Query::default()));
    Some(
        row()
            .key("chips")
            .w_full()
            .items_center()
            .flex_wrap()
            .gap(6.0)
            .px(20.0)
            .py(6.0)
            .child(text(format!("{kept} of {of} tasks")).font(type_::FAINT).color(theme::faint()))
            .children(all)
            .child(clear),
    )
}

fn search_box(s: &State) -> El {
    let find = ui::input("board/search", "Search tasks", "Search tasks", &s.kanban.search)
        .single_line()
        .font(TextStyle::new(12.5, 400.0))
        .min_h(28.0)
        .h(28.0)
        .pt(7.0)
        .pb(3.0)
        .pl(28.0)
        .pr(24.0)
        .radius(6.0)
        .fill(theme::panel())
        .on_edit(|s: &mut State| &mut s.kanban.search)
        .on_input_change(|s: &mut State, _: &mut Tx| s.kanban.hit = 0)
        .on_submit(|s: &mut State, tx: &mut Tx| open_hit(s, s.kanban.hit, tx));
    let clear = (!s.kanban.search.text.is_empty()).then(|| {
        let cross = ui::icon_button("board/search/clear", "Clear the search", &icons::X, 20.0);
        cross.key("board/search/clear").pin(None, Some(4.0), Some(4.0), None).on_press(|s: &mut State| s.kanban.leave_search())
    });
    el().key("find")
        .w(192.0)
        .on_key_preview(search_key)
        .child(find)
        .child(el().key("glass").absolute(8.0, 7.5).child(ui::icon(&icons::SEARCH, 13.0, theme::faint())))
        .children(clear)
}

fn hits(s: &State) -> Vec<Arc<Task>> {
    s.scope().map_or_else(Vec::new, |scope| search(&s.board, &scope, &s.kanban.search.text, s.now))
}

/// The arrows go through what the search found, round its ends, and Escape leaves it.
fn search_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let count = hits(s).len().clamp(1, HITS);
    match k.key {
        Key::Down => s.kanban.hit = (s.kanban.hit + 1) % count,
        Key::Up => s.kanban.hit = (s.kanban.hit + count - 1) % count,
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

/// `said` with the words of the search in the ink of what was found.
fn marked(said: &str, find: &[String], style: TextStyle, ink: Color) -> El {
    let mut at = 0;
    let mut spans = Vec::new();
    for (run, on) in highlighted(said, find) {
        if on {
            spans.push(rune::Span::new(at, at + run.len()).color(theme::accent()));
        }
        at += run.len();
    }
    text(said.to_owned()).font(style).color(ink).spans(spans)
}

/// What the search found, under its field.
pub fn found(s: &State) -> Option<El> {
    if s.kanban.search.text.trim().is_empty() {
        return None;
    }
    let find = words(&s.kanban.search.text);
    let found = hits(s);
    let more = found.len().saturating_sub(HITS);
    let several = matches!(s.scope(), Some(Scope::Profile(_)));
    let line = |(i, t): (usize, &Arc<Task>)| {
        let on = i == s.kanban.hit;
        let archived = is_archived(t, s.now);
        let ink = if t.status == Status::Done { theme::muted() } else { theme::fg() };
        let named = format!("{} {}", t.key, t.title).to_lowercase();
        // Where the words are when neither the key nor the title has them.
        let quote = (!find.iter().all(|w| named.contains(w.as_str()))).then(|| snippet(&t.description, &find)).flatten();
        let quote = quote.map(|q| marked(&q, &find, type_::FAINT, theme::faint()).w_full().truncate());
        let project = s.project_of(t).filter(|_| several).map(|p| p.name.clone());
        let place = [project, Some(if archived { "Archived" } else { status_label(t.status) }.to_owned())];
        let place = place.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let first = row()
            .w_full()
            .items_center()
            .gap(8.0)
            .child(ui::status_icon(t.status, 13.0))
            .child(marked(&t.key, &find, type_::KEY, theme::faint()))
            .child(marked(&t.title, &find, type_::NAV, ink).w(0.0).grow(1.0).truncate())
            .child(text(place).font(type_::FAINT).color(theme::faint()));
        ui::tap(format!("hit/{}/{}", t.host_id, t.id), format!("{} {}", t.key, t.title))
            .a11y_selected(on)
            .w_full()
            .px(8.0)
            .py(6.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(col().w_full().gap(3.0).child(first).children(quote.map(|q| row().w_full().pl(21.0).child(q))))
            .on_press(move |s: &mut State, tx: &mut Tx| open_hit(s, i, tx))
    };
    let small = |said: String| text(said).font(type_::SMALL).color(theme::faint()).px(8.0).py(6.0);
    let body = ui::popover("board/found", "board/search", Side::Bottom, Align::Start, 480.0)
        .role("listbox")
        .label("Tasks found")
        .child(ui::scroller("board/found/list").max_h(520.0).children(found.iter().take(HITS).enumerate().map(line)))
        .children(found.is_empty().then(|| small("No tasks found".into()).key("none")))
        .children((more > 0).then(|| small(format!("{more} more: type more to narrow the search")).key("more")));
    Some(body)
}
