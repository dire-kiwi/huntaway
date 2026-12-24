//! The window: the sidebar, the board, the open task over or beside it, what stands over them all, and the keys.

use std::cell::Cell;
use std::time::Duration;

use rune::{Cx, El, Key, KeyEvent, Tx, WindowPointerEvent, WindowPointerKind, col, el, row};
use rune_kit::Menu;

use crate::page::{self, Page, Stands};
use crate::state::{Over, Phase, State, Top};
use crate::{
    analytics, board, changes, code, compare, connect, controls, dialogs, gallery, guide, inbox, learn, local, new_task, pens, plugins, project, projects,
    requests, settings, setup, sidebar, stack, task, theme, ui, welcome, windows,
};
use huntaway_client::logic::shortcuts::{self, Shortcut};
use huntaway_client::model::Status;

/// What the mouse's buttons, or a finger, are doing.
#[derive(Clone, Copy, PartialEq)]
enum Hand {
    Free,
    Down,
    /// Let go since the last poll: what that does may still be to come.
    Up,
}

thread_local! {
    /// Beside the state, for the window's pointer observer has none and a poll isn't told.
    static HAND: Cell<Hand> = const { Cell::new(Hand::Free) };
}

pub fn on_pointer(e: &WindowPointerEvent) {
    match e.kind() {
        WindowPointerKind::Down => HAND.set(Hand::Down),
        WindowPointerKind::Up => HAND.set(Hand::Up),
        _ => {}
    }
}

/// Whether a click or a drag is under way, which a dialog that opens by itself would break off. Asked by the poll.
pub fn hand_busy(tx: &mut Tx) -> bool {
    let hand = HAND.get();
    if hand == Hand::Up {
        HAND.set(Hand::Free);
        tx.wake_after(Duration::ZERO);
    }
    hand != Hand::Free || tx.is_app_dragging()
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.reads.begin_drawing();
    s.requests.drawn.set(false);
    cx.zoom(windows::zoom(&s.prefs));
    crate::markdown::begin_drawing(s);
    theme::set(theme::Look { dark: s.look.is_dark(cx.system_dark()), tint: settings::profiles::tint(s) });
    let root = el().key("app").w_full().h_full().fill(theme::bg()).font(theme::type_::BODY);
    let root = root.on_window_focus(|s: &mut State, focused: bool, _: &mut Tx| {
        s.focused = focused;
        // A button let go over another window may never be heard of here.
        HAND.set(Hand::Free);
    });
    let mut layer = Vec::new();
    let body = match s.phase {
        Phase::Starting => col().w_full().h_full().center().child(ui::spinner(22.0, theme::accent())),
        Phase::Connect => connect::view(s),
        Phase::Local => local::view(s),
        Phase::Board => whole(s, cx, &mut layer),
    };
    if let Some(request) = &s.popup {
        let menu = Menu::from_popup_menu("popup", request, |s: &mut State, picked: Option<&str>, tx: &mut Tx| {
            s.popup = None;
            tx.resolve_popup_menu(picked);
        });
        menu.build_overlay(&ui::kit(), &mut layer);
    }
    root.child(body).children(layer)
}

fn whole(s: &State, cx: &mut Cx<State>, layer: &mut Vec<El>) -> El {
    ui::cover(!s.top.is_empty() || s.popup.is_some());
    let (width, height) = cx.window_size();
    let room = width - sidebar::WIDTH - 1.0;
    let line = |key: &str| el().key(key.to_owned()).w(1.0).h_full().fill(theme::line());
    let open = s.open.as_ref();
    let beside = open.filter(|_| s.stands() == Some(Stands::Beside)).map(|t| {
        let wide = (room * 0.5).clamp(420.0_f32.min(room), 900.0);
        (wide, task::panel(s, t, wide, cx))
    });
    let board = room - beside.as_ref().map_or(0.0, |(wide, _)| wide + 1.0);
    let whole = open.filter(|_| s.stands() == Some(Stands::Whole));
    let page = match (whole, &s.page) {
        (_, Page::Board) if let Some(p) = s.unready() => setup::view(s, p, board, cx).key("setup"),
        (Some(t), _) => task::panel(s, t, board, cx).w(board).key("page"),
        (None, Page::Board) if welcome::is_new(s) => welcome::view(s, board).key("page"),
        (None, Page::Board) if s.prefs.threads => inbox::empty(s, board).key("page"),
        (None, Page::Board) => board::view(s, board, cx).key("board"),
        (None, Page::Settings(tab)) => settings::view(s, *tab, board).key("page"),
        (None, Page::Analytics(profile)) => analytics::view(s, profile.as_deref(), board).key("page"),
        (None, Page::Guide(id)) => guide::view(id, board).key("page"),
        (None, Page::Host(id)) => settings::host::view(s, id, board).key("page"),
        (None, Page::Project { host, id, tab }) => project::view(s, host, id, *tab, board).key("page"),
        (None, Page::Gallery { host, id }) => gallery::view(s, host, id, board).key("page"),
        (None, Page::Learn(whose)) => learn::view(s, whose, board).key("page"),
        (None, Page::Subject { whose, host, id, guide }) => learn::subject::view(s, whose, host, id, guide.as_deref(), board, cx).key("page"),
        (None, Page::Plugin { id, path }) => plugins::view(s, id, path, board).key("page"),
        (None, _) => page::view(s, board),
    };
    let main = row()
        .w_full()
        .h_full()
        .child(if s.prefs.threads { inbox::view(s) } else { sidebar::view(s) })
        .child(line("line"))
        .child(page)
        .children(beside.map(|(wide, panel)| row().key("beside").h_full().child(line("edge")).child(panel.w(wide))));
    if let Some(t) = open.filter(|_| s.covers()) {
        layer.push(task::dialog(s, t, (width, height), cx));
    }
    layer.extend(controls::found(s));
    match &s.over {
        None => {}
        Some(Over::Settings(of)) => layer.push(settings::dialog(s, of, (width, height))),
        Some(Over::CardMenu(t, at)) => board::card_menu(s, t, *at, layer),
        Some(Over::Held(m)) => layer.extend(board::held(s, m)),
        Some(Over::Unmerged(m)) => layer.extend(board::unmerged(s, &m.to)),
        Some(Over::Queue) => layer.push(board::queue(s)),
        Some(Over::Reminders) => layer.push(board::reminders(s)),
        Some(Over::Remind(t)) => layer.extend(dialogs::remind_menu(s, t)),
        Some(Over::Filter) => layer.push(controls::filter_menu(s, &board::Seen::of(s))),
        Some(Over::Sort) => layer.push(controls::sort_menu(s)),
        Some(Over::StackMenu(key, at)) => stack::menu(s, key, *at, layer),
        Some(Over::PenMenu(key, at)) => pens::tab_menu(s, key, *at, layer),
        Some(Over::Pens) => layer.push(pens::inactive_menu(s)),
        Some(Over::Picked(first)) => board::picked_menu(s, first, layer),
        Some(Over::TaskReminder(t)) => task::remind_menu(s, t, layer),
        Some(Over::Tracked(id, at)) => crate::details::tracked_menu(s, id, *at, layer),
        Some(Over::Asana(t)) => layer.extend(crate::links::view(s, &crate::links::Of::Task(t.clone()))),
        Some(Over::Rules(t)) => layer.push(crate::rules::view(s, t)),
        Some(Over::Compare(t)) => layer.extend(crate::compare::view(s, t, (width, height))),
        Some(Over::Context(t)) => layer.extend(crate::context::view(s, t)),
        Some(Over::Agents(t)) => layer.push(crate::agents::menu(s, t)),
        Some(Over::Import(t)) => layer.extend(crate::memory::import_view(s, t)),
        Some(Over::Reply(t, at)) => layer.extend(crate::interactive::dialog(s, t, at, (width, height))),
        Some(Over::Rewind(t)) => layer.extend(crate::rewind::view(s, t)),
        Some(Over::Ask(ask)) => layer.extend(dialogs::view(s, ask)),
        Some(Over::Projects) => layer.push(projects::search_view(s)),
        Some(Over::ProjectMenu(host, id, at)) => projects::menu(s, host, id, *at, layer),
        Some(Over::GroupMenu(host, name, at)) => projects::group_menu(s, host, name, *at, layer),
        Some(Over::ProfileMenu(name, at)) => sidebar::profile_menu(name, *at, layer),
        Some(Over::MarkedMenu(t, at)) => inbox::menu(s, t, *at, layer),
        Some(Over::NewTask) => layer.push(new_task::view(s, height)),
        Some(Over::AppMenu) => sidebar::app_menu(s, layer),
        Some(Over::Modes(t)) => crate::composer::modes_menu(s, t, layer),
        Some(Over::Model(t)) => crate::models::models_menu(s, t, layer),
        Some(Over::Versions(t, label)) => crate::document::versions_menu(s, t, *label, layer),
        Some(Over::Briefs(t)) => crate::brief::days_menu(s, t, layer),
        Some(Over::Effort(t)) => crate::models::efforts_menu(s, t, layer),
        Some(Over::Picture(host, f)) => layer.push(crate::attach::lightbox(s, host, f, (width, height))),
        Some(Over::Google(of)) => layer.push(crate::google::dialog(s, of)),
        Some(Over::PlanModes(id)) => requests::modes_menu(s, id, layer),
        Some(Over::Disconnect) => layer.push(sidebar::disconnect(s)),
    }
    for (i, top) in s.top.iter().enumerate() {
        ui::cover(i + 1 < s.top.len() || s.popup.is_some());
        match top {
            Top::Pick(pick) => layer.push(crate::pick::view(s, pick)),
            Top::Confirm(asked) => layer.push(crate::confirm::view(s, asked)),
            Top::Asana => layer.extend(crate::links::view(s, &crate::links::Of::New)),
            Top::Help { anchor, label, said } => layer.push(settings::help_view(anchor, label, said)),
            Top::Settings(of) => layer.push(settings::dialog(s, of, (width, height))),
            Top::Automation => layer.extend(crate::automations::editor(s, height)),
        }
    }
    match welcome::rehearsal(s) {
        Some(strip) => col().w_full().h_full().child(strip).child(main.grow(1.0).min_h(0.0).key("main")),
        None => main,
    }
}

/// The web board's keys (apps/web/src/shortcuts.ts), for what is here. None of them while a text field is typed in.
pub fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    if windows::on_key(s, k, tx) {
        return true;
    }
    if s.phase != Phase::Board {
        return false;
    }
    if s.top.is_empty() && settings::keys::on_key(s, k) {
        return true;
    }
    let over = s.over.is_some() || !s.top.is_empty();
    let dialog = over || s.covers();
    if k.is_command('k') && !k.mods.shift && !k.mods.alt {
        if !dialog {
            projects::search(s, tx);
        }
        return !dialog;
    }
    if tx.text_focused() {
        return false;
    }
    if compare::on_key(s, k) {
        return true;
    }
    if !over && (changes::on_key(s, k, tx) || code::on_key(s, k, tx)) {
        return true;
    }
    if k.key == Key::Escape {
        let picked = !over && !s.kanban.picked.is_empty();
        let closes = over || picked || s.open.is_some();
        if picked {
            s.kanban.picked.clear();
        } else if !s.top.is_empty() {
            s.close_top(tx);
        } else if over {
            s.close_over(tx);
        } else {
            s.leave_task(tx);
        }
        return closes;
    }
    let Key::Text(said) = &k.key else { return false };
    if k.mods.cmd || k.mods.alt || k.mods.logo || over {
        return false;
    }
    if let Some(nth) = said.parse::<usize>().ok().filter(|n| (1..=9).contains(n)) {
        return s.popup.is_none() && !tx.key_repeat() && requests::pick_nth(s, nth - 1);
    }
    if dialog {
        return false;
    }
    let is = |of| shortcuts::is(&s.prefs.keys, of, said);
    match () {
        () if is(Shortcut::NextProfile) => sidebar::step(s, 1),
        () if is(Shortcut::PreviousProfile) => sidebar::step(s, -1),
        () if is(Shortcut::Assistant) => return sidebar::to_assistant(s),
        () if is(Shortcut::Projects) => projects::search(s, tx),
        () if is(Shortcut::NewTask) => new_task::open(s, Status::Todo, tx),
        () if is(Shortcut::Search) => tx.focus("board/search", false),
        () => return false,
    }
    true
}
