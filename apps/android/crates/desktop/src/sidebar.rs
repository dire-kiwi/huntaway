//! What the board can show: the profiles, and the projects of the one that is shown (apps/web/src/components/layout/sidebar).

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_client::logic::board::{epoch_ms, profile_names, status_label};
use huntaway_client::logic::inbox::{Inbox, Only};
use huntaway_client::logic::kanban::{Scope, on_board};
use huntaway_client::logic::sidebar::{
    Away, Counts, Entry, OnHost, assistant, assistant_home, group_key, group_of, group_projects, host_has, lists, profile_of, project_assistant,
};
use huntaway_client::logic::time::is_due;
use huntaway_client::model::{Project, Session, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, PointerPress, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::{Menu, MenuItem, Placement};

use crate::action::Action;
use crate::learn::Whose;
use crate::page::{PROJECT_ASSISTANTS, Page};
use crate::state::{Look, Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind};
use crate::windows::{self, At};
use crate::{add_project, icons, inbox, learn, local, plugins, projects};

pub const WIDTH: f32 = 240.0;
/// The statuses a profile's row counts.
const BAR: [Status; 4] = [Status::InProgress, Status::NeedsAttention, Status::InReview, Status::ReadyForMerge];

#[derive(Default)]
pub struct Ui {
    /// The search of the projects, and which of its hits Enter picks.
    pub find: TextEdit,
    pub hit: usize,
    /// Projects are being put in a group, or taken out of theirs.
    pub grouping: Action,
}

/// What the tasks of the projects, of the groups and of the profiles ask for, by a host and an id or a name of it.
#[derive(Default)]
pub struct Tally<'a> {
    projects: HashMap<(&'a str, &'a str), Counts>,
    groups: HashMap<(&'a str, &'a str), Counts>,
    profiles: HashMap<(&'a str, &'a str), [usize; 4]>,
}

pub fn tally(s: &State) -> Tally<'_> {
    let mut all = Tally::default();
    for t in s.board.tasks.values().filter(|t| on_board(t)) {
        if let Some(nth) = BAR.iter().position(|b| *b == t.status) {
            all.profiles.entry((&t.host_id, &t.profile_id)).or_default()[nth] += 1;
        }
        match (&t.project_id, group_of(t)) {
            (Some(p), _) => all.projects.entry((&t.host_id, p)).or_default().add(t),
            (None, Some(group)) => all.groups.entry((&t.host_id, group)).or_default().add(t),
            (None, None) => {}
        }
    }
    all
}

impl Tally<'_> {
    pub fn project(&self, p: &Project) -> Counts {
        self.projects.get(&(p.host_id.as_str(), p.id.as_str())).copied().unwrap_or_default()
    }

    fn all(&self, of: &[&Project]) -> Counts {
        of.iter().map(|p| self.project(p)).fold(Counts::default(), Counts::plus)
    }

    fn group(&self, host: &str, name: &str) -> Counts {
        self.groups.get(&(host, name)).copied().unwrap_or_default()
    }
}

pub fn avatar(name: &str, on: bool) -> El {
    let letter = name.chars().next().map_or_else(String::new, |c| c.to_uppercase().collect());
    let (fill, ink) = if on { (theme::accent().alpha(0.2), theme::accent()) } else { (theme::hover(), theme::muted()) };
    row().center().size(18.0, 18.0).radius(4.0).fill(fill).child(text(letter).font(TextStyle::new(10.0, 700.0)).color(ink)).a11y_hidden()
}

pub fn key_chip(p: &Project) -> El {
    let key: String = p.key.chars().take(3).collect();
    row()
        .center()
        .size(28.0, 18.0)
        .radius(4.0)
        .fill(theme::hover())
        .child(text(key).font(TextStyle::new(9.5, 600.0).mono()).color(theme::muted()))
        .a11y_hidden()
}

/// A line of the sidebar that can be shown.
pub fn item(key: String, label: &str, on: bool, mark: El, right: Option<El>) -> El {
    ui::tap(key, label)
        .a11y_selected(on)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(10.0)
        .radius(6.0)
        .fill(if on { theme::raised().alpha(0.7) } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(mark.key("mark"))
        .child(text(label.to_owned()).key("name").font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate())
        .children(right.map(|r| r.key("right")))
}

/// How many tasks of a profile there are in each status, as cells joined into one.
fn status_bar(counts: [usize; 4]) -> Option<El> {
    let all: Vec<_> = BAR.into_iter().zip(counts).filter(|(_, n)| *n > 0).collect();
    let last = all.len().checked_sub(1)?;
    let cells = all.iter().enumerate().map(|(i, (status, n))| {
        let (l, r) = (if i == 0 { 5.0 } else { 0.0 }, if i == last { 5.0 } else { 0.0 });
        row()
            .center()
            .h(18.0)
            .min_w(18.0)
            .px(6.0)
            .corners([l, r, r, l])
            .fill(theme::status(*status))
            .help(format!("{n} {}", status_label(*status).to_lowercase()))
            .child(text(n.to_string()).font(TextStyle::new(10.5, 600.0)).color(if theme::dark() { Color::BLACK.alpha(0.8) } else { Color::WHITE }))
    });
    Some(row().children(cells))
}

fn pill(n: usize, status: Status, said: String) -> El {
    let ink = theme::status(status);
    let words = text(n.to_string()).font(TextStyle::new(10.5, 600.0)).color(ink);
    row().key(status_label(status)).center().h(18.0).min_w(18.0).px(5.0).radius(9.0).fill(ink.alpha(0.2)).help(said).child(words)
}

pub fn badges(c: &Counts) -> El {
    let Counts { attention, running, ready } = *c;
    let badge = |n: usize, status: Status, said: String| (n > 0).then(|| pill(n, status, said));
    row()
        .items_center()
        .gap(5.0)
        .children((running > 0).then(|| ui::dot(6.0, theme::status(Status::InProgress)).key("running").help("An agent is working")))
        .children(badge(ready, Status::InReview, format!("{ready} in review and ready to check")))
        .children(badge(attention, Status::NeedsAttention, format!("{attention} need{} attention", if attention == 1 { "s" } else { "" })))
}

/// The connection to the board itself: the hub's. Its other computers can be off; the list of projects marks those.
fn hub(s: &State) -> Option<&Session> {
    let sessions = &s.board.sessions;
    // Until the hub has said who it is, its is the only one.
    s.board.local_host_id.as_ref().map_or_else(|| sessions.values().next(), |id| sessions.get(id))
}

fn connected(s: &State) -> bool {
    s.board.loaded && hub(s) == Some(&Session::Live)
}

/// Why the board isn't whole, in words.
fn trouble(s: &State) -> Option<(&'static str, String)> {
    let bad = hub(s).and_then(|x| match x {
        Session::Unauthorized => Some(("The board refused this app", "Its access was taken back. Disconnect and connect again.".to_owned())),
        Session::NeedsUpdate => Some(("The board is another version", "Update the board or this app.".to_owned())),
        Session::Offline(why) => Some(("Reconnecting…", why.clone())),
        Session::Connecting | Session::Live => None,
    });
    bad.filter(|_| !connected(s))
}

/// The name, whether the board is there, and what else belongs at the top.
pub fn head(s: &State, right: Option<El>) -> El {
    let live = connected(s);
    let state = if live { "Connected" } else { "Reconnecting…" };
    row()
        .key("head")
        .w_full()
        .h(48.0)
        .pl(16.0)
        .pr(if right.is_some() { 10.0 } else { 16.0 })
        .items_center()
        .gap(8.0)
        .child(ui::icon(&icons::HUNTAWAY, 20.0, theme::accent()))
        .child(text("Huntaway").font(TextStyle::new(13.5, 600.0)).color(theme::fg()))
        .child(spacer())
        .child(ui::dot(6.0, if live { theme::green() } else { theme::red() }).key("connection").role("img").label(state).help(state))
        .children(right)
}

/// Whether the threads or the boards are the workspace.
pub fn modes(s: &State, inbox: &Inbox) -> El {
    let (count, attention) = (inbox.active().count(), inbox.attention());
    let one = |threads: bool| {
        let on = s.prefs.threads == threads;
        let ink = if on { theme::fg() } else { theme::muted() };
        let (key, label, help, glyph) = if threads {
            ("mode/threads", "Threads", "Thread-first inbox sidebar", &icons::INBOX)
        } else {
            ("mode/kanban", "Kanban", "Kanban board view", &icons::KANBAN)
        };
        let count = (threads && count > 0).then(|| {
            let hot = theme::status(Status::NeedsAttention);
            let (fill, ink) = if attention > 0 { (hot.alpha(0.2), hot) } else { (theme::hover(), ink) };
            row().center().h(16.0).px(6.0).radius(8.0).fill(fill).child(text(count.to_string()).font(TextStyle::new(10.0, 600.0)).color(ink))
        });
        ui::tap(key, label)
            .a11y_selected(on)
            .center()
            .w(0.0)
            .grow(1.0)
            .h(28.0)
            .gap(6.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .help(help)
            .child(ui::icon(glyph, 13.0, ink))
            .child(text(label).font(type_::BUTTON).color(ink))
            .children(count)
            .on_press(move |s: &mut State| set_mode(s, threads))
    };
    let shape = row().key("modes").role("group").label("Workspace view").w_full().padding(2.0).gap(2.0).radius(8.0).border(1.0, theme::line());
    row().key("modes/line").w_full().px(8.0).pb(6.0).child(shape.child(one(true)).child(one(false)))
}

/// Goes between the threads and the boards, staying with what is shown.
pub fn set_mode(s: &mut State, threads: bool) {
    if s.prefs.threads == threads {
        return;
    }
    let profile = s.profile().map(str::to_owned);
    if threads {
        if let (Some(profile), Some(Scope::Project { host, id })) = (&profile, s.scope())
            && s.open.is_none()
            && s.page == Page::Board
        {
            projects::only(s, profile, Some(Only::Project(host, id)));
        }
        return s.prefer(|p| p.threads = true);
    }
    // The board of the project that the inbox was narrowed to, else the profile's.
    let only = profile.as_ref().and_then(|name| s.prefs.inbox_only.get(name)).cloned();
    let whole = s.page == Page::Board;
    if whole {
        s.shut_task();
    }
    s.prefer(|p| p.threads = false);
    match (only, profile) {
        (Some(Only::Project(host, id)), _) if whole && s.project(&host, &id).is_some() => s.show(Scope::Project { host, id }),
        (_, Some(name)) if whole => s.show(Scope::Profile(name)),
        _ => {}
    }
}

/// The assistant of the profile that is shown.
fn assistant_line(s: &State, profile: &str) -> Option<El> {
    let home = assistant_home(&s.board, profile)?;
    let task = assistant(&s.board, &home);
    let page = Page::Assistant(profile.to_owned());
    let help = match home.profile {
        Ok(_) => format!("{profile}'s assistant: a lasting conversation, outside every project"),
        Err(_) => crate::page::unavailable(s, profile, &home),
    };
    let away = home.profile.is_err().then(|| {
        let label = if home.profile == Err(Away::Offline) { "Offline" } else { "Unavailable" };
        el().size(7.0, 7.0).radius(3.5).border(1.5, theme::faint()).key("away").role("img").label(label)
    });
    let counts = Counts {
        attention: usize::from(task.is_some_and(|t| t.status == Status::NeedsAttention)),
        running: usize::from(task.is_some_and(|t| t.running)),
        ready: 0,
    };
    let right = row().items_center().gap(5.0).children(away).child(badges(&counts));
    let ink = if s.page == page { theme::fg() } else { theme::muted() };
    let line = item("assistant".into(), "Assistant", s.page == page, ui::icon(&icons::BOT, 15.0, ink), Some(right));
    Some(line.help(help).on_press(move |s: &mut State| s.visit(page.clone())))
}

/// Goes to the assistant of the profile that is shown, where it has one.
pub fn to_assistant(s: &mut State) -> bool {
    let name = s.profile().filter(|name| assistant_home(&s.board, name).is_some()).map(str::to_owned);
    let there = name.is_some();
    if let Some(name) = name {
        s.visit(Page::Assistant(name));
    }
    there
}

/// The pages that aren't boards.
pub fn entries(s: &State, profile: &str) -> El {
    let settings = crate::settings::entry(s);
    // By the threads there is less room: the other pages are icons there.
    let last = if s.prefs.threads {
        let icon = |key, label, glyph, on: bool| ui::icon_button(key, label, glyph, 32.0).fill(if on { theme::raised() } else { Color::TRANSPARENT });
        let analytics = icon("analytics", "Analytics", &icons::CHART_COLUMN, matches!(s.page, Page::Analytics(_)));
        let guide = icon("guide", "Guide", &icons::CIRCLE_QUESTION_MARK, matches!(s.page, Page::Guide(_)));
        row()
            .key("pages")
            .w_full()
            .gap(2.0)
            .child(col().w(0.0).grow(1.0).child(settings))
            .child(analytics.on_press(|s: &mut State| crate::analytics::visit(s, None)))
            .child(guide.on_press(|s: &mut State| crate::guide::visit(s, "board", None)))
    } else {
        settings
    };
    col()
        .key("entries")
        .w_full()
        .px(8.0)
        .pb(2.0)
        .gap(2.0)
        .children(assistant_line(s, profile))
        .children(learn::entry(s, profile))
        .children(plugins::entries(s))
        .child(last)
}

pub fn view(s: &State) -> El {
    let tally = tally(s);
    let shown = s.profile().map(str::to_owned);
    let scope = s.scope().filter(|_| s.page == Page::Board);
    let names = profile_names(&s.board.profiles);
    let rows = names.iter().map(|name| {
        let mut counts = [0; 4];
        for p in s.board.profiles.iter().filter(|p| p.name == *name) {
            for (sum, n) in counts.iter_mut().zip(tally.profiles.get(&(p.host_id.as_str(), p.id.as_str())).copied().unwrap_or_default()) {
                *sum += n;
            }
        }
        let on = scope == Some(Scope::Profile((*name).to_owned()));
        let (to, active) = ((*name).to_owned(), shown.as_deref() == Some(*name));
        let bar = (active && names.len() > 1).then(|| el().key("on").absolute(0.0, 6.0).size(2.0, 20.0).radius(1.0).fill(theme::accent()));
        let help = match (names.len() > 1, active) {
            (true, true) => format!("All of {name}'s tasks. The sidebar lists {name}'s projects"),
            (true, false) => format!("Switch to {name}, back on the page you were on there last"),
            _ => format!("All of {name}'s tasks"),
        };
        let line = item(format!("profile/{name}"), name, on, avatar(name, active), status_bar(counts)).children(bar).help(help);
        let of = to.clone();
        line.on_press(move |s: &mut State| s.switch(&to))
            .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| s.over = Some(Over::ProfileMenu(of.clone(), [p.x, p.y])))
    });
    let inbox = shown.as_deref().map(|name| inbox::all(s, name)).unwrap_or_default();
    col()
        .key("sidebar")
        .role("navigation")
        .label("Sidebar")
        .w(WIDTH)
        .h_full()
        .fill(theme::panel())
        .child(head(s, None))
        .child(modes(s, &inbox))
        .children(shown.as_deref().map(|name| entries(s, name)))
        .child(
            ui::scroller("sidebar/scroll")
                .grow(1.0)
                .px(8.0)
                .pt(2.0)
                .child(col().key("profiles").w_full().gap(2.0).children(rows).child(crate::analytics::entry(s)).child(crate::guide::entry(s)))
                .children(marked(s))
                .children(shown.map(|name| projects_view(s, &name, scope.as_ref(), &tally).key("projects"))),
        )
        .children(trouble_view(s))
        .children(crate::usage::panel(s))
        .child(ui::line())
        .child(foot(s))
}

pub fn trouble_view(s: &State) -> Option<El> {
    trouble(s).map(|(what, why)| {
        let gone = local::is_away(s);
        let why = if gone { "Its server doesn't answer. The app didn't start it, so it waits for it to come back.".to_owned() } else { why };
        let start = gone.then(|| {
            ui::button("trouble/start", "Start a server", Kind::Secondary, ui::Look::default())
                .help("Only when the other is gone for good: two on the same board would spoil it")
                .on_press(|s: &mut State| local::retry(s, false))
        });
        col()
            .key("trouble")
            .role("status")
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(2.0)
            .child(text(what).font(TextStyle::new(12.0, 500.0)).color(theme::amber()).w_full().wrap())
            .child(text(why).font(type_::FAINT).color(theme::faint()).w_full().max_lines(4))
            .children(start.map(|b| row().key("start").pt(4.0).child(b)))
    })
}

/// The tasks with a star, and those with a reminder.
fn marked(s: &State) -> Option<El> {
    let any = |on: &dyn Fn(&Task) -> bool| s.board.tasks.values().filter(|t| t.kind != "review" && on(t)).cloned().collect::<Vec<_>>();
    let (mut starred, mut reminders) = (any(&|t| t.starred), any(&|t| t.remind_at.is_some()));
    let place = |t: &Task| s.board.projects.iter().position(|p| p.host_id == t.host_id && Some(&p.id) == t.project_id.as_ref()).unwrap_or(usize::MAX);
    starred.sort_by_cached_key(|t| (place(t), t.number, t.id.clone()));
    reminders.sort_by_cached_key(|t| (t.remind_at.as_deref().and_then(epoch_ms), t.id.clone()));
    let due = |t: &Task| is_due(t.remind_at.as_deref(), s.now);
    let line = |at: &str, t: &Arc<Task>, help: String, right: El| {
        let (who, menu) = (TaskRef::of(t), TaskRef::of(t));
        let key = text(t.key.clone()).font(TextStyle::new(10.5, 400.0).mono()).color(theme::faint());
        item(format!("{at}/{}/{}", t.host_id, t.id), &t.title, s.open.as_ref() == Some(&who), key, Some(right))
            .help(help)
            .on_press(move |s: &mut State| s.open_task(who.clone()))
            .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| {
                s.kanban.sub = None;
                s.over = Some(Over::MarkedMenu(menu.clone(), [p.x, p.y]));
            })
    };
    let stars = starred.iter().map(|t| line("starred", t, t.title.clone(), ui::icon(&icons::STAR_ON, 11.0, theme::amber()))).collect();
    let bells = reminders.iter().map(|t| {
        let at = t.remind_at.as_deref().unwrap_or("");
        let (glyph, ink) = if due(t) { (&icons::BELL_RING, theme::amber()) } else { (&icons::BELL, theme::faint()) };
        let when = text(s.zone.reminder(at, s.now)).font(type_::FAINT).color(ink);
        let what = t.reminder.as_ref().filter(|r| !r.is_empty()).map_or_else(String::new, |r| format!("\n{r}"));
        let help = format!("{}\nReminder: {}{what}", t.title, s.zone.date_time(at));
        line("reminders", t, help, row().items_center().gap(4.0).child(ui::icon(glyph, 11.0, ink)).child(when))
    });
    let bells = bells.collect::<Vec<_>>();
    let late = reminders.iter().filter(|t| due(t)).count();
    let late = (late > 0).then(|| pill(late, Status::NeedsAttention, format!("{late} reminder{} due", if late == 1 { "" } else { "s" })));
    let all = [section(s, "starred", "Starred", stars, None), section(s, "reminders", "Reminders", bells, late)];
    let mut all = all.into_iter().flatten().peekable();
    all.peek().is_some().then(|| col().key("marked").w_full().gap(6.0).pt(12.0).children(all))
}

/// Lines that fold under their name.
fn section(s: &State, key: &'static str, label: &str, lines: Vec<El>, right: Option<El>) -> Option<El> {
    if lines.is_empty() {
        return None;
    }
    let open = !s.prefs.turned.contains(key);
    let head = ui::tap(format!("section/{key}"), label)
        .expanded(open)
        .w_full()
        .h(24.0)
        .px(6.0)
        .gap(5.0)
        .radius(5.0)
        .hover(theme::hover())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .child(small_caps(label.to_uppercase()).w(0.0).grow(1.0))
        .children(right)
        .on_press(move |s: &mut State| s.turn(key));
    Some(col().key(format!("marked/{key}")).role("group").label(label).w_full().gap(1.0).child(head).children(open.then_some(lines).into_iter().flatten()))
}

pub fn foot(s: &State) -> El {
    let host = s.link.url.split("//").last().unwrap_or(&s.link.url).to_owned();
    let on = s.over == Some(Over::AppMenu);
    let row = ui::tap("app-menu-trigger", "This app")
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(10.0)
        .radius(6.0)
        .expanded(on)
        .fill(if on { theme::raised() } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(ui::icon(&icons::SETTINGS, 15.0, theme::muted()))
        .child(text("This app").font(type_::NAV).color(theme::muted()))
        .child(text(host).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).align(rune::Align::End).truncate())
        .on_press(|s: &mut State| s.over = Some(Over::AppMenu));
    col().w_full().padding(8.0).gap(4.0).children(crate::settings::server::offered(s)).child(row)
}

/// What can be done with a profile.
pub fn profile_menu(name: &str, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let closes = |s: &mut State, _: &mut Tx| {
        if matches!(s.over, Some(Over::ProfileMenu(..))) {
            s.over = None;
        }
    };
    let at = At::new(name, Scope::Profile(name.to_owned()));
    let opens = MenuItem::new(windows::NEW).key("window").on_select_tx(move |s: &mut State, tx: &mut Tx| {
        s.close_over(tx);
        windows::open(s, Some(&at));
    });
    let menu = Menu::new("profile-menu").label(name.to_owned()).at(x, y).open(true).min_width(180.0).on_close_tx(closes);
    menu.focus_return(format!("profile/{name}")).item(opens).build_overlay(&ui::kit(), layer);
}

/// The app's own menu: how it looks, and leaving the board.
pub fn app_menu(s: &State, layer: &mut Vec<El>) {
    let closes = |s: &mut State, _: &mut Tx| {
        if s.over == Some(Over::AppMenu) {
            s.over = None;
        }
    };
    let mut menu = Menu::new("app-menu").label("This app").open(true).placement(Placement::TopStart).min_width(200.0).on_close_tx(closes);
    menu = menu.focus_return("app-menu-trigger").group_label("Look");
    for look in Look::ALL {
        let glyph: &'static Icon = match look {
            Look::System => &icons::SUN_MOON,
            Look::Light => &icons::SUN,
            Look::Dark => &icons::MOON,
        };
        menu = menu.item(MenuItem::new(look.name()).key(format!("look/{}", look.name())).icon(glyph).radio(s.look == look).on_select_tx(
            move |s: &mut State, _: &mut Tx| {
                s.over = None;
                s.look = look;
                s.keep();
            },
        ));
    }
    let keys = |keys: &str| if cfg!(target_os = "macos") { keys.replace("Ctrl+", "⌘") } else { keys.to_owned() };
    let new = MenuItem::new("New window").key("window").shortcut(keys("Ctrl+Shift+N")).on_select_tx(|s: &mut State, _: &mut Tx| {
        s.over = None;
        windows::open(s, None);
    });
    menu = menu.separator().item(new);
    let leave = MenuItem::new("Disconnect").key("disconnect").icon(&icons::LOG_OUT).danger(true);
    menu.separator().item(leave.on_select_tx(|s: &mut State, _: &mut Tx| s.over = Some(Over::Disconnect))).build_overlay(&ui::kit(), layer);
}

fn heading(said: El, right: Option<El>) -> El {
    row().w_full().items_center().h(28.0).pl(8.0).child(said.w(0.0).grow(1.0)).children(right)
}

fn small_caps(said: String) -> El {
    text(said).font(type_::HEADING.tracking(0.5)).color(theme::faint()).truncate()
}

fn projects_view(s: &State, profile: &str, scope: Option<&Scope>, tally: &Tally<'_>) -> El {
    let lists = lists(&s.board, profile, &s.prefs.marks);
    let several = profile_names(&s.board.profiles).len() > 1;
    let find = ui::icon_button("projects/search", "Search projects (g or Ctrl+K)", &icons::SEARCH, 26.0);
    let find = find.on_press(|s: &mut State, tx: &mut Tx| projects::search(s, tx));
    let new = ui::icon_button("projects/new", "Add project", &icons::PLUS, 26.0).on_press(add_project::begin);
    let whose = several.then(|| {
        let name = text(profile.to_owned()).font(TextStyle::new(11.0, 500.0)).color(theme::accent()).shrink().truncate();
        row().items_center().help(format!("{profile}'s projects, and the pinned ones")).child(small_caps(" · ".into())).child(name)
    });
    let title = row().items_center().child(small_caps("PROJECTS".into())).children(whose);
    let row_of = Rows { s, profile, scope, tally };
    let favorites = (!lists.favorites.is_empty()).then(|| {
        let title = row().items_center().gap(5.0).child(ui::icon(&icons::STAR, 11.0, theme::faint())).child(small_caps("FAVORITES".into()));
        let lines = lists.favorites.iter().map(|p| row_of.project(p, false, 10.0));
        col().key("favorites").role("group").label("Favorites").w_full().gap(2.0).pt(12.0).child(heading(title, None)).children(lines)
    });
    let refused = s.sidebar.grouping.error.as_ref().map(|why| {
        let close = ui::icon_button("groups/error/close", "Dismiss", &icons::X, 22.0).on_press(|s: &mut State| s.sidebar.grouping.error = None);
        row().key("groups/error").w_full().px(8.0).gap(6.0).child(ui::error_text(why).w(0.0).grow(1.0)).child(close)
    });
    let none = (!lists.any).then(|| {
        let said = if s.board.projects.is_empty() { "No projects yet".to_owned() } else { format!("No projects in {profile} yet") };
        text(said).key("none").font(type_::SMALL).color(theme::faint()).w_full().wrap().px(8.0).py(4.0)
    });
    let named = lists.hosts.len() > 1 || lists.hosts.iter().any(|h| !h.host.connected);
    col()
        .w_full()
        .gap(2.0)
        .pb(12.0)
        .children(favorites)
        .child(heading(title, Some(row().child(find).child(new))).key("heading").mt(12.0))
        .children(lists.hosts.iter().flat_map(|h| row_of.host(h, named)))
        .children(refused)
        .children(none)
}

/// Draws the lines of the projects.
struct Rows<'a> {
    s: &'a State,
    profile: &'a str,
    scope: Option<&'a Scope>,
    tally: &'a Tally<'a>,
}

impl Rows<'_> {
    fn host(&self, on: &OnHost<'_>, named: bool) -> Vec<El> {
        let (s, host) = (self.s, on.host);
        let mut all = Vec::new();
        if named {
            let ink = if host.connected { theme::muted() } else { theme::faint() };
            let away = match host.status.as_str() {
                _ if host.connected => "",
                "needs_update" => " · needs update",
                _ => " · offline",
            };
            let id = host.id.clone();
            let said = ui::tap(format!("open-host/{}", host.id), format!("Configure {}", host.name))
                .gap(6.0)
                .radius(5.0)
                .hover(theme::hover())
                .help(format!("Configure {}", host.name))
                .child(ui::icon(&icons::MONITOR, 12.0, ink))
                .child(text(format!("{}{away}", host.name)).font(TextStyle::new(11.5, 500.0)).color(ink).shrink().truncate())
                .on_press(move |s: &mut State| s.visit(Page::Host(id.clone())));
            all.push(heading(said, None).key(format!("host/{}", host.id)));
        }
        for entry in &on.entries {
            match entry {
                Entry::Project(p) => all.push(self.project(p, false, 10.0)),
                Entry::Group { name, projects } => all.extend(self.group(&host.id, name, projects)),
            }
        }
        if !on.hidden.is_empty() {
            let key = format!("hidden {}", host.id);
            let open = s.prefs.turned.contains(&key);
            let counts = (!open).then(|| badges(&self.tally.all(&on.hidden)).key("counts"));
            let arrow = ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::faint());
            let right = row().items_center().gap(5.0).children(counts).child(arrow);
            let holds = !open && on.hidden.iter().any(|p| self.shows(p));
            let label = format!("{} hidden", on.hidden.len());
            let line =
                item(format!("hidden/{}", host.id), &label, holds, row().center().w(28.0).child(ui::icon(&icons::EYE_OFF, 14.0, theme::faint())), Some(right));
            let help = if open { "Leave hidden projects out" } else { "Show hidden projects" };
            all.push(line.expanded(open).help(help).on_press(move |s: &mut State| s.turn(&key)));
            if open {
                all.extend(on.hidden.iter().map(|p| self.project(p, true, 10.0)));
            }
        }
        for name in &on.orphans {
            let to = Scope::Group { host: host.id.clone(), name: (*name).to_owned() };
            let help = if group_projects(&s.board, &host.id, name).is_empty() {
                format!("{name} has no projects any more; its group tasks are still here")
            } else {
                format!("{name}'s projects are in other profiles; {}'s group tasks in it are here", self.profile)
            };
            let mark = row().center().w(28.0).child(ui::icon(&icons::FOLDER, 14.0, theme::faint()));
            let right = badges(&self.tally.group(&host.id, name));
            let line = item(format!("group/{}/{name}", host.id), name, self.scope == Some(&to), mark, Some(right));
            all.push(line.help(help).on_press(move |s: &mut State| s.show(to.clone())));
        }
        all
    }

    fn shows(&self, p: &Project) -> bool {
        matches!(self.scope, Some(Scope::Project { host, id }) if *host == p.host_id && *id == p.id)
    }

    /// A group: its name opens the board of all its projects, and its arrow folds them.
    fn group(&self, host: &str, name: &str, projects: &[&Project]) -> Vec<El> {
        let key = group_key(host, name);
        let open = !self.s.prefs.turned.contains(&key);
        let to = Scope::Group { host: host.to_owned(), name: name.to_owned() };
        let on = self.scope == Some(&to) || (!open && projects.iter().any(|p| self.shows(p)));
        let counts = (!open || projects.is_empty()).then(|| badges(&self.tally.all(projects).plus(self.tally.group(host, name))));
        let ink = if on { theme::fg() } else { theme::muted() };
        let arrow = (!projects.is_empty()).then(|| {
            let label = format!("{} {name}", if open { "Collapse" } else { "Expand" });
            ui::tap(format!("fold/{host}/{name}"), label)
                .expanded(open)
                .center()
                .size(20.0, 24.0)
                .radius(4.0)
                .hover(theme::hover())
                .help(if open { "Collapse" } else { "Expand" })
                .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 13.0, theme::faint()))
                .on_press(move |s: &mut State| s.turn(&key))
        });
        let (of, called) = (host.to_owned(), name.to_owned());
        let head = ui::tap(format!("group/{host}/{name}"), name)
            .a11y_selected(on)
            .w(0.0)
            .grow(1.0)
            .h(30.0)
            .pr(10.0)
            .gap(8.0)
            .help(format!("All of {name}'s tasks"))
            .child(ui::icon(if open { &icons::FOLDER_OPEN } else { &icons::FOLDER }, 14.0, theme::faint()))
            .child(text(name.to_owned()).font(TextStyle::new(12.5, 500.0)).color(ink).w(0.0).grow(1.0).truncate())
            .children(counts)
            .on_press(move |s: &mut State| s.show(to.clone()))
            .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| s.over = Some(Over::GroupMenu(of.clone(), called.clone(), [p.x, p.y])));
        let line = row()
            .key(format!("group/line/{host}/{name}"))
            .w_full()
            .items_center()
            .pl(4.0)
            .gap(4.0)
            .radius(6.0)
            .fill(if on { theme::raised().alpha(0.7) } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .children(arrow)
            .child(if projects.is_empty() { head.pl(24.0) } else { head });
        let inside = open.then(|| projects.iter().map(|p| self.project(p, false, 22.0)));
        std::iter::once(line).chain(inside.into_iter().flatten()).collect()
    }

    /// A project, with its assistant's button where its host has those.
    fn project(&self, p: &Project, dim: bool, inset: f32) -> El {
        let s = self.s;
        let marks = &s.prefs.marks;
        let owner = profile_of(&s.board, &p.host_id, &p.profile_id).unwrap_or_default();
        let (pinned, elsewhere) = (marks.is_pinned(p), owner != self.profile);
        let host = s.host(&p.host_id);
        let notes = [
            (s.board.hosts.len() > 1 && marks.is_favorite(p)).then(|| format!("On {}", host.map_or(p.host_id.as_str(), |h| &h.name))),
            dim.then(|| format!("{} is hidden from the sidebar; right-click it to show it again", p.name)),
            pinned.then(|| if elsewhere { format!("In {owner}, pinned to every profile's sidebar") } else { "Pinned to every profile's sidebar".into() }),
        ];
        let notes: Vec<String> = notes.into_iter().flatten().collect();
        let page = Page::ProjectAssistant { host: p.host_id.clone(), id: p.id.clone() };
        let helper = host.is_some_and(|h| host_has(h, PROJECT_ASSISTANTS)).then(|| {
            let task = project_assistant(&s.board, &p.host_id, &p.id);
            let (dot, what) = match task {
                Some(t) if t.status == Status::NeedsAttention => (Some(theme::status(t.status)), " (it needs your attention)"),
                Some(t) if t.running => (Some(theme::status(Status::InProgress)), " (it's working)"),
                _ => (None, ""),
            };
            let on = s.page == page;
            let button = ui::tap(format!("project/{}/{}/assistant", p.host_id, p.id), format!("{}'s assistant", p.name))
                .a11y_selected(on)
                .center()
                .size(22.0, 22.0)
                .radius(5.0)
                .fill(if on { theme::raised() } else { Color::TRANSPARENT })
                .hover(theme::hover())
                .help(format!("{}'s assistant: a lasting conversation about this project, its tasks and its open work{what}", p.name))
                .child(ui::icon(&icons::BOT, 14.0, if on { theme::fg() } else { theme::muted() }))
                .children(dot.map(|ink| ui::dot(6.0, ink).pin(Some(1.0), Some(1.0), None, None)))
                .on_press(move |s: &mut State| s.visit(page.clone()));
            if on || dot.is_some() { button } else { button.group_opacity(0.0, 1.0) }
        });
        let to = Page::Learn(Whose::Project { host: p.host_id.clone(), id: p.id.clone() });
        let learns = (learn::is_on(s) && host.is_some_and(learn::teaches)).then(|| {
            let on = s.page == to;
            let button = ui::tap(format!("project/{}/{}/learn", p.host_id, p.id), format!("Learn: {}'s subjects", p.name))
                .a11y_selected(on)
                .center()
                .size(22.0, 22.0)
                .radius(5.0)
                .fill(if on { theme::raised() } else { Color::TRANSPARENT })
                .hover(theme::hover())
                .help(format!("Learn: {}'s subjects", p.name))
                .child(ui::icon(&icons::GRADUATION_CAP, 14.0, if on { theme::fg() } else { theme::muted() }))
                .on_press(move |s: &mut State| s.visit(to.clone()));
            if on { button } else { button.group_opacity(0.0, 1.0) }
        });
        let pin = pinned.then(|| row().key("pin").role("img").label("Pinned").child(ui::icon(&icons::PIN, 11.0, theme::faint())));
        let whose = (pinned && elsewhere).then(|| avatar(owner, false).key("whose"));
        let right =
            row().items_center().gap(5.0).children(learns).children(helper).child(badges(&self.tally.project(p)).key("counts")).children(pin).children(whose);
        let (host, id) = (p.host_id.clone(), p.id.clone());
        let (of, menu) = (host.clone(), id.clone());
        let line = item(format!("project/{host}/{id}"), &p.name, self.shows(p), key_chip(p), Some(right)).pl(inset).hover_group();
        let line = if notes.is_empty() { line } else { line.help(notes.join("\n")) };
        let line = if dim { line.opacity(0.6) } else { line };
        line.on_press(move |s: &mut State| projects::show(s, &host, &id))
            .on_secondary_press(move |s: &mut State, p: PointerPress, _: &mut Tx| s.over = Some(Over::ProjectMenu(of.clone(), menu.clone(), [p.x, p.y])))
    }
}

/// The next or the previous profile of the board.
pub fn step(s: &mut State, by: isize) {
    let names = profile_names(&s.board.profiles);
    let Some(at) = names.iter().position(|n| Some(*n) == s.profile()) else { return };
    let to = (at as isize + by).rem_euclid(names.len() as isize) as usize;
    if to != at {
        let to = names[to].to_owned();
        s.switch(&to);
    }
}

/// Asks before the board is left.
pub fn disconnect(s: &State) -> El {
    let said = if s.is_here() {
        "The app no longer opens this computer's board by itself, and stops its server unless another window uses it. The board, its tasks and its agents stay."
            .to_owned()
    } else {
        format!("The app forgets {} and its token. The board itself, its tasks and its agents go on.", s.link.url)
    };
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("disconnect/cancel", "Cancel", ui::Kind::Ghost, ui::Look::default()).on_press(State::close_over))
        .child(ui::button("disconnect/go", "Disconnect", ui::Kind::Danger, ui::Look::default()).autofocus().on_press(|s: &mut State| {
            crate::local::release(s, || {});
            s.leave_board();
            s.keep();
        }));
    ui::dialog("disconnect-dialog", "Disconnect from this board?", 420.0, vec![ui::prose(said)], footer, State::close_over)
}
