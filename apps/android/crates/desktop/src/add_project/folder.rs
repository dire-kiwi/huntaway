//! Finds a folder of the project's host by writing its path (`DirPicker` of
//! apps/web/src/components/settings/NewProjectModal.tsx).

use std::rc::Rc;
use std::time::Duration;

use huntaway_client::logic::repos::{Dir, Listing, common_start, with_slash};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, text};
use serde_json::json;

use super::{State, choice, list, step};
use crate::form::{self, MONO};
use crate::icons;
use crate::reads::Got;
use crate::theme::{self, type_};
use crate::ui;

const FIELD: &str = "add/path";
/// How long nothing is written before a folder is looked in.
const REST: i64 = 120;

#[derive(Default)]
pub struct Ui {
    pub path: TextEdit,
    /// It began in the home folder.
    begun: bool,
    /// The folder that is looked in, and when another was written.
    asked: String,
    typed: Option<i64>,
    at: Option<usize>,
}

impl Ui {
    /// The folder that is written, and the start of a name in it.
    fn parts(&self) -> (&str, &str) {
        self.path.text.split_at(self.path.text.rfind('/').map_or(0, |i| i + 1))
    }

    pub fn begin(&mut self, path: &str) {
        self.begun = true;
        self.go(path);
    }

    fn go(&mut self, to: &str) {
        // Another edit in its place would take the focus from the field.
        self.path.set_selection(0, self.path.text.len());
        self.path.insert(to);
        (self.at, self.typed) = (None, None);
        self.asked = self.parts().0.to_owned();
    }
}

fn home(s: &State) -> Got<Listing> {
    s.read_as(&s.adding.host, "host.listDirs", json!({}), None)
}

/// What is in the folder that is written, once it is known.
fn here(s: &State) -> Got<Listing> {
    let ui = &s.adding.folder;
    let (dir, _) = ui.parts();
    if dir.is_empty() {
        return match home(s) {
            Got::Refused(why) => Got::Refused(why),
            _ => Got::Asking,
        };
    }
    if dir != ui.asked {
        return Got::Asking;
    }
    s.read_as(&s.adding.host, "host.listDirs", json!({ "path": dir }), None)
}

pub fn poll(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    if !s.adding.folder.begun {
        let Got::Is(home) = home(s) else { return false };
        let ui = &mut s.adding.folder;
        if ui.path.text.is_empty() {
            ui.begin(&with_slash(&home.path));
        }
        ui.begun = true;
        return true;
    }
    if let Some(typed) = s.adding.folder.typed {
        if now - typed < REST {
            tx.wake_after(Duration::from_millis((typed + REST - now).unsigned_abs()));
            return false;
        }
        let ui = &mut s.adding.folder;
        (ui.typed, ui.asked) = (None, ui.parts().0.to_owned());
        return true;
    }
    // A path from the home folder is written out once that is known.
    let ui = &s.adding.folder;
    let (dir, rest) = ui.parts();
    if !dir.starts_with('~') {
        return false;
    }
    let Got::Is(found) = here(s) else { return false };
    let to = format!("{}{rest}", with_slash(&found.path));
    if to.starts_with('~') {
        return false;
    }
    s.adding.folder.go(&to);
    true
}

/// The folders whose name starts as is written; a hidden one only once its dot is.
fn matching<'a>(listing: &'a Listing, start: &str) -> Vec<&'a Dir> {
    let lower = start.to_lowercase();
    listing.entries.iter().filter(|e| (!e.hidden || start.starts_with('.')) && e.name.to_lowercase().starts_with(&lower)).collect()
}

fn known(s: &State) -> Option<Rc<Listing>> {
    if let Got::Is(listing) = here(s) { Some(listing) } else { None }
}

fn keys(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let listing = known(s).unwrap_or_default();
    let ui = &mut s.adding.folder;
    let (dir, start) = ui.parts();
    let found = matching(&listing, start);
    match k.key {
        Key::Down | Key::Up if !found.is_empty() => {
            ui.at = step(ui.at, found.len(), k.key == Key::Down);
            if let Some(e) = ui.at.and_then(|i| found.get(i)) {
                tx.scroll_into_view(format!("add/dir/{}", e.name));
            }
        }
        Key::Tab if !k.mods.shift && (ui.at.is_some() || !start.is_empty() && !found.is_empty()) => {
            let one = ui.at.and_then(|i| found.get(i)).or(found.first().filter(|_| found.len() == 1));
            if let Some(e) = one {
                let to = with_slash(&e.path);
                ui.go(&to);
            } else {
                let same = common_start(&found.iter().map(|e| e.name.as_str()).collect::<Vec<_>>());
                if same.len() >= start.len() {
                    let to = format!("{dir}{same}");
                    ui.go(&to);
                }
            }
        }
        Key::Enter => {
            let one = ui.at.and_then(|i| found.get(i).copied()).or_else(|| listing.entries.iter().find(|e| e.name == start));
            if let Some(to) = one.map(|e| with_slash(&e.path)) {
                ui.go(&to);
            }
        }
        _ => return false,
    }
    true
}

/// What will be made of the path as it is written.
fn status(listing: &Listing, start: &str, any: bool) -> Option<(String, bool)> {
    if matches!(start, "." | "..") {
        return None;
    }
    let is_git = if start.is_empty() { listing.exists.then_some(listing.is_git) } else { listing.entries.iter().find(|e| e.name == start).map(|e| e.is_git) };
    Some(match is_git {
        Some(true) => ("Git repository. Tasks can use worktrees.".into(), true),
        Some(false) => ("Not a git repository. Worktrees are disabled.".into(), false),
        None if any => ("Tab to complete, or keep typing to name a new folder.".into(), false),
        None => ("New folder. It's created when you add the project.".into(), false),
    })
}

pub fn view(s: &State) -> El {
    let ui = &s.adding.folder;
    let (dir, start) = ui.parts();
    let field = form::input(FIELD, "Repository folder", "/path/to/repo", &ui.path)
        .font(MONO)
        .on_edit(|s: &mut State| &mut s.adding.folder.path)
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            let ui = &mut s.adding.folder;
            ui.at = None;
            ui.typed = (ui.parts().0 != ui.asked).then(crate::now);
            tx.wake_after(Duration::from_millis(REST.unsigned_abs()));
        })
        .on_key_preview(keys)
        .autofocus();
    let got = here(s);
    let mut lines = Vec::new();
    let mut said = None;
    match &got {
        Got::Is(listing) => {
            if let Some(up) = listing.parent.clone().filter(|_| start.is_empty()) {
                let up = with_slash(&up);
                let line = choice("add/up".into(), "The folder above", false).child(ui::icon(&icons::ARROW_UP, 13.0, theme::faint()));
                lines.push(line.child(text("..").font(MONO).color(theme::muted())).on_press(move |s: &mut State, tx: &mut Tx| go(s, &up, tx)));
            }
            let found = matching(listing, start);
            said = status(listing, start, !found.is_empty());
            lines.extend(found.iter().enumerate().map(|(i, e)| {
                let (glyph, ink) = if e.is_git { (&icons::FOLDER_GIT_2, theme::accent()) } else { (&icons::FOLDER, theme::faint()) };
                let name = text(e.name.clone()).font(MONO).color(if e.is_git { theme::fg() } else { theme::muted() }).truncate();
                let to = with_slash(&e.path);
                choice(format!("add/dir/{}", e.name), &e.name, ui.at == Some(i))
                    .child(ui::icon(glyph, 13.0, ink))
                    .child(name)
                    .on_press(move |s: &mut State, tx: &mut Tx| go(s, &to, tx))
            }));
        }
        Got::Refused(why) => lines.push(ui::error_text(why).key("why").px(8.0).py(4.0)),
        Got::Asking => {}
    }
    if dir.is_empty() && !start.is_empty() {
        lines.push(form::note("Enter an absolute path, or start with ~/").key("absolute").px(8.0).py(4.0));
    }
    let said = said.map(|(said, good)| {
        let ink = if good { theme::green() } else { theme::faint() };
        text(said).key("said").role("status").font(type_::SMALL).color(ink)
    });
    col().w_full().gap(6.0).child(field).child(list("Folders", "add/dirs", lines)).children(said)
}

fn go(s: &mut State, to: &str, tx: &mut Tx) {
    s.adding.folder.go(to);
    tx.focus(FIELD, false);
}
