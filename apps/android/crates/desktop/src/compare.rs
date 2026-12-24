//! The tasks that were made from one prompt, beside each other, to pick one of (apps/web/src/components/changes/Compare.tsx).

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::logic::badges::{harness_labels, plural, resolution_label};
use huntaway_client::logic::board::status_label;
use huntaway_client::logic::kanban::duration;
use huntaway_client::logic::shortcuts::{self, Shortcut};
use huntaway_client::model::{Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, Key, KeyEvent, Tx, col, el, row, spacer, text};
use rune_kit::diff::{DiffMode, DiffState, DiffView, FileDiff, FoldRow};
use serde::Deserialize;
use serde_json::json;

use crate::action::{self, Action};
use crate::changes::{self, Answer};
use crate::reads::Got;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{badges, board, icons, patch, review};

/// How narrow a column is at the least.
const COLUMN: f32 = 420.0;
/// Up to how many files the table of them is open at first.
const FEW: usize = 12;

/// One of the answer of `tasks.fanout`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Facts {
    id: String,
    run_secs: f64,
    runs: usize,
    working: bool,
    uncommitted: Vec<String>,
    uncommitted_count: usize,
    uncommitted_error: Option<String>,
    stray_commits: usize,
    branch: Option<String>,
    pushed: Option<String>,
}

/// What became of one of the others, in the answer of `tasks.pickFanout`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Outcome {
    id: String,
    key: String,
    stopped: bool,
    completed: bool,
    worktree: String,
    branch: String,
    pushed_branch: String,
    pr: String,
    notes: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Picked {
    results: Vec<Outcome>,
}

/// The one that is being picked, and what happens to the others.
#[derive(Default)]
struct Picking {
    task: String,
    discard: bool,
    branches: bool,
    prs: bool,
    action: Action,
    /// What was done, when some of it has to be said.
    done: Option<Vec<Outcome>>,
}

#[derive(Default)]
pub struct Ui {
    diffs: HashMap<TaskRef, (Rc<Answer>, DiffState)>,
    none: DiffState,
    /// When each answer about them came, for the clocks of those at work.
    facts: Option<(Rc<Vec<Facts>>, i64)>,
    /// The one that is shown, one at a time.
    shown: Option<String>,
    /// The table of files was opened or closed by hand.
    files: Option<bool>,
    picking: Option<Picking>,
}

pub fn open(s: &mut State, t: TaskRef) {
    (s.over, s.kanban.sub) = (Some(Over::Compare(t)), None);
    s.compare = Ui::default();
}

/// The tasks made from the prompt of `t`, itself among them.
fn siblings(s: &State, t: &TaskRef) -> Vec<Arc<Task>> {
    s.task(t).map(|task| s.relations().fanout(task).to_vec()).unwrap_or_default()
}

/// How many tasks there are to compare with `task`, when there are some.
pub fn count(s: &State, task: &Task) -> Option<usize> {
    Some(s.relations().fanout(task).len()).filter(|n| *n > 1)
}

fn diff(s: &State, t: &TaskRef) -> Got<Answer> {
    s.read_as(&t.host, "git.taskDiff", json!({ "id": t.id }), None)
}

fn facts(s: &State, t: &TaskRef) -> Got<Vec<Facts>> {
    s.read_as(&t.host, "tasks.fanout", json!({ "id": t.id }), None)
}

fn compared(s: &State) -> Option<TaskRef> {
    if let Some(Over::Compare(t)) = &s.over { Some(t.clone()) } else { None }
}

/// Follows what the hosts say of the tasks that are compared. True when what is shown is another.
pub fn follow(s: &mut State, now: i64) -> bool {
    let Some(t) = compared(s) else {
        // The diffs of a prompt can be large, and may have changed when they are next looked at.
        if !s.compare.diffs.is_empty() {
            s.compare = Ui::default();
        }
        return false;
    };
    let mut other = false;
    if let Got::Is(got) = facts(s, &t)
        && !s.compare.facts.as_ref().is_some_and(|(had, _)| Rc::ptr_eq(had, &got))
    {
        s.compare.facts = Some((got, now));
        other = true;
    }
    let mode = if s.prefs.split && s.prefs.alone { DiffMode::Split } else { DiffMode::Unified };
    for task in siblings(s, &t) {
        let t = TaskRef::of(&task);
        let Got::Is(got) = diff(s, &t) else { continue };
        let had = s.compare.diffs.get(&t);
        if !had.is_some_and(|(had, _)| Rc::ptr_eq(had, &got)) {
            let mut diff = DiffState::default();
            changes::fill(&mut diff, &got, &HashMap::new());
            s.compare.diffs.insert(t.clone(), (got, diff));
            other = true;
        }
        if let Some((_, diff)) = s.compare.diffs.get_mut(&t).filter(|(_, d)| d.mode() != mode) {
            diff.set_mode(mode);
            diff.set_wrap(mode == DiffMode::Split);
            other = true;
        }
    }
    other
}

fn close(s: &mut State, tx: &mut Tx) {
    s.close_over(tx);
}

fn step(s: &mut State, by: isize) {
    let Some(t) = compared(s) else { return };
    let all = siblings(s, &t);
    let at = one(s, &t, &all).and_then(|one| all.iter().position(|x| x.id == one.id)).unwrap_or(0);
    let next = (at as isize + by).rem_euclid(all.len().max(1) as isize) as usize;
    s.compare.shown = all.get(next).map(|t| t.id.clone());
}

/// The one that is shown, one at a time.
fn one(s: &State, t: &TaskRef, all: &[Arc<Task>]) -> Option<Arc<Task>> {
    let id = s.compare.shown.as_ref().unwrap_or(&t.id);
    all.iter().find(|x| x.id == *id).or(all.first()).cloned()
}

/// Does what a key does while tasks are compared. False when it does nothing.
pub fn on_key(s: &mut State, k: &KeyEvent) -> bool {
    let Some(t) = compared(s).filter(|_| s.prefs.alone && s.compare.picking.is_none()) else { return false };
    if k.mods.cmd || k.mods.alt || k.mods.logo {
        return false;
    }
    match &k.key {
        Key::Right => step(s, 1),
        Key::Left => step(s, -1),
        Key::Text(said) if shortcuts::is(&s.prefs.keys, Shortcut::CompareNext, said) => step(s, 1),
        Key::Text(said) if shortcuts::is(&s.prefs.keys, Shortcut::ComparePrevious, said) => step(s, -1),
        Key::Text(said) if said == "|" => s.prefer(|p| p.split = !p.split),
        Key::Text(said) => {
            let nth = said.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            let Some(task) = nth.and_then(|n| siblings(s, &t).get(n).cloned()) else { return false };
            s.compare.shown = Some(task.id.clone());
        }
        _ => return false,
    }
    true
}

fn files<'a>(s: &'a State, t: &Task) -> &'a [FileDiff] {
    s.compare.diffs.get(&TaskRef::of(t)).map_or(&[], |(_, d)| d.files())
}

fn stat(files: &[FileDiff]) -> (usize, usize) {
    files.iter().fold((0, 0), |(a, r), f| (a + f.additions(), r + f.deletions()))
}

fn dropped(t: &Task) -> bool {
    t.status == Status::Done && t.resolution.as_deref() == Some("not_done")
}

fn status(t: &Task) -> &str {
    match t.resolution.as_deref().filter(|_| t.status == Status::Done) {
        Some(how) => resolution_label(how),
        None => status_label(t.status),
    }
}

fn small(what: impl Into<String>, ink: Color) -> El {
    text(what.into()).font(type_::SMALL).color(ink)
}

pub fn view(s: &State, t: &TaskRef, (width, height): (f32, f32)) -> Vec<El> {
    let all = siblings(s, t);
    let labels = harness_labels(&s.board, &all);
    let picking = s.compare.picking.as_ref().and_then(|p| Some((p, all.iter().find(|x| x.id == p.task)?)));
    let head = header(s, t, &all);
    let failed = facts(s, t).refused().map(|why| row().key("failed").w_full().px(16.0).py(8.0).child(ui::error_text(why)));
    let body = if all.len() < 2 {
        let said = "The other tasks made from this prompt aren't on the board any more.";
        col().key("alone").w_full().grow(1.0).center().child(small(said, theme::muted()))
    } else if s.prefs.alone {
        single(s, t, &all, &labels, width)
    } else {
        beside(s, &all, &labels, width)
    };
    let page = col()
        .key("compare")
        .role("dialog")
        .label("Compare")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .size(width, height)
        .fill(theme::bg())
        .child(head)
        .child(ui::line())
        .children(failed)
        .child(body);
    // One at a time: of two that are open, Rune may take the lower for the top one.
    let page = if picking.is_some() || s.popup.is_some() { page } else { page.modal_tx(true, close) };
    let ask = picking.map(|(p, task)| dialog(s, t, p, task, &all, &labels));
    std::iter::once(page).chain(ask).collect()
}

fn header(s: &State, t: &TaskRef, all: &[Arc<Task>]) -> El {
    let way = |name: &str, glyph, is: bool| {
        let on = s.prefs.alone == is;
        ui::tap(format!("compare/{name}"), name.to_owned())
            .a11y_selected(on)
            .h(24.0)
            .px(8.0)
            .gap(6.0)
            .radius(5.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .child(ui::icon(glyph, 13.0, if on { theme::fg() } else { theme::muted() }))
            .child(small(name, if on { theme::fg() } else { theme::muted() }))
            .on_press(move |s: &mut State| s.prefer(|p| p.alone = is))
    };
    let title = s.task(t).map(|t| format!("· {}", t.title)).unwrap_or_default();
    row()
        .key("compare/head")
        .w_full()
        .h(48.0)
        .items_center()
        .gap(8.0)
        .pl(16.0)
        .pr(12.0)
        .child(ui::icon(&icons::GIT_COMPARE_ARROWS, 15.0, theme::muted()))
        .child(
            text(format!("Compare {} from one prompt", plural(all.len(), "task")))
                .key("title")
                .role("heading")
                .font(TextStyle::new(13.5, 600.0))
                .color(theme::fg()),
        )
        .child(text(title).key("of").font(type_::BODY).color(theme::faint()).w(0.0).grow(1.0).truncate())
        .child(row().key("ways").gap(2.0).child(way("Side by side", &icons::COLUMNS_3, false)).child(way("One at a time", &icons::PANEL_TOP, true)))
        .children(s.prefs.alone.then(|| changes::layout(s)))
        .child(
            ui::icon_button("compare/again", "Load the diffs again", &icons::REFRESH_CW, 28.0)
                .on_press(|s: &mut State| s.reread(&["git.taskDiff", "tasks.fanout"])),
        )
        .child(ui::icon_button("compare/close", "Close (Esc)", &icons::X, 28.0).on_press(close))
}

fn beside(s: &State, all: &[Arc<Task>], labels: &[String], width: f32) -> El {
    let each = ((width - (all.len() - 1) as f32) / all.len() as f32).max(COLUMN);
    let columns = all.iter().zip(labels).enumerate().map(|(i, (task, label))| {
        let edge = (i > 0).then(|| el().w(1.0).h_full().fill(theme::line()));
        let inside = col().key("column").role("region").label(task.key.clone()).w(each).h_full();
        let inside = inside.child(col().key("said").w_full().padding(12.0).child(summary(s, task, label, all, each - 24.0))).child(ui::line());
        row().key(format!("compare/column/{}", task.id)).h_full().children(edge).child(inside.child(shows(s, task)))
    });
    let across = row().key("compare/columns").w_full().grow(1.0).min_h(0.0).scroll_x().children(columns);
    col().key("compare/beside").w_full().grow(1.0).min_h(0.0).children(overview(s, all, None)).child(across)
}

fn single(s: &State, t: &TaskRef, all: &[Arc<Task>], labels: &[String], width: f32) -> El {
    let shown = one(s, t, all);
    let on = |task: &Task| shown.as_ref().is_some_and(|x| x.id == task.id);
    let tabs = all.iter().zip(labels).enumerate().map(|(i, (task, label))| {
        let on = on(task);
        let id = task.id.clone();
        let nth = if i < 9 { format!(" ({})", i + 1) } else { String::new() };
        let count = (!files(s, task).is_empty()).then(|| stat(files(s, task))).map(|(a, r)| patch::counts(a, r));
        ui::tap(format!("compare/tab/{id}"), format!("{} · {label}{nth}", task.key))
            .role("tab")
            .a11y_selected(on)
            .h(30.0)
            .px(10.0)
            .gap(6.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .help(format!("{} · {label}{nth}", task.key))
            .child(ui::status_icon(task.status, 12.0))
            .child(text(task.key.clone()).font(type_::KEY).color(theme::faint()))
            .child(small(label.clone(), if on { theme::fg() } else { theme::muted() }))
            .children(task.running.then(|| ui::dot(6.0, theme::status(Status::InProgress))))
            .children(count)
            .on_press(move |s: &mut State| s.compare.shown = Some(id.clone()))
    });
    let tabs = row().key("compare/tabs").role("tablist").w_full().items_center().gap(4.0).px(12.0).py(6.0).flex_wrap().children(tabs);
    let tabs = tabs.child(spacer().key("space")).child(small("← → to switch", theme::faint()).key("hint"));
    let part = shown.as_ref().map(|task| {
        let label = all.iter().position(|x| x.id == task.id).and_then(|i| labels.get(i)).map_or("", String::as_str);
        let side = 340.0_f32.min(width * 0.4);
        let said = ui::scroller("compare/said").w(side).h_full().padding(16.0).child(summary(s, task, label, all, side - 32.0));
        let edge = el().key("edge").w(1.0).h_full().fill(theme::line());
        row()
            .key(format!("compare/one/{}", task.id))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(said)
            .child(edge)
            .child(col().key("diff").w(0.0).grow(1.0).h_full().child(shows(s, task)))
    });
    let table = overview(s, all, shown.as_ref().map(|t| t.id.as_str()));
    col().key("compare/single").w_full().grow(1.0).min_h(0.0).child(tabs).child(ui::line()).children(table).children(part)
}

/// The diff of one of them.
fn shows(s: &State, task: &Task) -> El {
    let t = TaskRef::of(task);
    let shape = col().key("shows").w_full().grow(1.0).min_h(0.0);
    let Some((got, state)) = s.compare.diffs.get(&t) else {
        let said = diff(s, &t).refused().map(ui::error_text);
        let said =
            said.unwrap_or_else(|| row().gap(8.0).items_center().child(ui::spinner(12.0, theme::muted())).child(small("Loading the diff…", theme::muted())));
        return shape.child(col().w_full().padding(16.0).child(said));
    };
    if let Some(none) = got.none() {
        return shape.child(small(none, theme::muted()).w_full().wrap().padding(16.0));
    }
    if state.files().is_empty() {
        return shape.children(changes::branch(got, &t.id)).child(small("No changes yet.", theme::muted()).padding(16.0));
    }
    let view = diff_view(t.clone()).key(format!("compare/diff/{}", t.id)).fold_row(FoldRow::Summary).look(changes::look()).header_height(32.0);
    let view = view.scroll_bar(true).build(s, &ui::kit());
    shape.children(changes::branch(got, &t.id)).child(col().key("held").w_full().grow(1.0).min_h(0.0).child(view))
}

fn diff_view(t: TaskRef) -> DiffView<State> {
    fn of<'a>(s: &'a State, t: &TaskRef) -> &'a DiffState {
        s.compare.diffs.get(t).map_or(&s.compare.none, |(_, d)| d)
    }
    fn of_mut<'a>(s: &'a mut State, t: &TaskRef) -> &'a mut DiffState {
        let Ui { diffs, none, .. } = &mut s.compare;
        diffs.get_mut(t).map_or(none, |(_, d)| d)
    }
    let mine = t.clone();
    DiffView::new(move |s: &State| of(s, &t), move |s: &mut State| of_mut(s, &mine))
}

fn summary(s: &State, task: &Arc<Task>, label: &str, all: &[Arc<Task>], width: f32) -> El {
    let mine = TaskRef::of(task);
    let facts = s.compare.facts.as_ref().and_then(|(all, at)| Some((all.iter().find(|f| f.id == task.id)?, *at)));
    let picked = !dropped(task) && all.iter().all(|x| x.id == task.id || dropped(x));
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::status_icon(task.status, 14.0))
        .child(text(task.key.clone()).font(type_::KEY).color(theme::faint()))
        .child(text(label.to_owned()).font(TextStyle::new(13.0, 500.0)).color(theme::fg()).shrink().truncate().help(label.to_owned()))
        .children(task.running.then(|| ui::dot(6.0, theme::status(Status::InProgress))))
        .children(picked.then(|| ui::tag("Picked", theme::green(), theme::green().alpha(0.12))));

    let fact = |name: &str, said: El| {
        row()
            .key(name.to_owned())
            .w_full()
            .gap(8.0)
            .items_start()
            .child(small(name, theme::faint()).w(92.0))
            .child(row().w(0.0).grow(1.0).gap(6.0).flex_wrap().child(said))
    };
    let said = |what: String| small(what, theme::fg());
    let time = facts.map_or_else(
        || said("…".into()),
        |(f, at)| {
            let secs = f.run_secs + if task.running { (s.now - at).max(0) as f64 / 1000.0 } else { 0.0 };
            let time = match secs {
                secs if secs >= 1.0 => duration((secs * 1000.0) as i64),
                secs if secs > 0.0 => "<1s".to_owned(),
                _ => "—".to_owned(),
            };
            let runs = if f.runs > 1 { format!(" · {}", plural(f.runs, "run")) } else { String::new() };
            said(format!("{time}{runs}")).help(format!("{}, all together", plural(f.runs, "run")))
        },
    );
    let changed = match s.compare.diffs.get(&mine) {
        None => said("…".into()),
        Some((got, _)) if got.none().is_some() => small("none to show", theme::faint()),
        Some((got, state)) => {
            let (added, removed) = stat(state.files());
            let commits = got.commit_count();
            let commits = (commits > 0).then(|| small(format!("· {}", plural(commits, "commit")), theme::muted()));
            row().gap(6.0).items_center().child(said(plural(state.files().len(), "file"))).child(patch::counts(added, removed)).children(commits)
        }
    };
    let left = facts
        .filter(|(f, _)| f.uncommitted_count > 0)
        .map(|(f, _)| fact("Uncommitted", small(plural(f.uncommitted_count, "file"), theme::amber()).help(f.uncommitted.join("\n"))));
    let pr = task.pr_url.as_ref().map(|url| {
        let number = url.rsplit('/').next().unwrap_or(url);
        let inside = vec![ui::icon(&icons::GIT_PULL_REQUEST, 12.0, theme::muted()), small(format!("#{number}"), theme::accent())];
        fact("Pull request", badges::link(format!("compare/pr/{}", task.id), format!("#{number}"), url, url.clone(), inside))
    });
    let facts = col()
        .key("facts")
        .w_full()
        .gap(4.0)
        .child(fact("Status", said(status(task).to_owned())))
        .child(fact("Cost", said(board::cost(task.cost_usd).unwrap_or_else(|| "—".into()))))
        .child(fact("Agent time", time))
        .child(fact("Changes", changed))
        .children(left)
        .children(pr);

    let verdict = review::verdict(s, &mine, &s.whole(task), width);
    let verdict = ui::scroller(format!("compare/review/{}", task.id)).max_h(if s.prefs.alone { f32::MAX } else { 160.0 }).gap(6.0).children(verdict);
    let verdict = col().key("review").w_full().gap(4.0).child(small("Review", theme::faint())).child(verdict);

    let goes = mine;
    let id = task.id.clone();
    let pick = (!dropped(task)).then(|| {
        ui::button(format!("compare/pick/{id}"), "Pick this one", Kind::Primary, Look::default())
            .h(26.0)
            .help(format!("Keep {}, and complete the others as Not done", task.key))
            .on_press(move |s: &mut State| {
                // What the others would lose is asked for anew.
                s.reread(&["tasks.fanout"]);
                ask(s, &id, None);
            })
    });
    let open =
        ui::button(format!("compare/open/{}", task.id), "Open", Kind::Ghost, Look::default()).h(26.0).on_press(move |s: &mut State| s.open_task(goes.clone()));
    let foot = row().key("foot").w_full().gap(8.0).child(open).children(pick);
    col().key("summary").w_full().gap(10.0).child(head).child(facts).child(verdict).child(foot)
}

/// Goes to a file in the diff of one of them.
fn go(s: &mut State, t: &TaskRef, path: &str, tx: &mut Tx) {
    s.compare.shown = Some(t.id.clone());
    if let Some((_, diff)) = s.compare.diffs.get_mut(t)
        && let Some(i) = diff.files().iter().position(|f| f.path() == path)
    {
        diff.scroll_to_file(i, tx);
    }
}

/// Which files each of them changed.
fn overview(s: &State, all: &[Arc<Task>], current: Option<&str>) -> Option<El> {
    let paths: BTreeSet<&str> = all.iter().flat_map(|t| files(s, t)).map(FileDiff::path).collect();
    if paths.is_empty() {
        return None;
    }
    let open = s.compare.files.unwrap_or(paths.len() <= FEW);
    let said = format!("{} changed between them", plural(paths.len(), "file"));
    let fold = ui::tap("compare/files", said.clone())
        .a11y_selected(open)
        .w_full()
        .h(32.0)
        .px(12.0)
        .gap(6.0)
        .hover(theme::hover())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .child(small(said, theme::muted()))
        .on_press(move |s: &mut State| s.compare.files = Some(!open));
    let table = open.then(|| {
        let cell = |inside: El| row().w(96.0).justify_end().child(inside);
        let line = || row().w_full().min_h(22.0).items_center().gap(8.0).px(12.0);
        let names = all.iter().map(|t| {
            let ink = if current == Some(t.id.as_str()) { theme::fg() } else { theme::faint() };
            cell(text(t.key.clone()).font(type_::KEY).color(ink)).key(format!("of/{}", t.id))
        });
        let head = line().key("names").child(small("File", theme::faint()).w(0.0).grow(1.0)).children(names);
        let lines = paths.iter().map(|path| {
            let cells = all.iter().map(|task| {
                let of = TaskRef::of(task);
                let Some(f) = files(s, task).iter().find(|f| f.path() == *path) else {
                    return cell(small("·", theme::faint())).key(format!("of/{}", of.id));
                };
                let (key, to) = (format!("compare/file/{}/{path}", of.id), (*path).to_owned());
                let go = ui::tap(key, format!("{}: go to its diff of {path}", task.key))
                    .help(format!("{}: go to its diff of {path}", task.key))
                    .hover_brightness(1.4)
                    .child(patch::counts(f.additions(), f.deletions()))
                    .on_press({
                        let of = of.clone();
                        move |s: &mut State, tx: &mut Tx| go(s, &of, &to, tx)
                    });
                cell(go).key(format!("of/{}", of.id))
            });
            line()
                .key(format!("path/{path}"))
                .child(text((*path).to_owned()).font(type_::KEY).color(theme::muted()).w(0.0).grow(1.0).truncate().help((*path).to_owned()))
                .children(cells)
        });
        ui::scroller("compare/table").max_h(200.0).pb(8.0).child(head).children(lines)
    });
    Some(col().key("compare/overview").w_full().fill(theme::panel()).child(fold).children(table).child(ui::line()))
}

/// Asks whether to pick a task, or says what picking it did.
pub fn ask(s: &mut State, task: &str, done: Option<Vec<Outcome>>) {
    s.compare.picking = Some(Picking { task: task.to_owned(), done, ..Picking::default() });
}

fn picks(s: &mut State) -> &mut Picking {
    s.compare.picking.get_or_insert_default()
}

fn pick(s: &mut State, t: &TaskRef) {
    let p = picks(s);
    if p.action.busy() {
        return;
    }
    let how = json!({ "delete_branches": p.branches, "close_prs": p.prs, "discard_uncommitted": p.discard });
    let (payload, of) = (json!({ "id": p.task, "pick": how }), p.task.clone());
    action::run(
        s,
        &t.host,
        "tasks.pickFanout",
        payload,
        |s| &mut picks(s).action,
        move |s, answer, _| {
            // One that was closed meanwhile, which the call's end has just made again.
            s.compare.picking.take_if(|p| p.task.is_empty());
            let Some(answer) = answer else { return };
            s.reread(&["tasks.fanout", "git.taskDiff"]);
            if s.compare.picking.as_ref().is_none_or(|p| p.task != of) {
                return;
            }
            let results = Picked::deserialize(answer).map(|p| p.results).unwrap_or_default();
            if results.iter().any(|o| !o.notes.is_empty()) {
                picks(s).done = Some(results);
            } else {
                s.compare.picking = None;
            }
        },
    );
}

fn shut(s: &mut State, _: &mut Tx) {
    s.compare.picking = None;
}

fn outcome(o: &Outcome) -> String {
    let first = match (o.completed, o.stopped) {
        (true, _) => "completed as Not done",
        (_, true) => "stopped",
        _ => "left as it was",
    };
    let more = [("worktree", &o.worktree), ("branch", &o.branch), ("pushed branch", &o.pushed_branch)];
    let more = more.into_iter().filter(|(_, how)| !how.is_empty() && *how != "none").map(|(what, how)| format!("{what} {how}"));
    let pr = match o.pr.as_str() {
        "" | "none" => None,
        "closed" => Some("pull request closed".to_owned()),
        _ => Some("pull request kept open".to_owned()),
    };
    std::iter::once(first.to_owned()).chain(more).chain(pr).collect::<Vec<_>>().join(" · ")
}

/// What picking comes to for one of the others.
fn notes(t: &Task, f: Option<&Facts>) -> Vec<(String, Color)> {
    let mut all = Vec::new();
    if t.running || f.is_some_and(|f| f.working) {
        all.push(("Its agent is at work: it's stopped.".to_owned(), theme::amber()));
    }
    if t.status == Status::Done {
        all.push((format!("Done already ({}): it stays so, and is cleaned up.", status(t)), theme::muted()));
    }
    if let Some(f) = f {
        if f.uncommitted_count > 0 {
            let names: Vec<&str> = f.uncommitted.iter().take(3).map(|l| l.get(3..).unwrap_or(l)).collect();
            let more = if f.uncommitted_count > 3 { "…" } else { "" };
            all.push((format!("{} in its worktree: {}{more}", plural(f.uncommitted_count, "uncommitted change"), names.join(", ")), theme::amber()));
        }
        if f.stray_commits > 0 {
            let what = plural(f.stray_commits, "commit");
            all.push((format!("{what} in its worktree on no branch (a detached HEAD): its worktree is kept, so they aren't lost."), theme::amber()));
        }
        if let Some(why) = &f.uncommitted_error {
            all.push((format!("Its worktree couldn't be checked: {why}"), theme::amber()));
        }
    }
    if t.worktree_path.is_none() {
        all.push(("It has no worktree.".to_owned(), theme::muted()));
    }
    all
}

/// Something that may be done to the others.
fn option(key: &str, label: &str, on: bool, said: String, flip: fn(&mut Picking)) -> El {
    let words =
        col().w(0.0).grow(1.0).gap(2.0).child(text(label.to_owned()).font(type_::NAV).color(theme::fg())).child(small(said, theme::faint()).w_full().wrap());
    ui::tap(format!("compare/{key}"), label.to_owned())
        .role("checkbox")
        .a11y_selected(on)
        .w_full()
        .items_start()
        .gap(8.0)
        .child(ui::check_mark(on))
        .child(words)
        .on_press(move |s: &mut State| flip(picks(s)))
}

fn dialog(s: &State, t: &TaskRef, p: &Picking, task: &Arc<Task>, all: &[Arc<Task>], labels: &[String]) -> El {
    let label = |t: &Task| all.iter().position(|x| x.id == t.id).and_then(|i| labels.get(i)).map_or("", String::as_str);
    let name = format!("{} ({})", task.key, label(task));
    if let Some(done) = &p.done {
        let lines = done.iter().map(|o| {
            let notes = o.notes.iter().map(|n| {
                let words = small(n.clone(), theme::amber()).w(0.0).grow(1.0).wrap();
                row().w_full().gap(6.0).items_start().child(ui::icon(&icons::TRIANGLE_ALERT, 12.0, theme::amber())).child(words)
            });
            let head = row()
                .w_full()
                .gap(8.0)
                .child(text(o.key.clone()).font(type_::KEY).color(theme::faint()))
                .child(small(outcome(o), theme::fg()).w(0.0).grow(1.0).wrap());
            col().key(format!("done/{}", o.id)).w_full().gap(4.0).child(head).children(notes)
        });
        let foot = row().w_full().justify_end().child(ui::button("compare/done", "Done", Kind::Primary, Look::default()).on_press(shut));
        return ui::dialog("compare/ask", &format!("Picked {name}"), 512.0, lines.collect(), foot, shut);
    }
    let others: Vec<&Arc<Task>> = all.iter().filter(|x| x.id != task.id).collect();
    let single = others.len() == 1;
    let lead = format!(
        "{} stays as it is. {} completed as Not done, and {} removed:",
        task.key,
        if single { "The other one is".to_owned() } else { format!("The other {} are", others.len()) },
        if single { "its worktree is" } else { "their worktrees are" }
    );
    let got = facts(s, t);
    let known = got.is().filter(|_| !s.reads.renews("tasks.fanout"));
    let of = |t: &Task| known.and_then(|all| all.iter().find(|f| f.id == t.id));
    let mut body = vec![ui::prose(lead)];
    match (&got, known) {
        (Got::Refused(why), _) => body.push(ui::error_text(&format!("Couldn't check their worktrees: {why}"))),
        (_, None) => {
            let words = small("Checking their worktrees…", theme::muted());
            body.push(row().key("checking").gap(8.0).items_center().child(ui::spinner(13.0, theme::muted())).child(words));
        }
        _ => {
            let lines = others.iter().map(|x| {
                let head = row()
                    .w_full()
                    .gap(6.0)
                    .items_center()
                    .child(ui::status_icon(x.status, 13.0))
                    .child(text(x.key.clone()).font(type_::KEY).color(theme::faint()))
                    .child(small(label(x), theme::fg()).shrink().truncate());
                let notes = notes(x, of(x)).into_iter().map(|(said, ink)| small(said, ink).w_full().wrap().pl(19.0));
                col().key(format!("other/{}", x.id)).w_full().gap(3.0).child(head).children(notes)
            });
            body.push(col().key("others").w_full().gap(8.0).children(lines));
            body.push(options(p, &others, of));
        }
    }
    body.extend(p.action.error.as_deref().map(|why| ui::error_text(why).key("error")));
    let to = t.clone();
    let look = Look { busy: p.action.busy(), disabled: known.is_none(), ..Look::default() };
    let foot = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("compare/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(shut))
        .child(ui::button("compare/go", &format!("Pick {}", task.key), Kind::Primary, look).on_press(move |s: &mut State| pick(s, &to)));
    ui::dialog("compare/ask", &format!("Pick {name}?"), 512.0, body, foot, shut)
}

fn options<'a>(p: &Picking, others: &[&'a Arc<Task>], of: impl Fn(&Task) -> Option<&'a Facts>) -> El {
    let keys = |all: &[&Arc<Task>]| all.iter().map(|t| t.key.as_str()).collect::<Vec<_>>().join(", ");
    let with = |has: &dyn Fn(&Arc<Task>) -> bool| others.iter().copied().filter(|t| has(t)).collect::<Vec<_>>();
    let dirty = with(&|t| of(t).is_some_and(|f| f.uncommitted_count > 0));
    let branches = with(&|t| of(t).is_some_and(|f| f.branch.is_some()));
    let prs = with(&|t| t.pr_url.is_some());
    let discard = (!dirty.is_empty()).then(|| {
        let said = if p.discard {
            format!("The uncommitted changes in {} are lost.", keys(&dirty))
        } else {
            let keep = if dirty.len() == 1 { "keeps its worktree" } else { "keep their worktrees" };
            format!("Unticked, {} {keep} with the changes in, to look at later.", keys(&dirty))
        };
        option("discard", "Discard their uncommitted changes", p.discard, said, |p| p.discard = !p.discard)
    });
    let gone = (!branches.is_empty()).then(|| {
        let names: Vec<&str> = branches.iter().filter_map(|t| of(t)?.branch.as_deref()).collect();
        let pushed = if branches.iter().any(|t| of(t).is_some_and(|f| f.pushed.is_some())) { ", here and where they're pushed" } else { "" };
        let said = format!(
            "{}{pushed}. Commits on them that aren't merged anywhere are lost. A branch is kept while its worktree is, while a pull request kept open has it, or if its pushed copy can't be deleted: picking again deletes it.",
            names.join(", ")
        );
        option("branches", if branches.len() == 1 { "Delete its branch" } else { "Delete their branches" }, p.branches, said, |p| p.branches = !p.branches)
    });
    let closed = (!prs.is_empty()).then(|| {
        let said: Vec<String> = prs.iter().map(|t| format!("{}: {}", t.key, t.pr_url.as_deref().unwrap_or_default())).collect();
        option("prs", if prs.len() == 1 { "Close its pull request" } else { "Close their pull requests" }, p.prs, said.join(", "), |p| p.prs = !p.prs)
    });
    col().key("options").w_full().gap(10.0).children(discard).children(gone).children(closed)
}
