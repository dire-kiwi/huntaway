//! The files of a task's worktree, to read (apps/web/src/components/code/Code.tsx): highlighted, with what a file defines
//! and where a name is defined and used.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use huntaway_client::logic::files::{Looked, Place, Reader, ancestors, base_name};
use huntaway_client::logic::symbols::{self, Entry};
use rune::el::GrowthSpec;
use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, TextHighlight, Tx, col, el, row, spacer, text};
use rune_kit::syntax::{SyntaxSession, SyntaxTheme, lang_for_path};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::changes::CODE;
use crate::reads::Got;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::tree::{self, BOTH, Changed, Files, Find};
use crate::{icons, markdown, task, ui};

const EVERY: Duration = Duration::from_secs(10);
/// The names a folder's own words go by.
const README: [&str; 5] = ["readme.md", "readme", "readme.markdown", "readme.txt", "readme.rst"];
const PANEL: f32 = 320.0;
const PAD: f32 = 12.0;

/// The answer of `git.files`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Listed {
    available: bool,
    reason: Option<String>,
    folder: Option<String>,
    files: Vec<String>,
    truncated: bool,
    ignored: Vec<String>,
}

/// What the tab wants of `git.status`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Status {
    files: Vec<Changed>,
}

/// The answer of `git.readFile`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Content {
    size: u64,
    text: Option<String>,
    binary: bool,
    too_large: bool,
    not_utf8: bool,
}

/// The answer of `git.symbol`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Symbol {
    hits: Vec<Hit>,
    truncated: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Hit {
    path: String,
    line: usize,
    text: String,
    definition: bool,
}

/// A file made ready to be drawn.
struct Shown {
    path: String,
    of: Rc<Content>,
    lines: Vec<String>,
    colors: RefCell<SyntaxSession>,
    outline: Vec<Entry>,
    /// The width of its longest line, in letters.
    widest: usize,
}

impl Shown {
    fn new(path: &str, of: Rc<Content>) -> Self {
        let said = of.text.as_deref().unwrap_or_default();
        // A tab is as wide as four letters, wherever it is.
        let flat: String = said.replace("\r\n", "\n").replace('\t', "    ");
        let mut lines: Vec<String> = flat.split('\n').map(str::to_owned).collect();
        if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        let widest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let colors = RefCell::new(SyntaxSession::for_path(path, &flat));
        Self { path: path.to_owned(), lines, colors, outline: symbols::outline(said, path), widest, of }
    }
}

#[derive(Default)]
pub struct Ui {
    /// What [`Self::files`] is made of.
    of: Option<(TaskRef, Rc<Listed>, Option<Rc<Status>>)>,
    pub files: Rc<Files>,
    readme: Option<String>,
    pub find: Find,
    readers: HashMap<TaskRef, Reader>,
    shown: Option<Rc<Shown>>,
    /// The tree is over the file, where only one of them fits.
    listed: bool,
    /// The Markdown file whose text is shown, or drawn, by hand.
    plain: Option<(String, bool)>,
    /// What the outline is narrowed by.
    filter: TextEdit,
}

impl Ui {
    pub fn left(&mut self) {
        *self = Self { readers: std::mem::take(&mut self.readers), ..Self::default() };
    }

    #[cfg(test)]
    pub fn reader(&self, t: &TaskRef) -> Option<&Reader> {
        self.readers.get(t)
    }
}

fn shown(s: &State) -> Option<TaskRef> {
    let t = s.open.clone()?;
    let task = s.task(&t)?;
    (task::shown(s, task) == task::Tab::Code).then_some(t)
}

/// Which files are asked for: those git ignores too, in the folders that are open.
fn asked(s: &State, t: &TaskRef) -> Value {
    if !s.prefs.ignored {
        return json!({ "id": t.id });
    }
    let open: Vec<&String> = s.code.readers.get(t).map(|r| r.open.iter().collect()).unwrap_or_default();
    json!({ "id": t.id, "ignored": true, "open": open })
}

fn listed(s: &State, t: &TaskRef) -> Got<Listed> {
    s.read_as(&t.host, "git.files", asked(s, t), Some(EVERY))
}

fn status(s: &State, t: &TaskRef) -> Got<Status> {
    s.read_as(&t.host, "git.status", json!({ "id": t.id }), None)
}

fn content(s: &State, t: &TaskRef, path: &str) -> Got<Content> {
    s.read_as(&t.host, "git.readFile", json!({ "id": t.id, "path": path }), Some(EVERY))
}

/// The file that is read: the one that was opened, else the folder's own words.
fn at(s: &State, t: &TaskRef) -> Option<Place> {
    let opened = s.code.readers.get(t).and_then(|r| r.at.clone());
    opened.or_else(|| s.code.readme.clone().map(|path| Place { path, line: None }))
}

fn is_readme(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|name| README.contains(&name.to_lowercase().as_str()))
}

/// Follows what the host says of the files that are shown. True when what is shown is another.
pub fn follow(s: &mut State) -> bool {
    let Some(t) = shown(s) else { return false };
    let mut other = false;
    let state = status(s, &t).is().cloned();
    if let Got::Is(got) = listed(s, &t) {
        let same = |(of, had, marks): &(TaskRef, Rc<Listed>, Option<Rc<Status>>)| {
            *of == t && Rc::ptr_eq(had, &got) && marks.as_ref().map(Rc::as_ptr) == state.as_ref().map(Rc::as_ptr)
        };
        if !s.code.of.as_ref().is_some_and(same) {
            let folder = got.folder.as_deref();
            let mut files = Files::new(got.files.clone(), &got.ignored, folder);
            files.mark(state.as_ref().map_or(&[], |s| &s.files));
            files.truncated = got.truncated;
            s.code.readme = got.files.iter().find(|p| is_readme(p, folder.unwrap_or_default())).cloned();
            (s.code.files, s.code.of) = (Rc::new(files), Some((t.clone(), got, state)));
            other = true;
        }
    }
    let Some(place) = at(s, &t) else { return other };
    if let Got::Is(got) = content(s, &t, &place.path)
        && !s.code.shown.as_ref().is_some_and(|had| had.path == place.path && Rc::ptr_eq(&had.of, &got))
    {
        s.code.shown = Some(Rc::new(Shown::new(&place.path, got)));
        other = true;
    }
    other
}

fn reader<'a>(s: &'a mut State, t: &TaskRef) -> &'a mut Reader {
    s.code.readers.entry(t.clone()).or_default()
}

fn line_key(line: usize) -> String {
    format!("code/line/{line}")
}

/// Has the open task's file read from `line`, with whatever else `change` does to how it is.
pub fn read_at(s: &mut State, path: &str, line: Option<usize>, change: impl FnOnce(&mut Reader)) {
    let Some(t) = s.open.clone() else { return };
    s.code.listed = false;
    if line.is_some() {
        s.code.plain = Some((path.to_owned(), true));
    }
    // The folder's own words are what one comes back to.
    let from = at(s, &t);
    let had = reader(s, &t);
    had.at = from;
    had.go(Place { path: path.to_owned(), line });
    change(had);
}

/// Opens a file at a line, counted from 1.
pub fn open(s: &mut State, path: &str, line: Option<usize>, tx: &mut Tx) {
    read_at(s, path, line, |_| {});
    reveal(line, tx);
}

fn reveal(line: Option<usize>, tx: &mut Tx) {
    tx.blur();
    if let Some(line) = line {
        tx.scroll_into_view(line_key(line));
    }
}

/// Opens a file in the Code tab, from another one.
pub fn show(s: &mut State, path: &str, line: Option<usize>, tx: &mut Tx) {
    s.task.tab = Some(task::Tab::Code);
    open(s, path, line, tx);
}

pub fn toggle(s: &mut State, folder: &str) {
    if let Some(t) = s.open.clone() {
        reader(s, &t).toggle(folder);
    }
}

fn back(s: &mut State, tx: &mut Tx) {
    let Some(t) = s.open.clone() else { return };
    reader(s, &t).go_back();
    let line = at(s, &t).and_then(|p| p.line);
    reveal(line, tx);
}

/// Looks up where a name of the open file is defined and used.
fn look(s: &mut State, name: Option<&str>) {
    let Some(t) = s.open.clone() else { return };
    let from = at(s, &t);
    reader(s, &t).symbol = name.zip(from).map(|(name, from)| Looked { name: name.to_owned(), from: from.path });
}

/// Does what a key does here. False when it does nothing.
pub fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(t) = shown(s) else { return false };
    if k.mods.cmd || k.mods.logo {
        return false;
    }
    let had = reader(s, &t);
    match &k.key {
        Key::Left if k.mods.alt && !had.back.is_empty() => back(s, tx),
        Key::Text(said) if said == "t" && !k.mods.alt => {
            s.code.listed = true;
            tree::ask(tree::Of::Code, tx);
        }
        Key::Escape if had.symbol.is_some() || had.outline => (had.symbol, had.outline) = (None, false),
        _ => return false,
    }
    true
}

fn size(n: u64) -> String {
    let n = n as f64;
    match n {
        n if n < 1024.0 => format!("{n} B"),
        n if n < 1024.0 * 1024.0 => format!("{:.1} KB", n / 1024.0),
        n => format!("{:.1} MB", n / 1024.0 / 1024.0),
    }
}

/// `n` with a comma between its thousands.
fn thousands(n: usize) -> String {
    let said = n.to_string();
    let mut out = String::new();
    for (i, digit) in said.chars().enumerate() {
        if i > 0 && (said.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn note(what: &str) -> El {
    text(what.to_owned()).font(type_::SMALL).color(theme::muted()).w_full().wrap().px(16.0).py(12.0)
}

/// The open task's files, in `width` points.
pub fn tab(s: &State, t: &TaskRef, width: f32) -> El {
    let mine = s.code.of.as_ref().filter(|(of, ..)| of == t).map(|(_, had, _)| had.clone());
    let got = listed(s, t);
    let Some(list) = mine.or_else(|| got.is().cloned()) else {
        let said = got.refused().map_or_else(|| ui::spinner(18.0, theme::accent()), ui::error_text);
        return col().w_full().h_full().center().padding(24.0).child(said);
    };
    if !list.available {
        return col().w_full().h_full().child(note(&format!("No files to show: {}.", list.reason.as_deref().unwrap_or("not a git repository"))));
    }
    let none = Reader::default();
    let had = s.code.readers.get(t).unwrap_or(&none);
    let place = at(s, t);
    let both = width >= BOTH;
    let over = !both && (s.code.listed || place.is_none());
    let side = (both || over).then(|| {
        let on = s.prefs.ignored;
        let help = if on { "Hide ignored files" } else { "Show ignored files" };
        let eye = ui::icon_button("code/ignored", help, if on { &icons::EYE } else { &icons::EYE_OFF }, 26.0)
            .a11y_selected(on)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .on_press(|s: &mut State| s.prefer(|p| p.ignored = !p.ignored));
        let files =
            tree::view(tree::Of::Code, &s.code.files, &s.code.find, |f| had.open.contains(f), place.as_ref().map(|p| p.path.as_str()), Some(eye), "No files.");
        files.w(if both { tree::WIDTH } else { width })
    });
    let room = if both { width - tree::WIDTH - 1.0 } else { width };
    let main = (!over).then(|| {
        let folder = list.folder.as_deref().unwrap_or_default();
        let beside = match (&had.symbol, &place) {
            (Some(looked), _) => Some(symbol(s, t, looked, place.as_ref())),
            (None, Some(place)) if had.outline => Some(outline(s, place)),
            _ => None,
        };
        let read = if beside.is_some() { room - PANEL - 1.0 } else { room };
        let body = place.as_ref().map_or_else(
            || note("Pick a file in the tree, or press t to find one. Click a name in a file to see where it's defined and used."),
            |place| file(s, t, place, had.symbol.as_ref().map(|l| l.name.as_str()), read),
        );
        let beside = beside.map(|e| row().key("code/beside").h_full().child(el().w(1.0).h_full().fill(theme::line())).child(e.w(PANEL).h_full()));
        let split = row().key("code/split").w_full().grow(1.0).min_h(0.0).child(col().key("read").w(read).h_full().child(body)).children(beside);
        col().key("code/main").w(room).h_full().child(header(s, place.as_ref(), had, folder, both)).child(ui::line()).child(split)
    });
    let edge = both.then(|| el().key("edge").w(1.0).h_full().fill(theme::line()));
    row().key("code").w_full().h_full().children(side).children(edge).children(main)
}

fn header(s: &State, place: Option<&Place>, had: &Reader, folder: &str, both: bool) -> El {
    let files = (!both).then(|| ui::icon_button("code/tree", "Files", &icons::FOLDER_TREE, 26.0).on_press(|s: &mut State| s.code.listed = true));
    let nowhere = had.back.is_empty();
    let to = ui::icon_button("code/back", "Back (Alt+←)", &icons::ARROW_LEFT, 26.0)
        .disabled(nowhere)
        .opacity(if nowhere { 0.4 } else { 1.0 })
        .on_press(|s: &mut State, tx: &mut Tx| back(s, tx));
    let shape = row().key("code/head").w_full().h(38.0).items_center().gap(8.0).px(12.0).children(files).child(to);
    let Some(place) = place else {
        return shape.child(text("Pick a file").key("none").font(type_::SMALL).color(theme::faint()));
    };
    let facts = s.code.shown.as_ref().filter(|f| f.path == place.path).map(|f| {
        let lines = f.of.text.as_ref().map(|_| format!("{} lines · ", thousands(f.lines.len()))).unwrap_or_default();
        text(format!("{lines}{}", size(f.of.size))).key("facts").font(type_::FAINT).color(theme::faint())
    });
    let copied = place.path.clone();
    let on = had.outline && had.symbol.is_none();
    let outlined = ui::icon_button("code/outline", "Symbols in this file", &icons::LIST_TREE, 26.0)
        .a11y_selected(on)
        .fill(if on { theme::raised() } else { Color::TRANSPARENT })
        .on_press(move |s: &mut State| {
            if let Some(t) = s.open.clone() {
                let had = reader(s, &t);
                (had.outline, had.symbol) = (!on, None);
            }
        });
    shape
        .child(crumbs(&place.path, folder))
        .child(spacer().key("space"))
        .children(facts)
        .child(ui::icon_button("code/copy", "Copy the path", &icons::COPY, 26.0).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copied.clone())))
        .child(outlined)
}

/// The path of the open file, whose folders open in the tree.
fn crumbs(path: &str, folder: &str) -> El {
    let shown = path.strip_prefix(folder).unwrap_or(path);
    let from = path.len() - shown.len();
    let dirs = ancestors(shown).map(|dir| {
        let whole = path[..from + dir.len()].to_owned();
        let name = text(format!("{}/", base_name(dir))).font(type_::KEY).color(theme::muted());
        ui::tap(format!("code/crumb/{whole}"), whole.clone()).hover_brightness(1.4).child(name).on_press(move |s: &mut State| {
            let Some(t) = s.open.clone() else { return };
            let open = &mut reader(s, &t).open;
            open.extend(ancestors(&whole).map(str::to_owned));
            open.insert(whole.clone());
            s.code.listed = true;
        })
    });
    let name = text(base_name(path).to_owned()).key("name").font(type_::KEY).color(theme::fg()).shrink().truncate();
    row().key("code/path").label(path.to_owned()).items_center().shrink().min_w(0.0).children(dirs).child(name)
}

fn file(s: &State, t: &TaskRef, place: &Place, mark: Option<&str>, width: f32) -> El {
    let Some(f) = s.code.shown.as_ref().filter(|f| f.path == place.path) else {
        let got = content(s, t, &place.path);
        let said = got.refused().map_or_else(|| ui::spinner(18.0, theme::accent()), ui::error_text);
        return col().w_full().h_full().center().padding(24.0).child(said);
    };
    if f.of.binary {
        return note(&format!("A binary file ({}).", size(f.of.size)));
    }
    if f.of.too_large {
        return note(&format!("Too large to show here ({}).", size(f.of.size)));
    }
    let written = lang_for_path(&place.path) == Some("markdown");
    let plain = s.code.plain.as_ref().filter(|(of, _)| *of == place.path).map_or(place.line.is_some(), |(_, plain)| *plain);
    let drawn = written && !plain;
    let odd = f.of.not_utf8.then(|| text("Not UTF-8: shown with what couldn't be read replaced.").key("odd").font(type_::FAINT).color(theme::amber()));
    let ways = written.then(|| {
        let one = |name: &str, is: bool| {
            let (on, path) = (plain == is, place.path.clone());
            ui::tap(format!("code/as/{name}"), name.to_owned())
                .a11y_selected(on)
                .h(22.0)
                .px(8.0)
                .radius(5.0)
                .fill(if on { theme::raised() } else { Color::TRANSPARENT })
                .child(text(name.to_owned()).font(type_::SMALL).color(if on { theme::fg() } else { theme::muted() }))
                .on_press(move |s: &mut State| s.code.plain = Some((path.clone(), is)))
        };
        row().key("ways").gap(2.0).child(one("Preview", false)).child(one("Code", true))
    });
    let bar = (odd.is_some() || ways.is_some())
        .then(|| row().key("bar").w_full().items_center().px(12.0).py(6.0).gap(8.0).children(odd).child(spacer().key("space")).children(ways));
    let body = if drawn {
        let said = markdown::view(f.of.text.as_deref().unwrap_or_default(), (width - 40.0).min(860.0), false);
        ui::scroller("code/preview").grow(1.0).child(col().w_full().max_w(860.0).px(20.0).pt(4.0).pb(24.0).child(said))
    } else {
        lines(f, place.line, mark, width)
    };
    col().w_full().h_full().children(bar).child(body)
}

fn lines(f: &Rc<Shown>, at: Option<usize>, mark: Option<&str>, width: f32) -> El {
    let digits = f.lines.len().to_string().len();
    let one = rune::text::measure("0", &[], CODE, None).0;
    let gutter = (digits as f32 + 3.0) * one;
    let (of, mark) = (f.clone(), mark.map(str::to_owned));
    let colors = SyntaxTheme::from_kit(&ui::kit());
    let list =
        col().key("rows").w(width.max(gutter + PAD * 2.0 + (f.widest as f32 + 1.0) * one)).selection_group(true).growth(GrowthSpec::default()).virtual_rows(
            f.lines.len(),
            CODE.line_px(),
            |_: &State, i| line_key(i + 1).into(),
            move |_: &State, i| line(&of, i, at == Some(i + 1), mark.as_deref(), &colors, gutter),
        );
    // Another file begins at its top.
    col()
        .key(format!("code/lines/{}", f.path))
        .role("code")
        .label(f.path.clone())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_xy()
        .child(list)
}

fn line(f: &Rc<Shown>, i: usize, on: bool, mark: Option<&str>, colors: &SyntaxTheme, gutter: f32) -> El {
    let said = f.lines[i].as_str();
    let spans = {
        let mut session = f.colors.borrow_mut();
        session.flush_through(i + 1);
        session.line_spans(i, colors, 0).map(|(_, spans)| spans).unwrap_or_default()
    };
    let marks = mark.map(|name| symbols::occurrences(said, name).into_iter().map(|at| at..at + name.len()).collect::<Vec<_>>()).unwrap_or_default();
    let key = format!("code/text/{}", i + 1);
    let (of, me) = (f.clone(), key.clone());
    let words = text(if said.is_empty() { " ".to_owned() } else { said.to_owned() })
        .key(key)
        .font(CODE)
        .color(theme::code())
        .nowrap()
        .spans(spans)
        .text_highlights(marks.into_iter().map(|at| TextHighlight::new(at, theme::amber().alpha(0.2)).ring(theme::amber().alpha(0.4), 1.0)))
        .selectable(true)
        .on_background_press(move |_: &mut State, tx: &mut Tx| {
            let Some(p) = tx.press_point().filter(|_| tx.press_clicks() < 2) else { return };
            let of = of.clone();
            tx.text_offset_at(me.clone(), p.window_x, p.window_y, move |s: &mut State, at, _| {
                if let Some((name, _)) = at.and_then(|at| symbols::word_at(&of.lines[i], at)) {
                    look(s, Some(name));
                }
            });
        });
    let number = text((i + 1).to_string()).font(CODE).color(if on { theme::muted() } else { theme::faint() }).selectable(false);
    let number = ui::tap(format!("code/number/{}", i + 1), format!("Line {}", i + 1))
        .focusable(false)
        .w(gutter)
        .h(CODE.line_px())
        .justify_end()
        .pr(PAD)
        .fill(if on { theme::tint(theme::bg(), theme::accent(), 0.15) } else { theme::bg() })
        .sticky_left(0.0)
        .child(number)
        .on_press(move |s: &mut State| {
            let Some(t) = s.open.clone() else { return };
            let Some(path) = at(s, &t).map(|p| p.path) else { return };
            // Only a mark: nothing to go back from.
            s.code.plain = Some((path.clone(), true));
            reader(s, &t).at = Some(Place { path, line: Some(i + 1) });
        });
    row().w_full().h(CODE.line_px()).fill(if on { theme::accent().alpha(0.15) } else { Color::TRANSPARENT }).child(number).child(words)
}

/// What is beside a file: a title, a button that closes it, and `body`.
fn panel(label: &str, title: El, body: Vec<El>) -> El {
    let close = ui::icon_button("code/panel/close", "Close (Esc)", &icons::X, 24.0).on_press(|s: &mut State| {
        if let Some(t) = s.open.clone() {
            let had = reader(s, &t);
            (had.symbol, had.outline) = (None, false);
        }
    });
    let head = row().w_full().h(36.0).items_center().gap(8.0).pl(12.0).pr(8.0).child(title.w(0.0).grow(1.0).truncate()).child(close);
    col().key("code/panel").role("complementary").label(label).child(head).child(ui::line()).children(body)
}

fn symbol(s: &State, t: &TaskRef, looked: &Looked, place: Option<&Place>) -> El {
    let got: Got<Symbol> = s.read_as(&t.host, "git.symbol", json!({ "id": t.id, "name": looked.name, "path": looked.from }), None);
    let body = match &got {
        Got::Asking => vec![note("Searching…")],
        Got::Refused(why) => vec![col().w_full().padding(12.0).child(ui::error_text(why))],
        Got::Is(got) => {
            let part = |title: &str, definition: bool, none: &str| {
                let hits: Vec<&Hit> = got.hits.iter().filter(|h| h.definition == definition).collect();
                let mut files: Vec<(&str, Vec<&Hit>)> = Vec::new();
                for h in &hits {
                    match files.iter_mut().find(|(path, _)| *path == h.path) {
                        Some((_, list)) => list.push(h),
                        None => files.push((&h.path, vec![h])),
                    }
                }
                let head =
                    row().w_full().gap(6.0).px(12.0).pt(10.0).pb(4.0).child(text(title.to_owned()).role("heading").font(type_::HEADING).color(theme::muted()));
                let head = head.child(text(hits.len().to_string()).font(type_::HEADING).color(theme::faint()));
                let empty = files.is_empty().then(|| note(none));
                let files = files.into_iter().map(|(path, list)| {
                    let name = base_name(path);
                    let folder = path.strip_suffix(name).unwrap_or_default();
                    let head = row()
                        .w_full()
                        .gap(6.0)
                        .px(12.0)
                        .py(3.0)
                        .help(path.to_owned())
                        .child(text(name.to_owned()).font(type_::SMALL).color(theme::fg()))
                        .child(text(folder.to_owned()).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate());
                    col().key(path.to_owned()).w_full().child(head).children(list.into_iter().map(|h| hit(h, &looked.name, place)))
                });
                col().key(title.to_owned()).w_full().child(head).children(empty).children(files)
            };
            let cut = got.truncated.then(|| note("Only the first 1,000 lines are shown."));
            let how = "Found by searching for the name as a word, so a definition is a line that looks like one.";
            let all = ui::scroller("code/hits").grow(1.0).pb(12.0).child(part("Definitions", true, "No definition found."));
            vec![all.child(part("References", false, "No other uses.")).children(cut).child(note(how).color(theme::faint()))]
        }
    };
    panel("Symbol", text(looked.name.clone()).font(type_::TOOL_CODE).color(theme::fg()), body)
}

fn hit(h: &Hit, name: &str, place: Option<&Place>) -> El {
    let on = place.is_some_and(|p| p.path == h.path && p.line == Some(h.line));
    let said = h.text.trim_start();
    let mark = symbols::occurrences(said, name).first().map(|at| TextHighlight::new(*at..at + name.len(), theme::amber().alpha(0.2)));
    let (path, line) = (h.path.clone(), h.line);
    ui::tap(format!("code/hit/{path}/{line}"), format!("{path}:{line}"))
        .w_full()
        .h(20.0)
        .px(12.0)
        .gap(8.0)
        .fill(if on { theme::accent().alpha(0.2) } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(text(line.to_string()).font(type_::KEY).color(theme::faint()))
        .child(text(said.to_owned()).font(type_::KEY).color(theme::muted()).text_highlights(mark).w(0.0).grow(1.0).truncate())
        .on_press(move |s: &mut State, tx: &mut Tx| open(s, &path, Some(line), tx))
}

fn outline(s: &State, place: &Place) -> El {
    let all: &[Entry] = s.code.shown.as_ref().filter(|f| f.path == place.path).map_or(&[], |f| &f.outline);
    let q = s.code.filter.text.trim().to_lowercase();
    let mut steps: Vec<usize> = all.iter().map(|e| e.depth).collect();
    steps.sort_unstable();
    steps.dedup();
    let field = ui::input("code/filter", "Filter symbols", "Filter symbols", &s.code.filter)
        .min_h(28.0)
        .py(4.0)
        .single_line()
        .on_edit(|s: &mut State| &mut s.code.filter);
    let there: Vec<&Entry> = all.iter().filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q)).collect();
    let none = there.is_empty().then(|| note(if all.is_empty() { "No symbols found." } else { "None match." }));
    let lines = there.into_iter().map(|e| {
        let on = place.line == Some(e.line);
        let deep = if q.is_empty() { steps.iter().position(|d| *d == e.depth).unwrap_or(0) } else { 0 };
        let (path, line) = (place.path.clone(), e.line);
        ui::tap(format!("code/symbol/{line}"), e.name.clone())
            .w_full()
            .h(22.0)
            .pl(12.0 + deep as f32 * 12.0)
            .pr(12.0)
            .gap(8.0)
            .fill(if on { theme::accent().alpha(0.2) } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(text(e.name.clone()).font(type_::KEY).color(if on { theme::fg() } else { theme::muted() }).w(0.0).grow(1.0).truncate())
            .child(text(line.to_string()).font(type_::KEY).color(theme::faint()))
            .on_press(move |s: &mut State, tx: &mut Tx| open(s, &path, Some(line), tx))
    });
    let list = ui::scroller("code/symbols").grow(1.0).pb(12.0).children(none).children(lines);
    panel("Outline", text("Symbols in this file").font(type_::SMALL).color(theme::fg()), vec![col().w_full().padding(8.0).child(field), list])
}
