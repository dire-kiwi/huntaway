//! Huntaway on a phone, drawn with Rune: apps/mobile's five tabs, threads and requests as one native Rust app
//! (apps/android/README.md).

#![forbid(unsafe_code)]

pub mod icons;
pub mod keep;
pub mod scenes;
pub mod screens;
pub mod shell;
pub mod state;
#[cfg(test)]
mod tests;
pub mod theme;
pub mod ui;

use rune::{App, AppSpec, ColorScheme, Tx};
use state::State;

pub const FONTS: &[&[u8]] = &[include_bytes!("../assets/Ionicons.ttf")];

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn poll(s: &mut State, _now: f64, tx: &mut Tx) -> bool {
    s.sync(now(), tx)
}

pub fn spec() -> AppSpec<State> {
    let mut spec = AppSpec::new("Huntaway", (412.0, 880.0), State::default, shell::view);
    spec.fonts = FONTS;
    spec.scenes = scenes::SCENES;
    spec.poll = Some(poll);
    spec.setup = Some(|s, waker| {
        huntaway_platform::wake_with({
            let waker = waker.clone();
            move || waker()
        });
        s.waker = Some(waker);
    });
    spec.on_key = Some(shell::on_key);
    spec
}

pub fn start() {
    let app = App::new(spec()).color_scheme(ColorScheme::Dark).on_open_url(screens::page::on_open_url);
    let handle = app.handle();
    // Read after the first frame: a slow store never holds the launch up, and scenes never look at it.
    app.on_ready(move |_| {
        let handle = handle.clone();
        keep::read(move |kept| handle.update(move |s, _| s.begin(kept)));
    })
    .run();
}

rune::android_main!(start);
