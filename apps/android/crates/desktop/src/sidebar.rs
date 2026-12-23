//! What the board can show: the profiles, and the projects of the one that is shown (apps/web/src/components/layout/sidebar).

use std::collections::{HashMap, HashSet};

use huntaway_client::logic::board::{profile_names, status_label};
use huntaway_client::logic::kanban::{Scope, on_board};
use huntaway_client::model::{Project, Session, Status};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::{Menu, MenuItem, Placement};

use crate::state::{Look, Over, State};
use crate::theme::{self, type_};
use crate::{icons, ui};

pub const WIDTH: f32 = 240.0;
/// The statuses a profile's row counts.
const BAR: [Status; 4] = [Status::InProgress, Status::NeedsAttention, Status::InReview, Status::ReadyForMerge];

#[derive(Default)]
pub struct Ui {
    /// The groups that are folded, by profile and name.
    folded: HashSet<(String, String)>,
    /// The search of the projects, and which of its hits Enter picks.
    find: TextEdit,
    hit: usize,
}

#[derive(Clone, Copy, Default)]
struct Counts {
    by: [usize; 4],
    running: bool,
}

/// What is in each status, by host and project, or by host and profile.
type Tally<'a> = HashMap<(&'a str, &'a str), Counts>;

fn tally(s: &State) -> (Tally<'_>, Tally<'_>) {
    let (mut projects, mut profiles) = (Tally::new(), Tally::new());
    for t in s.board.tasks.values().filter(|t| on_board(t)) {
        let nth = BAR.iter().position(|b| *b == t.status);
        let add = |c: &mut Counts| {
            if let Some(nth) = nth {
                c.by[nth] += 1;
            }
            c.running |= t.running;
        };
        add(profiles.entry((&t.host_id, &t.profile_id)).or_default());
        if let Some(p) = &t.project_id {
            add(projects.entry((&t.host_id, p)).or_default());
        }
    }
    (projects, profiles)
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

fn item(key: String, label: &str, on: bool, mark: El, right: Option<El>) -> El {
    let bar = on.then(|| el().key("on").absolute(0.0, 6.0).size(2.0, 20.0).radius(1.0).fill(theme::accent()));
    ui::tap(key, label)
        .a11y_selected(on)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(10.0)
        .radius(6.0)
        .fill(if on { theme::raised().alpha(0.7) } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .children(bar)
        .child(mark.key("mark"))
        .child(text(label.to_owned()).key("name").font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate())
        .children(right.map(|r| r.key("right")))
}

/// How many tasks of a profile there are in each status, as cells joined into one.
fn status_bar(c: &Counts) -> Option<El> {
    let all: Vec<_> = BAR.into_iter().zip(c.by).filter(|(_, n)| *n > 0).collect();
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

fn badges(c: &Counts) -> El {
    let badge = |n: usize, status: Status, said: String| {
        let ink = theme::status(status);
        (n > 0).then(|| {
            row()
                .key(status_label(status))
                .center()
                .h(18.0)
                .min_w(18.0)
                .px(5.0)
                .radius(9.0)
                .fill(ink.alpha(0.2))
                .help(said)
                .child(text(n.to_string()).font(TextStyle::new(10.5, 600.0)).color(ink))
        })
    };
    let [_, attention, review, _] = c.by;
    row()
        .items_center()
        .gap(5.0)
        .children(c.running.then(|| ui::dot(6.0, theme::status(Status::InProgress)).key("running").help("An agent is working")))
        .children(badge(review, Status::InReview, format!("{review} in review and ready to check")))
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

pub fn view(s: &State) -> El {
    let live = connected(s);
    let state = if live { "Connected" } else { "Reconnecting…" };
    let head = row()
        .w_full()
        .h(48.0)
        .px(16.0)
        .items_center()
        .gap(8.0)
        .child(ui::icon(&icons::HUNTAWAY, 20.0, theme::accent()))
        .child(text("Huntaway").font(TextStyle::new(13.5, 600.0)).color(theme::fg()))
        .child(spacer())
        .child(ui::dot(6.0, if live { theme::green() } else { theme::red() }).key("connection").role("img").label(state).help(state));
    let (projects, profiles) = tally(s);
    let shown = s.profile().map(str::to_owned);
    let scope = s.scope();
    let names = profile_names(&s.board.profiles);
    let rows = names.iter().map(|name| {
        let mut c = Counts::default();
        for p in s.board.profiles.iter().filter(|p| p.name == *name) {
            for (sum, n) in c.by.iter_mut().zip(profiles.get(&(p.host_id.as_str(), p.id.as_str())).copied().unwrap_or_default().by) {
                *sum += n;
            }
        }
        let on = scope == Some(Scope::Profile((*name).to_owned()));
        let to = Scope::Profile((*name).to_owned());
        let active = shown.as_deref() == Some(*name);
        item(format!("profile/{name}"), name, on, avatar(name, active), status_bar(&c)).on_press(move |s: &mut State| s.show(to.clone()))
    });
    let trouble = trouble(s).map(|(what, why)| {
        col()
            .key("trouble")
            .role("status")
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(2.0)
            .child(text(what).font(TextStyle::new(12.0, 500.0)).color(theme::amber()).w_full().wrap())
            .child(text(why).font(type_::FAINT).color(theme::faint()).w_full().max_lines(3))
    });
    col()
        .key("sidebar")
        .role("navigation")
        .label("Sidebar")
        .w(WIDTH)
        .h_full()
        .fill(theme::panel())
        .child(head)
        .child(
            ui::scroller("sidebar/scroll")
                .grow(1.0)
                .px(8.0)
                .pt(4.0)
                .child(col().key("profiles").w_full().gap(2.0).children(rows))
                .children(shown.map(|name| projects_view(s, &name, scope.as_ref(), &projects).key("projects"))),
        )
        .children(trouble)
        .child(ui::line())
        .child(foot(s))
}

fn foot(s: &State) -> El {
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
    col().w_full().padding(8.0).child(row)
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
    let leave = MenuItem::new("Disconnect").key("disconnect").icon(&icons::LOG_OUT).danger(true);
    menu.separator().item(leave.on_select_tx(|s: &mut State, _: &mut Tx| s.over = Some(Over::Disconnect))).build_overlay(&ui::kit(), layer);
}

fn heading(said: El, right: Option<El>) -> El {
    row().w_full().items_center().h(28.0).pl(8.0).child(said.w(0.0).grow(1.0)).children(right)
}

fn small_caps(said: String) -> El {
    text(said).font(type_::HEADING.tracking(0.5)).color(theme::faint()).truncate()
}

fn projects_view(s: &State, profile: &str, scope: Option<&Scope>, counts: &Tally<'_>) -> El {
    let ids: HashSet<(&str, &str)> = s.board.profiles.iter().filter(|p| p.name == profile).map(|p| (p.host_id.as_str(), p.id.as_str())).collect();
    let mine: Vec<&Project> = s.board.projects.iter().filter(|p| ids.contains(&(p.host_id.as_str(), p.profile_id.as_str()))).collect();
    let find = ui::icon_button("projects/search", "Search projects (g)", &icons::SEARCH, 26.0).on_press(|s: &mut State, tx: &mut Tx| search(s, tx));
    let title = row()
        .items_center()
        .child(small_caps("PROJECTS".into()))
        .child(small_caps(" · ".into()))
        .child(text(profile.to_owned()).font(TextStyle::new(11.0, 500.0)).color(theme::accent()).shrink().truncate());
    let mut all = vec![heading(title, Some(find)).key("heading").mt(12.0)];
    if mine.is_empty() {
        let said = if s.board.projects.is_empty() { "No projects yet".to_owned() } else { format!("No projects in {profile} yet") };
        all.push(text(said).key("none").font(type_::SMALL).color(theme::faint()).w_full().wrap().px(8.0).py(4.0));
    }
    let hosts: Vec<_> = s.board.hosts.iter().filter(|h| mine.iter().any(|p| p.host_id == h.id)).collect();
    for host in &hosts {
        if hosts.len() > 1 {
            let ink = if host.connected { theme::muted() } else { theme::faint() };
            let said = row()
                .items_center()
                .gap(6.0)
                .child(ui::icon(&icons::MONITOR, 12.0, ink))
                .child(text(host.name.clone()).font(TextStyle::new(11.5, 500.0)).color(ink).shrink().truncate());
            let away = (!host.connected).then(|| text("away").font(type_::FAINT).color(theme::faint()).pr(8.0));
            all.push(heading(said, away).key(format!("host/{}", host.id)));
        }
        let here = || mine.iter().filter(|p| p.host_id == host.id);
        let mut done: HashSet<&str> = HashSet::new();
        for p in here() {
            match p.group_name.as_deref().filter(|g| !g.is_empty()) {
                None => all.push(project_row(p, scope, counts, false)),
                Some(group) if done.insert(group) => {
                    let id = (format!("{profile}/{}", host.id), group.to_owned());
                    let open = !s.sidebar.folded.contains(&id);
                    all.push(group_row(host, group, open).on_press(move |s: &mut State| {
                        if !s.sidebar.folded.remove(&id) {
                            s.sidebar.folded.insert(id.clone());
                        }
                    }));
                    if open {
                        all.extend(here().filter(|p| p.group_name.as_deref() == Some(group)).map(|p| project_row(p, scope, counts, true)));
                    }
                }
                Some(_) => {}
            }
        }
    }
    col().w_full().gap(2.0).pb(12.0).children(all)
}

fn group_row(host: &huntaway_client::model::Host, group: &str, open: bool) -> El {
    ui::tap(format!("group/{}/{group}", host.id), group)
        .expanded(open)
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .hover(theme::hover())
        .child(ui::icon(if open { &icons::FOLDER_OPEN } else { &icons::FOLDER }, 13.0, theme::faint()))
        .child(text(group.to_owned()).font(TextStyle::new(12.0, 500.0)).color(theme::muted()).w(0.0).grow(1.0).truncate())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
}

fn project_row(p: &Project, scope: Option<&Scope>, counts: &Tally<'_>, inside: bool) -> El {
    let to = Scope::Project { host: p.host_id.clone(), id: p.id.clone() };
    let c = counts.get(&(p.host_id.as_str(), p.id.as_str())).copied().unwrap_or_default();
    let row = item(format!("project/{}/{}", p.host_id, p.id), &p.name, scope == Some(&to), key_chip(p), Some(badges(&c)));
    let row = if inside { row.pl(20.0) } else { row };
    row.on_press(move |s: &mut State| s.show(to.clone()))
}

/// The next or the previous profile of the board.
pub fn step(s: &mut State, by: isize) {
    let names = profile_names(&s.board.profiles);
    let Some(at) = names.iter().position(|n| Some(*n) == s.profile()) else { return };
    let to = (at as isize + by).rem_euclid(names.len() as isize) as usize;
    if to != at {
        let to = Scope::Profile(names[to].to_owned());
        s.show(to);
    }
}

/// Opens the search of the projects.
pub fn search(s: &mut State, tx: &mut Tx) {
    begin_search(s);
    tx.focus_when_shown("projects/find", false);
}

pub fn begin_search(s: &mut State) {
    s.sidebar.find = TextEdit::default();
    s.sidebar.hit = 0;
    s.over = Some(Over::Projects);
}

/// The projects with every word of the search in their name, key, group, profile or host: those of the shown profile first.
fn found(s: &State) -> Vec<(&Project, &str, &str)> {
    let whole = s.sidebar.find.text.to_lowercase();
    let words: Vec<&str> = whole.split_whitespace().collect();
    let whole = words.join(" ");
    let shown = s.profile();
    let mut all: Vec<_> = s
        .board
        .projects
        .iter()
        .filter_map(|p| {
            let profile = s.board.profiles.iter().find(|f| f.host_id == p.host_id && f.id == p.profile_id).map_or("", |f| &f.name);
            let host = s.host(&p.host_id).map_or("", |h| &h.name);
            let (key, name) = (p.key.to_lowercase(), p.name.to_lowercase());
            let more = format!("{}\n{}\n{profile}\n{host}", p.group_name.as_deref().unwrap_or(""), p.repo_path).to_lowercase();
            let rank = match () {
                () if words.is_empty() || key == whole => 0,
                () if name == whole => 1,
                () if key.starts_with(&whole) => 2,
                () if name.starts_with(&whole) => 3,
                () if words.iter().all(|w| key.contains(w) || name.contains(w)) => 4,
                () => 5,
            };
            let hit = words.iter().all(|w| key.contains(w) || name.contains(w) || more.contains(w));
            hit.then_some(((rank, shown != Some(profile), name), (p, profile, host)))
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|(_, p)| p).collect()
}

fn pick(s: &mut State, at: usize) {
    if let Some((p, ..)) = found(s).get(at) {
        let to = Scope::Project { host: p.host_id.clone(), id: p.id.clone() };
        s.show(to);
    }
}

fn search_key(s: &mut State, k: &KeyEvent, _: &mut Tx) -> bool {
    let last = found(s).len().saturating_sub(1);
    match k.key {
        Key::Down => s.sidebar.hit = (s.sidebar.hit + 1).min(last),
        Key::Up => s.sidebar.hit = s.sidebar.hit.saturating_sub(1),
        Key::Enter => pick(s, s.sidebar.hit),
        _ => return false,
    }
    true
}

pub fn search_view(s: &State) -> El {
    let hits = found(s);
    let several = s.board.hosts.len() > 1;
    let line = |(i, (p, profile, host)): (usize, &(&Project, &str, &str))| {
        let on = i == s.sidebar.hit;
        let from = if several { format!("{profile} · {host}") } else { (*profile).to_owned() };
        ui::tap(format!("find/{}/{}", p.host_id, p.id), &p.name)
            .a11y_selected(on)
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(10.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(key_chip(p))
            .child(text(p.name.clone()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
            .child(text(from).font(type_::FAINT).color(theme::faint()))
            .on_press(move |s: &mut State| pick(s, i))
    };
    let none = hits.is_empty().then(|| {
        let said = if s.board.projects.is_empty() { "No projects yet".to_owned() } else { format!("No projects match “{}”", s.sidebar.find.text) };
        text(said).key("none").font(TextStyle::new(12.5, 400.0)).color(theme::muted()).align(rune::Align::Center).w_full().wrap().py(24.0)
    });
    let field = ui::input("projects/find", "Search projects", "Search projects by name, key, group or profile…", &s.sidebar.find)
        .single_line()
        .on_edit(|s: &mut State| &mut s.sidebar.find)
        .on_input_change(|s: &mut State, _: &mut Tx| s.sidebar.hit = 0);
    let card = col()
        .key("projects")
        .role("dialog")
        .label("Search projects")
        .w(560.0)
        .max_w_full()
        .padding(8.0)
        .gap(6.0)
        .radius(12.0)
        .fill(theme::panel())
        .border(1.0, theme::line_strong())
        .shadow(16.0, 48.0, Color::BLACK.alpha(0.5))
        .modal_tx(true, State::close_over)
        .on_key_preview(search_key)
        .child(field)
        .child(ui::scroller("projects/hits").max_h(380.0).children(hits.iter().enumerate().map(line)).children(none));
    ui::over("projects/over").items_center().pt(110.0).child(card)
}

/// Asks before the board is left.
pub fn disconnect(s: &State) -> El {
    let said = format!("The app forgets {} and its token. The board itself, its tasks and its agents go on.", s.link.url);
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("disconnect/cancel", "Cancel", ui::Kind::Ghost, ui::Look::default()).on_press(State::close_over))
        .child(ui::button("disconnect/go", "Disconnect", ui::Kind::Danger, ui::Look::default()).autofocus().on_press(|s: &mut State| {
            s.leave_board();
            s.keep();
        }));
    ui::dialog("disconnect-dialog", "Disconnect from this board?", 420.0, vec![ui::prose(said)], footer, State::close_over)
}
