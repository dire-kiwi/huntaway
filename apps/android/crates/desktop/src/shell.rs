//! The window: the sidebar, the board, the open task over or beside it, what stands over them all, and the keys.

use rune::{Cx, El, Key, KeyEvent, Tx, col, el, row};
use rune_kit::Menu;

use crate::state::{Over, Phase, State};
use crate::{board, connect, new_task, requests, sidebar, task, theme, ui};
use huntaway_client::model::Status;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    theme::set_dark(s.look.is_dark(cx.system_dark()));
    let root = el().key("app").w_full().h_full().fill(theme::bg()).font(theme::type_::BODY);
    let root = root.on_window_focus(|s: &mut State, focused: bool, _: &mut Tx| s.focused = focused);
    let mut layer = Vec::new();
    let body = match s.phase {
        Phase::Starting => col().w_full().h_full().center().child(ui::spinner(22.0, theme::accent())),
        Phase::Connect => connect::view(s),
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
    let (width, height) = cx.window_size();
    let room = width - sidebar::WIDTH - 1.0;
    let line = |key: &str| el().key(key.to_owned()).w(1.0).h_full().fill(theme::line());
    let open = s.open.as_ref();
    let beside = open.filter(|_| s.beside).map(|t| {
        let wide = (room * 0.5).clamp(420.0_f32.min(room), 900.0);
        (wide, task::panel(s, t, wide, cx))
    });
    let board = room - beside.as_ref().map_or(0.0, |(wide, _)| wide + 1.0);
    let main = row()
        .w_full()
        .h_full()
        .child(sidebar::view(s))
        .child(line("line"))
        .child(board::view(s, board, cx).key("board"))
        .children(beside.map(|(wide, panel)| row().key("beside").h_full().child(line("edge")).child(panel.w(wide))));
    if let Some(t) = open.filter(|_| !s.beside) {
        layer.push(task::dialog(s, t, (width, height), cx));
    }
    layer.extend(board::found(s));
    match &s.over {
        None => {}
        Some(Over::CardMenu(t, at)) => board::card_menu(s, t, *at, layer),
        Some(Over::Held(m)) => layer.extend(board::held(s, m)),
        Some(Over::Unmerged(m)) => layer.extend(board::unmerged(s, m)),
        Some(Over::Queue) => layer.push(board::queue(s)),
        Some(Over::Projects) => layer.push(sidebar::search_view(s)),
        Some(Over::NewTask) => layer.push(new_task::view(s)),
        Some(Over::AppMenu) => sidebar::app_menu(s, layer),
        Some(Over::Modes(t)) => crate::composer::modes_menu(s, t, layer),
        Some(Over::PlanModes(id)) => requests::modes_menu(s, id, layer),
        Some(Over::Disconnect) => layer.push(sidebar::disconnect(s)),
    }
    main
}

/// The web board's keys (apps/web/src/shortcuts.ts), for what is here. None of them while a text field is typed in.
pub fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    if s.phase != Phase::Board {
        return false;
    }
    let over = s.over.is_some();
    let dialog = over || (s.open.is_some() && !s.beside);
    if k.is_command('k') && !k.mods.shift && !k.mods.alt {
        if !dialog {
            sidebar::search(s, tx);
        }
        return !dialog;
    }
    if tx.text_focused() {
        return false;
    }
    if k.key == Key::Escape {
        let closes = over || s.open.is_some();
        if over {
            s.close_over(tx);
        } else {
            s.close_task(tx);
        }
        return closes;
    }
    let Key::Text(said) = &k.key else { return false };
    if k.mods.cmd || k.mods.alt || k.mods.logo || over {
        return false;
    }
    if let Some(nth) = said.parse::<usize>().ok().filter(|n| (1..=9).contains(n)) {
        return requests::pick_nth(s, nth - 1);
    }
    if dialog {
        return false;
    }
    match said.as_str() {
        "p" => sidebar::step(s, 1),
        "P" => sidebar::step(s, -1),
        "g" => sidebar::search(s, tx),
        "c" => new_task::open(s, Status::Todo, tx),
        "/" => tx.focus("board/search", false),
        _ => return false,
    }
    true
}
