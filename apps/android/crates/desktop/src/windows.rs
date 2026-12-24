//! More windows than one, how large what they show is, and full screen.
//!
//! Rune's windows share one state, and so could only ever show the same: each window here is a process of its own, as if
//! the app had been started again. What they would do twice is left to one of them ([`speaks`]).

use std::fs::File;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use rune::dirs::AppDirs;
use rune::{Key, KeyEvent, Tx};
use serde::{Deserialize, Serialize};

use crate::page::{Page, Place};
use crate::prefs::Prefs;
use crate::state::State;

/// How far each step of the zoom goes, and how many there are to either side.
const STEP: f32 = 1.2;
const STEPS: (i8, i8) = (-4, 6);

pub const NEW: &str = "Open in new window";

/// What a new window shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct At {
    profile: String,
    place: Place,
}

impl At {
    pub fn new(profile: &str, scope: huntaway_client::logic::kanban::Scope) -> Self {
        Self { profile: profile.to_owned(), place: Place { page: Page::Board, scope: Some(scope) } }
    }

    /// What this window was opened for.
    pub fn given() -> Option<Self> {
        serde_json::from_str(&std::env::var(crate::AT).ok()?).ok()
    }

    /// Has the window start there rather than where the last one was.
    pub fn put(self, prefs: &mut Prefs) {
        prefs.places.insert(self.profile.clone(), self.place);
        prefs.profile = Some(self.profile);
    }
}

fn command(at: Option<&At>) -> std::io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    match at.and_then(|at| serde_json::to_string(at).ok()) {
        Some(at) => command.env(crate::AT, at),
        None => command.env_remove(crate::AT),
    };
    // It stays when this one goes.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.stdin(Stdio::null());
    Ok(command)
}

/// Opens a window at `at`, or where the last one was.
pub fn open(s: &mut State, at: Option<&At>) {
    if !s.launched {
        s.windows.asked.push(at.cloned());
        return;
    }
    match command(at).and_then(|mut command| command.spawn()) {
        Ok(mut child) => {
            // Its end is taken note of, so that nothing is left of it.
            let _started = rune::task::spawn("window", move || {
                let _ended = child.wait();
            });
        }
        Err(why) => s.say(format!("Couldn't open a window: {why}")),
    }
}

#[derive(Default)]
pub struct Ui {
    /// The windows that a test asked for.
    pub asked: Vec<Option<At>>,
}

/// How large everything is.
pub fn zoom(prefs: &Prefs) -> f32 {
    STEP.powi(prefs.zoom.clamp(STEPS.0, STEPS.1).into())
}

fn zoom_to(s: &mut State, step: i8) {
    s.prefer(|p| p.zoom = step.clamp(STEPS.0, STEPS.1));
}

/// The keys that work wherever the person is.
pub fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    match &k.key {
        Key::Function(11) => tx.toggle_full_screen(),
        Key::Command('n') if k.mods.shift && !k.mods.alt => open(s, None),
        Key::Command('=' | '+') if !k.mods.alt => zoom_to(s, s.prefs.zoom.saturating_add(1)),
        Key::Command('-' | '_') if !k.mods.alt => zoom_to(s, s.prefs.zoom.saturating_sub(1)),
        Key::Command('0') if !k.mods.alt && !k.mods.shift => zoom_to(s, 0),
        _ => return false,
    }
    true
}

/// Whether this is the window that notifies of the board's news: the first of those that show it, until it is closed.
pub fn speaks(s: &State) -> bool {
    static HELD: Mutex<Option<(String, File)>> = Mutex::new(None);
    if !s.launched {
        return true;
    }
    let board: String = s.link.url.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if held.as_ref().is_some_and(|(of, _)| *of == board) {
        return true;
    }
    // Better twice than not at all, where there is no such folder.
    let Some(dirs) = AppDirs::new(crate::ID) else { return true };
    let file = std::fs::create_dir_all(dirs.state()).and_then(|()| File::create(dirs.state().join(format!("notifies-{board}.lock"))));
    let Ok(file) = file else { return true };
    let mine = file.try_lock().is_ok();
    if mine {
        *held = Some((board, file));
    }
    mine
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_client::logic::kanban::Scope;

    #[test]
    fn a_window_is_told_where_to_start() {
        let at = At::new("Work", Scope::Project { host: "local".into(), id: "p".into() });
        let command = command(Some(&at)).unwrap_or_else(|why| panic!("{why}"));
        let said = command.get_envs().find(|(name, _)| *name == crate::AT).and_then(|(_, v)| v?.to_str()).unwrap_or_default();
        let read: At = serde_json::from_str(said).unwrap_or_else(|why| panic!("{why}: {said}"));
        assert_eq!(read, at);
        let mut prefs = Prefs { profile: Some("Home".into()), ..Prefs::default() };
        read.put(&mut prefs);
        assert_eq!((prefs.profile.as_deref(), prefs.places.get("Work")), (Some("Work"), Some(&at.place)));
    }

    #[test]
    fn the_zoom_has_its_ends() {
        let at = |zoom| super::zoom(&Prefs { zoom, ..Prefs::default() });
        assert!((at(0) - 1.0).abs() < 1e-6 && (at(1) - 1.2).abs() < 1e-6);
        assert!((at(100) - at(6)).abs() < 1e-6 && (at(-100) - at(-4)).abs() < 1e-6);
    }
}
