//! The editors in a guide: a file of the project's repository or of the subject's own folder, to explore and to change
//! (apps/web/src/components/learning/guide/{EditorBlock,MonacoEditor}.tsx). What is typed is kept as the person's own copy.

use std::collections::HashMap;
use std::time::Duration;

use huntaway_client::logic::learning::editors::{Editor, File, FileRef};
use huntaway_client::logic::learning::guide::{Anchor, quote_of};
use huntaway_client::logic::learning::lsp::{Event, Offer, Place, Problem, matching, word_before};
use rune::tok::TextStyle;
use rune::{Align, El, InputPress, Key, KeyEvent, LineFill, Side, TextDecoration, TextEdit, Tx, col, row, spacer, text};
use rune_kit::code_editor::byte_to_line_col;
use rune_kit::{CodeEditor, CodeLayoutHandle};
use serde::Deserialize;
use serde_json::json;

use super::guide::{self, Showing};
use super::server::{self, Ask, Shown};
use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, markdown, ui};

const LINE: f32 = 19.0;
const PADDING: f32 = 6.0;
const CODE: TextStyle = TextStyle::new(12.5, 400.0).lh(LINE).mono();
/// How long nothing is typed before it is saved.
const SETTLES: i64 = 700;
/// How long the pointer rests on a name before it is asked what that is.
const RESTS: i64 = 350;
const OFFERS: usize = 10;

/// A file that is open in one or more editors.
struct Doc {
    edit: TextEdit,
    language: Option<String>,
    uri: String,
    edited: bool,
    /// Counts what changed it: an answer to what was asked before that is old.
    changes: u64,
    /// Something was typed that its host doesn't have yet.
    unsaved: bool,
    save_at: Option<i64>,
    error: Option<String>,
}

/// What a file that is wanted has come to.
#[derive(Default)]
struct Held {
    doc: Option<Doc>,
    /// Why it can't be read.
    refused: Option<String>,
    /// It is being read, or was since the page was opened.
    asked: bool,
}

/// Another file that an editor went to, to be read there.
struct Elsewhere {
    file: FileRef,
    uri: String,
    language: Option<String>,
    edit: TextEdit,
}

struct Hover {
    byte: usize,
    ask_at: Option<i64>,
    asked: Option<u64>,
    said: Option<String>,
}

#[derive(Default)]
struct Offering {
    asked: Option<u64>,
    all: Vec<Offer>,
    at: usize,
}

#[derive(Default)]
struct View {
    file: FileRef,
    tall: bool,
    elsewhere: Option<Elsewhere>,
    laid: CodeLayoutHandle,
    /// The line to be shown near the top, from 0.
    goes_to: Option<usize>,
    hover: Option<Hover>,
    offers: Option<Offering>,
    /// What was asked for the definition of the name that was pressed.
    defines: Option<u64>,
}

#[derive(Default)]
pub struct Ui {
    /// The subject, and the page of its guide.
    of: (String, String),
    page: String,
    files: HashMap<FileRef, Held>,
    /// The editors, each by its key.
    views: HashMap<String, View>,
}

fn key_of(page: &str, block: usize) -> String {
    format!("lesson/editor/{page}/{block}")
}

fn replace(edit: &mut TextEdit, with: &str) {
    edit.set_selection(0, edit.text.len());
    edit.insert(with);
    edit.set_caret(0);
}

impl Ui {
    fn doc(&mut self, file: &FileRef) -> Option<&mut Doc> {
        self.files.get_mut(file)?.doc.as_mut()
    }
}

/// The files that the editors show, and the subject that has them.
pub fn shown(s: &State) -> Option<((String, String), Vec<Shown>)> {
    let own = &s.learn.editors;
    if own.views.is_empty() {
        return None;
    }
    let mut all: Vec<Shown> = Vec::new();
    for view in own.views.values() {
        let other = view.elsewhere.as_ref().map(|e| (&e.uri, &e.language, &e.edit));
        let doc = own.files.get(&view.file).and_then(|held| held.doc.as_ref()).map(|d| (&d.uri, &d.language, &d.edit));
        for (uri, language, edit) in [other, doc].into_iter().flatten() {
            if let Some(language) = language.as_ref().filter(|_| !all.iter().any(|f| f.uri == *uri)) {
                all.push(Shown { uri: uri.clone(), language: language.clone(), text: edit.text.clone() });
            }
        }
    }
    Some((own.of.clone(), all))
}

/// Opens the files of the page that is shown, and saves what was typed in them.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    let showing = guide::showing(s);
    let own = &mut s.learn.editors;
    if showing.is_none() && own.files.is_empty() {
        return false;
    }
    let (of, page) = showing.as_ref().map(|at| (at.of.clone(), at.page.clone())).unwrap_or_default();
    if own.of != of || own.page != page {
        // What was typed there last is kept before it is left.
        let unsaved: Vec<FileRef> = own.files.iter().filter(|(_, held)| held.doc.as_ref().is_some_and(|d| d.unsaved)).map(|(f, _)| f.clone()).collect();
        for file in unsaved {
            save(s, &file);
        }
        let own = &mut s.learn.editors;
        own.views.clear();
        if own.of == of {
            for held in own.files.values_mut() {
                held.asked = false;
            }
        } else {
            own.files.clear();
        }
        (own.of, own.page) = (of, page);
    }
    let Some(Showing { of, page, editors, .. }) = showing else { return true };
    let mut wanted = Vec::new();
    for (block, spec) in &editors {
        let held = s.learn.editors.files.entry(spec.file.clone()).or_default();
        if !held.asked {
            held.asked = true;
            wanted.push(spec.file.clone());
        }
        let first = spec.lines.map(|(from, _)| from.saturating_sub(2));
        s.learn.editors.views.entry(key_of(&page, *block)).or_insert_with(|| View { file: spec.file.clone(), goes_to: first, ..View::default() });
    }
    for file in wanted {
        read(s, &of, file);
    }
    let due: Vec<FileRef> =
        s.learn.editors.files.iter().filter(|(_, h)| h.doc.as_ref().is_some_and(|d| d.save_at.is_some_and(|at| at <= now))).map(|(f, _)| f.clone()).collect();
    for file in due {
        save(s, &file);
    }
    let hovers = follow_views(s, now, tx);
    let saves = s.learn.editors.files.values().filter_map(|h| h.doc.as_ref()?.save_at);
    if let Some(at) = saves.chain(hovers).min() {
        tx.wake_after(Duration::from_millis((at - now).max(1).unsigned_abs()));
    }
    false
}

/// Scrolls to where the editors are to be, and asks what the pointer rests on. Answers when to look again.
fn follow_views(s: &mut State, now: i64, tx: &mut Tx) -> Option<i64> {
    let (mut next, mut asks) = (None, Vec::new());
    for (key, view) in &mut s.learn.editors.views {
        if view.goes_to.is_some() && view.laid.text_rect().is_some() {
            let line = view.goes_to.take().unwrap_or_default();
            tx.scroll_to_instant(format!("{key}/code/scroll"), 0.0, line as f32 * LINE);
        }
        match view.hover.as_ref().and_then(|h| Some((h.ask_at?, h.byte))) {
            Some((at, byte)) if at <= now => asks.push((key.clone(), byte)),
            Some((at, _)) => next = Some(next.map_or(at, |n: i64| n.min(at))),
            None => {}
        }
    }
    for (key, byte) in asks {
        let asked = ask(s, &key, byte, Ask::Hover);
        if let Some(hover) = s.learn.editors.views.get_mut(&key).and_then(|v| v.hover.as_mut()) {
            (hover.asked, hover.ask_at) = (asked, None);
        }
    }
    next
}

/// Reads a file as its host has it, and shows that unless something was typed meanwhile.
fn read(s: &mut State, (host, subject): &(String, String), file: FileRef) {
    let Some(client) = s.client.clone() else { return };
    let changes = s.learn.editors.doc(&file).map(|d| d.changes);
    let (answer, of) = (client.call(host, "learning.file", json!({ "id": subject, "file": file.payload() })), (host.clone(), subject.clone()));
    s.when(answer, move |s, answer, _| {
        if s.learn.editors.of != of {
            return;
        }
        let Some(held) = s.learn.editors.files.get_mut(&file) else { return };
        match answer.map_err(|why| why.text).and_then(|a| File::deserialize(&a).map_err(|why| why.to_string())) {
            Err(why) if held.doc.is_none() => held.refused = Some(why),
            Err(_) => {}
            Ok(got) => take(held, got, changes),
        }
    });
}

fn take(held: &mut Held, got: File, since: Option<u64>) {
    held.refused = None;
    match held.doc.as_mut() {
        None => {
            let mut edit = TextEdit::new(got.content);
            edit.set_caret(0);
            let (language, uri, edited) = (got.language, got.uri, got.edited);
            held.doc = Some(Doc { edit, language, uri, edited, changes: 0, unsaved: false, save_at: None, error: None });
        }
        Some(doc) if doc.unsaved || Some(doc.changes) != since => {}
        Some(doc) => {
            doc.edited = got.edited;
            if doc.edit.text != got.content {
                replace(&mut doc.edit, &got.content);
                doc.changes += 1;
            }
        }
    }
}

/// Has a file there without a host, for the scenes.
pub fn put(s: &mut State, of: (&str, &str), page: &str, file: File) {
    let own = &mut s.learn.editors;
    (own.of, own.page) = ((of.0.to_owned(), of.1.to_owned()), page.to_owned());
    let at = FileRef { root: file.root.clone(), path: file.path.clone() };
    let held = own.files.entry(at).or_default();
    held.asked = true;
    take(held, file, None);
}

fn save(s: &mut State, file: &FileRef) {
    let (Some(client), (host, subject)) = (s.client.clone(), s.learn.editors.of.clone()) else { return };
    let Some(doc) = s.learn.editors.doc(file) else { return };
    doc.save_at = None;
    let (changes, payload) = (doc.changes, json!({ "id": subject, "file": file.payload(), "content": doc.edit.text }));
    let (answer, file) = (client.call(&host, "learning.saveFile", payload), file.clone());
    s.when(answer, move |s, answer, _| {
        if s.learn.editors.of != (host, subject) {
            return;
        }
        let Some(doc) = s.learn.editors.doc(&file) else { return };
        match answer {
            Ok(got) => {
                doc.unsaved &= doc.changes != changes;
                doc.edited = got["edited"].as_bool().unwrap_or(true);
                doc.error = None;
            }
            Err(why) => doc.error = Some(why.text),
        }
    });
}

/// Drops the person's own copy.
fn reset(s: &mut State, file: &FileRef) {
    let (Some(client), (host, subject)) = (s.client.clone(), s.learn.editors.of.clone()) else { return };
    let answer = client.call(&host, "learning.resetFile", json!({ "id": subject, "file": file.payload() }));
    let file = file.clone();
    if let Some(doc) = s.learn.editors.doc(&file) {
        doc.save_at = None;
    }
    s.when(answer, move |s, answer, _| {
        if s.learn.editors.of != (host, subject) {
            return;
        }
        let Some(doc) = s.learn.editors.doc(&file) else { return };
        match answer {
            Ok(got) => {
                replace(&mut doc.edit, got["content"].as_str().unwrap_or_default());
                (doc.edited, doc.unsaved, doc.save_at, doc.error) = (false, false, None, None);
                doc.changes += 1;
            }
            Err(why) => doc.error = Some(why.text),
        }
    });
}

/// Something was typed.
fn typed(s: &mut State, key: &str, file: &FileRef, tx: &mut Tx) {
    let Some(doc) = s.learn.editors.doc(file) else { return };
    doc.changes += 1;
    doc.unsaved = true;
    doc.save_at = Some(crate::now() + SETTLES);
    let caret = doc.edit.focus;
    let before = &doc.edit.text[..caret.min(doc.edit.text.len())];
    let wants = !word_before(before, caret).is_empty() || before.ends_with(['.', ':', '>']);
    if wants {
        offer(s, key, caret);
    } else if let Some(view) = s.learn.editors.views.get_mut(key) {
        view.offers = None;
    }
    if let Some(view) = s.learn.editors.views.get_mut(key) {
        view.hover = None;
    }
    tx.wake_after(Duration::from_millis(1));
}

fn offer(s: &mut State, key: &str, caret: usize) {
    let asked = ask(s, key, caret, Ask::Offers);
    let Some(view) = s.learn.editors.views.get_mut(key) else { return };
    match (asked, view.offers.as_mut()) {
        (None, _) => view.offers = None,
        // What was offered for less of the word still holds until there is more.
        (asked, Some(had)) => (had.asked, had.at) = (asked, 0),
        (asked, None) => view.offers = Some(Offering { asked, ..Offering::default() }),
    }
}

/// Asks the server of what an editor shows about the name at `byte`.
fn ask(s: &mut State, key: &str, byte: usize, what: Ask) -> Option<u64> {
    let (language, uri, now) = {
        let own = &s.learn.editors;
        let view = own.views.get(key)?;
        let doc = own.files.get(&view.file).and_then(|held| held.doc.as_ref());
        let (language, uri, edit) = match &view.elsewhere {
            Some(e) => (e.language.clone()?, e.uri.clone(), &e.edit),
            None => doc.map(|d| (d.language.clone(), d.uri.clone(), &d.edit)).and_then(|(l, u, e)| Some((l?, u, e)))?,
        };
        (language, uri, edit.text.clone())
    };
    server::ask(s, &language, &uri, &now, byte, what)
}

/// Shows what a server answered in the editor that asked.
pub fn heard(s: &mut State, event: Event, tx: &mut Tx) {
    match event {
        Event::Ready | Event::Problems(..) => {}
        Event::Hover(id, said) => {
            for hover in s.learn.editors.views.values_mut().filter_map(|v| v.hover.as_mut()).filter(|h| h.asked == Some(id)) {
                hover.said.clone_from(&said);
            }
        }
        Event::Offers(id, all) => {
            for offers in s.learn.editors.views.values_mut().filter_map(|v| v.offers.as_mut()).filter(|o| o.asked == Some(id)) {
                (offers.asked, offers.at) = (None, 0);
                offers.all.clone_from(&all);
            }
        }
        Event::Defined(id, places) => {
            let key = s.learn.editors.views.iter().find(|(_, v)| v.defines == Some(id)).map(|(key, _)| key.clone());
            if let (Some(key), Some(place)) = (key, places.into_iter().next()) {
                go(s, &key, place, tx);
            }
        }
    }
}

/// Goes to a place in the editor `key`: another file is only to be read there.
fn go(s: &mut State, key: &str, place: Place, tx: &mut Tx) {
    let own = &mut s.learn.editors;
    let Some(view) = own.views.get_mut(key) else { return };
    (view.defines, view.hover, view.offers) = (None, None, None);
    let line = place.at.line.saturating_sub(3);
    if place.file == view.file {
        view.elsewhere = None;
        view.goes_to = Some(line);
        if let Some(doc) = own.files.get_mut(&place.file).and_then(|held| held.doc.as_mut()) {
            let at = place.at.byte(&doc.edit.text);
            doc.edit.set_caret(at);
        }
        tx.wake_after(Duration::from_millis(1));
        return;
    }
    if let Some(e) = view.elsewhere.as_mut().filter(|e| e.file == place.file) {
        e.edit.set_caret(place.at.byte(&e.edit.text));
        view.goes_to = Some(line);
        tx.wake_after(Duration::from_millis(1));
        return;
    }
    let (Some(client), (host, subject)) = (s.client.clone(), own.of.clone()) else { return };
    let answer = client.call(&host, "learning.file", json!({ "id": subject, "file": place.file.payload() }));
    let key = key.to_owned();
    s.when(answer, move |s, answer, tx| {
        let Some(view) = s.learn.editors.views.get_mut(&key) else { return };
        let Some(got) = answer.ok().and_then(|a| File::deserialize(&a).ok()) else { return };
        let mut edit = TextEdit::new(got.content);
        edit.set_caret(place.at.byte(&edit.text));
        view.elsewhere = Some(Elsewhere { file: place.file, uri: got.uri, language: got.language, edit });
        view.goes_to = Some(line);
        tx.wake_after(Duration::from_millis(1));
    });
}

fn back(s: &mut State, key: &str, first: Option<usize>, tx: &mut Tx) {
    if let Some(view) = s.learn.editors.views.get_mut(key) {
        (view.elsewhere, view.hover, view.goes_to) = (None, None, Some(first.map_or(0, |l| l.saturating_sub(2))));
        tx.wake_after(Duration::from_millis(1));
    }
}

/// Begins a question about the file, or about the lines that are selected in it.
fn about(s: &mut State, spec: &Editor, block: usize, said: &str, tx: &mut Tx) {
    let Some(doc) = s.learn.editors.doc(&spec.file) else { return };
    let text = &doc.edit.text;
    let (from, to) = (doc.edit.anchor.min(doc.edit.focus), doc.edit.anchor.max(doc.edit.focus));
    let (quote, start, end) = if from < to {
        let ((first, _), (last, at)) = (byte_to_line_col(text, from), byte_to_line_col(text, to));
        // A selection that ends where a line begins has nothing of that line.
        let last = if at == 0 && last > first { last - 1 } else { last };
        (quote_of(&text[from..to]), Some(first + 1), Some(last + 1))
    } else {
        (String::new(), spec.lines.map(|(from, _)| from), spec.lines.map(|(_, to)| to))
    };
    let anchor = Anchor { before: None, file: Some(spec.file.clone()), start, end };
    guide::begin(s, Some(block), quote, anchor, said, tx);
}

fn on_key(s: &mut State, key: &str, k: &KeyEvent) -> bool {
    let file = s.learn.editors.views.get(key).map(|v| v.file.clone()).unwrap_or_default();
    if k.mods.cmd && matches!(&k.key, Key::Text(t) if t == " ") {
        let caret = s.learn.editors.doc(&file).map(|d| d.edit.focus);
        if let Some(caret) = caret {
            offer(s, key, caret);
        }
        return true;
    }
    let count = offered(s, key).len();
    let Some(offers) = s.learn.editors.views.get_mut(key).and_then(|v| v.offers.as_mut()).filter(|_| count > 0) else { return false };
    match k.key {
        Key::Down => offers.at = (offers.at + 1) % count,
        Key::Up => offers.at = (offers.at + count - 1) % count,
        Key::Enter | Key::Tab if !k.mods.shift && !k.mods.cmd => {
            let at = offers.at.min(count - 1);
            write(s, key, at);
        }
        Key::Escape => s.learn.editors.views.get_mut(key).into_iter().for_each(|v| v.offers = None),
        _ => return false,
    }
    true
}

/// What can be written at the caret of an editor.
fn offered(s: &State, key: &str) -> Vec<Offer> {
    let own = &s.learn.editors;
    let of = own.views.get(key).and_then(|v| Some((v.offers.as_ref()?, own.files.get(&v.file)?.doc.as_ref()?)));
    let Some((offers, doc)) = of else { return Vec::new() };
    let written = &doc.edit.text[word_before(&doc.edit.text, doc.edit.focus)];
    matching(&offers.all, written).into_iter().take(OFFERS).cloned().collect()
}

/// Writes one of what is offered.
fn write(s: &mut State, key: &str, nth: usize) {
    let Some(offer) = offered(s, key).into_iter().nth(nth) else { return };
    let own = &mut s.learn.editors;
    let Some(view) = own.views.get_mut(key) else { return };
    view.offers = None;
    let Some(doc) = own.files.get_mut(&view.file).and_then(|held| held.doc.as_mut()) else { return };
    let caret = doc.edit.focus;
    let from = offer.over.map_or_else(|| word_before(&doc.edit.text, caret).start, |over| over.start.byte(&doc.edit.text));
    doc.edit.set_selection(from.min(caret), caret);
    doc.edit.insert(&offer.insert);
    doc.changes += 1;
    doc.unsaved = true;
    doc.save_at = Some(crate::now() + SETTLES);
}

fn chip(said: &str, help: &str, amber: bool) -> El {
    let ink = if amber { theme::amber_ink() } else { theme::muted() };
    ui::tag(said, ink, if amber { theme::amber().alpha(0.15) } else { theme::hover() }).key(said.to_owned()).help(help.to_owned())
}

/// An editor under the line that says what it shows.
fn frame(key: &str, spec: &Editor, elsewhere: Option<&FileRef>, right: Vec<El>, body: Vec<El>) -> El {
    let path = elsewhere.unwrap_or(&spec.file).path.clone();
    let name = |size, ink| text(path.clone()).font(TextStyle::new(size, 400.0).mono()).color(ink).shrink().truncate().help(path.clone());
    let title = spec.title.as_ref().map(|t| text(t.clone()).font(type_::SMALL).color(theme::fg()).shrink().truncate());
    let of = elsewhere.is_none().then(|| {
        if spec.file.root == "repo" {
            chip("repository", "A file of the project's repository, as it is now. What you type is kept as your own copy: the repository isn't changed.", false)
        } else {
            chip("exercise", "A file its agent wrote for this subject, in the subject's own folder. What you type is kept as your own copy.", false)
        }
    });
    let name = if title.is_some() { name(11.0, theme::faint()) } else { name(11.5, theme::fg()) };
    let head = row()
        .key("head")
        .w_full()
        .min_h(36.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .fill(theme::panel())
        .child(ui::icon(&icons::FILE_CODE, 13.0, theme::faint()))
        .children(title)
        .child(name.key("path"))
        .children(of)
        .child(spacer().key("space"))
        .children(right);
    col()
        .key(key.to_owned())
        .role("group")
        .label(spec.file.said())
        .w_full()
        .my(4.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::line())
        .border_layout()
        .fill(theme::bg())
        .child(head)
        .child(ui::line().key("line"))
        .children(body)
}

/// The editor of a block, which can be typed in while there is somebody to ask.
pub fn view(s: &State, page: &str, block: usize, spec: &Editor, width: f32, can_ask: bool) -> El {
    let key = key_of(page, block);
    let held = s.learn.editors.files.get(&spec.file);
    let Some(doc) = held.and_then(|h| h.doc.as_ref()) else {
        let refused = held.and_then(|h| h.refused.as_ref());
        let (said, ink) = refused.map_or(("Reading the file…", theme::muted()), |why| (why.as_str(), theme::amber_ink()));
        let body = text(said.to_owned()).font(type_::SMALL).color(ink).w_full().wrap().px(12.0).py(12.0);
        return frame(&key, spec, None, Vec::new(), vec![body]);
    };
    let none = View::default();
    let shown = s.learn.editors.views.get(&key).unwrap_or(&none);
    let other = shown.elsewhere.as_ref();
    let (edit, uri, language) = other.map_or((&doc.edit, &doc.uri, &doc.language), |e| (&e.edit, &e.uri, &e.language));
    let problems = server::problems(s, uri);
    let rows = spec.rows(doc.edit.text.split('\n').count(), shown.tall);
    let read_only = other.is_some() || spec.read_only || !can_ask;
    let marked = spec.lines.filter(|_| other.is_none()).and_then(|(from, to)| bytes_of(&edit.text, from, to));
    let marks = marked.map(|of| LineFill::new(of.start, of.end).bg(theme::accent().alpha(0.07)).left_bar(2.0, theme::accent()));
    let wrong = problems.iter().map(|p| TextDecoration::underline(under(p, &edit.text)).wavy().color(ink(p)));
    let (at, changed, keys, pressed, hovered) = (key.clone(), key.clone(), key.clone(), key.clone(), key.clone());
    let file = spec.file.clone();
    let code = CodeEditor::new(edit)
        .key(format!("{key}/code"))
        .label(spec.title.clone().unwrap_or_else(|| spec.file.path.clone()))
        .language_opt(language.clone())
        .style(CODE)
        .plain()
        .width(Some(width - 2.0))
        .height(rows as f32 * LINE + 2.0 * PADDING)
        .padding(10.0, PADDING)
        .scroll_bar(true)
        .read_only(read_only)
        .layout_handle(&shown.laid)
        .line_fills(marks)
        .line_fills_include_gutter(true)
        .text_decorations(wrong)
        .on_edit_opt(move |s: &mut State| {
            let own = &mut s.learn.editors;
            let view = own.views.get_mut(&at)?;
            match &mut view.elsewhere {
                Some(e) => Some(&mut e.edit),
                None => own.files.get_mut(&view.file)?.doc.as_mut().map(|d| &mut d.edit),
            }
        })
        .on_change(move |s: &mut State, tx: &mut Tx| typed(s, &changed, &file, tx))
        .on_key(move |s: &mut State, k: &KeyEvent, _: &mut Tx| on_key(s, &keys, k))
        .on_input_press(move |s: &mut State, p: &InputPress, _: &mut Tx| {
            let at = p.offset().filter(|_| p.mods().cmd);
            if let Some(view) = s.learn.editors.views.get_mut(&pressed) {
                view.offers = None;
            }
            let Some(at) = at else { return false };
            let asked = ask(s, &pressed, at, Ask::Definition);
            if let Some(view) = s.learn.editors.views.get_mut(&pressed) {
                view.defines = asked;
            }
            true
        })
        .on_hover_offset(move |s: &mut State, at: Option<usize>, tx: &mut Tx| {
            let Some(view) = s.learn.editors.views.get_mut(&hovered) else { return };
            view.hover = at.map(|byte| Hover { byte, ask_at: Some(crate::now() + RESTS), asked: None, said: None });
            tx.wake_after(Duration::from_millis(RESTS.unsigned_abs()));
        });
    // The field in it is what can be written in, and has the name.
    let code = code.build(&ui::kit()).role("group");
    let small = |key: &str, title: &str, glyph| ui::icon_button(key.to_owned(), title, glyph, 24.0);
    let mut right: Vec<El> = language.as_deref().and_then(|l| server::status(s, &key, l)).into_iter().collect();
    if other.is_some() {
        let (at, first) = (key.clone(), spec.lines.map(|(from, _)| from));
        let said = format!("Back to {}", spec.file.name());
        let words = text(said.clone()).font(type_::FAINT).color(theme::accent());
        let tap = ui::tap(format!("{key}/back"), said).gap(4.0).px(6.0).py(2.0).radius(4.0).hover(theme::hover());
        let tap = tap.child(ui::icon(&icons::ARROW_LEFT, 11.0, theme::accent())).child(words);
        right.push(tap.on_press(move |s: &mut State, tx: &mut Tx| back(s, &at, first, tx)));
    } else {
        if doc.edited {
            right.push(chip("your copy", "You changed it: your copy is kept for this subject, and the file itself is as it was", true));
            let file = spec.file.clone();
            right.push(
                small(&format!("{key}/reset"), "Reset: drop your copy, and show the file as it is", &icons::ROTATE_CCW)
                    .on_press(move |s: &mut State| reset(s, &file)),
            );
            if can_ask {
                let of = spec.clone();
                right.push(
                    small(&format!("{key}/check"), "Ask the subject's agent to check what you changed", &icons::LIST_CHECKS)
                        .on_press(move |s: &mut State, tx: &mut Tx| about(s, &of, block, "Check my work on this file.", tx)),
                );
            }
        }
        if can_ask {
            let of = spec.clone();
            right.push(
                small(&format!("{key}/ask"), "Ask about this file, or the lines selected in it", &icons::MESSAGE_CIRCLE_QUESTION_MARK)
                    .on_press(move |s: &mut State, tx: &mut Tx| about(s, &of, block, "", tx)),
            );
        }
    }
    let (at, glyph) = (key.clone(), if shown.tall { &icons::MINIMIZE_2 } else { &icons::MAXIMIZE_2 });
    right.push(small(&format!("{key}/size"), if shown.tall { "Smaller" } else { "Taller" }, glyph).on_press(move |s: &mut State| {
        if let Some(view) = s.learn.editors.views.get_mut(&at) {
            view.tall = !view.tall;
        }
    }));
    let error = doc.error.as_ref().map(|why| col().key("error").w_full().px(12.0).py(6.0).child(ui::error_text(why)));
    let over = [hover_view(&key, shown, edit, problems), offers_view(s, &key, shown, edit)];
    let body = std::iter::once(code).chain(error).chain(over.into_iter().flatten()).collect();
    frame(&key, spec, other.map(|e| &e.file), right, body)
}

/// Where the lines `from` to `to` of a text are, counted from 1.
fn bytes_of(text: &str, from: usize, to: usize) -> Option<std::ops::Range<usize>> {
    let mut at = 0;
    let lines = text.split('\n').map(|line| {
        let start = at;
        at += line.len() + 1;
        start..start + line.len()
    });
    let mut wanted = lines.skip(from.max(1) - 1).take((to + 1).saturating_sub(from));
    let first = wanted.next()?;
    Some(first.start..wanted.last().map_or(first.end, |last| last.end))
}

fn ink(p: &Problem) -> rune::Color {
    match () {
        () if p.is_error() => theme::red(),
        () if p.is_warning() => theme::amber(),
        () => theme::muted(),
    }
}

/// Where a problem is marked: at least one letter, for one that is between two.
fn under(p: &Problem, text: &str) -> std::ops::Range<usize> {
    let of = p.range.bytes(text);
    if of.is_empty() { of.start..text[of.start..].chars().next().map_or(of.start, |c| of.start + c.len_utf8()) } else { of }
}

/// Where a letter of an editor is in the window.
fn place(shown: &View, byte: usize) -> Option<[f32; 4]> {
    let ([x, y, ..], [at_x, at_y]) = (shown.laid.text_rect()?, shown.laid.position_for_byte(byte)?);
    Some([x + at_x, y + at_y, 1.0, LINE])
}

/// What there is to know of the name under the pointer, and what is wrong with it.
fn hover_view(key: &str, shown: &View, edit: &TextEdit, problems: &[Problem]) -> Option<El> {
    let hover = shown.hover.as_ref().filter(|h| h.ask_at.is_none())?;
    let wrong = problems.iter().filter(|p| {
        let of = under(p, &edit.text);
        of.contains(&hover.byte)
    });
    let wrong: Vec<El> = wrong.map(|p| text(p.message.clone()).font(type_::SMALL).color(ink(p)).w_full().wrap()).collect();
    if wrong.is_empty() && hover.said.is_none() {
        return None;
    }
    let from = word_start(&edit.text, hover.byte);
    let said = hover.said.as_ref().map(|said| markdown::view(said, 436.0, false));
    let body = ui::scroller(format!("{key}/hover/said")).max_h(260.0).child(col().w_full().gap(6.0).children(wrong).children(said));
    let card = ui::popover(&format!("{key}/hover"), "", Side::Top, Align::Start, 460.0).padding(12.0).role("tooltip").label("What this is");
    Some(card.anchored_rect(place(shown, from)?, Side::Top, Align::Start, 4.0).inert().child(body))
}

fn word_start(text: &str, byte: usize) -> usize {
    let end = text[byte.min(text.len())..].chars().next().map_or(byte, |c| byte + c.len_utf8());
    let word = word_before(text, end);
    if word.is_empty() { byte } else { word.start }
}

fn offers_view(s: &State, key: &str, shown: &View, edit: &TextEdit) -> Option<El> {
    let at = shown.offers.as_ref()?.at;
    let all = offered(s, key);
    if all.is_empty() || shown.elsewhere.is_some() {
        return None;
    }
    let from = word_before(&edit.text, edit.focus).start;
    let lines = all.iter().enumerate().map(|(i, o)| {
        let to = key.to_owned();
        let detail = o.detail.as_ref().map(|d| text(d.clone()).font(type_::FAINT).color(theme::faint()).shrink().truncate());
        crate::complete::option(format!("{key}/offer/{i}"), o.label.clone(), i == at)
            .no_focus_ring()
            .w_full()
            .child(text(o.label.clone()).font(TextStyle::new(12.0, 400.0).mono()).color(theme::fg()).max_w(260.0).truncate())
            .child(spacer().key("space"))
            .children(detail)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                write(s, &to, i);
                tx.focus(format!("{to}/code"), false);
            })
    });
    let card = ui::popover(&format!("{key}/offers"), "", Side::Bottom, Align::Start, 380.0).role("listbox").label("What can be written here");
    Some(card.anchored_rect(place(shown, from)?, Side::Bottom, Align::Start, 2.0).children(lines))
}
