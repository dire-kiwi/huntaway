//! Huntaway on a desktop, drawn with Rune: the web board's columns and a task's thread as one native Rust app
//! (apps/android/crates/desktop/README.md).

#![forbid(unsafe_code)]

mod action;
mod add_project;
mod agents;
mod analytics;
mod attach;
mod automations;
mod background;
mod badges;
mod board;
mod brief;
mod browser;
mod cards;
mod changes;
mod code;
mod compare;
mod complete;
mod composer;
mod confirm;
mod connect;
mod context;
mod controls;
mod desk;
mod details;
mod dialogs;
mod dictate;
mod document;
mod film;
mod flows;
mod form;
mod forward;
mod frame;
mod gallery;
mod google;
mod graph;
mod guide;
pub mod icons;
mod inbox;
mod interactive;
mod keep;
mod lasso;
mod learn;
mod links;
mod list;
mod local;
mod log;
mod markdown;
mod memory;
mod models;
mod new_task;
mod notify;
mod page;
mod patch;
mod pens;
mod pick;
mod plugins;
mod prefs;
mod project;
mod projects;
mod reads;
mod requests;
mod review;
mod reviewers;
mod rewind;
mod routines;
mod rules;
mod saved;
pub mod scenes;
mod settings;
mod setup;
mod shell;
mod sidebar;
mod stack;
mod state;
mod task;
mod terminal;
#[cfg(test)]
mod tests;
mod theme;
mod thread;
mod tools;
mod tree;
mod ui;
mod usage;
mod vt;
mod vt_input;
mod welcome;
mod windows;

use std::ffi::OsStr;
use std::time::Duration;

use huntaway_client::BoardLink;
use huntaway_client::logic::connect::parse_board_link;
use rune::{App, AppSpec, Tx};
use state::State;

pub(crate) const SIZE: (f32, f32) = (1440.0, 900.0);
/// What the system knows the app by.
const ID: &str = "nz.dire.huntaway.desktop";
/// Where a link to a board can be handed to the app, token and all, for this launch only: nothing of it is kept.
const BOARD: &str = "HUNTAWAY_BOARD";
/// What a new window shows first (`windows.rs`).
const AT: &str = "HUNTAWAY_AT";

/// For this computer's server to stop in, once the last window is closed.
const STOP: Duration = Duration::from_secs(12);

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    s.sync(now(), tx)
}

pub(crate) fn spec() -> AppSpec<State> {
    let mut spec = AppSpec::new("Huntaway", SIZE, State::default, shell::view);
    spec.min_size = Some((760.0, 480.0));
    spec.scenes = scenes::SCENES;
    spec.poll = Some(poll);
    spec.setup = Some(|s, waker| s.waker = Some(waker));
    spec.on_key = Some(shell::on_key);
    spec
}

/// The app with what [`spec`] can't say, for its window and for tests.
pub(crate) fn app() -> App<State> {
    App::new(spec()).on_window_pointer(shell::on_pointer).on_ime(browser::on_ime).on_popup_menu(|s: &mut State, menu, _| s.popup = Some(menu.clone()))
}

/// The board that [`BOARD`] hands over, or why it is none.
fn handed(link: &OsStr) -> Result<BoardLink, String> {
    link.to_str().ok_or_else(|| "That isn't text.".to_owned()).and_then(parse_board_link).map_err(|why| format!("{BOARD} has no board's link in it. {why}"))
}

pub fn start() {
    // Rune's flags (`--scene`, `--snap`): what they draw is made up, so nothing kept is read and no board is looked for.
    let drawing = std::env::args().skip(1).any(|arg| arg.starts_with("--"));
    let app = app().app_id(ID).on_quit(|s: &mut State, _| saved::quit(s)).on_quit_cleanup(STOP, |s, done, _| local::release(s, move || done.finish()));
    let handle = app.handle();
    // Read after the first frame: a slow store never holds the launch up, and scenes never look at it.
    app.on_ready(move |_| {
        if drawing {
            return;
        }
        let (handle, clicks) = (handle.clone(), handle.clone());
        // One that can't be used never leads to the kept board: it was given to use another.
        match std::env::var_os(BOARD).map(|link| handed(&link)) {
            Some(link) => handle.update(move |s, _| {
                s.launch();
                crate::notify::begin(s, clicks);
                s.begin_with(link);
            }),
            None => keep::read(move |mut kept| {
                if let Some(at) = windows::At::given() {
                    at.put(&mut kept.prefs);
                }
                let written = saved::read();
                handle.update(move |s, _| {
                    s.launch();
                    crate::notify::begin(s, clicks);
                    written.put(s);
                    s.begin(kept);
                });
            }),
        }
    })
    .run();
}
