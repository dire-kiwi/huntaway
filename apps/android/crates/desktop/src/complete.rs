//! What a message is helped along with: the commands and skills it can start with, and the projects and tasks an `@`
//! offers (apps/web/src/components/task/SkillMenu.tsx, RefCompletion.tsx). Both are lists over the field that keep the
//! keyboard in it: the arrows pick, Enter or Tab takes, Escape closes.

use std::rc::Rc;

use huntaway_client::logic::board::status_label;
use huntaway_client::logic::refs::{self, Ref, Typed};
use huntaway_client::logic::skills::{self, Asked, Entry, Skills};
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row, text};
use serde_json::json;

use crate::reads::Got;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::{composer, icons, rewind, ui};

/// How many projects and tasks are offered.
const MOST: usize = 30;

/// The line of a list that Enter takes, and whether the list was closed. Both hold for what was asked for then.
#[derive(Clone, Debug, Default)]
pub struct Picker {
    at: usize,
    of: String,
    /// The text it was closed at; a list of commands stays closed until no command is written.
    closed: Option<String>,
}

impl Picker {
    fn at(&self, of: &str, count: usize) -> usize {
        if self.of == of { self.at.min(count.saturating_sub(1)) } else { 0 }
    }

    /// The text was changed: a closed list may open again.
    pub fn reopen(&mut self) {
        self.closed = None;
    }

    fn go(&mut self, of: String, to: usize) {
        (self.at, self.of) = (to, of);
    }
}

/// The commands a message could start with now.
pub struct Commands {
    pub all: Vec<Entry>,
    /// The agent's own are still being read.
    loading: bool,
    asked: Asked,
}

impl Commands {
    fn of(&self) -> String {
        format!("{:?}", self.asked)
    }
}

fn skills_of(s: &State, t: &TaskRef) -> (Option<Rc<Skills>>, bool) {
    match s.read_as::<Skills>(&t.host, "tasks.skills", json!({ "id": t.id }), None) {
        Got::Asking => (None, true),
        Got::Refused(_) => (None, false),
        Got::Is(it) => (Some(it), false),
    }
}

/// The commands that `written` asks for, unless their list was closed.
pub fn commands(s: &State, t: &TaskRef, task: &Task, written: &str, picker: &Picker) -> Option<Commands> {
    skills::asked(written, None)?;
    let (of, loading) = skills_of(s, t);
    let asked = skills::asked(written, of.as_ref().map(|s| s.agent.as_str()))?;
    let all = skills::entries(task, of.as_deref(), &asked);
    (picker.closed.is_none() && (loading || !all.is_empty())).then_some(Commands { all, loading, asked })
}

/// What the command that `written` starts with is, and what comes after it.
pub fn hint(s: &State, t: &TaskRef, task: &Task, written: &str) -> Option<El> {
    if !written.trim_start().starts_with(['/', '$']) {
        return None;
    }
    let e = skills::hint(task, skills_of(s, t).0.as_deref(), written)?;
    let about = match e.about.as_str() {
        "" if e.prefix == '$' => "Ask the agent to use this skill",
        "" => "Run this skill",
        about => about,
    };
    let line = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .px(16.0)
        .py(6.0)
        .child(ui::icon(glyph(&e), 12.0, theme::faint()))
        .child(text(format!("{} {}", e.command(), e.args).trim_end().to_owned()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::muted()))
        .child(text(about.to_owned()).font(type_::SMALL).color(theme::faint()).w(0.0).grow(1.0).truncate().help(about.to_owned()));
    Some(col().key("hint").w_full().child(line).child(ui::line()))
}

fn glyph(e: &Entry) -> &'static rune::Icon {
    match e.kind {
        skills::Kind::Style { .. } => &icons::PALETTE,
        skills::Kind::Builtin => &icons::LAYERS,
        skills::Kind::Skill => &icons::SPARKLES,
    }
}

fn take_command(s: &mut State, t: &TaskRef, e: &Entry, tx: &mut Tx) {
    let draft = s.composer.draft(t);
    if e.kind == skills::Kind::Builtin && e.name == skills::REWIND {
        draft.edit = TextEdit::default();
        return rewind::open(s, t, None);
    }
    draft.edit = TextEdit::new(e.written());
    tx.focus(composer::owner(t), false);
}

/// The list of commands over the field.
pub fn commands_view(t: &TaskRef, menu: &Commands, picker: &Picker) -> El {
    let (of, styles) = (menu.of(), matches!(menu.asked, Asked::Style(_)));
    let lit = picker.at(&of, menu.all.len());
    let lines = menu.all.iter().enumerate().map(|(i, e)| {
        let current = matches!(e.kind, skills::Kind::Style { current: true });
        let name = if styles { e.name.clone() } else { e.command() };
        let (to, at, take) = (t.clone(), of.clone(), (t.clone(), e.clone()));
        let line = option(format!("command/{name}"), name.clone(), i == lit).px(16.0).py(4.0);
        line.help(e.about.clone())
            .child(ui::icon(glyph(e), 12.0, theme::faint()))
            .child(text(name).font(TextStyle::new(12.5, 400.0).mono()).color(theme::fg()))
            .children(current.then(|| ui::tag("current", theme::muted(), theme::hover())))
            .child(text(e.about.clone()).font(TextStyle::new(12.5, 400.0)).color(theme::faint()).w(0.0).grow(1.0).truncate())
            .on_pointer_move(move |s: &mut State, _| s.composer.draft(&to).commands.go(at.clone(), i))
            .on_press(move |s: &mut State, tx: &mut Tx| take_command(s, &take.0, &take.1, tx))
    });
    let what = if styles { "output styles" } else { "skills" };
    let loading = menu.loading.then(|| {
        let said = text(format!("Loading {what}…")).font(type_::SMALL).color(theme::faint());
        row().key("loading").w_full().items_center().gap(8.0).px(16.0).py(4.0).child(ui::spinner(12.0, theme::faint())).child(said)
    });
    let label = if styles { "Output styles" } else { "Skills" };
    let list = ui::scroller("commands").role("listbox").label(label).max_h(240.0).py(4.0).children(lines).children(loading);
    col().key("commands/box").w_full().child(list).child(ui::line())
}

/// A line of a list. The keyboard goes back to the field when it is pressed.
pub fn option(key: String, label: String, lit: bool) -> El {
    let line = row().key(key).role("option").label(label).a11y_selected(lit).w_full().items_center().gap(8.0);
    if lit { line.fill(theme::hover()) } else { line }
}

/// Moves in a list of `count`, or says that a line of it is taken. Nothing for a key that isn't the list's.
pub fn step(k: &KeyEvent, at: usize, count: usize) -> Option<Step> {
    let plain = !k.mods.shift && !k.mods.alt && !k.mods.ctrl && !k.mods.cmd;
    Some(match k.key {
        Key::Escape => Step::Close,
        Key::Down if count > 0 => Step::To((at + 1) % count),
        Key::Up if count > 0 => Step::To((at + count - 1) % count),
        Key::Enter | Key::Tab if plain => Step::Take,
        _ => return None,
    })
}

pub enum Step {
    To(usize),
    Take,
    Close,
}

/// A key while the message is typed in: true when one of the lists took it.
pub fn on_key(s: &mut State, t: &TaskRef, k: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(task) = s.task(t).cloned() else { return false };
    let draft = s.composer.draft(t);
    let (written, picker) = (draft.edit.text.clone(), draft.commands.clone());
    if let Some(menu) = commands(s, t, &task, &written, &picker) {
        let of = menu.of();
        let at = picker.at(&of, menu.all.len());
        let picker = &mut s.composer.draft(t).commands;
        match step(k, at, menu.all.len()) {
            None => return false,
            Some(Step::Close) => picker.closed = Some(written),
            Some(Step::To(to)) => {
                picker.go(of, to);
                tx.scroll_into_view(lit_key(
                    "command",
                    menu.all.get(to).map(|e| if matches!(menu.asked, Asked::Style(_)) { e.name.clone() } else { e.command() }),
                ));
            }
            Some(Step::Take) => {
                // Nothing of it is there yet: the key waits with the list.
                let Some(e) = menu.all.get(at) else { return true };
                if k.key == Key::Enter && skills::is_written(e, &written) {
                    return false;
                }
                take_command(s, t, e, tx);
            }
        }
        return true;
    }
    let owner = (t.host.clone(), task.profile_id.clone());
    let draft = s.composer.draft(t);
    let (mut edit, mut picker) = (std::mem::take(&mut draft.edit), std::mem::take(&mut draft.refs));
    let took = refs_key(s, &owner, &mut edit, &mut picker, k, tx);
    let draft = s.composer.draft(t);
    (draft.edit, draft.refs) = (edit, picker);
    took
}

fn lit_key(list: &str, name: Option<String>) -> String {
    format!("{list}/{}", name.unwrap_or_default())
}

/// What was changed in the field: a closed list may open again.
pub fn typed(commands: &mut Picker, refs: &mut Picker, written: &str) {
    if skills::asked(written, None).is_none() {
        commands.closed = None;
    }
    refs.reopen();
}

/// The `@` being typed in `edit`, and what it offers.
fn offered(s: &State, (host, profile): &(String, String), edit: &TextEdit, picker: &Picker) -> Option<(Typed, Vec<Ref>)> {
    let at = refs::typed(&edit.text, edit.focus).filter(|_| edit.focus == edit.anchor && picker.closed.is_none())?;
    let all = refs::matches(refs::refs(&s.board, host, profile), &at.query, MOST);
    (!all.is_empty()).then_some((at, all))
}

fn of(at: &Typed) -> String {
    format!("{}:{}", at.start, at.query)
}

/// A key in a field that takes references; `owner` is the host and the profile of the agent that reads it.
pub fn refs_key(s: &State, owner: &(String, String), edit: &mut TextEdit, picker: &mut Picker, k: &KeyEvent, tx: &mut Tx) -> bool {
    let Some((typed, all)) = offered(s, owner, edit, picker) else { return false };
    let at = picker.at(&of(&typed), all.len());
    match step(k, at, all.len()) {
        None => return false,
        Some(Step::Close) => picker.closed = Some(edit.text.clone()),
        Some(Step::To(to)) => {
            picker.go(of(&typed), to);
            tx.scroll_into_view(lit_key("ref", all.get(to).map(|r| r.id.clone())));
        }
        Some(Step::Take) => {
            if let Some(it) = all.get(at) {
                put(edit, &typed, &it.value);
            }
        }
    }
    true
}

fn put(edit: &mut TextEdit, at: &Typed, value: &str) {
    let (text, caret) = refs::put(&edit.text, at, value);
    edit.set_selection(at.start, at.end);
    // The space after it is written with it, unless there is one.
    let written = text.len() + (at.end - at.start) - edit.text.len();
    edit.insert(&text[at.start..at.start + written]);
    edit.set_caret(caret);
}

fn mark(r: &Ref, ink: rune::Color) -> El {
    if r.project { ui::icon(&icons::FOLDER_GIT_2, 12.0, ink) } else { ui::status_icon(r.status.unwrap_or(Status::Todo), 12.0) }
}

/// The list of projects and tasks for the `@` in `edit`, the field keyed `key`.
pub fn refs_view(
    s: &State,
    owner: &(String, String),
    edit: &TextEdit,
    picker: &Picker,
    key: &str,
    field: impl for<'a> Fn(&'a mut State) -> (&'a mut TextEdit, &'a mut Picker) + Clone + 'static,
) -> Option<El> {
    let (typed, all) = offered(s, owner, edit, picker)?;
    let lit = picker.at(&of(&typed), all.len());
    let lines = all.iter().enumerate().map(|(i, r)| {
        let project = r.of.as_ref().map(|(_, name)| name.clone());
        let about = if r.project {
            "project".to_owned()
        } else {
            r.status.map(|s| status_label(s).to_owned()).into_iter().chain(project.clone()).collect::<Vec<_>>().join(" · ")
        };
        let help = if r.project { format!("Project {}", r.title) } else { with_project(r) };
        let (goes, takes, focus) = (field.clone(), field.clone(), key.to_owned());
        let (at, value, typed) = (of(&typed), r.value.clone(), typed.clone());
        option(format!("ref/{}", r.id), r.value.clone(), i == lit)
            .px(8.0)
            .py(4.0)
            .radius(6.0)
            .help(help)
            .child(mark(r, theme::faint()))
            .child(text(r.value.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::accent()))
            .child(
                text(r.title.clone()).font(TextStyle::new(12.5, 400.0)).color(if i == lit { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate(),
            )
            .child(text(about).font(type_::FAINT).color(theme::faint()))
            .on_pointer_move(move |s: &mut State, _| goes(s).1.go(at.clone(), i))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                put(takes(s).0, &typed, &value);
                tx.focus(focus.clone(), false);
            })
    });
    let list = ui::scroller("refs").role("listbox").label("Projects and tasks").max_h(240.0).padding(4.0).children(lines);
    Some(col().key("refs/box").w_full().child(list).child(ui::line()))
}

fn with_project(r: &Ref) -> String {
    r.of.as_ref().map_or_else(|| r.title.clone(), |(_, name)| format!("{} ({name})", r.title))
}

/// The projects and tasks that `written` names.
pub fn mentions(s: &State, (host, profile): &(String, String), written: &str) -> Option<El> {
    if !refs::may_mention(written) {
        return None;
    }
    let named = refs::mentions(written, refs::refs(&s.board, host, profile));
    let chips = named.iter().map(|r| {
        let (what, whole) = if r.project { ("project", format!("Project {}", r.title)) } else { ("task", with_project(r)) };
        row()
            .key(format!("mention/{}", r.value))
            .h(24.0)
            .max_w(256.0)
            .items_center()
            .gap(4.0)
            .px(6.0)
            .radius(6.0)
            .fill(theme::panel2())
            .border(1.0, theme::line())
            .help(format!("{whole}: its agent reads the key {}, and can look the {what} up on the board", r.value))
            .child(mark(r, theme::accent()))
            .child(text(r.value.clone()).font(TextStyle::new(11.5, 400.0).mono()).color(theme::accent()))
            .child(text(r.title.clone()).font(type_::SMALL).color(theme::fg()).shrink().truncate())
    });
    let label = text("Mentions").key("label").font(type_::SMALL).color(theme::faint());
    (!named.is_empty()).then(|| row().key("mentions").w_full().flex_wrap().items_center().gap(6.0).child(label).children(chips))
}
