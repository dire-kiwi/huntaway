//! A folder's files beside what is read of them, with a field that finds one
//! (apps/web/src/components/code/FileTree.tsx).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use huntaway_client::logic::files::{self, Row, Tree, ancestors, base_name};
use rune::el::GrowthSpec;
use rune::tok::TextStyle;
use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, edit_access, row, text};
use serde::Deserialize;

use crate::state::State;
use crate::theme::{self, type_};
use crate::{icons, ui};

/// How wide the tree is beside a file, and from which width on both fit.
pub const WIDTH: f32 = 256.0;
pub const BOTH: f32 = 760.0;
/// How many files are found at most.
const MOST: usize = 100;
const LINE: f32 = 22.0;
const NAME: TextStyle = TextStyle::new(12.0, 400.0);

/// Whose files they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Changes,
    Code,
}

impl Of {
    fn key(self) -> &'static str {
        match self {
            Self::Changes => "changes",
            Self::Code => "code",
        }
    }

    /// The key of the field that finds a file.
    pub fn field(self) -> String {
        format!("{}/find", self.key())
    }

    fn find(self, s: &mut State) -> &mut Find {
        match self {
            Self::Changes => &mut s.changes.find,
            Self::Code => &mut s.code.find,
        }
    }

    fn open(self, s: &mut State, path: &str, tx: &mut Tx) {
        *self.find(s) = Find::default();
        match self {
            Self::Changes => crate::changes::pick(s, Some(path), tx),
            Self::Code => crate::code::open(s, path, None, tx),
        }
    }

    fn toggle(self, s: &mut State, folder: &str) {
        match self {
            Self::Changes => crate::changes::toggle(s, folder),
            Self::Code => crate::code::toggle(s, folder),
        }
    }
}

/// What is typed to find a file, and which of those that were found is lit.
#[derive(Default)]
pub struct Find {
    edit: TextEdit,
    lit: usize,
}

/// One of git's changed files, by the letters of `git status --porcelain`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Changed {
    pub path: String,
    pub x: String,
    pub y: String,
}

/// How a file changed: a letter, the word for it and a colour.
#[derive(Clone, Copy)]
struct Mark(&'static str, &'static str, fn() -> Color);

impl Changed {
    fn mark(&self) -> Mark {
        let has = |letter: &str| self.x == letter || self.y == letter;
        match () {
            () if self.x == "?" => Mark("U", "untracked", theme::green),
            () if self.x == "A" => Mark("A", "added", theme::green),
            () if has("U") => Mark("!", "conflicted", theme::red),
            () if has("D") => Mark("D", "deleted", theme::red),
            () if has("R") => Mark("R", "renamed", theme::sky),
            () => Mark("M", "modified", theme::amber),
        }
    }
}

/// The files, made of the host's answer once.
#[derive(Default)]
pub struct Files {
    paths: Vec<String>,
    tree: Tree,
    marks: HashMap<String, Mark>,
    /// The folders with something changed in them.
    changed: HashSet<String>,
    /// The part of the paths that isn't shown: the folder they are all in.
    root: String,
    ignored: HashSet<String>,
    pub truncated: bool,
}

impl Files {
    pub fn new(mut paths: Vec<String>, ignored: &[String], root: Option<&str>) -> Self {
        let tree = Tree::new(paths.iter().map(String::as_str), ignored, root);
        let ignored: HashSet<String> = ignored.iter().filter(|p| !p.ends_with('/')).cloned().collect();
        paths.extend(ignored.iter().cloned());
        Self { paths, tree, root: root.unwrap_or_default().to_owned(), ignored, ..Self::default() }
    }

    pub fn mark(&mut self, changed: &[Changed]) {
        self.marks = changed.iter().map(|c| (c.path.clone(), c.mark())).collect();
        self.changed = changed.iter().flat_map(|c| ancestors(&c.path)).map(str::to_owned).collect();
    }

    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// The files one after another, as an open tree has them.
    pub fn order(&self) -> Vec<String> {
        self.tree.rows(|_| true).into_iter().filter(|r| !r.folder).map(|r| r.path).collect()
    }
}

fn find_key(s: &mut State, of: Of, k: &KeyEvent, tx: &mut Tx) -> bool {
    let paths = match of {
        Of::Changes => s.changes.files.clone(),
        Of::Code => s.code.files.clone(),
    };
    let find = of.find(s);
    let found = files::find(paths.paths().iter().map(String::as_str), &find.edit.text, MOST);
    let lit = find.lit.min(found.len().saturating_sub(1));
    match k.key {
        Key::Down => find.lit = (lit + 1).min(found.len().saturating_sub(1)),
        Key::Up => find.lit = lit.saturating_sub(1),
        Key::Enter => {
            if let Some(path) = found.get(lit) {
                of.open(s, path, tx);
            }
            return true;
        }
        Key::Escape if !find.edit.text.is_empty() => {
            *find = Find::default();
            return true;
        }
        _ => return false,
    }
    let lit = find.lit;
    tx.scroll_into_view(format!("{}/found/{lit}", of.key()));
    true
}

/// Puts the caret where a file is found by its name.
pub fn ask(of: Of, tx: &mut Tx) {
    tx.focus_when_shown(of.field(), false);
}

/// The tree in `width` points; `at` is the file that is read, and `more` a button beside the field.
pub fn view(of: Of, files: &Rc<Files>, find: &Find, open: impl Fn(&str) -> bool, at: Option<&str>, more: Option<El>, empty: &str) -> El {
    let key = of.key();
    let field = ui::input(of.field(), "Go to file", "Go to file", &find.edit)
        .font(NAME)
        .w(0.0)
        .grow(1.0)
        .min_h(28.0)
        .py(4.0)
        .single_line()
        .on_edit(edit_access(move |s: &mut State| &mut of.find(s).edit))
        .on_input_change(move |s: &mut State, _: &mut Tx| of.find(s).lit = 0)
        .on_input_key(move |s: &mut State, k: &KeyEvent, tx: &mut Tx| find_key(s, of, k, tx));
    let hint = find.edit.text.is_empty().then(|| ui::tag("t", theme::faint(), theme::raised()).key("hint").help("Press t to find a file"));
    let head = row().key("head").w_full().items_center().gap(6.0).px(8.0).py(8.0).child(field).children(hint).children(more);
    let said = |what: &str| text(what.to_owned()).key("said").font(type_::SMALL).color(theme::faint()).w_full().wrap().px(12.0).py(6.0);
    let body = if find.edit.text.trim().is_empty() {
        let rows: Rc<[Row]> = files.tree.rows(open).into();
        let none = rows.is_empty().then(|| said(empty));
        let (keys, at, files) = (rows.clone(), at.map(str::to_owned), files.clone());
        let list = col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
            rows.len(),
            LINE,
            move |_: &State, i| format!("{}/{}", of.key(), keys[i].path).into(),
            move |_: &State, i| line(of, &rows[i], &files, at.as_deref() == Some(rows[i].path.as_str())),
        );
        col().w_full().children(none).child(list)
    } else {
        let found = files::find(files.paths.iter().map(String::as_str), &find.edit.text, MOST);
        let none = found.is_empty().then(|| said("No file matches."));
        let lit = find.lit.min(found.len().saturating_sub(1));
        col().w_full().children(none).children(found.into_iter().enumerate().map(|(i, path)| hit(of, i, path, files, i == lit)))
    };
    let cut = files.truncated.then(|| said("Only the first 50,000 files are listed."));
    let list = ui::scroller(format!("{key}/tree")).role("tree").label("Files").grow(1.0).pb(8.0).child(body).children(cut);
    col().key(format!("{key}/files")).w_full().h_full().child(head).child(list)
}

fn hit(of: Of, i: usize, path: &str, files: &Files, lit: bool) -> El {
    let (name, to) = (base_name(path), path.to_owned());
    let folder = path.strip_prefix(files.root.as_str()).unwrap_or(path);
    let folder = folder.strip_suffix(name).unwrap_or(folder);
    let faded = if files.ignored.contains(path) { 0.6 } else { 1.0 };
    ui::tap(format!("{}/found/{i}", of.key()), path.to_owned())
        .role("option")
        .w_full()
        .h(LINE + 2.0)
        .px(12.0)
        .gap(8.0)
        .fill(if lit { theme::hover() } else { Color::TRANSPARENT })
        .child(text(name.to_owned()).font(NAME).color(theme::fg()).opacity(faded).shrink().truncate())
        .child(text(folder.to_owned()).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate())
        .on_hover(move |s: &mut State| of.find(s).lit = i)
        .on_press(move |s: &mut State, tx: &mut Tx| of.open(s, &to, tx))
}

fn line(of: Of, r: &Row, files: &Files, on: bool) -> El {
    let mark = files.marks.get(&r.path).filter(|_| !r.folder);
    let dot = r.folder && files.changed.contains(&r.path);
    let ink = match mark {
        Some(Mark(_, _, ink)) => ink(),
        None if on => theme::fg(),
        None => theme::muted(),
    };
    let help = match mark {
        _ if r.ignored => format!("{} (ignored by git)", r.path),
        Some(Mark(_, what, _)) => format!("{} ({what})", r.path),
        None if dot => format!("{} (has changes)", r.path),
        None => r.path.clone(),
    };
    let glyph = match (r.folder, r.open) {
        (false, _) => ui::icon(&icons::FILE_TEXT, 12.0, theme::faint()),
        (true, true) => ui::icon(&icons::CHEVRON_DOWN, 13.0, theme::faint()),
        (true, false) => ui::icon(&icons::CHEVRON_RIGHT, 13.0, theme::faint()),
    };
    let (to, folder) = (r.path.clone(), r.folder);
    let shape = ui::tap(format!("{}/{}", of.key(), r.path), help.clone())
        .role("treeitem")
        .a11y_selected(on)
        .w_full()
        .h(LINE)
        .pl(8.0 + r.depth as f32 * 12.0)
        .pr(8.0)
        .gap(5.0)
        .help(help)
        .fill(if on { theme::accent().alpha(0.2) } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .child(glyph)
        .child(text(r.name.clone()).font(NAME).color(ink).opacity(if r.ignored { 0.6 } else { 1.0 }).w(0.0).grow(1.0).truncate())
        .children(mark.map(|Mark(letter, ..)| text(*letter).font(type_::FAINT).color(ink)))
        .children(dot.then(|| ui::dot(5.0, theme::amber())));
    let shape = if folder { shape.expanded(r.open) } else { shape };
    shape.on_press(move |s: &mut State, tx: &mut Tx| if folder { of.toggle(s, &to) } else { of.open(s, &to, tx) })
}
