//! Huntaway on a phone, drawn with Rune: apps/mobile's five tabs, threads and requests as one native Rust app
//! (apps/android/README.md).

#![forbid(unsafe_code)]

pub mod icons;
pub mod screens;
pub mod shell;
pub mod state;
pub mod theme;
pub mod ui;

use rune::{App, AppSpec, Tx};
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
    spec.poll = Some(poll);
    spec.setup = Some(|s, waker| s.waker = Some(waker));
    spec
}

pub fn start() {
    App::new(spec()).run();
}

rune::android_main!(start);
