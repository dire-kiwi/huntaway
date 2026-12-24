//! What a task's branch changes, file by file, and comments on its lines for the agent
//! (apps/web/src/components/changes/Changes.tsx).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use huntaway_client::logic::badges::plural;
use huntaway_client::logic::comments::{self, Comment, Draft, Line, Lines, Review, Side};
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, edit_access, el, row, spacer, text};
use rune_kit::diff::{
    Annotation, DiffAction, DiffLook, DiffMode, DiffState, DiffView, FileDiff, FileStatus, FoldRow, LineKind, LineRange, LineRef, Side as Of,
};
use serde::Deserialize;
use serde_json::json;

use crate::action::{self, Action};
use crate::reads::Got;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::tree::{self, BOTH, Changed, Files, Find};
use crate::ui::{self, Kind, Look};
use crate::{dialogs, icons, task};

/// The diff that comments are on, among those of a task.
const BRANCH: &str = "branch";
/// A file of more changed lines than this is folded at first.
const FOLDED: usize = 1500;
const EVERY: Duration = Duration::from_secs(4);
/// How long something is said for.
const SAID: i64 = 4000;
const CUT: &str = "\n… [truncated";
pub const CODE: TextStyle = TextStyle::new(12.0, 400.0).lh(19.0).mono();

/// The answer of `git.taskDiff`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Answer {
    available: bool,
    reason: Option<String>,
    base: Option<String>,
    merge_base: Option<String>,
    commits: Option<String>,
    patch: Option<String>,
    untracked: Vec<String>,
    /// The branch, when the task has no worktree.
    branch: Option<String>,
}

impl Answer {
    /// Why there is nothing to show, when there isn't.
    pub fn none(&self) -> Option<String> {
        (!self.available).then(|| format!("No changes to show: {}.", self.reason.as_deref().unwrap_or("not a git repository")))
    }

    pub fn commit_count(&self) -> usize {
        self.commits.as_deref().unwrap_or_default().trim().lines().count()
    }

    fn files(&self) -> Vec<FileDiff> {
        let patch = self.patch.as_deref().unwrap_or_default();
        rune_kit::diff::parse(patch.split(CUT).next().unwrap_or(patch))
    }
}

/// Has `diff` show what `got` says, each file folded as it is in `had`, or because it is long.
pub fn fill(diff: &mut DiffState, got: &Answer, had: &HashMap<String, bool>) {
    let files = got.files();
    let folds: Vec<bool> = files.iter().map(|f| had.get(f.path()).copied().unwrap_or_else(|| f.additions() + f.deletions() > FOLDED)).collect();
    diff.set_files(files);
    for (i, _) in folds.iter().enumerate().filter(|(_, folded)| **folded) {
        diff.set_collapsed(i, true);
    }
}

/// Where a task's changes are read.
#[derive(Default)]
struct Place {
    at: Option<String>,
    /// The folders that are closed.
    closed: HashSet<String>,
}

#[derive(Default)]
pub struct Ui {
    /// What [`Self::diff`] is made of.
    of: Option<(TaskRef, Rc<Answer>)>,
    diff: DiffState,
    pub files: Rc<Files>,
    /// New files whose lines the diff hasn't.
    unread: HashSet<String>,
    pub find: Find,
    /// The tree is over the diff, where only one of them fits.
    listed: bool,
    places: HashMap<TaskRef, Place>,
    /// The drafts of the comments, as they are written in.
    notes: HashMap<String, TextEdit>,
    /// The comments are listed.
    pub reviewed: bool,
    sending: Action,
    /// Something to say for a moment, and until when.
    said: Option<(String, i64)>,
}

impl Ui {
    /// Another task is open.
    pub fn left(&mut self) {
        *self = Self { places: std::mem::take(&mut self.places), ..Self::default() };
    }
}

/// The open task, while its changes are shown.
fn shown(s: &State) -> Option<TaskRef> {
    let t = s.open.clone()?;
    let task = s.task(&t)?;
    (task::shown(s, task) == task::Tab::Changes).then_some(t)
}

fn answer(s: &State, t: &TaskRef) -> Got<Answer> {
    s.read_as(&t.host, "git.taskDiff", json!({ "id": t.id }), Some(EVERY))
}

fn changed(f: &FileDiff) -> Changed {
    let x = match f.status {
        FileStatus::Added => "A",
        FileStatus::Deleted => "D",
        FileStatus::Renamed => "R",
        _ => "M",
    };
    Changed { path: f.path().to_owned(), x: x.to_owned(), y: " ".to_owned() }
}

/// Follows what the host says of the changes that are shown. True when what is shown is another.
pub fn follow(s: &mut State, now: i64) -> bool {
    let mut other = s.changes.said.take_if(|(_, until)| *until <= now).is_some();
    let Some(t) = shown(s) else { return other };
    let mode = if s.prefs.split { DiffMode::Split } else { DiffMode::Unified };
    if s.changes.diff.mode() != mode {
        s.changes.diff.set_mode(mode);
        s.changes.diff.set_wrap(s.prefs.split);
        other = true;
    }
    let Got::Is(got) = answer(s, &t) else { return other };
    if s.changes.of.as_ref().is_some_and(|(of, had)| *of == t && Rc::ptr_eq(had, &got)) {
        return other;
    }
    let ui = &mut s.changes;
    let had: HashMap<String, bool> = ui.diff.files().iter().enumerate().map(|(i, f)| (f.path().to_owned(), ui.diff.collapsed(i))).collect();
    fill(&mut ui.diff, &got, &had);
    let files = ui.diff.files();
    let paths: HashSet<&str> = files.iter().map(FileDiff::path).collect();
    ui.unread = got.untracked.iter().filter(|p| !paths.contains(p.as_str())).cloned().collect();
    let mut unread: Vec<String> = ui.unread.iter().cloned().collect();
    unread.sort();
    let marks: Vec<Changed> = files.iter().map(changed).chain(unread.iter().map(|p| Changed { path: p.clone(), x: "A".into(), y: " ".into() })).collect();
    let mut all = Files::new(files.iter().map(|f| f.path().to_owned()).chain(unread).collect(), &[], None);
    all.mark(&marks);
    ui.files = Rc::new(all);
    ui.of = Some((t.clone(), got));
    only(s, &t);
    annotate(s, &t);
    true
}

/// Has the diff show the picked file, or all of them.
fn only(s: &mut State, t: &TaskRef) {
    let at = s.changes.places.get(t).and_then(|p| p.at.as_deref());
    let file = at.and_then(|at| s.changes.diff.files().iter().position(|f| f.path() == at));
    if s.changes.diff.only() != file {
        s.changes.diff.show_only(file);
    }
}

fn line_ref(at: comments::At) -> LineRef {
    LineRef::new(if at.side == Side::Old { Of::Old } else { Of::New }, at.line)
}

/// Shows the comments under their lines, one that is changed as its draft.
fn annotate(s: &mut State, t: &TaskRef) {
    let none = Review::default();
    let review = s.comments.get(t).unwrap_or(&none);
    let ui = &mut s.changes;
    ui.notes.retain(|id, _| review.draft(id).is_some());
    for d in &review.drafts {
        ui.notes.entry(d.id.clone()).or_insert_with(|| TextEdit::new(&d.note));
    }
    let changing: HashSet<&str> = review.drafts.iter().filter_map(|d| d.of.as_deref()).collect();
    let added = review.comments.iter().filter(|c| !changing.contains(c.id.as_str())).map(|c| (&c.on, &c.id));
    let all = added.chain(review.drafts.iter().map(|d| (&d.on, &d.id))).filter(|(on, _)| on.diff == BRANCH);
    let files = ui.diff.files();
    let there = all.filter_map(|(on, id)| Some(Annotation::new(files.iter().position(|f| f.path() == on.path)?, line_ref(on.at), id.as_str())));
    let there: Vec<Annotation> = there.collect();
    ui.diff.set_annotations(there);
}

/// Changes the comments of a task, and what the diff shows of them.
pub fn comment<T>(s: &mut State, t: &TaskRef, change: impl FnOnce(&mut Review) -> T) -> T {
    let review = s.comments.entry(t.clone()).or_default();
    let out = change(review);
    if review.is_empty() {
        s.comments.remove(t);
    }
    if s.open.as_ref() == Some(t) {
        annotate(s, t);
    }
    out
}

/// Shows one file, or all of them.
pub fn pick(s: &mut State, path: Option<&str>, tx: &mut Tx) {
    let Some(t) = s.open.clone() else { return };
    s.changes.listed = false;
    s.changes.places.entry(t.clone()).or_default().at = path.map(str::to_owned);
    only(s, &t);
    tx.blur();
}

pub fn toggle(s: &mut State, folder: &str) {
    let Some(t) = s.open.clone() else { return };
    let closed = &mut s.changes.places.entry(t).or_default().closed;
    if !closed.remove(folder) {
        closed.insert(folder.to_owned());
    }
}

fn step(s: &mut State, forward: bool, tx: &mut Tx) {
    let Some(t) = s.open.clone() else { return };
    let order = s.changes.files.order();
    let Some(last) = order.len().checked_sub(1) else { return };
    let at = s.changes.places.get(&t).and_then(|p| p.at.as_ref()).and_then(|at| order.iter().position(|p| p == at));
    let next = match (at, forward) {
        (None, true) => 0,
        (None, false) => last,
        (Some(i), true) => (i + 1).min(last),
        (Some(i), false) => i.saturating_sub(1),
    };
    pick(s, Some(&order[next]), tx);
}

fn say(s: &mut State, what: &str, tx: &mut Tx) {
    s.changes.said = Some((what.to_owned(), crate::now() + SAID));
    tx.wake_after(Duration::from_millis(SAID.unsigned_abs() + 10));
}

/// The picked lines of a file, as a comment has them.
pub fn lines(s: &State, range: LineRange) -> Option<Lines> {
    let (_, got) = s.changes.of.as_ref()?;
    let file = s.changes.diff.files().get(range.file)?;
    let headers: Vec<String> = file.hunks.iter().map(rune_kit::diff::Hunk::header).collect();
    let all: Vec<_> = file.hunks.iter().enumerate().flat_map(|(h, hunk)| hunk.lines.iter().map(move |l| (h, l))).collect();
    let of = |at: LineRef| all.iter().position(|(_, l)| l.number(at.side) == Some(at.line));
    let (from, to) = (of(range.start)?, of(range.end)?);
    let picked = all[from.min(to)..=from.max(to)].iter().map(|(h, l)| Line {
        sign: match l.kind {
            LineKind::Added => '+',
            LineKind::Removed => '-',
            LineKind::Context => ' ',
        },
        text: &l.text,
        old: l.old,
        new: l.new,
        no_newline: l.no_newline,
        hunk: (*h, &headers[*h]),
    });
    let source = match got.base.as_deref().filter(|base| !base.is_empty()) {
        Some(base) => format!("the branch's changes against {base}, uncommitted ones too"),
        None => "the branch's changes".to_owned(),
    };
    Lines::of(BRANCH, &source, file.path(), picked)
}

fn note_key(id: &str) -> String {
    format!("comment/{id}/note")
}

/// Begins a comment on `range`, with the caret in it.
fn begin(s: &mut State, range: LineRange, tx: &mut Tx) {
    let Some(t) = s.open.clone() else { return };
    let Some(on) = lines(s, range) else { return };
    let id = comment(s, &t, |r| r.open(on));
    s.changes.diff.set_selection(None);
    tx.focus_when_shown(note_key(&id), false);
}

/// Does what a key does here. False when it does nothing.
pub fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(t) = shown(s) else { return false };
    if k.is_command('c') {
        return s.changes.diff.handle_key(k, tx) != DiffAction::Ignored;
    }
    if k.mods.cmd || k.mods.alt || k.mods.logo {
        return false;
    }
    let picked = s.changes.places.get(&t).is_some_and(|p| p.at.is_some());
    match &k.key {
        Key::Text(said) => match said.as_str() {
            "t" => {
                s.changes.listed = true;
                tree::ask(tree::Of::Changes, tx);
            }
            "j" => step(s, true, tx),
            "k" => step(s, false, tx),
            "|" => s.prefer(|p| p.split = !p.split),
            "n" => match s.changes.diff.selection() {
                Some(range) => begin(s, range, tx),
                None => say(s, "Pick lines by their numbers first (drag or shift-click for more), or use the + beside a line", tx),
            },
            _ => return route(s, k, tx),
        },
        Key::Escape if s.changes.diff.selection().is_some() => s.changes.diff.set_selection(None),
        Key::Escape if picked => pick(s, None, tx),
        _ => return route(s, k, tx),
    }
    true
}

/// The keys the diff has of its own: the arrows, and Enter to comment on the line they are at.
fn route(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
    match s.changes.diff.handle_key(k, tx) {
        DiffAction::Ignored => return false,
        DiffAction::Comment(range) => begin(s, range, tx),
        _ => {}
    }
    true
}

fn note(what: &str) -> El {
    text(what.to_owned()).font(type_::SMALL).color(theme::muted()).w_full().wrap().px(16.0).py(12.0)
}

/// The open task's changes, in `width` points.
pub fn tab(s: &State, t: &TaskRef, task: &Task, width: f32) -> El {
    let got = answer(s, t);
    let had = s.changes.of.as_ref().filter(|(of, _)| of == t).map(|(_, had)| had);
    let Some(got) = had.or_else(|| got.is()) else {
        let said = got.refused().map_or_else(|| ui::spinner(18.0, theme::accent()), ui::error_text);
        return col().w_full().h_full().center().padding(24.0).child(said);
    };
    if let Some(none) = got.none() {
        return col().w_full().h_full().child(note(&none));
    }
    let both = width >= BOTH;
    let at = s.changes.places.get(t).and_then(|p| p.at.as_deref()).filter(|at| s.changes.files.paths().iter().any(|p| p == at));
    let side = (both || s.changes.listed).then(|| listed(s, t, got, at).w(if both { tree::WIDTH } else { width }));
    let main = (both || !s.changes.listed).then(|| {
        let room = if both { width - tree::WIDTH - 1.0 } else { width };
        col().key("changes/main").w(room).h_full().child(header(s, got, at, both)).child(ui::line()).child(body(s, got, at))
    });
    let edge = both.then(|| el().key("edge").w(1.0).h_full().fill(theme::line()));
    let split = row().key("changes/split").w_full().grow(1.0).min_h(0.0).children(side).children(edge).children(main);
    let said = s
        .changes
        .said
        .as_ref()
        .map(|(what, _)| text(what.clone()).key("changes/said").role("status").font(type_::SMALL).color(theme::amber()).w_full().wrap().px(12.0).py(6.0));
    col().key("changes").w_full().h_full().child(split).children(bar(s, t, task)).children(said)
}

fn listed(s: &State, t: &TaskRef, got: &Answer, at: Option<&str>) -> El {
    let cut = got.patch.as_deref().is_some_and(|p| p.contains(CUT));
    let cut = cut.then(|| note("The diff is too big to read whole: the files after its first 2 MB aren't listed.").key("cut"));
    let closed = s.changes.places.get(t).map(|p| &p.closed);
    let open = |folder: &str| closed.is_none_or(|closed| !closed.contains(folder));
    let files = tree::view(tree::Of::Changes, &s.changes.files, &s.changes.find, open, at, None, "No changes yet.");
    col().key("changes/side").h_full().children(cut).child(col().key("list").w_full().grow(1.0).min_h(0.0).child(files))
}

/// Unified or split, for what shows a diff.
pub fn layout(s: &State) -> El {
    let one = |name: &str, split: bool| {
        let on = s.prefs.split == split;
        ui::tap(format!("layout/{name}"), name.to_owned())
            .a11y_selected(on)
            .h(20.0)
            .px(6.0)
            .radius(4.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .help("Unified or split diffs (|)")
            .child(text(name.to_owned()).font(type_::KEY).color(if on { theme::fg() } else { theme::faint() }))
            .on_press(move |s: &mut State| s.prefer(|p| p.split = split))
    };
    row().key("layout").items_center().gap(2.0).child(one("unified", false)).child(one("split", true))
}

fn header(s: &State, got: &Answer, at: Option<&str>, both: bool) -> El {
    let files = (!both).then(|| ui::icon_button("changes/tree", "Files", &icons::FOLDER_TREE, 26.0).on_press(|s: &mut State| s.changes.listed = true));
    let shape = row().key("changes/head").w_full().h(38.0).items_center().gap(8.0).px(12.0).children(files);
    let shape = match at {
        None => {
            let mut said = format!("{} changed", plural(s.changes.files.paths().len(), "file"));
            if let Some(base) = got.base.as_deref().filter(|b| !b.is_empty()) {
                said += &format!(" against {base}");
            }
            let (added, removed) = s.changes.diff.files().iter().fold((0, 0), |(a, r), f| (a + f.additions(), r + f.deletions()));
            let count = (added + removed > 0).then(|| crate::patch::counts(added, removed));
            shape.child(text(said).key("count").font(type_::SMALL).color(theme::muted()).shrink().truncate()).children(count)
        }
        Some(path) => {
            let file = s.changes.diff.files().iter().find(|f| f.path() == path);
            let (copied, open) = (path.to_owned(), path.to_owned());
            let line = file.and_then(first_change);
            let back = ui::tap("changes/all", "All changes")
                .help("All the changes (Esc)")
                .hover_brightness(1.4)
                .child(text("All changes").font(type_::SMALL).color(theme::muted()))
                .on_press(|s: &mut State, tx: &mut Tx| pick(s, None, tx));
            let code = file.is_none_or(|f| f.new_path.is_some()).then(|| {
                ui::icon_button("changes/code", "Open in the Code tab", &icons::FILE_CODE, 26.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| crate::code::show(s, &open, line, tx))
            });
            shape
                .child(back)
                .child(text("/").font(type_::SMALL).color(theme::faint()))
                .child(text(path.to_owned()).key("path").font(type_::KEY).color(theme::fg()).shrink().truncate().selectable(true).help(path.to_owned()))
                .children(file.map(|f| crate::patch::counts(f.additions(), f.deletions())))
                .child(ui::icon_button("changes/copy", "Copy the path", &icons::COPY, 26.0).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copied.clone())))
                .children(code)
        }
    };
    shape.child(spacer().key("space")).child(layout(s))
}

/// The line of the new file that its first change is at.
fn first_change(f: &FileDiff) -> Option<usize> {
    let hunk = f.hunks.first()?;
    let from = hunk.lines.iter().position(|l| l.kind != LineKind::Context).unwrap_or(0);
    let line = hunk.lines[from..].iter().find_map(|l| l.new).unwrap_or(hunk.new_start.max(1));
    Some(line as usize)
}

/// What the branch is compared with, and its commits.
pub fn branch(got: &Answer, at: &str) -> Option<El> {
    let from = got.merge_base.as_deref().filter(|sha| !sha.is_empty()).map(|sha| {
        let sha: String = sha.chars().take(8).collect();
        let on = got.base.as_deref().unwrap_or("its base");
        let rest = match got.branch.as_deref().filter(|b| !b.is_empty()) {
            Some(branch) => format!(": the commits on {branch} (the task has no worktree)"),
            None => ", with uncommitted changes".to_owned(),
        };
        text(format!("From {sha} on {on}{rest}")).key("from").font(type_::FAINT).color(theme::faint()).w_full().wrap()
    });
    let commits = got.commits.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(|c| {
        let said = text(c.to_owned()).font(type_::KEY).color(theme::muted()).w_full().wrap().selectable(true);
        ui::scroller(format!("changes/commits/{at}")).max_h(90.0).child(said)
    });
    let cut = got.patch.as_deref().is_some_and(|p| p.contains(CUT));
    let cut = cut.then(|| text("The diff is too big to show all of it.").key("cut").font(type_::FAINT).color(theme::amber()));
    let all: Vec<El> = [from, commits, cut].into_iter().flatten().collect();
    (!all.is_empty()).then(|| col().key("changes/branch").w_full().gap(4.0).px(12.0).py(8.0).children(all).border_sides([0.0, 0.0, 1.0, 0.0], theme::line()))
}

/// The colours of a diff: the board's.
pub fn look() -> DiffLook {
    let k = ui::kit();
    let (green, red) = (theme::green(), theme::red());
    let on = |ink: Color, alpha: f32| theme::tint(theme::bg(), ink, alpha);
    DiffLook::from_kit(&k)
        .bg(theme::bg())
        .text(theme::code())
        .muted(theme::muted())
        .faint(theme::faint())
        .border(theme::line())
        .header(theme::panel2())
        .hover(theme::hover())
        .added(on(green, 0.09), on(green, 0.14), on(green, 0.26))
        .removed(on(red, 0.09), on(red, 0.14), on(red, 0.26))
        .gap(theme::panel())
        .separator(theme::panel())
        .empty(theme::panel())
        .selected(on(theme::accent(), 0.25), on(theme::accent(), 0.4))
        .accent(theme::accent_strong(), Color::WHITE)
        .code_font(CODE)
}

fn body(s: &State, got: &Answer, at: Option<&str>) -> El {
    if let Some(path) = at.filter(|at| s.changes.unread.contains(*at)) {
        let open = path.to_owned();
        let said = note("A new file. Its contents aren't in the diff, which reads only the first 50 new files and its first 2 MB.");
        let button = ui::button("changes/unread", "Open it in the Code tab", Kind::Secondary, Look::default());
        let button = button.on_press(move |s: &mut State, tx: &mut Tx| crate::code::show(s, &open, None, tx));
        return col().key("changes/body").w_full().grow(1.0).items_start().child(said).child(row().px(16.0).child(button));
    }
    let head = at.is_none().then(|| branch(got, "open")).flatten();
    let shape = col().key("changes/body").w_full().grow(1.0).min_h(0.0).children(head);
    if s.changes.diff.files().is_empty() {
        return shape.child(note(if s.changes.files.paths().is_empty() { "No changes yet." } else { "Only new files, which the diff doesn't show." }));
    }
    let view = DiffView::new(|s: &State| &s.changes.diff, |s: &mut State| &mut s.changes.diff)
        .key("changes/diff")
        .fold_row(FoldRow::Summary)
        .look(look())
        .header_height(32.0)
        .scroll_bar(true)
        .header_actions(|s: &State, i| {
            let f = &s.changes.diff.files()[i];
            if f.new_path.is_none() {
                return row();
            }
            let (open, line) = (f.path().to_owned(), first_change(f));
            let button = ui::icon_button(format!("changes/code/{i}"), "Open in the Code tab", &icons::FILE_CODE, 24.0)
                .on_press(move |s: &mut State, tx: &mut Tx| crate::code::show(s, &open, line, tx));
            row().child(button)
        })
        .annotation(|s: &State, a: &Annotation| under(s, &a.id))
        .on_comment(begin)
        .build(s, &ui::kit());
    // The keyboard's place in the diff: its letters are the tab's.
    let held = col()
        .key("changes/held")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .focusable(true)
        .on_key(|s: &mut State, k: &KeyEvent, tx: &mut Tx| !matches!(k.key, Key::Text(_)) && route(s, k, tx));
    shape.child(held.child(view))
}

/// A comment under its line, or its draft.
fn under(s: &State, id: &str) -> El {
    let review = s.open.as_ref().and_then(|t| s.comments.get(t));
    let Some(review) = review else { return el() };
    let inner = match (review.draft(id), review.comments.iter().find(|c| c.id == id)) {
        (Some(d), _) => draft(s, d),
        (None, Some(c)) => added(c),
        (None, None) => return el(),
    };
    let shape = col().key(format!("comment/{id}")).w_full().max_w(720.0).padding(10.0).gap(6.0).radius(8.0).fill(theme::panel2());
    row().w_full().px(12.0).py(6.0).child(shape.border(1.0, theme::accent().alpha(0.4)).child(inner))
}

fn small(key: &str, title: &str, kind: Kind, disabled: bool) -> El {
    ui::button(key, title, kind, Look { disabled, ..Look::default() }).h(24.0).px(8.0)
}

fn head(said: String) -> El {
    row()
        .items_center()
        .gap(6.0)
        .w(0.0)
        .grow(1.0)
        .child(ui::icon(&icons::MESSAGE_SQUARE, 11.0, theme::accent()))
        .child(text(said).font(type_::FAINT).color(theme::muted()).shrink().truncate())
}

fn added(c: &Comment) -> El {
    let (edit, delete) = (c.id.clone(), c.id.clone());
    let change = small(&format!("comment/{edit}/edit"), "Edit", Kind::Ghost, false).on_press(move |s: &mut State, tx: &mut Tx| {
        let Some(t) = s.open.clone() else { return };
        if let Some(id) = comment(s, &t, |r| r.edit(&edit)) {
            tx.focus_when_shown(note_key(&id), false);
        }
    });
    let gone = small(&format!("comment/{delete}/delete"), "Delete", Kind::Ghost, false).on_press(move |s: &mut State| {
        if let Some(t) = s.open.clone() {
            comment(s, &t, |r| r.remove(std::slice::from_ref(&delete)));
        }
    });
    let said = head(format!("Comment for the agent on {}, not sent yet", c.on.range()));
    col()
        .w_full()
        .gap(4.0)
        .child(row().w_full().items_center().gap(4.0).child(said).child(change).child(gone))
        .child(text(c.note.clone()).font(type_::BODY).color(theme::fg()).w_full().wrap().selectable(true))
}

fn save(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(t) = s.open.clone() else { return };
    if comment(s, &t, |r| r.add(id)) {
        tx.blur();
    }
}

fn draft(s: &State, d: &Draft) -> El {
    let empty = TextEdit::default();
    let edit = s.changes.notes.get(&d.id).unwrap_or(&empty);
    let (at, changed, keys, cancel, go) = (d.id.clone(), d.id.clone(), d.id.clone(), d.id.clone(), d.id.clone());
    let new = d.of.is_none();
    let lead = if new { "Comment for the agent on" } else { "Change the comment on" };
    let drop = |s: &mut State, id: &str, tx: &mut Tx| {
        if let Some(t) = s.open.clone() {
            comment(s, &t, |r| r.drop_draft(id));
        }
        tx.blur();
    };
    let field = ui::input(note_key(&d.id), "Comment", "What should the agent know or change here?", edit)
        .min_h(58.0)
        .on_edit(edit_access(move |s: &mut State| s.changes.notes.entry(at.clone()).or_default()))
        .on_input_change(move |s: &mut State, _: &mut Tx| {
            let said = s.changes.notes.get(&changed).map(|e| e.text.clone()).unwrap_or_default();
            if let Some(r) = s.open.as_ref().and_then(|t| s.comments.get_mut(t)) {
                r.write(&changed, &said);
            }
        })
        .on_input_key(move |s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            match k.key {
                Key::Enter if !k.mods.shift => save(s, &keys, tx),
                Key::Escape => {
                    let bare = s
                        .open
                        .as_ref()
                        .and_then(|t| s.comments.get(t))
                        .and_then(|r| r.draft(&keys))
                        .is_some_and(|d| d.of.is_none() && d.note.trim().is_empty());
                    if bare { drop(s, &keys, tx) } else { tx.blur() }
                }
                _ => return false,
            }
            true
        });
    let hint = format!("Enter to {} · Shift+Enter for a new line · Esc to leave it", if new { "add" } else { "save" });
    let foot = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(text(hint).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate())
        .child(
            small(&format!("comment/{cancel}/cancel"), if new { "Discard" } else { "Cancel" }, Kind::Secondary, false)
                .on_press(move |s: &mut State, tx: &mut Tx| drop(s, &cancel, tx)),
        )
        .child(
            small(&format!("comment/{go}/save"), if new { "Add comment" } else { "Save" }, Kind::Primary, d.note.trim().is_empty())
                .on_press(move |s: &mut State, tx: &mut Tx| save(s, &go, tx)),
        );
    col().w_full().gap(6.0).child(row().w_full().child(head(format!("{lead} {}", d.on.range())))).child(field).child(foot)
}

/// Goes to where a comment is.
fn jump(s: &mut State, on: &Lines, tx: &mut Tx) {
    let file = s.changes.diff.files().iter().position(|f| f.path() == on.path);
    pick(s, file.map(|_| on.path.as_str()), tx);
    if let Some(file) = file {
        s.changes.diff.scroll_to_line(file, line_ref(on.at), tx);
    }
}

fn send(s: &mut State, t: &TaskRef) {
    let Some(all) = s.comments.get(t).map(|r| r.comments.clone()).filter(|all| !all.is_empty()) else { return };
    if s.changes.sending.busy() {
        return;
    }
    let (payload, to) = (json!({ "id": t.id, "text": comments::message(&all) }), t.clone());
    action::run(
        s,
        &t.host,
        "tasks.send",
        payload,
        |s| &mut s.changes.sending,
        move |s, answer, _| {
            if answer.is_some() {
                comment(s, &to, |r| r.sent(&all));
                s.changes.reviewed = false;
            }
        },
    );
}

/// The comments that weren't sent yet, under the diff.
fn bar(s: &State, t: &TaskRef, task: &Task) -> Option<El> {
    let review = s.comments.get(t)?;
    let open = s.changes.reviewed;
    let list = open.then(|| {
        let added = review.comments.iter().map(|c| (c.id.as_str(), &c.on, c.note.as_str(), review.drafts.iter().any(|d| d.of.as_ref() == Some(&c.id)), false));
        let drafts = review.unfinished().map(|d| (d.id.as_str(), &d.on, d.note.as_str(), true, true));
        let lines = added.chain(drafts).map(|(id, on, said, written, new)| {
            let words = match (written, said.trim().is_empty()) {
                (true, true) => "(being written)".to_owned(),
                (true, false) => format!("{said} (being written)"),
                (false, _) => said.to_owned(),
            };
            let (place, gone) = (on.clone(), id.to_owned());
            let go = ui::tap(format!("review/{id}"), format!("{}, {}: {words}", on.path, on.range()))
                .w(0.0)
                .grow(1.0)
                .h(26.0)
                .px(8.0)
                .gap(8.0)
                .radius(6.0)
                .hover(theme::hover())
                .child(text(format!("{}, {}", on.path, on.range())).font(type_::KEY).color(theme::muted()).shrink().truncate())
                .child(text(words).font(type_::SMALL).color(if written { theme::amber() } else { theme::fg() }).w(0.0).grow(1.0).truncate())
                .on_press(move |s: &mut State, tx: &mut Tx| jump(s, &place, tx));
            let delete = ui::icon_button(format!("review/{id}/delete"), "Delete the comment", &icons::X, 24.0).on_press(move |s: &mut State| {
                if let Some(t) = s.open.clone() {
                    comment(s, &t, |r| if new { r.drop_draft(&gone) } else { r.remove(std::slice::from_ref(&gone)) });
                }
            });
            row().key(format!("line/{id}")).w_full().items_center().child(go).child(delete)
        });
        ui::scroller("review/list").max_h(180.0).px(8.0).pt(6.0).children(lines)
    });
    let count = match review.comments.len() {
        0 => "No comments added yet".to_owned(),
        n => format!("{} for the agent", plural(n, "comment")),
    };
    let writing = Some(review.unfinished().count()).filter(|n| *n > 0).map(|n| format!(" · {n} being written")).unwrap_or_default();
    let said = format!("{count}{writing}");
    let fold = ui::tap("review/fold", said.clone())
        .a11y_selected(open)
        .gap(6.0)
        .hover_brightness(1.3)
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .child(ui::icon(&icons::MESSAGE_SQUARE, 12.0, theme::accent()))
        .child(text(said).font(type_::SMALL).color(theme::fg()))
        .on_press(|s: &mut State| s.changes.reviewed = !s.changes.reviewed);
    let queues = task.running && (!task.steerable || task.queued_message.is_some());
    let (to, of) = (t.clone(), t.clone());
    let discard =
        small("review/discard", "Discard", Kind::Secondary, false).on_press(move |s: &mut State| dialogs::begin(s, dialogs::Ask::Comments(of.clone())));
    let busy = s.changes.sending.busy();
    let look = Look { busy, disabled: review.comments.is_empty(), ..Look::default() };
    let go = ui::button("review/send", if queues { "Queue for the agent" } else { "Send to the agent" }, Kind::Primary, look)
        .h(24.0)
        .px(8.0)
        .help(if queues { "Queued: the agent gets them when it finishes" } else { "Sends them to the agent as one message" })
        .on_press(move |s: &mut State| send(s, &to));
    let hint = text("also in the thread's composer, to send with a message").font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate();
    let line = row().key("line").w_full().items_center().gap(8.0).px(12.0).py(7.0).child(fold).child(hint).child(discard).child(go);
    let failed = s
        .changes
        .sending
        .error
        .as_ref()
        .map(|why| row().key("failed").w_full().px(12.0).pb(6.0).child(ui::error_text(&format!("Couldn't send the comments: {why}"))));
    Some(col().key("review").w_full().fill(theme::panel()).border_sides([1.0, 0.0, 0.0, 0.0], theme::line()).children(list).child(line).children(failed))
}

/// Throws away the comments that weren't sent.
pub fn discard(s: &mut State, t: &TaskRef) {
    comment(s, t, |r| *r = Review::default());
    if matches!(s.over, Some(Over::Ask(_))) {
        s.over = None;
    }
}
