//! Huntaway on a desktop, drawn with Rune: the web board's columns and a task's thread as one native Rust app
//! (apps/android/crates/desktop/README.md).

#![forbid(unsafe_code)]

mod action;
mod board;
mod composer;
mod connect;
pub mod icons;
mod keep;
mod markdown;
mod new_task;
mod requests;
pub mod scenes;
mod shell;
mod sidebar;
mod state;
mod task;
#[cfg(test)]
mod tests;
mod theme;
mod thread;
mod tools;
mod ui;

use huntaway_client::logic::connect::parse_board_link;
use rune::{App, AppSpec, Tx};
use state::{Look, State};

pub(crate) const SIZE: (f32, f32) = (1440.0, 900.0);
/// Where a link to a board can be handed to the app, token and all, for this launch only: nothing of it is kept.
const BOARD: &str = "HUNTAWAY_BOARD";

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

pub fn start() {
    // Rune's flags (`--scene`, `--snap`): what they draw is made up, so nothing kept is read and no board is looked for.
    let drawing = std::env::args().skip(1).any(|arg| arg.starts_with("--"));
    let app = App::new(spec()).app_id("nz.dire.huntaway.desktop").on_popup_menu(|s: &mut State, menu, _| {
        s.popup = Some(menu.clone());
    });
    let handle = app.handle();
    // Read after the first frame: a slow store never holds the launch up, and scenes never look at it.
    app.on_ready(move |_| {
        if drawing {
            return;
        }
        let handle = handle.clone();
        match std::env::var(BOARD).ok().and_then(|link| parse_board_link(&link).ok()) {
            Some(link) => handle.update(move |s, _| {
                (s.launched, s.passing) = (true, true);
                s.begin(keep::Kept { link: Some(link), look: Look::System });
            }),
            None => keep::read(move |kept| {
                handle.update(move |s, _| {
                    s.launched = true;
                    s.begin(kept);
                });
            }),
        }
    })
    .run();
}
