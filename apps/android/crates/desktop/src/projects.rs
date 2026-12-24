//! The projects of the sidebar: their search, their menus and their groups (apps/web/src/components/layout/ProjectSearchModal.tsx,
//! sidebar/sidebarState.ts).

use huntaway_client::logic::board::profile_names;
use huntaway_client::logic::inbox::Only;
use huntaway_client::logic::kanban::Scope;
use huntaway_client::logic::sidebar::{Hit, group_key, group_names, group_projects, mark, profile_of, search as find, set};
use huntaway_client::model::Project;
use rune::tok::TextStyle;
use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, row, text};
use rune_kit::{Menu, MenuItem};
use serde_json::json;

use crate::action::{self, Action};
use crate::confirm::{self, Confirm};
use crate::dialogs::{self, Ask};
use crate::sidebar::{avatar, badges, key_chip, tally};
use crate::state::{Over, State};
use crate::theme::{self, type_};
use crate::windows::{self, At};
use crate::{icons, ui};

/// Shows a project: its board, or its threads in the threads workspace.
pub fn show(s: &mut State, host: &str, id: &str) {
    let Some(p) = s.project(host, id) else { return };
    let owner = profile_of(&s.board, host, &p.profile_id).map(str::to_owned);
    if let Some(owner) = owner.filter(|_| s.prefs.threads) {
        only(s, &owner, Some(Only::Project(host.to_owned(), id.to_owned())));
        return s.show(Scope::Profile(owner));
    }
    s.show(Scope::Project { host: host.to_owned(), id: id.to_owned() });
}

/// Narrows a profile's inbox to `of`.
pub fn only(s: &mut State, profile: &str, of: Option<Only>) {
    s.prefer(|p| {
        match of {
            Some(of) => p.inbox_only.insert(profile.to_owned(), of),
            None => p.inbox_only.remove(profile),
        };
    });
}

/// Opens the search of the projects.
pub fn search(s: &mut State, tx: &mut Tx) {
    begin_search(s);
    tx.focus_when_shown(FIND, false);
}

const FIND: &str = "projects/find";

pub fn begin_search(s: &mut State) {
    s.sidebar.find = TextEdit::default();
    s.sidebar.hit = 0;
    s.over = Some(Over::Projects);
}

fn found(s: &State) -> Vec<Hit<'_>> {
    find(&s.board, &s.sidebar.find.text, s.profile(), &s.prefs.marks)
}

fn pick(s: &mut State, at: usize, board: bool) {
    let Some((host, id)) = found(s).get(at).map(|hit| (hit.project.host_id.clone(), hit.project.id.clone())) else { return };
    if board && s.prefs.threads {
        s.prefer(|p| p.threads = false);
    }
    show(s, &host, &id);
}

fn search_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let count = found(s).len();
    let step = |s: &mut State, by: usize, tx: &mut Tx| {
        if count > 0 {
            s.sidebar.hit = (s.sidebar.hit.min(count - 1) + by) % count;
            if let Some(hit) = found(s).get(s.sidebar.hit) {
                tx.scroll_into_view(format!("find/{}/{}", hit.project.host_id, hit.project.id));
            }
        }
    };
    if k.is_command('k') {
        s.over = None;
        return true;
    }
    match k.key {
        Key::Down => step(s, 1, tx),
        Key::Up => step(s, count.saturating_sub(1), tx),
        _ if k.is_command('n') || k.is_command('j') => step(s, 1, tx),
        _ if k.is_command('p') => step(s, count.saturating_sub(1), tx),
        Key::Enter => pick(s, s.sidebar.hit, k.mods.shift),
        _ => return false,
    }
    true
}

fn chip(what: &str) -> El {
    text(what.to_owned()).key(what.to_owned()).font(TextStyle::new(10.5, 400.0)).color(theme::faint())
}

fn hit_line(s: &State, i: usize, hit: &Hit<'_>, tally: &crate::sidebar::Tally) -> El {
    let p = hit.project;
    let on = i == s.sidebar.hit;
    let marks = &s.prefs.marks;
    let current = matches!(s.scope(), Some(Scope::Project { host, id }) if host == p.host_id && id == p.id);
    let several = s.board.hosts.len() > 1;
    let offline = !s.host(&p.host_id).is_some_and(|h| h.connected);
    let says = [(current, "current"), (marks.is_hidden(p), "hidden"), (offline, "offline")].into_iter().filter(|(on, _)| *on).map(|(_, said)| chip(said));
    let group = p.group_name.as_deref().filter(|g| !g.is_empty());
    let place: Vec<&str> = group.into_iter().chain(several.then_some(hit.host)).collect();
    let place = (!place.is_empty()).then(|| text(place.join(" · ")).key("place").font(type_::FAINT).color(theme::faint()).w_full().truncate());
    let names =
        row().w_full().items_center().gap(6.0).child(text(p.name.clone()).key("name").font(type_::NAV).color(theme::fg()).shrink().truncate()).children(says);
    let glyph = |on: bool, glyph, label: &str| on.then(|| row().key(label.to_owned()).role("img").label(label).child(ui::icon(glyph, 11.0, theme::faint())));
    let elsewhere = s.profile() != Some(hit.profile);
    let from = elsewhere.then(|| {
        row()
            .key("profile")
            .items_center()
            .gap(5.0)
            .child(avatar(hit.profile, false))
            .child(text(hit.profile.to_owned()).font(type_::FAINT).color(theme::faint()))
    });
    ui::tap(format!("find/{}/{}", p.host_id, p.id), &p.name)
        .role("option")
        .a11y_selected(on)
        .w_full()
        .min_h(36.0)
        .px(10.0)
        .py(5.0)
        .gap(10.0)
        .radius(6.0)
        .fill(if on { theme::raised() } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(key_chip(p))
        .child(col().w(0.0).grow(1.0).child(names).children(place))
        .child(badges(&tally.project(p)).key("counts"))
        .children(glyph(marks.is_favorite(p), &icons::STAR_ON, "Favorite"))
        .children(glyph(marks.is_pinned(p), &icons::PIN, "Pinned"))
        .children(from)
        .on_press(move |s: &mut State, tx: &mut Tx| pick(s, i, tx.mods().shift))
}

pub fn search_view(s: &State) -> El {
    let hits = found(s);
    let tally = tally(s);
    let none = hits.is_empty().then(|| {
        let said = if s.board.projects.is_empty() { "No projects yet".to_owned() } else { format!("No projects match “{}”", s.sidebar.find.text) };
        text(said).key("none").font(TextStyle::new(12.5, 400.0)).color(theme::muted()).align(rune::Align::Center).w_full().wrap().py(24.0)
    });
    let field = ui::input(FIND, "Search projects", "Search projects by name, key, group or profile…", &s.sidebar.find)
        .single_line()
        .on_edit(|s: &mut State| &mut s.sidebar.find)
        .on_input_change(|s: &mut State, _: &mut Tx| s.sidebar.hit = 0);
    let keys = if s.prefs.threads { "↑ ↓ navigate   ↵ filter threads   ⇧↵ kanban board" } else { "↑ ↓ navigate   ↵ open" };
    let count = format!("{} project{}", hits.len(), if hits.len() == 1 { "" } else { "s" });
    let small = |said: String| text(said).font(type_::FAINT).color(theme::faint());
    let card = col()
        .key("projects/dialog")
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
        .child(ui::scroller("projects/hits").max_h(380.0).children(hits.iter().enumerate().map(|(i, hit)| hit_line(s, i, hit, &tally))).children(none))
        .child(row().w_full().px(8.0).py(2.0).justify_between().child(small(keys.into())).child(small(count)));
    ui::over("projects/over").items_center().pt(110.0).child(card)
}

/// Puts projects of a host in the group called `name`, or in none, one after another, then goes on.
fn regroup(
    s: &mut State,
    host: String,
    mut left: Vec<String>,
    name: Option<String>,
    at: fn(&mut State) -> &mut Action,
    then: impl FnOnce(&mut State) + 'static,
) {
    let Some(next) = left.pop() else { return then(s) };
    let payload = json!({ "id": next, "patch": { "group_name": name } });
    action::run(s, &host.clone(), "projects.update", payload, at, move |s, answer, _| {
        if answer.is_some() {
            regroup(s, host, left, name, at, then);
        }
    });
}

/// Goes from the board of a group that is no more to `to`.
fn leave_group(s: &mut State, host: &str, name: &str, to: Scope) {
    let was = Scope::Group { host: host.to_owned(), name: name.to_owned() };
    if s.picked.as_ref() == Some(&was) {
        s.show(to);
    }
}

/// Gives projects the group that is written in the dialog: a new one, or the name `was` is to have.
pub fn name_group(s: &mut State, host: &str, was: Option<&str>, projects: &[String]) {
    let name = s.asked.first.text.trim().to_owned();
    if name.is_empty() || s.asked.action.busy() {
        return;
    }
    let (host, was) = (host.to_owned(), was.map(str::to_owned));
    let to = name.clone();
    regroup(
        s,
        host.clone(),
        projects.to_vec(),
        Some(name),
        |s| &mut s.asked.action,
        move |s| {
            if matches!(s.over, Some(Over::Ask(Ask::Group { .. }))) {
                s.over = None;
            }
            let Some(was) = was.filter(|was| *was != to) else { return };
            let (old, new) = (group_key(&host, &was), group_key(&host, &to));
            s.prefer(|p| {
                if p.turned.remove(&old) {
                    p.turned.insert(new);
                }
            });
            // The board hears of its projects' new group a moment later.
            let to = Scope::Group { host: host.clone(), name: to };
            leave_group(s, &host, &was, to);
        },
    );
}

fn closes(s: &mut State, _: &mut Tx) {
    if matches!(s.over, Some(Over::ProjectMenu(..) | Over::GroupMenu(..))) {
        s.over = None;
    }
}

fn line(label: &str, key: &str, does: impl Fn(&mut State, &mut Tx) + 'static) -> MenuItem {
    MenuItem::new(label).key(key).on_select_tx(move |s: &mut State, tx: &mut Tx| {
        s.close_over(tx);
        does(s, tx);
    })
}

/// Asks whether to take a project off the board.
pub fn archive(s: &mut State, p: &Project) {
    let (host, id) = (p.host_id.clone(), p.id.clone());
    let asked = Confirm {
        title: format!("Archive {}", p.name),
        body: "The project goes off the board: out of the sidebar, the inbox and its group, and agents can't add tasks to it. Its tasks, worktrees and \
               branches are kept. To bring it back, unarchive it in Settings → Archived projects."
            .into(),
        does: "Archive project",
        host: p.host_id.clone(),
        method: "projects.update",
        payload: json!({ "id": p.id, "patch": { "archived": true } }),
        then: Box::new(move |s, _| {
            let open = s.open.as_ref().and_then(|t| s.task(t)).is_some_and(|t| t.host_id == host && t.project_id.as_ref() == Some(&id));
            if open {
                s.shut_task();
            }
            if matches!(&s.picked, Some(Scope::Project { host: at, id: of }) if *at == host && *of == id) {
                s.picked = None;
                s.visit(crate::page::Page::Board);
            }
        }),
    };
    confirm::ask(s, asked);
}

/// What can be done with a project in the sidebar.
pub fn menu(s: &State, host: &str, id: &str, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let Some(p) = s.project(host, id) else { return };
    let marks = &s.prefs.marks;
    let mut menu = Menu::new("project-menu")
        .label(p.name.clone())
        .at(x, y)
        .open(true)
        .min_width(210.0)
        .on_close_tx(closes)
        .focus_return(format!("project/{host}/{id}"))
        .group_label(format!("Group {} in", p.name));
    let puts = |name: Option<&str>| {
        let (host, id, name) = (host.to_owned(), id.to_owned(), name.map(str::to_owned));
        move |s: &mut State, _: &mut Tx| regroup(s, host.clone(), vec![id.clone()], name.clone(), |s| &mut s.sidebar.grouping, |_| {})
    };
    for name in group_names(&s.board, p) {
        menu = menu.item(line(name, &format!("group/{name}"), puts(Some(name))).checked(p.group_name.as_deref() == Some(name)));
    }
    let new = Ask::Group { host: host.to_owned(), was: None, projects: vec![id.to_owned()] };
    let grouped = p.group_name.as_deref().is_some_and(|g| !g.is_empty());
    let marked = |change: fn(&mut huntaway_client::logic::sidebar::Marks, &Project)| {
        let p = p.clone();
        move |s: &mut State, _: &mut Tx| s.prefer(|prefs| change(&mut prefs.marks, &p))
    };
    menu = menu
        .item(line("New group…", "group-new", move |s, tx| dialogs::open(s, new.clone(), tx)))
        .item(line("No group", "group-none", puts(None)).checked(!grouped))
        .separator()
        .item(if marks.favorites.contains(&mark(p)) {
            line("Remove from favorites", "favorite", marked(|m, p| m.favor(p, false)))
        } else {
            line("Add to favorites", "favorite", marked(|m, p| m.favor(p, true)))
        });
    if marks.is_pinned(p) {
        menu = menu.item(line("Unpin", "pin", marked(|m, p| set(&mut m.pinned, mark(p), false))));
    } else if profile_names(&s.board.profiles).len() > 1 {
        menu = menu.item(line("Pin to every profile", "pin", marked(|m, p| set(&mut m.pinned, mark(p), true))));
    }
    let hides = if marks.is_hidden(p) {
        line("Show in sidebar", "hide", marked(|m, p| set(&mut m.hidden, mark(p), false)))
    } else {
        line("Hide from sidebar", "hide", marked(|m, p| set(&mut m.hidden, mark(p), true)))
    };
    if let Some(profile) = profile_of(&s.board, host, &p.profile_id) {
        let at = At::new(profile, Scope::Project { host: host.to_owned(), id: id.to_owned() });
        menu = menu.item(line(windows::NEW, "window", move |s, _| windows::open(s, Some(&at))));
    }
    let gone = p.clone();
    menu.item(hides).item(line("Archive…", "archive", move |s, _| archive(s, &gone))).build_overlay(&ui::kit(), layer);
}

/// What can be done with a group: with all its projects, or as far as it is listed.
pub fn group_menu(s: &State, host: &str, name: &str, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let all: Vec<String> = group_projects(&s.board, host, name).iter().map(|p| p.id.clone()).collect();
    let profile = s.profile();
    let marks = &s.prefs.marks;
    let listed: Vec<Project> = group_projects(&s.board, host, name)
        .into_iter()
        .filter(|p| profile_of(&s.board, host, &p.profile_id) == profile || marks.is_pinned(p))
        .cloned()
        .collect();
    let (some, every) = (listed.iter().any(|p| marks.is_pinned(p)), listed.iter().all(|p| marks.is_pinned(p)));
    let (of, was, ids) = (host.to_owned(), name.to_owned(), all.clone());
    let renames = Ask::Group { host: of.clone(), was: Some(was.clone()), projects: all };
    let ungroup = move |s: &mut State, _: &mut Tx| {
        let (host, was, first) = (of.clone(), was.clone(), ids.first().cloned());
        regroup(
            s,
            of.clone(),
            ids.clone(),
            None,
            |s| &mut s.sidebar.grouping,
            move |s| {
                if let Some(id) = first {
                    leave_group(s, &host.clone(), &was, Scope::Project { host, id });
                }
            },
        );
    };
    let each = |to: bool, of: fn(&mut huntaway_client::logic::sidebar::Marks) -> &mut std::collections::BTreeSet<String>| {
        let listed: Vec<String> = listed.iter().map(mark).collect();
        move |s: &mut State, _: &mut Tx| s.prefer(|p| listed.iter().for_each(|key| set(of(&mut p.marks), key.clone(), to)))
    };
    let mut menu = Menu::new("group-menu")
        .label(name.to_owned())
        .at(x, y)
        .open(true)
        .min_width(200.0)
        .on_close_tx(closes)
        .focus_return(format!("group/{host}/{name}"))
        .group_label(name.to_owned())
        .item(line("Rename group…", "rename", move |s, tx| dialogs::open(s, renames.clone(), tx)))
        .item(line("Ungroup", "ungroup", ungroup))
        .separator();
    if some || profile_names(&s.board.profiles).len() > 1 {
        menu = menu.item(line(if every { "Unpin" } else { "Pin to every profile" }, "pin", each(!every, |m| &mut m.pinned)));
    }
    menu.item(line("Hide from sidebar", "hide", each(true, |m| &mut m.hidden))).build_overlay(&ui::kit(), layer);
}
