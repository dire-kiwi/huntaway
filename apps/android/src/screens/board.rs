//! The Board tab: which board this is and how it does, its profiles, hosts and pages, and the way off it.

use huntaway_client::logic::board::profile_names;
use huntaway_client::model::Session;
use rune::{Cx, El, Tx, col, row, text};
use serde_json::Value;

use crate::icons::{self, Icon};
use crate::screens::{connect, page};
use crate::shell::pick_profile;
use crate::state::{PageRef, Screen, Sheet, State};
use crate::theme::{self, space, type_};
use crate::ui::{self, Kind, Mark};

/// How the phone's own connection to the hub is.
pub fn hub_session(s: &State) -> Session {
    let hub = s.board.local_host_id.as_deref().unwrap_or_default();
    s.board.sessions.get(hub).cloned().unwrap_or_default()
}

fn session_pill(session: &Session) -> El {
    let away = Mark::Icon(icons::ALERT_CIRCLE_OUTLINE);
    match session {
        Session::Live => ui::pill("Live", theme::green(), Mark::Dot),
        Session::Connecting => ui::pill("Connecting…", theme::muted(), Mark::Busy),
        Session::Offline(_) => ui::pill("Offline", theme::amber(), away),
        Session::Unauthorized => ui::pill("Turned down", theme::amber(), away),
        Session::NeedsUpdate => ui::pill("Needs an update", theme::amber(), away),
    }
}

/// The hub's own name, or its address.
fn name(s: &State) -> &str {
    s.board.hosts.iter().find(|h| h.local).map_or(&s.link.url, |h| &h.name)
}

fn title(key: &str, title: &str) -> El {
    ui::section(format!("board/{key}"), title, None, None, None)
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let hub = hub_session(s);
    let address = s.link.url.split_once("://").map_or(s.link.url.as_str(), |(_, rest)| rest);
    let refused = "The board turned this phone down: it was unpaired, or its token changed. Pair with it again.";
    let card = ui::card()
        .padding(space::LG)
        .gap(space::SM)
        .child(
            row()
                .w_full()
                .gap(space::SM)
                .items_center()
                .child(text(name(s).to_owned()).font(rune::tok::TextStyle { size: 18.0, ..type_::TITLE }).color(theme::fg()).grow(1.0).truncate())
                .child(session_pill(&hub)),
        )
        .child(text(address.to_owned()).key("board/address").font(type_::MUTED).color(theme::muted()).w_full().wrap_anywhere().selectable(true))
        .children((hub == Session::Unauthorized).then(|| text(refused).font(type_::MUTED).color(theme::amber()).w_full().wrap()));
    let body = col().w_full().pb(space::XL).child(card).children(profiles(s)).children(hosts(s)).children(pages(s)).children(this_board(s));
    ui::scroller("board/scroll").child(body)
}

fn profiles(s: &State) -> Vec<El> {
    let names = profile_names(&s.board.profiles);
    if names.len() < 2 {
        return Vec::new();
    }
    let chips = names.into_iter().map(|name| {
        let picked = name.to_owned();
        ui::chip(format!("board/profile/{name}"), name, Some(name) == s.profile(), Some(icons::PERSON_CIRCLE_OUTLINE))
            .on_press(move |s: &mut State| pick_profile(s, &picked))
    });
    vec![title("profile", "Profile"), row().w_full().flex_wrap().gap(space::SM).px(space::MD).children(chips)]
}

fn hosts(s: &State) -> Vec<El> {
    if s.board.hosts.len() < 2 {
        return Vec::new();
    }
    let rows = s.board.hosts.iter().map(|h| {
        let session = s.board.sessions.get(&h.id).cloned().unwrap_or_default();
        row()
            .w_full()
            .gap(space::SM)
            .items_center()
            .child(text(h.name.clone()).font(type_::BODY).color(theme::fg()).grow(1.0).truncate())
            .child(if h.connected { session_pill(&session) } else { ui::pill("Away", theme::faint(), Mark::Dot) })
    });
    vec![title("hosts", "Hosts"), ui::card().gap(space::MD).children(rows)]
}

fn lead(glyph: Icon) -> Option<El> {
    Some(ui::icon(glyph, 20.0, theme::muted()))
}

/// The hub's plugins with a page of their own. Docs has its tab.
fn pages(s: &State) -> Vec<El> {
    let Some(hub) = &s.board.local_host_id else { return Vec::new() };
    let page::Listed::Plugins(plugins) = page::plugins(s, hub) else { return Vec::new() };
    let rows: Vec<El> = plugins
        .iter()
        .filter(|p| p.error.is_none() && p.id != "docs")
        .filter_map(|p| {
            let nav = p.nav.as_ref()?;
            let page = PageRef { plugin: p.id.clone(), path: String::new(), search: String::new() };
            let row = ui::sheet_row(format!("board/page/{}", p.id), &nav.title, None, lead(icons::BROWSERS_OUTLINE), false, false);
            Some(row.on_press(move |s: &mut State| s.open(Screen::Page(page.clone()))))
        })
        .collect();
    if rows.is_empty() { rows } else { vec![title("pages", "Pages"), ui::card().padding(space::XS).gap(0.0).children(rows)] }
}

fn this_board(s: &State) -> Vec<El> {
    let url = s.link.url.clone();
    let rows = [
        ui::sheet_row("board/web", "Open on the web", None, lead(icons::OPEN_OUTLINE), false, false)
            .on_press(move |_: &mut State, tx: &mut Tx| page::open_in_browser(&url, tx)),
        ui::sheet_row("board/another", "Connect another board", None, lead(icons::ADD_CIRCLE_OUTLINE), false, false).on_press(|s: &mut State| {
            connect::enter(s);
            s.open(Screen::Connect);
        }),
        ui::sheet_row("board/forget", "Forget this board", None, Some(ui::icon(icons::LOG_OUT_OUTLINE, 20.0, theme::red())), false, true)
            .on_press(|s: &mut State| s.sheet = Some(Sheet::Forget)),
    ];
    vec![title("this", "This board"), ui::card().padding(space::XS).gap(0.0).children(rows)]
}

pub fn forget_sheet(s: &State, cx: &Cx<State>) -> El {
    let said = format!("The phone unpairs from {} and forgets its address. The board and its tasks stay as they are; pair again to come back.", name(s));
    let body = text(said).font(type_::MUTED).color(theme::muted()).w_full().wrap().px(space::SM);
    let confirm = ("Forget it", Kind::Danger, Some(icons::LOG_OUT_OUTLINE));
    ui::confirm_sheet("Forget this board?", ui::sheet_insets(cx), col().child(body), confirm, forget)
}

fn forget(s: &mut State, _: &mut Tx) {
    if let Some(client) = s.leave_board() {
        // The client stays until the board has heard, or can't be reached to be told.
        s.when(client.call_hub("hub.devices.unpair", Value::Null), move |_, _, _| drop(client));
    }
    s.keep();
    connect::enter(s);
}
