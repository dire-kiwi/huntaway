//! What an assistant remembers: its files, to read and to change, and how they became what they are
//! (apps/web/src/components/task/Memory.tsx).

use std::collections::HashMap;

use huntaway_client::logic::context::day_before;
use huntaway_client::logic::kanban::time_ago;
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, edit_access_opt, row, spacer, text};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::reads::Got;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{composer, icons, task};

const FILES: f32 = 240.0;
const HISTORY: f32 = 260.0;
const FIRST: &str = "USER.md";
const CODE: TextStyle = TextStyle::new(12.5, 400.0).lh(20.0).mono();

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Info {
    path: String,
    /// `user`, `memory`, `log` or `other`.
    kind: String,
    size: u64,
    chars: Option<u64>,
    modified: Option<String>,
}

/// The answer of `assistant.memory`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Overview {
    cap: u64,
    cap_bytes: u64,
    today: String,
    history: bool,
    files: Vec<Info>,
    import_prompt: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Commit {
    sha: String,
    author: String,
    date: String,
    message: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct History {
    commits: Vec<Commit>,
}

/// One file as it is written in, kept while other tasks are looked at.
#[derive(Default)]
struct File {
    edit: TextEdit,
    /// What it held when the writing began; nothing when it wasn't there.
    base: Option<String>,
    saving: bool,
    /// The assistant changed it meanwhile.
    conflict: bool,
    error: Option<String>,
}

impl File {
    fn changed(&self) -> bool {
        self.edit.text != self.base.as_deref().unwrap_or_default()
    }
}

#[derive(Default)]
pub struct Ui {
    files: HashMap<(TaskRef, String), File>,
    /// The file that is open; `USER.md` at first.
    path: Option<String>,
    history: bool,
    viewing: Option<Commit>,
    /// Restoring would drop what was written, which was asked about.
    drops: bool,
    pub answer: TextEdit,
    importing: Action,
    copied: bool,
}

impl Ui {
    fn path(&self) -> &str {
        self.path.as_deref().unwrap_or(FIRST)
    }

    /// Another task is open. What was written stays.
    pub fn left(&mut self) {
        *self = Self { files: std::mem::take(&mut self.files), ..Self::default() };
    }

    /// As it is when a change is looked at, for a scene.
    #[cfg(any(test, feature = "tooling"))]
    pub fn shows_history(&mut self, sha: &str) {
        self.history = true;
        self.viewing = Some(Commit { sha: sha.into(), author: "Assistant".into(), date: String::new(), message: "Note what they like".into() });
    }

    fn at(&mut self, path: &str) {
        (self.path, self.viewing, self.drops) = (Some(path.to_owned()), None, false);
    }
}

/// Whose memory it is.
fn owner(t: &Task) -> Value {
    match &t.assistant_project_id {
        Some(p) => json!({ "profile_id": t.profile_id, "project_id": p }),
        None => json!({ "profile_id": t.profile_id }),
    }
}

fn with(t: &Task, more: Value) -> Value {
    let mut all = owner(t);
    if let (Some(all), Value::Object(more)) = (all.as_object_mut(), more) {
        all.extend(more);
    }
    all
}

fn overview(s: &State, t: &Task) -> Got<Overview> {
    s.read_as(&t.host_id, "assistant.memory", owner(t), None)
}

impl Overview {
    /// The files, today's log among them before anything is written in it.
    fn all(&self) -> Vec<Info> {
        let mut all = self.files.clone();
        if !all.iter().any(|f| f.path == self.today) {
            let at = all.iter().position(|f| f.kind == "other").unwrap_or(all.len());
            all.insert(at, Info { path: self.today.clone(), kind: "log".into(), ..Info::default() });
        }
        all
    }

    /// Whether the assistant is told `f` at the start of each run.
    fn loads(&self, f: &Info) -> bool {
        matches!(f.kind.as_str(), "user" | "memory") || f.path == self.today || Some(&f.path) == day_before(&self.today).as_ref()
    }
}

/// Follows what the open file holds, but for one that is written in.
pub fn follow(s: &mut State) {
    let Some(t) = s.open.clone() else { return };
    let Some(task) = s.task(&t).cloned().filter(|task| task::shown(s, task) == task::Tab::Memory) else { return };
    let Got::Is(all) = overview(s, &task) else { return };
    let path = s.memory.path().to_owned();
    let there = all.files.iter().any(|f| f.path == path);
    let now = if there {
        let read = s.read(&t.host, "assistant.memoryFile", with(&task, json!({ "path": path })), None);
        let Some(said) = read.value().and_then(|v| v["content"].as_str()).map(str::to_owned) else { return };
        Some(said)
    } else {
        None
    };
    let at = (t, path);
    match s.memory.files.get_mut(&at) {
        None => {
            let edit = TextEdit::new(now.as_deref().unwrap_or_default());
            s.memory.files.insert(at, File { edit, base: now, ..File::default() });
        }
        Some(f) if !f.saving && !f.changed() && f.base != now => {
            f.edit = TextEdit::new(now.as_deref().unwrap_or_default());
            f.base = now;
        }
        Some(_) => {}
    }
}

/// Saves what is written in `path`; `force` over what the assistant made of it meanwhile.
fn save(s: &mut State, t: &TaskRef, path: &str, force: bool) {
    let (Some(task), Some(client)) = (s.task(t).cloned(), s.client.clone()) else { return };
    let at = (t.clone(), path.to_owned());
    let Some(f) = s.memory.files.get_mut(&at).filter(|f| !f.saving && (force || f.changed())) else { return };
    let said = f.edit.text.clone();
    (f.saving, f.conflict, f.error) = (true, false, None);
    let mut what = json!({ "path": path, "content": said, "expected": f.base });
    if force {
        what["force"] = true.into();
    }
    s.when(client.call(&t.host, "assistant.writeMemoryFile", with(&task, what)), move |s, answer, _| {
        let Some(f) = s.memory.files.get_mut(&at) else { return };
        f.saving = false;
        match answer {
            Ok(written) => {
                let now = written["content"].as_str().unwrap_or(&said).to_owned();
                if f.edit.text == said && now != said {
                    f.edit = TextEdit::new(&now);
                }
                f.base = Some(now);
                s.reread(&["assistant.memory", "assistant.memoryFile", "assistant.memoryHistory"]);
            }
            Err(why) if why.tag == "Conflict" && !force => f.conflict = true,
            Err(why) => f.error = Some(why.text),
        }
    });
}

fn discard(s: &mut State, t: &TaskRef, path: &str) {
    s.memory.files.remove(&(t.clone(), path.to_owned()));
    s.reread(&["assistant.memory", "assistant.memoryFile"]);
}

fn restore(s: &mut State, t: &TaskRef, path: &str, sha: &str) {
    let Some(task) = s.task(t).cloned() else { return };
    let at = (t.clone(), path.to_owned());
    if s.memory.files.get(&at).is_some_and(File::changed) && !s.memory.drops {
        s.memory.drops = true;
        return;
    }
    let what = with(&task, json!({ "path": path, "rev": sha }));
    task::act(s, t, "restore", "assistant.restoreMemory", what, move |s, answer| {
        let Some(now) = answer.and_then(|a| a["content"].as_str().map(str::to_owned)) else { return };
        s.memory.files.insert(at, File { edit: TextEdit::new(&now), base: Some(now), ..File::default() });
        (s.memory.viewing, s.memory.drops) = (None, false);
        s.reread(&["assistant.memory", "assistant.memoryFile", "assistant.memoryHistory"]);
    });
}

fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The Memory tab.
pub fn tab(s: &State, t: &TaskRef, task: &Task, width: f32) -> El {
    let whole = || col().key("memory").w_full().grow(1.0).min_h(0.0);
    let all = match overview(s, task) {
        Got::Is(all) => all,
        Got::Asking => return whole().center().child(ui::spinner(16.0, theme::faint())),
        Got::Refused(why) => return whole().padding(24.0).child(ui::error_text(&format!("Couldn't open the assistant's memory: {why}"))),
    };
    let files = all.all();
    let edge = || col().w(1.0).h_full().fill(theme::line());
    let narrow = width < 620.0;
    let list = side(s, t, &all, &files, if narrow { 170.0 } else { FILES });
    whole().child(row().w_full().h_full().child(list).child(edge()).child(editor(s, t, task, &all, &files, narrow).w(0.0).grow(1.0)))
}

fn side(s: &State, t: &TaskRef, all: &Overview, files: &[Info], width: f32) -> El {
    let now = s.memory.path();
    let line = |f: &Info| {
        let (on, loaded) = (f.path == now, all.loads(f));
        let over = loaded && (f.chars.unwrap_or(0) > all.cap || f.size > all.cap_bytes);
        let name = if f.kind == "log" { f.path.strip_prefix("memory/").unwrap_or(&f.path) } else { &f.path };
        let unsaved = s.memory.files.get(&(t.clone(), f.path.clone())).is_some_and(File::changed);
        let note = |said: String, ink: Color| text(said).font(type_::FAINT).color(ink);
        let size = match (f.chars, &f.modified) {
            (None, None) => Some(note("new".into(), theme::faint())),
            (Some(n), _) if loaded => Some(note(count(n), if over { theme::amber_ink() } else { theme::faint() })),
            _ => None,
        };
        let path = f.path.clone();
        ui::tap(format!("memory/{}", f.path), f.path.clone())
            .a11y_selected(on)
            .w_full()
            .h(28.0)
            .px(12.0)
            .gap(8.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .help(if loaded { "Loaded into each of the assistant's runs" } else { "Not loaded: the assistant reads it when it needs it" })
            .child(ui::icon(&icons::FILE_TEXT, 13.0, if loaded { theme::accent() } else { theme::faint() }))
            .child(text(name.to_owned()).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate())
            .children(unsaved.then(|| ui::dot(6.0, theme::amber()).key("unsaved").help("Not saved")))
            .children(size)
            .on_press(move |s: &mut State| s.memory.at(&path))
    };
    let groups = [("user", "About you"), ("memory", "Memory"), ("log", "Daily logs"), ("other", "Other files")];
    let groups = groups.into_iter().filter_map(|(kind, title)| {
        let of: Vec<El> = files.iter().filter(|f| f.kind == kind).map(line).collect();
        (!of.is_empty()).then(|| col().key(kind).w_full().child(ui::group(title).px(12.0)).children(of))
    });
    let imports = ui::button("memory/import", "Import", Kind::Ghost, Look { icon: Some(&icons::IMPORT), ..Look::default() })
        .h(26.0)
        .px(8.0)
        .help("Bring in what another assistant knows about you")
        .on_press(|s: &mut State, tx: &mut Tx| {
            let Some(t) = s.open.clone() else { return };
            (s.memory.answer, s.memory.importing, s.memory.copied) = Default::default();
            s.over = Some(Over::Import(t));
            tx.focus_when_shown(ANSWER, false);
        });
    let head = row().w_full().h(40.0).px(12.0).items_center().child(text("Memory").font(type_::HEADING).color(theme::faint())).child(spacer()).child(imports);
    let note = format!(
        "Highlighted files go into every run, up to {} characters ({} KB) each. The assistant keeps them up to date; you can edit them too.",
        count(all.cap),
        count(all.cap_bytes / 1024)
    );
    let note = text(note).font(type_::FAINT.lh(16.0)).color(theme::faint()).w_full().wrap().px(12.0).py(10.0);
    col()
        .w(width)
        .h_full()
        .fill(theme::panel().alpha(0.5))
        .child(head)
        .child(ui::scroller("memory/files").w_full().grow(1.0).pb(8.0).children(groups))
        .child(note)
}

const EDITOR: &str = "memory/editor";

fn editor(s: &State, t: &TaskRef, task: &Task, all: &Overview, files: &[Info], narrow: bool) -> El {
    let path = s.memory.path().to_owned();
    let info = files.iter().find(|f| f.path == path);
    let exists = info.is_some_and(|f| f.modified.is_some());
    let at = (t.clone(), path.clone());
    let file = s.memory.files.get(&at);
    let changed = file.is_some_and(File::changed);
    let viewing = s.memory.viewing.as_ref();
    let size = info.filter(|f| all.loads(f)).zip(file).map(|(_, f)| {
        let (chars, bytes) = (f.edit.text.chars().count() as u64, f.edit.text.len() as u64);
        let over = chars > all.cap || bytes > all.cap_bytes;
        let kb = if chars <= all.cap && over { format!(" (over {} KB)", count(all.cap_bytes / 1024)) } else { String::new() };
        let rest = match (over, path.starts_with("memory/")) {
            (false, _) => "",
            (_, true) => ": only the end is loaded",
            _ => ": the rest isn't loaded",
        };
        text(format!("{} / {} characters{kb}{rest}", count(chars), count(all.cap)))
            .font(type_::FAINT)
            .color(if over { theme::amber_ink() } else { theme::faint() })
            .shrink()
            .truncate()
            .help("How much of it the assistant is told at the start of each run")
    });
    let small = |key: &str, title: &str, kind, look| ui::button(key, title, kind, look).h(26.0).px(8.0);
    let history = (all.history && exists).then(|| {
        let on = s.memory.history;
        let look = Look { icon: Some(&icons::HISTORY), ..Look::default() };
        small("memory/history", "History", if on { Kind::Secondary } else { Kind::Ghost }, look).a11y_selected(on).on_press(move |s: &mut State| {
            (s.memory.history, s.memory.viewing) = (!on, None);
        })
    });
    let (who, of) = at.clone();
    let revert = (changed && viewing.is_none())
        .then(|| small("memory/revert", "Revert", Kind::Ghost, Look::default()).help("Drop your changes").on_press(move |s: &mut State| discard(s, &who, &of)));
    let (who, of) = at.clone();
    let saves = viewing.is_none().then(|| {
        let look = Look { icon: Some(&icons::SAVE), busy: file.is_some_and(|f| f.saving), disabled: !changed };
        small("memory/save", "Save", Kind::Primary, look).help("Save (Ctrl+S)").on_press(move |s: &mut State| save(s, &who, &of, false))
    });
    let head = row()
        .key("head")
        .w_full()
        .h(40.0)
        .px(12.0)
        .items_center()
        .gap(8.0)
        .child(text(path.clone()).font(type_::KEY).color(theme::fg()))
        .children(size)
        .child(spacer().key("space"))
        .children(history)
        .children(revert)
        .children(saves);
    let conflict = file.filter(|f| f.conflict).map(|_| {
        let ((theirs, of), (mine, over)) = (at.clone(), at.clone());
        let said = text(format!("The assistant changed {path} since you opened it.")).font(type_::SMALL).color(theme::amber_ink());
        row()
            .key("conflict")
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(8.0)
            .px(12.0)
            .py(8.0)
            .fill(theme::amber().alpha(0.08))
            .child(said)
            .child(small("memory/theirs", "Load its version", Kind::Secondary, Look::default()).on_press(move |s: &mut State| discard(s, &theirs, &of)))
            .child(small("memory/mine", "Overwrite it with yours", Kind::Danger, Look::default()).on_press(move |s: &mut State| save(s, &mine, &over, true)))
    });
    let read = exists.then(|| s.read(&t.host, "assistant.memoryFile", with(task, json!({ "path": path })), None));
    let refused = match &read {
        Some(crate::reads::Answer::Got(a)) => a.as_ref().as_ref().err().map(|why| why.text.clone()),
        _ => None,
    };
    let why = file.and_then(|f| f.error.clone()).or(refused).map(|why| col().key("error").w_full().px(12.0).py(6.0).child(ui::error_text(&why)));
    let body = match (viewing, file) {
        (Some(c), _) => commit(s, t, task, &path, c),
        (None, None) => col().center().child(ui::spinner(14.0, theme::faint())),
        (None, Some(f)) => {
            let hint = if exists { String::new() } else { format!("{path} isn't there yet: write it, then save.") };
            let (edits, keys) = (at.clone(), at.clone());
            let field = ui::input(EDITOR, &format!("Edit {path}"), &hint, &f.edit)
                .font(CODE)
                .w_full()
                .min_h(240.0)
                .px(16.0)
                .py(12.0)
                .fill(Color::TRANSPARENT)
                .border(0.0, Color::TRANSPARENT)
                .focus_border(Color::TRANSPARENT)
                .on_edit_opt(edit_access_opt(move |s: &mut State| s.memory.files.get_mut(&edits).map(|f| &mut f.edit)))
                .on_key_preview(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
                    let saves = k.is_command('s') || (k.key == Key::Enter && k.mods.cmd);
                    if saves {
                        save(s, &keys.0, &keys.1, false);
                    }
                    saves
                });
            ui::scroller(format!("memory/text/{path}")).child(field)
        }
    };
    let body = body.w(0.0).grow(1.0).h_full();
    let beside = (s.memory.history && !(narrow && viewing.is_some())).then(|| commits(s, t, task, &path));
    let lower = row().key("body").w_full().grow(1.0).min_h(0.0).child(body).children(beside);
    col().h_full().child(head).child(ui::line().key("line")).children(conflict).children(why).child(lower)
}

fn commits(s: &State, t: &TaskRef, task: &Task, path: &str) -> El {
    let read = s.read_as::<History>(&t.host, "assistant.memoryHistory", with(task, json!({ "path": path })), None);
    let line = |(i, c): (usize, &Commit)| {
        let on = s.memory.viewing.as_ref() == Some(c);
        let dim = |said: String| text(said).font(type_::FAINT).color(theme::faint());
        let who = text(c.author.clone()).font(type_::FAINT).color(if c.author == "You" { theme::accent() } else { theme::faint() });
        let picked = c.clone();
        ui::tap(format!("memory/at/{}", c.sha), c.message.clone())
            .a11y_selected(on)
            .w_full()
            .px(12.0)
            .py(8.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(
                col().w_full().gap(3.0).child(text(c.message.clone()).font(type_::NAV).color(theme::fg()).w_full().truncate()).child(
                    row()
                        .gap(6.0)
                        .child(who)
                        .child(dim(time_ago(&c.date, s.now)).help(s.zone.date_time(&c.date)))
                        .child(text(crate::review::short(&c.sha)).font(type_::KEY).color(theme::faint()))
                        .children((i == 0).then(|| dim("(current)".into()))),
                ),
            )
            .on_press(move |s: &mut State| (s.memory.viewing, s.memory.drops) = (Some(picked.clone()), false))
    };
    let faint = |said: &str| text(said.to_owned()).font(type_::SMALL).color(theme::faint()).px(12.0).py(8.0);
    let body = match &read {
        Got::Asking => vec![col().w_full().padding(12.0).child(ui::spinner(14.0, theme::faint()))],
        Got::Refused(why) => vec![ui::error_text(why).px(12.0)],
        Got::Is(h) if h.commits.is_empty() => vec![faint("No history yet.")],
        Got::Is(h) => h.commits.iter().enumerate().map(line).collect(),
    };
    row()
        .key("history")
        .w(HISTORY)
        .h_full()
        .child(col().w(1.0).h_full().fill(theme::line()))
        .child(ui::scroller("memory/commits").w(HISTORY - 1.0).h_full().children(body))
}

fn commit(s: &State, t: &TaskRef, task: &Task, path: &str, c: &Commit) -> El {
    let read = s.read(&t.host, "assistant.memoryDiff", with(task, json!({ "rev": c.sha, "path": path })), None);
    let said = read.value().and_then(|v| v["diff"].as_str()).map(huntaway_client::logic::patch::parse);
    let now = s.task.of(t, "restore");
    let (who, of, sha) = (t.clone(), path.to_owned(), c.sha.clone());
    let back = ui::button("memory/back", "Back to editing", Kind::Ghost, Look::default())
        .h(26.0)
        .on_press(|s: &mut State| (s.memory.viewing, s.memory.drops) = (None, false));
    let look = Look { icon: Some(&icons::ROTATE_CCW), busy: now.is_some_and(Action::busy), disabled: false };
    let title = if s.memory.drops { "Restore it anyway" } else { "Restore this version" };
    let again = ui::button("memory/restore", title, if s.memory.drops { Kind::Danger } else { Kind::Secondary }, look)
        .h(26.0)
        .help(format!("Put {path} back as it was after this change"))
        .on_press(move |s: &mut State| restore(s, &who, &of, &sha));
    let what = format!("{} · {}, {}", c.message, c.author, s.zone.date_time(&c.date));
    let head = row()
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .child(text(what.clone()).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).truncate().help(what))
        .child(back)
        .child(again);
    let drops = s.memory.drops.then(|| {
        text(format!("Restoring drops the changes you haven't saved to {path}.")).font(type_::SMALL).color(theme::amber_ink()).px(12.0).pb(6.0).w_full().wrap()
    });
    let refused = match &read {
        crate::reads::Answer::Got(a) => a.as_ref().as_ref().err().map(|why| why.text.clone()),
        crate::reads::Answer::Asking => None,
    };
    let why = now.and_then(|a| a.error.clone()).or(refused).map(|why| ui::error_text(&why).px(12.0));
    let body = match &said {
        None if why.is_some() => col(),
        None => col().padding(12.0).child(ui::spinner(14.0, theme::faint())),
        Some(files) => {
            let lines: Vec<El> = files.iter().flat_map(|f| f.lines.iter().map(crate::patch::line)).collect();
            if lines.is_empty() {
                text(format!("No changes to {path} in this commit.")).font(type_::SMALL).color(theme::faint()).px(12.0)
            } else {
                col().w_full().selection_group(true).children(lines)
            }
        }
    };
    col().child(head).children(drops).children(why).child(ui::scroller("memory/diff").w_full().grow(1.0).child(body))
}

// Bringing in what another assistant knows

const ANSWER: &str = "import/answer";

fn send(s: &mut State, t: &TaskRef) {
    let Some(task) = s.task(t).cloned() else { return };
    let said = s.memory.answer.text.clone();
    if said.trim().is_empty() || s.memory.importing.busy() {
        return;
    }
    let to = t.clone();
    action::run(
        s,
        &t.host,
        "assistant.importMemory",
        with(&task, json!({ "text": said })),
        |s| &mut s.memory.importing,
        move |s, answer, _| {
            if answer.is_none() {
                return;
            }
            s.memory.answer = TextEdit::default();
            if s.over == Some(Over::Import(to.clone())) {
                s.over = None;
            }
            if s.open.as_ref() == Some(&to) {
                s.task.tab = Some(task::Tab::Thread);
            }
        },
    );
}

pub fn import_view(s: &State, t: &TaskRef) -> Option<El> {
    let Got::Is(all) = overview(s, s.task(t)?) else { return None };
    let prompt = all.import_prompt.clone();
    let copies = prompt.clone();
    let copy =
        ui::button("import/copy", if s.memory.copied { "Copied" } else { "Copy" }, Kind::Secondary, Look { icon: Some(&icons::COPY), ..Look::default() })
            .h(26.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.copy(copies.clone());
                s.memory.copied = true;
            });
    let first = ui::prose("1. Paste this into the assistant that knows you (ChatGPT, Claude.ai, Gemini…), in a chat where it can use its memory:");
    let shown = col()
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(8.0)
        .fill(theme::pre_bg())
        .border(1.0, theme::line())
        .child(ui::scroller("import/prompt").w_full().max_h(160.0).child(text(prompt).font(type_::CODE).color(theme::pre()).w_full().wrap().selectable(true)))
        .child(row().w_full().justify_end().child(copy));
    let second = ui::prose("2. Paste its answer here. Your assistant folds it into USER.md and MEMORY.md, and tells you what it changed.");
    let (keys, who) = (t.clone(), t.clone());
    let field = ui::input(ANSWER, "The other assistant's answer", "Its answer…", &s.memory.answer)
        .min_h(160.0)
        .on_edit(|s: &mut State| &mut s.memory.answer)
        .on_key_preview(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
            let sends = k.key == Key::Enter && k.mods.cmd;
            if sends {
                send(s, &keys);
            }
            sends
        });
    let why = s.memory.importing.error.as_deref().map(|why| ui::error_text(why).key("error"));
    let look = Look { busy: s.memory.importing.busy(), disabled: s.memory.answer.text.trim().is_empty(), ..Look::default() };
    let foot = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("import/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("import/go", "Send to the assistant", Kind::Primary, look).on_press(move |s: &mut State| send(s, &who)));
    let body = [first, shown, second, composer::growing(field, 8.0, 260.0)].into_iter().chain(why).collect();
    Some(ui::dialog("import", "Import memory from another assistant", 672.0, body, foot, State::close_over))
}
