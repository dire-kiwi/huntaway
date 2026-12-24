//! What there is to know and to change of a task beside its thread: the sections of its Details, and the ones that matter
//! while the thread is read (apps/web/src/components/task/view/details, components/board/MergesInto.tsx, StackedOn.tsx).

use std::rc::Rc;
use std::sync::Arc;

use huntaway_client::logic::badges::{harness_labels, on_github, plural, resolution_label, stack_wait, wait_title};
use huntaway_client::logic::board::{agent_waiting, ago, background_idle, epoch_ms, status_label};
use huntaway_client::logic::details::{self as rules, Facts};
use huntaway_client::logic::kanban::{duration, time_ago};
use huntaway_client::logic::message::split_attachments;
use huntaway_client::logic::query::{
    Kind as Label, dependency_queued, failed_checks, is_group_task, is_merged, labels, limit_queued, merge_awaits_approval, merge_queued, pr_checks,
    rejoins_merge, resets_in,
};
use huntaway_client::logic::relations::{Fate, Relations, below_id, find, level, target, unmet};
use huntaway_client::model::{Config, Project, Status, Task, TrackedItem};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, PointerPress, TextEdit, Tx, col, edit_access, el, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::action::Action;
use crate::board::{ENDS, Move};
use crate::dialogs::{self, Ask};
use crate::page::Page;
use crate::pick::{self, Pick};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{attach, badges, board, composer, controls, icons, links, markdown, rules as approval, task};

const EDGE: f32 = 16.0;

/// A task that others were going to and that is gone, by its host and id.
#[derive(Clone, Debug, PartialEq)]
pub struct Gone {
    pub host: String,
    pub id: String,
    /// They land after it rather than merge into it.
    pub stacked: bool,
}

/// A field of one line that saves what is written in it when it is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Preview,
    PullRequest,
    StartFrom,
}

impl Field {
    const ALL: [Self; 3] = [Self::Preview, Self::PullRequest, Self::StartFrom];

    fn key(self) -> &'static str {
        match self {
            Self::Preview => "details/preview",
            Self::PullRequest => "details/pr",
            Self::StartFrom => "details/start",
        }
    }

    fn patch(self) -> &'static str {
        match self {
            Self::Preview => "preview_url",
            Self::PullRequest => "pr_url",
            Self::StartFrom => "start_from",
        }
    }

    fn of(self, s: &State, t: &Task) -> String {
        match self {
            Self::Preview => t.preview_url.clone(),
            Self::PullRequest => t.pr_url.clone(),
            Self::StartFrom => rules::start_said(&s.board, t),
        }
        .unwrap_or_default()
    }
}

/// What is written in one, and what the task had when it was last looked at.
#[derive(Default)]
pub struct Draft {
    pub edit: TextEdit,
    saved: String,
}

/// Follows what the open task has in its fields, but for those that are written in.
pub fn follow(s: &mut State) {
    let Some(task) = s.open.as_ref().and_then(|t| s.task(t)).cloned() else { return };
    for field in Field::ALL {
        let now = field.of(s, &task);
        let draft = &mut s.task.fields[field as usize];
        if draft.saved != now {
            if draft.edit.text == draft.saved {
                draft.edit = TextEdit::new(&now);
            }
            draft.saved = now;
        }
    }
}

fn save_field(s: &mut State, t: &TaskRef, field: Field) {
    let draft = &s.task.fields[field as usize];
    let said = draft.edit.text.trim().to_owned();
    if said != draft.saved {
        let to = if said.is_empty() { Value::Null } else { said.into() };
        s.update_task(t, json!({ field.patch(): to }));
    }
}

fn field(s: &State, t: &TaskRef, field: Field, label: &str, placeholder: &str) -> El {
    let (enter, leave) = (t.clone(), t.clone());
    ui::input(field.key(), label, placeholder, &s.task.fields[field as usize].edit)
        .single_line()
        .font(TextStyle::new(12.0, 400.0).lh(20.0))
        .on_edit(edit_access(move |s: &mut State| &mut s.task.fields[field as usize].edit))
        .on_submit(move |s: &mut State, _: &mut Tx| save_field(s, &enter, field))
        .on_focus_change(move |s: &mut State, on: bool, _: &mut Tx| {
            if !on {
                save_field(s, &leave, field);
            }
        })
}

/// The branch that a task's work goes to when nothing else is said.
pub fn base_of(s: &State, t: &Task, none: &str) -> String {
    s.project_of(t).and_then(|p| p.base_branch.clone()).filter(|b| !b.is_empty()).unwrap_or_else(|| none.to_owned())
}

/// The logins a task's agent can run with.
pub fn configs<'a>(s: &'a State, t: &Task) -> Vec<&'a Config> {
    s.board.configs.iter().filter(|c| c.host_id == t.host_id).collect()
}

/// A task and what its sections are told by.
struct Of<'a> {
    s: &'a State,
    t: &'a TaskRef,
    task: &'a Arc<Task>,
    project: Option<&'a Project>,
    facts: Facts,
    relations: Rc<Relations>,
    width: f32,
}

impl<'a> Of<'a> {
    fn new(s: &'a State, t: &'a TaskRef, task: &'a Arc<Task>, width: f32) -> Self {
        Self { s, t, task, project: s.project_of(task), facts: Facts::of(task), relations: s.relations(), width }
    }
}

fn head(title: &str) -> El {
    text(title.to_uppercase()).role("heading").font(type_::HEADING.tracking(0.5)).color(theme::faint())
}

fn framed(title: &str, top: El, body: Vec<El>) -> El {
    col().key(title.to_owned()).w_full().child(col().w_full().px(EDGE).py(14.0).gap(8.0).child(top).children(body)).child(ui::line())
}

/// A section with something at the right of its heading.
fn section_with(title: &str, right: Option<El>, body: Vec<El>) -> El {
    framed(title, row().w_full().h(18.0).items_center().child(head(title)).child(spacer()).children(right), body)
}

pub fn section(title: &str, body: Vec<El>) -> El {
    section_with(title, None, body)
}

/// A section that is folded and unfolded by its heading, as it was left the last time.
pub fn folding(s: &State, id: &'static str, title: &str, at_first: bool, right: Option<El>, body: impl FnOnce() -> Vec<El>) -> El {
    let open = s.prefs.folds.get(id).copied().unwrap_or(at_first);
    let mark = ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint());
    let top =
        ui::tap(format!("details/fold/{id}"), title.to_owned()).a11y_selected(open).gap(4.0).hover_brightness(1.4).child(mark).child(head(title)).on_press(
            move |s: &mut State| {
                s.prefer(|p| {
                    p.folds.insert(id.to_owned(), !open);
                });
            },
        );
    let top = row().w_full().h(18.0).items_center().child(top).child(spacer()).children(right);
    framed(id, top, if open { body() } else { Vec::new() })
}

pub fn small(said: impl Into<String>) -> El {
    text(said.into()).font(type_::SMALL).color(theme::muted()).w_full().wrap()
}

pub fn faint(said: impl Into<String>) -> El {
    text(said.into()).font(type_::SMALL).color(theme::faint()).w_full().wrap()
}

fn note(said: impl Into<String>) -> El {
    col().w_full().px(10.0).py(8.0).radius(6.0).fill(theme::hover()).child(small(said))
}

fn mono(said: impl Into<String>) -> El {
    text(said.into()).font(TextStyle::new(11.5, 400.0).lh(17.0).mono()).color(theme::muted()).selectable(true)
}

/// A name and what it is.
pub fn fact(name: &str, what: El) -> El {
    row()
        .key(name.to_owned())
        .w_full()
        .gap(12.0)
        .child(text(name.to_owned()).font(type_::SMALL).color(theme::faint()).w(84.0))
        .child(row().w(0.0).grow(1.0).items_center().gap(6.0).child(what))
}

fn said(what: impl Into<String>) -> El {
    text(what.into()).font(type_::SMALL).color(theme::muted()).w(0.0).grow(1.0).wrap().selectable(true)
}

/// A few words to click.
fn word(key: impl Into<String>, label: &str) -> El {
    ui::tap(key, label).hover_brightness(1.4).child(text(label.to_owned()).font(type_::SMALL).color(theme::accent()))
}

pub fn small_button(key: &str, title: &str, kind: Kind, look: Look) -> El {
    ui::button(key, title, kind, look).h(26.0).px(8.0)
}

pub fn error_of(a: Option<&Action>, lead: &str) -> Option<El> {
    a.and_then(|a| a.error.as_ref()).map(|why| ui::error_text(&format!("{lead}{why}")).key("error"))
}

/// A line that opens a task.
fn task_line(at: &str, t: &Arc<Task>, now: bool, more: Vec<El>) -> El {
    let who = TaskRef::of(t);
    ui::tap(format!("{at}/{}", t.id), format!("{} {}", t.key, t.title))
        .w_full()
        .min_h(24.0)
        .px(4.0)
        .py(2.0)
        .gap(8.0)
        .radius(4.0)
        .fill(if now { theme::raised() } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .help(format!("{} ({})", t.title, huntaway_client::logic::relations::fate_label(t)))
        .child(ui::status_icon(t.status, 13.0))
        .child(text(t.key.clone()).font(type_::KEY).color(theme::faint()))
        .children(more)
        .on_press(move |s: &mut State| s.open_task(who.clone()))
}

fn titled(t: &Task) -> El {
    text(t.title.clone()).font(type_::NAV).color(theme::muted()).w(0.0).grow(1.0).truncate()
}

fn dim(what: impl Into<String>) -> El {
    text(what.into()).font(type_::FAINT).color(theme::faint())
}

fn run_mark(t: &Task) -> Option<El> {
    if !t.running {
        return None;
    }
    Some(match (agent_waiting(t).is_some(), background_idle(t)) {
        (true, _) => ui::icon(&icons::HOURGLASS, 11.0, theme::muted()),
        (_, true) => ui::icon(&icons::MONITOR_PLAY, 11.0, theme::muted()),
        _ => ui::dot(6.0, theme::status(Status::InProgress)),
    })
}

fn link_line(key: &str, glyph: &'static Icon, label: String, url: &str) -> El {
    let inside = vec![ui::icon(glyph, 12.0, theme::muted()), text(label.clone()).font(type_::SMALL).color(theme::accent()).truncate()];
    badges::link(key.to_owned(), label, url, url.to_owned(), inside)
}

/// Everything about a task but its title and description: the column beside those.
pub fn side(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32) -> El {
    let of = Of::new(s, t, task, width);
    let status = (!of.facts.lasting).then(|| status(&of));
    ui::scroller("details/side").w(width).h_full().fill(theme::panel().alpha(0.5)).children(status).children(rest(&of))
}

/// The Details tab: all of them where there is no column beside it, else the title and what is asked for.
pub fn tab(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32, column: bool) -> El {
    let of = Of::new(s, t, task, width);
    let about = [Some(title(&of)), (!of.facts.assistant).then(|| description(&of, column))];
    let status = (!column && !of.facts.lasting).then(|| status(&of));
    let rest = if column { Vec::new() } else { rest(&of) };
    ui::scroller("details/tab").w(width).h_full().children(status).children(about.into_iter().flatten()).children(rest)
}

/// What matters of a task while its thread is read.
pub fn key_items(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32) -> El {
    let of = Of::new(s, t, task, width);
    let f = of.facts;
    let mut all = Vec::new();
    if !f.lasting {
        all.push(section("Status", std::iter::once(status_line(&of)).chain(status_notes(&of)).collect()));
    }
    all.extend(f.assistant.then(|| tracked(&of)));
    all.extend(todos(task));
    if let Some(url) = task.pr_url.as_ref().filter(|_| task.kind == "task" && f.code) {
        let link = link_line("task/pr", &icons::GIT_PULL_REQUEST, board::pr_label(url), url);
        all.push(section("Pull request", std::iter::once(row().w_full().child(link)).chain(broken_checks(&of)).collect()));
    }
    if let Some(url) = task.preview_url.as_ref().filter(|_| !f.lasting) {
        let up = preview_dot(&of, url);
        let bare = url.trim_start_matches("https://").trim_start_matches("http://").to_owned();
        all.push(section("Preview", vec![row().w_full().gap(6.0).items_center().children(up).child(link_line("task/preview", &icons::GLOBE, bare, url))]));
    }
    all.extend(crate::agents::section(s, t));
    all.extend(crate::flows::list(s, t, task).map(|lines| section("Workflows", lines)));
    all.extend(crate::plugins::sections(s, t, width));
    all.extend(fanout(&of));
    all.extend(set(&of));
    all.extend(made(&of));
    if task.kind == "task" && f.code && !task.depends_on.is_empty() {
        all.push(section("Depends on", depends(&of, true)));
    }
    all.extend(goes(&of, true));
    all.extend(branch(&of));
    ui::scroller("task/items").w(width).h_full().fill(theme::panel().alpha(0.5)).children(all)
}

fn rest(of: &Of) -> Vec<El> {
    let Of { s, t, task, facts: f, .. } = of;
    let mut all = Vec::new();
    let ordinary = task.kind == "task";
    all.extend(f.assistant.then(|| tracked(of)));
    all.extend(todos(task));
    let asana = links::uses_asana(s, &links::Of::Task((*t).clone()));
    if ordinary && ((asana && !f.lasting) || !task.external_links.is_empty()) {
        all.push(section("Asana", links::section(s, t, task, asana)));
    }
    all.extend(fanout(of));
    all.extend(set(of));
    all.extend(made(of));
    all.extend((ordinary && !f.assistant).then(|| label_section(of)));
    if let Some((title, said)) = rules::about(&s.board, task) {
        let folder = task.work_dir.as_ref().filter(|_| f.scratch).map(|dir| fact("Folder", mono(dir.clone()).w(0.0).grow(1.0).wrap_anywhere()));
        all.push(section(title, std::iter::once(small(said)).chain(folder).collect()));
    }
    if f.assistant {
        all.push(folding(s, "rules", "Rules", false, None, || approval::section(s, t, task)));
    }
    if ordinary && f.code {
        all.push(section("Depends on", depends(of, false)));
    }
    all.extend(crate::flows::list(s, t, task).map(|lines| section("Workflows", lines)));
    if !f.lasting {
        let mark = task.preview_url.as_ref().and_then(|url| preview_dot(of, url));
        all.push(section_with("Preview", mark, vec![field(s, t, Field::Preview, "Preview address", "https://… (where to try this task)")]));
    }
    if ordinary && f.code {
        let link = task.pr_url.as_ref().map(|url| link_line("task/pr", &icons::GIT_PULL_REQUEST, board::pr_label(url), url));
        let write = field(s, t, Field::PullRequest, "Pull request address", "https://… (found with gh once the agent opens one)");
        all.push(section_with("Pull request", link, std::iter::once(write).chain(broken_checks(of)).collect()));
    }
    all.extend(crate::plugins::sections(s, t, of.width));
    all.extend(goes(of, false));
    all.extend(f.code.then(|| worktree(of)));
    all.extend(images(of));
    all.push(folding(s, "agent", "Agent", false, None, || agent(of)));
    if !f.assistant {
        all.push(ends(of));
    }
    all
}

/// The pictures that were made for the task.
fn images(of: &Of) -> Option<El> {
    if of.task.kind != "task" || of.task.project_id.is_none() {
        return None;
    }
    let all = of.s.read_as::<Vec<crate::gallery::Image>>(&of.t.host, "images.ofTask", json!({ "task_id": of.t.id }), None).is().cloned()?;
    let one = |i: &crate::gallery::Image| row().key(i.id.clone()).child(attach::tile(of.s, &of.t.host, &i.file(), &i.title, 92.0));
    let page = Page::Gallery { host: of.t.host.clone(), id: of.task.project_id.clone()? };
    let more = ui::tap("details/gallery", "Gallery")
        .hover_brightness(1.4)
        .help("Every image of the project")
        .child(text("Gallery").font(type_::SMALL).color(theme::faint()))
        .on_press(move |s: &mut State| s.visit(page.clone()));
    (!all.is_empty()).then(|| section_with("Images", Some(more), vec![row().w_full().flex_wrap().gap(8.0).children(all.iter().map(one))]))
}

fn ends(of: &Of) -> El {
    let ask = |what: Ask| move |s: &mut State, tx: &mut Tx| dialogs::open(s, what.clone(), tx);
    let icon = |glyph| Look { icon: Some(glyph), ..Look::default() };
    let moves = (of.task.kind == "task" && !of.facts.lasting)
        .then(|| small_button("details/move", "Move to project…", Kind::Secondary, icon(&icons::ARROW_RIGHT_LEFT)).on_press(ask(Ask::Move(of.t.clone()))));
    let deletes = small_button("details/delete", "Delete task", Kind::Danger, icon(&icons::TRASH_2)).on_press(ask(Ask::Delete(of.t.clone())));
    row().key("ends").w_full().flex_wrap().px(EDGE).py(16.0).gap(8.0).children(moves).child(deletes)
}

// Status

fn move_to(s: &mut State, t: &TaskRef, to: Status, how: Option<&'static str>) {
    s.task.refused = None;
    board::start(s, Move { resolution: how, ..Move::to(t.clone(), to) });
}

fn status(of: &Of) -> El {
    let task = of.task;
    let line = |to: Status| {
        let on = task.status == to;
        let who = of.t.clone();
        ui::tap(format!("details/status/{}", serde_json::to_value(to).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()), status_label(to))
            .role("radio")
            .a11y_selected(on)
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .radius(6.0)
            .fill(if on { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .child(ui::status_icon(to, 13.0))
            .child(text(status_label(to)).font(type_::NAV).color(if on { theme::fg() } else { theme::muted() }))
            .children(if on { run_mark(task) } else { None })
            .on_press(move |s: &mut State| move_to(s, &who, to, None))
    };
    let mut body = vec![col().w_full().gap(1.0).role("radiogroup").label("Status").children(controls::statuses().map(line))];
    if task.status == Status::Done {
        let now = task.resolution.as_deref().unwrap_or("done");
        let ends = ENDS.map(|(how, label)| {
            let (on, who) = (now == how, of.t.clone());
            ui::tap(format!("details/resolution/{how}"), label)
                .role("radio")
                .a11y_selected(on)
                .h(24.0)
                .px(8.0)
                .radius(4.0)
                .fill(if on { theme::raised() } else { Color::TRANSPARENT })
                .hover(theme::hover())
                .child(text(label).font(type_::BUTTON).color(if on { theme::fg() } else { theme::muted() }))
                .on_press(move |s: &mut State| move_to(s, &who, Status::Done, Some(how)))
        });
        body.push(row().key("resolution").w_full().items_center().gap(8.0).child(dim("Resolution")).child(row().gap(2.0).children(ends)));
    }
    body.extend(status_notes(of));
    section("Status", body)
}

fn status_line(of: &Of) -> El {
    let (s, task) = (of.s, of.task);
    let since = task.run_started_at.as_deref().filter(|_| task.running).and_then(epoch_ms);
    let when = since.map_or_else(|| time_ago(&task.last_activity_at, s.now), |since| duration(s.now - since));
    let how = task.resolution.as_deref().filter(|_| task.status == Status::Done).map(|how| dim(format!("· {}", resolution_label(how))));
    let spent = board::cost(task.cost_usd).map(|c| dim(format!("· {c}")).help("What its agent has cost"));
    row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(ui::status_icon(task.status, 13.0))
        .child(text(status_label(task.status)).font(TextStyle::new(12.5, 400.0)).color(theme::fg()))
        .children(how)
        .child(spacer())
        .children(run_mark(task).map(|m| row().key("dot").child(m)))
        .child(text(when).font(TextStyle::new(11.5, 400.0)).color(theme::faint()))
        .children(spent)
}

/// Why a task is where it is, and what it waits for.
fn status_notes(of: &Of) -> Vec<El> {
    let Of { s, t, task, relations, .. } = of;
    let mut all = Vec::new();
    let mut say = |key: &str, what: String| all.push(note(what).key(format!("note/{key}")));
    if merge_queued(task) {
        let waits = relations.set_waits(&s.board, task);
        let at = |t: &Task| if t.status == Status::ReadyForMerge { "waiting for approval" } else { status_label(t.status) };
        let set = (!waits.is_empty()).then(|| {
            let who: Vec<String> = waits.iter().map(|t| format!("{} ({})", t.key, at(t))).collect();
            format!(
                "Waits for the rest of its set: {}. Once every open task of the set is in Ready for merge, each merges in its own project's queue.",
                who.join(", ")
            )
        });
        let queued = || "Queued to merge. Another task in this project is merging; this one starts when it's done.".into();
        say("queue", stack_wait(&s.board, task).or(set).unwrap_or_else(queued));
    }
    if merge_awaits_approval(task) {
        let said = if task.running {
            "The merge waits for your approval. Its agent is summarizing what will be merged; then you're asked to approve or deny it in its thread."
        } else {
            "The merge waits for your approval: approve or deny it in its thread. Its agent can't merge until you approve."
        };
        say("approval", said.into());
    }
    if rejoins_merge(task) {
        let said = "Stepped out of the merge queue to make changes, so the tasks behind it could merge. It rejoins the end of the queue when its agent is \
                    done, unless you move it to another column first.";
        say("rejoins", said.into());
    }
    if dependency_queued(task) {
        say("depends", "Queued. Its agent starts once the tasks it depends on are merged.".into());
    }
    if let Some(said) = usage(s, task) {
        say("usage", said);
    }
    if let Some(why) = task.attention_reason.as_ref().filter(|w| !w.is_empty()) {
        all.push(board::reason(why, 0).key("note/reason"));
    }
    if let Some(at) = &task.remind_at {
        let who = (*t).clone();
        let clear = word("details/reminder/clear", "Clear").on_press(move |s: &mut State| s.update_task(&who, json!({ "remind_at": null, "reminder": null })));
        let what = task.reminder.as_ref().filter(|r| !r.is_empty()).map_or_else(String::new, |r| format!("\n{r}"));
        let line = row().w_full().gap(8.0).child(small(format!("Reminder {}{what}", s.zone.date_time(at))).w(0.0).grow(1.0)).child(clear);
        all.push(col().key("note/reminder").w_full().px(10.0).py(8.0).radius(6.0).fill(theme::hover()).child(line));
    }
    all.extend((task.status == Status::NeedsAttention).then(|| crate::review::more_rounds(s, t, task)).flatten());
    all
}

/// That its login's usage limit stopped the agent, and when it is over.
fn usage(s: &State, t: &Task) -> Option<String> {
    let at = t.limit_reset_at.as_deref().filter(|at| !at.is_empty())?;
    let config = s.board.configs.iter().find(|c| c.host_id == t.host_id && Some(&c.id) == t.claude_config_id.as_ref());
    let name = config.map_or("Its config", |c| &c.name);
    let left = resets_in(at, s.now).map_or_else(|| "resets".into(), |left| if left == "now" { "resets now".into() } else { format!("resets in {left}") });
    let when = format!("{left} ({})", s.zone.day_time(at));
    if limit_queued(t) {
        return Some(format!("Waiting for {name}'s usage limit to reset: it {when}. Its agent carries on then, with any message you queue."));
    }
    let more = if t.merging { " Its merge keeps its place in the merge queue: message its agent once it has reset to carry on." } else { "" };
    epoch_ms(at).is_some_and(|at| at > s.now).then(|| format!("{name} is out of usage; it {when}.{more}"))
}

// Title and description

fn edits(key: &'static str, label: &str) -> El {
    ui::tap(key, label).hover_brightness(1.4).child(text("Edit").font(type_::SMALL).color(theme::faint()))
}

/// Starts to rename the task, in its header or in its Details.
pub fn rename(s: &mut State, at: task::Renames, tx: &mut Tx) {
    let Some(task) = s.open.as_ref().and_then(|t| s.task(t)) else { return };
    s.task.title = TextEdit::new(&task.title);
    s.task.renames = Some(at);
    tx.focus_when_shown(TITLE, true);
}

pub const TITLE: &str = "task/title";

/// Saves the title that was written. It stays open until the board has taken it.
pub fn save_title(s: &mut State, t: &TaskRef) {
    let title = s.task.title.text.trim().to_owned();
    let same = s.task(t).is_some_and(|task| task.title == title);
    if title.is_empty() || same {
        if same {
            s.task.renames = None;
        }
        return;
    }
    task::act(s, t, "title", "tasks.update", json!({ "id": t.id, "patch": { "title": title } }), |s, answer| {
        if answer.is_some() {
            s.task.renames = None;
        }
    });
}

/// The field that a title is written in. Enter saves it and Escape leaves it as it was.
pub fn title_field(s: &State, t: &TaskRef) -> El {
    let who = t.clone();
    ui::input(TITLE, "Title", "What the task is called", &s.task.title)
        .single_line()
        .on_edit(|s: &mut State| &mut s.task.title)
        .on_submit(move |s: &mut State, _: &mut Tx| save_title(s, &who))
        .on_key_preview(|s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            let leaves = k.key == Key::Escape;
            if leaves {
                s.task.renames = None;
                tx.blur();
            }
            leaves
        })
}

fn title(of: &Of) -> El {
    let Of { s, t, task, .. } = of;
    let now = s.task.of(t, "title");
    let failed = error_of(now, "Couldn't rename the task: ");
    if s.task.renames == Some(task::Renames::Details) {
        let who = (*t).clone();
        let look = Look { busy: now.is_some_and(Action::busy), disabled: s.task.title.text.trim().is_empty(), ..Look::default() };
        let foot = row()
            .key("foot")
            .w_full()
            .justify_end()
            .gap(6.0)
            .child(small_button("details/title/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(|s: &mut State| s.task.renames = None))
            .child(small_button("details/title/save", "Save", Kind::Primary, look).on_press(move |s: &mut State| save_title(s, &who)));
        return section("Title", std::iter::once(title_field(s, t)).chain(failed).chain([foot]).collect());
    }
    let edit = edits("details/title/edit", "Edit title").on_press(|s: &mut State, tx: &mut Tx| rename(s, task::Renames::Details, tx));
    let who = (*t).clone();
    let pinned = task.title_pinned.then(|| {
        let follow = word("details/title/unpin", "Unpin").on_press(move |s: &mut State| s.update_task(&who, json!({ "title_pinned": false })));
        row()
            .key("pinned")
            .w_full()
            .items_center()
            .gap(6.0)
            .child(ui::icon(&icons::PIN, 11.0, theme::faint()))
            .child(text("Set by hand, so it doesn't follow your messages.").font(type_::SMALL).color(theme::faint()))
            .child(follow)
    });
    let shown = text(task.title.clone()).font(TextStyle::new(15.0, 500.0).lh(21.0)).color(theme::fg()).w_full().wrap().selectable(true);
    section_with("Title", Some(edit), std::iter::once(shown).chain(pinned).chain(failed).collect())
}

const DESCRIPTION: &str = "details/description";

fn save_description(s: &mut State, t: &TaskRef) {
    if s.task.of(t, "description").is_some_and(Action::busy) {
        return;
    }
    let said = s.task.description.text.clone();
    task::act(s, t, "description", "tasks.update", json!({ "id": t.id, "patch": { "description": said } }), |s, answer| {
        if answer.is_some() {
            s.task.describing = None;
        }
    });
}

fn description(of: &Of, large: bool) -> El {
    let Of { s, t, task, width, .. } = of;
    let now = s.task.of(t, "description");
    if let Some(base) = &s.task.describing {
        let (who, enter) = ((*t).clone(), (*t).clone());
        let field = ui::input(DESCRIPTION, "Description", "What its agent is asked to do", &s.task.description)
            .min_h(if large { 320.0 } else { 180.0 })
            .on_edit(|s: &mut State| &mut s.task.description)
            .on_key_preview(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
                let sends = k.key == Key::Enter && k.mods.cmd;
                if sends {
                    save_description(s, &enter);
                }
                sends
            });
        let changed = (*base != task.description).then(|| {
            let said = "It was changed while you were editing it: saving replaces that change.";
            text(said).key("changed").font(type_::SMALL).color(theme::amber_ink()).w_full().wrap()
        });
        let foot = row()
            .key("foot")
            .w_full()
            .justify_end()
            .gap(6.0)
            .child(small_button("details/description/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(|s: &mut State| s.task.describing = None))
            .child(
                small_button("details/description/save", "Save", Kind::Primary, Look { busy: now.is_some_and(Action::busy), ..Look::default() })
                    .help("Save (Ctrl+Enter)")
                    .on_press(move |s: &mut State| save_description(s, &who)),
            );
        let field = composer::growing(field, 8.0, 520.0);
        let body = std::iter::once(field).chain(changed).chain(error_of(now, "Couldn't save the description: ")).chain([foot]);
        return section("Description", body.collect());
    }
    let edit = edits("details/description/edit", "Edit description").on_press(|s: &mut State, tx: &mut Tx| {
        let Some(said) = s.open.as_ref().and_then(|t| s.task(t)).map(|t| t.description.clone()) else { return };
        s.task.description = TextEdit::new(&said);
        s.task.describing = Some(said);
        tx.focus_when_shown(DESCRIPTION, false);
    });
    let (said, files) = split_attachments(&task.description);
    let mut body = Vec::new();
    if task.description.trim().is_empty() {
        body.push(faint("No description."));
    }
    if !said.trim().is_empty() {
        body.push(markdown::view(&said, width - 2.0 * EDGE, false).key("said"));
    }
    body.extend(crate::attach::list(of.s, &task.host_id, &files));
    section_with("Description", Some(edit), body)
}

// Lists

fn todos(t: &Task) -> Option<El> {
    let done = t.todos.iter().filter(|t| t.status == "completed").count();
    let count = dim(format!("{done}/{}", t.todos.len()));
    (!t.todos.is_empty()).then(|| section_with("Todo list", Some(count), vec![board::todos(t, usize::MAX)]))
}

fn open_tracked(s: &mut State, host: &str, item: &TrackedItem, tx: &mut Tx) {
    if let Some(id) = &item.task_id {
        s.open_task(TaskRef { host: host.to_owned(), id: id.clone() });
    } else if let Some(url) = &item.url {
        let _opened = tx.open_url(url);
    }
}

fn untrack(s: &mut State, t: &TaskRef, ids: Vec<String>) {
    task::act(s, t, "tracked", "tasks.removeTracked", json!({ "id": t.id, "ids": ids }), |_, _| {});
}

/// What the assistant is doing or following for the person.
fn tracked(of: &Of) -> El {
    let Of { s, t, task, .. } = of;
    let rows: Vec<(&TrackedItem, Option<&Arc<Task>>, String)> = task
        .tracked
        .iter()
        .map(|item| {
            let linked = item.task_id.as_deref().and_then(|id| find(&s.board, task, id));
            (item, linked, rules::tracked_status(item, linked.map(|t| &**t)).to_owned())
        })
        .collect();
    let done: Vec<String> = rows.iter().filter(|r| r.2 == "done").map(|r| r.0.id.clone()).collect();
    let waiting = rows.iter().filter(|r| r.2 == "waiting_user").count();
    let title = if rows.is_empty() { "Working on".to_owned() } else { format!("Working on · {}", rows.len() - done.len()) };
    let right = (waiting > 0).then(|| text(format!("{waiting} waiting on you")).font(type_::FAINT).color(theme::amber_ink()));
    let hides = s.prefs.hides_tracked;
    let line = |(item, linked, status): &(&TrackedItem, Option<&Arc<Task>>, String)| {
        let (glyph, ink, look) = match status.as_str() {
            "working" => (&icons::CIRCLE_DOT, theme::status(Status::InProgress), "Working on it"),
            "waiting_user" => (&icons::MESSAGE_CIRCLE_QUESTION_MARK, theme::amber(), "Waiting on you"),
            "waiting_task" => (&icons::HOURGLASS, theme::muted(), "Waiting on a task"),
            "done" => (&icons::CIRCLE_CHECK, theme::green(), "Done"),
            _ => (&icons::CIRCLE_X, theme::red(), "Failed"),
        };
        let behind = linked.filter(|_| *status != item.status);
        let state = |t: &Task| huntaway_client::logic::relations::fate_label(t).to_lowercase();
        let note = behind.map_or_else(|| item.note.clone(), |t| Some(format!("{} is {}", item.task_key.as_deref().unwrap_or("Its task"), state(t))));
        let last = item.note.as_ref().filter(|_| behind.is_some()).map(|n| format!("The assistant's last note: {n}"));
        let of_task = item.task_key.as_ref().map(|k| linked.map_or_else(|| k.clone(), |t| format!("{k}: {} ({})", t.title, state(t))));
        let tip: Vec<String> = [Some(look.to_owned()), last, of_task, item.url.clone(), Some(format!("Updated {}", s.zone.date_time(&item.updated_at)))]
            .into_iter()
            .flatten()
            .collect();
        let (host, open, id) = (t.host.clone(), (*item).clone(), item.id.clone());
        let said = col()
            .w(0.0)
            .grow(1.0)
            .child(text(item.title.clone()).font(type_::NAV).color(theme::muted()).w_full().wrap())
            .children(note.filter(|n| !n.is_empty()).map(|n| text(n).font(type_::FAINT).color(theme::faint()).w_full().wrap()));
        let shape = ui::tap(format!("tracked/{}", item.id), item.title.clone())
            .w_full()
            .px(6.0)
            .py(4.0)
            .gap(8.0)
            .radius(6.0)
            .hover(theme::hover())
            .help(tip.join("\n"))
            .child(ui::icon(glyph, 13.0, ink))
            .child(said)
            .children(item.task_key.clone().map(dim))
            .children(linked.map(|t| ui::status_icon(t.status, 11.0)))
            .on_press(move |s: &mut State, tx: &mut Tx| open_tracked(s, &host, &open, tx))
            .on_secondary_press(move |s: &mut State, e: PointerPress, _: &mut Tx| s.over = Some(Over::Tracked(id.clone(), [e.x, e.y])));
        if status == "done" { shape.opacity(0.6) } else { shape }
    };
    folding(s, "tracked", &title, true, right, || {
        let mut body = Vec::new();
        if rows.is_empty() {
            body.push(faint("Nothing yet: the assistant lists here what it's doing or following for you."));
        }
        body.push(col().key("list").w_full().role("group").label("Tracked work").children(rows.iter().filter(|r| !hides || r.2 != "done").map(line)));
        if !done.is_empty() {
            let n = done.len();
            let hide = word("tracked/hide", &if hides { format!("Show {n} done") } else { format!("Hide {n} done") })
                .on_press(move |s: &mut State| s.prefer(|p| p.hides_tracked = !hides));
            let (who, ids) = ((*t).clone(), done.clone());
            let clear = word("tracked/clear", "Clear done")
                .help("Take the done items off the assistant's list")
                .on_press(move |s: &mut State| untrack(s, &who, ids.clone()));
            body.push(row().key("done").w_full().items_center().gap(6.0).px(6.0).child(hide).child(dim("·")).child(clear));
        }
        body.extend(error_of(s.task.of(t, "tracked"), ""));
        body
    })
}

/// What can be done with an item of that list.
pub fn tracked_menu(s: &State, id: &str, [x, y]: [f32; 2], layer: &mut Vec<El>) {
    let Some(t) = s.open.clone() else { return };
    let Some(item) = s.task(&t).and_then(|task| task.tracked.iter().find(|i| i.id == id)).cloned() else { return };
    let mut menu = Menu::new("tracked-menu").open(true).at(x, y).label(item.title.as_str()).on_close_tx(State::close_over);
    let of = |label: String, key: &'static str| MenuItem::new(label).key(key);
    if item.task_id.is_some() {
        let (host, open) = (t.host.clone(), item.clone());
        menu = menu.item(of(format!("Open {}", item.task_key.as_deref().unwrap_or("the task")), "tracked/open").on_select_tx(
            move |s: &mut State, tx: &mut Tx| {
                s.close_over(tx);
                open_tracked(s, &host, &open, tx);
            },
        ));
    }
    if let Some(url) = item.url.clone() {
        menu = menu.item(of("Open link".into(), "tracked/link").on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.close_over(tx);
            let _opened = tx.open_url(&url);
        }));
    }
    let id = item.id;
    menu.item(of("Remove from the list".into(), "tracked/remove").on_select_tx(move |s: &mut State, tx: &mut Tx| {
        s.close_over(tx);
        untrack(s, &t, vec![id.clone()]);
    }))
    .build_overlay(&ui::kit(), layer);
}

fn fanout(of: &Of) -> Option<El> {
    let Of { s, task, relations, .. } = of;
    let tasks = relations.fanout(task);
    let named = harness_labels(&s.board, tasks);
    let line = |(t, label): (&Arc<Task>, String)| {
        let label = text(label).font(type_::NAV).color(theme::muted()).w(0.0).grow(1.0).truncate();
        let more = std::iter::once(label).chain(run_mark(t)).chain(board::cost(t.cost_usd).map(dim));
        task_line("fanout", t, t.id == task.id, more.collect())
    };
    let all = crate::compare::count(s, task)?;
    let to = TaskRef::of(task);
    let said = format!("Compare all {all}");
    let compare = ui::tap("details/compare", said.clone())
        .gap(4.0)
        .hover_brightness(1.4)
        .help("Compare their work side by side, and pick one")
        .child(ui::icon(&icons::GIT_COMPARE_ARROWS, 12.0, theme::faint()))
        .child(dim(said))
        .on_press(move |s: &mut State| crate::compare::open(s, to.clone()));
    Some(section_with("Same prompt", Some(compare), tasks.iter().zip(named).map(line).collect()))
}

fn set(of: &Of) -> Option<El> {
    let Of { s, task, relations, .. } = of;
    let set = relations.set(&s.board, task);
    if set.len() < 2 {
        return None;
    }
    let line = |t: &Arc<Task>| {
        let project = s.project_of(t).map_or("Another project", |p| &p.name).to_owned();
        let lead = t.lead_id.is_none().then(|| {
            row()
                .items_center()
                .gap(3.0)
                .help("The set's lead: its agent works in the others' worktrees")
                .child(ui::icon(&icons::CROWN, 11.0, theme::amber()))
                .child(dim("lead"))
        });
        let project = text(project).font(type_::NAV).color(theme::muted()).w(0.0).grow(1.0).truncate();
        task_line("set", t, t.id == task.id, [Some(project), lead, Some(dim(status_label(t.status))), run_mark(t)].into_iter().flatten().collect())
    };
    let mut body: Vec<El> = set.iter().map(line).collect();
    if let Some(branch) = task.branch.clone().or_else(|| task.set_branch.clone()) {
        let name = mono(branch).w(0.0).grow(1.0).wrap_anywhere();
        body.push(
            row()
                .key("branch")
                .w_full()
                .gap(6.0)
                .help("The branch the set's tasks share, one in each repository")
                .child(el().pt(2.0).child(ui::icon(&icons::GIT_BRANCH, 11.0, theme::faint())))
                .child(name),
        );
    }
    Some(section_with("Set", Some(dim(plural(set.len(), "repository").replace("repositorys", "repositories"))), body))
}

/// The tasks that a plan or a group task made.
fn made(of: &Of) -> Option<El> {
    let Of { s, task, relations, .. } = of;
    if !of.facts.group && !labels(task).contains(&Label::Plan) {
        return None;
    }
    let (own, elsewhere) = rules::made(&s.board, task);
    let line = |t: &Arc<Task>| task_line("made", t, false, std::iter::once(titled(t)).chain(run_mark(t)).collect());
    let mut body: Vec<El> = own.iter().map(line).collect();
    if own.is_empty() {
        body.push(faint(if of.facts.group {
            "None yet. Its agent plans the work and creates tasks in the group's projects."
        } else {
            "None yet. Once you're happy with the plan, ask its agent to break it into tasks."
        }));
    }
    if !elsewhere.is_empty() {
        let tip = "Tasks its agent created outside the group's projects. They don't count towards its progress.";
        body.push(dim("Outside the group").key("elsewhere").help(tip));
        body.extend(elsewhere.iter().map(line));
    }
    let done = relations.progress(task).filter(|p| p.total > 0).map(|p| dim(format!("{}/{} done", p.done, p.total)));
    Some(section_with("Tasks", done, body))
}

fn label_section(of: &Of) -> El {
    let Of { s: _, t, task, .. } = of;
    let now = labels(task);
    const ALL: [(Label, &str, &Icon, &str); 3] = [
        (Label::Plan, "Plan", &icons::MAP, "A plan its agent publishes with docs, and you iterate on together"),
        (Label::Artifact, "Artifact", &icons::FILE_TEXT, "A designed page published with docs: a document, explainer, dashboard or prototype"),
        (Label::Diagram, "Diagram", &icons::WORKFLOW, "A diagram published with docs"),
    ];
    let button = |(label, name, glyph, hint): (Label, &str, &'static Icon, &str)| {
        let on = now.contains(&label);
        let next: Vec<&str> = ALL.iter().filter(|a| now.contains(&a.0) != (a.0 == label)).map(|a| rules::label_id(a.0)).collect();
        let (patch, who) = (json!({ "labels": next }), (*t).clone());
        let ink = if on { theme::accent() } else { theme::muted() };
        ui::tap(format!("details/label/{}", rules::label_id(label)), name)
            .a11y_selected(on)
            .h(24.0)
            .px(8.0)
            .gap(4.0)
            .radius(6.0)
            .border(1.0, if on { theme::accent().alpha(0.5) } else { theme::line() })
            .fill(if on { theme::accent().alpha(0.1) } else { Color::TRANSPARENT })
            .hover(theme::hover())
            .help(format!("{} the {} label: {hint}", if on { "Take off" } else { "Add" }, name.to_lowercase()))
            .child(ui::icon(glyph, 12.0, ink))
            .child(text(name.to_owned()).font(type_::SMALL).color(ink))
            .on_press(move |s: &mut State| s.update_task(&who, patch.clone()))
    };
    let place = if is_group_task(task) { "group's repositories" } else { "project's repository" };
    let mut about = match (of.facts.documents, now.is_empty()) {
        (true, none) => {
            let made = if none { "a document for each label it's given" } else { "a document for each label" };
            format!("Rather than changing code, its agent makes {made}, reading the {place}, and publishes it with docs.")
        }
        (false, false) => "Besides its other work, its agent makes a document for each label, publishes it with docs and links it in the thread.".into(),
        (false, true) => "A label has its agent make a document besides its other work: a plan to agree on first, an artifact or a diagram, published with \
                          docs and linked in the thread."
            .into(),
    };
    if task.running {
        about += " A label changed while its agent works reaches it the next time it starts.";
    }
    section("Labels", vec![row().w_full().flex_wrap().gap(6.0).children(ALL.map(button)), faint(about)])
}

// Where its work goes

fn depends(of: &Of, only_list: bool) -> Vec<El> {
    let Of { s, t, task, .. } = of;
    let deps: Vec<&Arc<Task>> = task.depends_on.iter().filter_map(|id| find(&s.board, task, id)).collect();
    let mut body = Vec::new();
    if deps.is_empty() {
        body.push(faint("Starts whenever it's moved to In progress.").key("none"));
    }
    for d in &deps {
        let rest: Vec<&String> = task.depends_on.iter().filter(|id| **id != d.id).collect();
        let (patch, who) = (json!({ "depends_on": rest }), (*t).clone());
        let drop = ui::icon_button(format!("depends/{}/drop", d.id), "Remove this dependency", &icons::X, 22.0)
            .on_press(move |s: &mut State| s.update_task(&who, patch.clone()));
        let merged = is_merged(d).then(|| text("merged").font(type_::FAINT).color(theme::green()));
        let line = task_line("depends", d, false, std::iter::once(titled(d)).chain(merged).collect());
        body.push(row().key(d.id.clone()).w_full().items_center().gap(4.0).child(line.w(0.0).grow(1.0)).child(drop));
    }
    let waits = !unmet(&s.board, task).is_empty() && !dependency_queued(task) && !task.running;
    if waits && !matches!(task.status, Status::Done | Status::ReadyForMerge) {
        body.push(faint("Moved to In progress, it waits for these to be merged before its agent starts.").key("waits"));
    }
    if !only_list && !rules::dependable(&s.board, task).is_empty() {
        let pick = pick::button(Pick::DependsOn((*t).clone()), "Depends on", "Add a task it depends on…", "Another task that has to be merged first");
        body.push(row().key("add").w_full().child(pick));
    }
    body
}

/// What it merges into and lands after, and what goes into it and lands after it.
fn goes(of: &Of, only_set: bool) -> Vec<El> {
    let Of { s, t, task, relations, .. } = of;
    let mut all = Vec::new();
    let below = below_id(task);
    let settled = below.is_some() && (task.merging || task.status == Status::Done);
    if of.facts.merges_into && (!only_set || task.merges_into.is_some()) && !settled {
        all.push(section("Merges into", merges_into(of)));
    }
    let incoming = relations.incoming(task);
    let closed = task.status == Status::Done && !is_merged(task);
    let merged = |t: &Task| is_merged(t).then(|| text("merged").font(type_::FAINT).color(theme::green()));
    if !incoming.is_empty() {
        let mut body: Vec<El> = incoming.iter().map(|t| task_line("incoming", t, false, std::iter::once(titled(t)).chain(merged(t)).collect())).collect();
        if closed {
            body.extend(held(of, &task.id, false));
        } else if incoming.iter().any(|t| t.status != Status::Done) {
            body.push(faint(if task.status == Status::Done {
                "They go where this went."
            } else {
                "They merge into this task's branch, and go where it goes once it's merged."
            }));
        }
        all.push(section("Merging into this", body));
    }
    if let Some(below) = below {
        all.push(section(if on_github(task) { "Stacked on" } else { "Lands after" }, lands_after(of, below)));
    }
    let levels = relations.levels(&t.host, &task.id);
    if !levels.is_empty() {
        let line = |t: &Arc<Task>| {
            let mark = ui::icon(if on_github(t) { &icons::LAYERS } else { &icons::ARROW_UP_FROM_LINE }, 11.0, theme::faint());
            let due = t.restack.as_deref().filter(|_| t.status != Status::Done);
            let due = due.map(|d| text(if d == "due" { "restacking" } else { "restack conflict" }).font(type_::FAINT).color(theme::amber_ink()));
            task_line("level", t, false, [Some(titled(t)), Some(mark), merged(t), due].into_iter().flatten().collect())
        };
        let mut body: Vec<El> = levels.iter().map(line).collect();
        if closed {
            body.extend(held(of, &task.id, true));
        } else if task.status != Status::Done && levels.iter().any(|t| t.status != Status::Done) {
            body.push(faint(rules::levels_note(levels)));
        }
        all.push(section(if levels.iter().all(|t| on_github(t)) { "Stacked on this" } else { "Landing after this" }, body));
    }
    let _ = s;
    all
}

fn merges_into(of: &Of) -> Vec<El> {
    let Of { s, t, task, .. } = of;
    let base = base_of(s, task, "base branch");
    let to = task.merges_into.as_deref().and_then(|id| find(&s.board, task, id));
    let mut body = Vec::new();
    if task.status == Status::Done || task.merging {
        body.push(match (to, &task.merges_into) {
            (Some(to), _) => {
                let how = dim(if is_merged(task) { "Merged into" } else { "Merges into" });
                row().w_full().items_center().gap(6.0).child(how).child(task_line("into", to, false, vec![titled(to)]).w(0.0).grow(1.0))
            }
            (None, Some(_)) => small("Merges into a task that's since been deleted."),
            (None, None) => small(format!("Merges into the {base}.")),
        });
        if task.merging && task.status != Status::Done {
            body.push(faint("It's merging: move it out of Ready for merge to change this."));
        }
    } else {
        let now = match (&task.merges_into, to) {
            (None, _) => format!("None ({base})"),
            (_, Some(to)) => format!("{} {}", to.key, to.title),
            _ => "A deleted task".into(),
        };
        let help = "The task whose branch this task's work merges into: its worktree starts from that branch, its pull request targets it, and Ready for \
                    merge merges it there";
        body.push(row().w_full().child(pick::button(Pick::MergesInto((*t).clone()), "Merges into", &now, help)));
        if let Some(to) = to.filter(|to| is_merged(to)) {
            body.push(faint(format!("{} is merged, so this goes where that went.", to.key)));
        }
    }
    if let Some((fate, gone)) = target(&s.board, task).filter(|(fate, _)| fate.holds() && task.status != Status::Done) {
        // A deleted one is only known by who was going there.
        let id = if fate == Fate::Deleted { last_target(s, task) } else { gone.map(|g| g.id.clone()) };
        body.extend(id.and_then(|id| held(of, &id, false)));
    }
    body
}

/// The id of the last target that `t` leads to, there or not.
fn last_target(s: &State, t: &Task) -> Option<String> {
    let mut id = t.merges_into.clone()?;
    for _ in 0..16 {
        match find(&s.board, t, &id).and_then(|t| t.merges_into.clone()) {
            Some(next) => id = next,
            None => break,
        }
    }
    Some(id)
}

fn lands_after(of: &Of, below: &str) -> Vec<El> {
    let Of { s, task, .. } = of;
    let mut body = vec![match find(&s.board, task, below) {
        Some(b) => task_line("below", b, false, vec![titled(b), dim(format!("({})", huntaway_client::logic::relations::fate_label(b)))]),
        None => small("A task that's since been deleted."),
    }];
    body.extend(rules::stacked_note(&s.board, task, &base_of(s, task, "the base branch")).map(faint));
    body.extend(rules::stack_link(task).map(|(label, url)| row().w_full().child(link_line("details/stack", &icons::LAYERS, label, &url))));
    let gone = matches!(level(&s.board, task), Some((huntaway_client::logic::relations::Level::On(fate), _)) if fate.holds());
    if gone && task.status != Status::Done {
        body.extend(held(of, below, true));
    }
    body
}

/// Asks where the tasks that went to one that is gone go now.
fn held(of: &Of, gone: &str, stacked: bool) -> Option<El> {
    let Of { s, t, task, relations, .. } = of;
    let all = rules::held(&s.board, relations, &t.host, gone, stacked, &base_of(s, task, "the base branch"))?;
    let now = s.task.of(t, "held");
    let look = Look { busy: now.is_some_and(Action::busy), ..Look::default() };
    let first = all.tasks.first()?.id.clone();
    let choose = |to: String| {
        let (who, id) = ((*t).clone(), first.clone());
        move |s: &mut State| task::act(s, &who, "held", "tasks.mergeTarget", json!({ "id": id, "to": to }), |_, _| {})
    };
    let mut body = vec![text(all.said()).font(type_::SMALL).color(theme::amber_ink()).w_full().wrap()];
    body.push(row().child(small_button("held/onward", &all.onward_said(), Kind::Secondary, look).on_press(choose("onward".into()))));
    if all.tasks.len() > 1 {
        let heir = all.tasks.iter().find(|t| Some(&t.id) == s.task.heir.as_ref());
        let named = heir.map_or_else(|| "Pick one of them…".into(), |t| format!("{} {}", t.key, t.title));
        let pick = Pick::Heir(Gone { host: t.host.clone(), id: gone.to_owned(), stacked });
        let (go, help) = if stacked {
            ("Put the others after it", "It takes the closed task's place: the others land after it")
        } else {
            ("Make it the new target", "It takes the closed task's place: the others merge into it")
        };
        let to = heir.map(|t| t.id.clone());
        let takes = small_button("held/heir", go, Kind::Secondary, Look { disabled: to.is_none(), ..look }).help(help);
        let takes = takes.on_press(choose(to.unwrap_or_default()));
        body.push(row().key("heir").w_full().items_center().gap(6.0).child(pick::button(pick, "The new target", &named, help)).child(takes));
    }
    body.push(row().child(small_button("held/close", &all.close_said(), Kind::Danger, look).on_press(choose("close".into()))));
    body.extend(error_of(now, ""));
    let ink = theme::status(Status::NeedsAttention);
    let shape = col().key(format!("held/{stacked}")).role("group").label("Where they merge now").w_full().padding(10.0).gap(8.0).radius(8.0);
    Some(shape.border(1.0, ink.alpha(0.3)).fill(ink.alpha(0.06)).children(body))
}

/// The same question in the thread of a task whose own merge waits for it, where the thread is all there is.
pub fn held_bar(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32) -> Option<El> {
    if task.status == Status::Done {
        return None;
    }
    let of = Of::new(s, t, task, width);
    let into = target(&s.board, task).filter(|(fate, _)| fate.holds()).and_then(|_| last_target(s, task));
    let on = matches!(level(&s.board, task), Some((huntaway_client::logic::relations::Level::On(fate), _)) if fate.holds());
    let below = below_id(task).filter(|_| on).map(str::to_owned);
    let shown = into.map(|id| (id, false)).or_else(|| below.map(|id| (id, true)))?;
    held(&of, &shown.0, shown.1).map(|e| col().key("held").w_full().px(EDGE).py(10.0).child(e))
}

// Its branch and its agent

fn preview_dot(of: &Of, url: &str) -> Option<El> {
    if of.task.status != Status::InReview {
        return None;
    }
    let every = Some(std::time::Duration::from_secs(2));
    let up = of.s.read(&of.t.host, "board.previewStatus", json!({ "url": url }), every).value().is_some_and(|v| v["up"] == true);
    let (ink, said) = if up { (theme::green(), "up") } else { (theme::amber(), "not running") };
    Some(row().key("dot").items_center().gap(5.0).child(ui::dot(7.0, ink)).child(dim(said)))
}

/// The checks of its pull request that failed, and a way to have its agent see to them.
fn broken_checks(of: &Of) -> Vec<El> {
    let Of { s, t, task, .. } = of;
    if task.pr_url.is_none() || task.status == Status::Done {
        return Vec::new();
    }
    let now = s.task.of(t, "checks");
    let who = (*t).clone();
    let help = "Read the pull request's checks now and send the agent the failed ones, with the ends of their logs, asking it to fix them and push";
    let fix = small_button("details/checks/fix", "Fix broken checks", Kind::Secondary, Look { busy: now.is_some_and(Action::busy), ..Look::default() })
        .help(help)
        .on_press(move |s: &mut State| {
            task::act(s, &who, "checks", "tasks.fixChecks", json!({ "id": who.id }), |s, answer| {
                s.task.sent_checks = answer.and_then(|a| a["pr_checks"]["head"].as_str().map(str::to_owned));
            });
        });
    let short = |head: &str| head.chars().take(7).collect::<String>();
    let since = |iso: &str| if iso.is_empty() { String::new() } else { format!(", {} ago", ago(iso, s.now)) };
    let Some(c) = failed_checks(task) else {
        let read = pr_checks(task).map_or_else(
            || "Reads the pull request's checks now".into(),
            |c| format!("Checks {} on {} as last read{}", c.outcome, short(&c.head), since(&c.since)),
        );
        let line = row().key("checks").w_full().flex_wrap().items_center().gap(8.0).child(fix).child(dim(read));
        return std::iter::once(line).chain(error_of(now, "")).collect();
    };
    let count = plural(c.failed.len() + c.more_failed as usize, "check");
    let head = row()
        .key("failed")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(ui::icon(&icons::CIRCLE_X, 12.0, theme::red()))
        .child(text(format!("{count} failed on {}{}", short(&c.head), since(&c.since))).font(type_::SMALL).color(theme::red()));
    let one = |(i, f): (usize, &huntaway_client::model::FailedCheck)| {
        let name = match &f.url {
            Some(url) => link_line(&format!("details/check/{i}"), &icons::CIRCLE_X, f.name.clone(), url),
            None => text(f.name.clone()).font(type_::SMALL).color(theme::muted()).truncate(),
        };
        row().w_full().items_center().gap(6.0).child(name.shrink()).child(dim(f.conclusion.replace('_', " ")))
    };
    let more = (c.more_failed > 0).then(|| dim(format!("and {} more", c.more_failed)));
    let sent = (s.task.sent_checks.as_deref() == Some(&c.head)).then(|| dim("Sent to the agent").key("sent"));
    let pending = (c.pending > 0).then(|| dim(format!("{} still running", c.pending)).key("pending"));
    let foot = row().key("fix").w_full().flex_wrap().items_center().gap(8.0).child(fix).children(sent).children(pending);
    [head, col().key("names").w_full().gap(3.0).children(c.failed.iter().enumerate().map(one)).children(more), foot]
        .into_iter()
        .chain(error_of(now, ""))
        .collect()
}

fn worktree_said(t: &Task) -> (String, Color) {
    match t.worktree_state.as_str() {
        "ready" => ("ready".into(), theme::green()),
        "error" => ("error".into(), theme::red()),
        "setting_up" | "tearing_down" => (t.worktree_state.replace('_', " "), theme::status(Status::InProgress)),
        _ if t.branch.is_some() => ("removed (set up again on the next run)".into(), theme::muted()),
        _ => ("not created (created on first run)".into(), theme::muted()),
    }
}

/// Its branch while the thread is read.
fn branch(of: &Of) -> Option<El> {
    let Of { s, task, .. } = of;
    if !of.facts.code || (task.branch.is_none() && task.worktree_error.is_none()) {
        return None;
    }
    let mut body = Vec::new();
    if let Some(branch) = &task.branch {
        let mark = el().pt(2.0).child(ui::icon(&icons::GIT_BRANCH, 12.0, theme::faint()));
        body.push(row().w_full().gap(6.0).child(mark).child(mono(branch.clone()).w(0.0).grow(1.0).wrap_anywhere()));
    }
    body.extend(badges::work_line(s, task));
    if matches!(task.worktree_state.as_str(), "setting_up" | "tearing_down" | "error") {
        let (said, ink) = worktree_said(task);
        body.push(text(format!("Worktree {said}")).key("state").font(type_::SMALL).color(ink));
    }
    body.extend(task.worktree_error.as_deref().map(ui::error_text));
    Some(section("Branch", body))
}

fn worktree(of: &Of) -> El {
    let Of { s, t, task, project, .. } = of;
    let now = s.task.of(t, "worktree");
    let uses = |on: bool| {
        let who = (*t).clone();
        move |s: &mut State| s.update_task(&who, json!({ "use_worktree": on }))
    };
    let mut body = Vec::new();
    if !task.use_worktree && matches!(task.worktree_state.as_str(), "none" | "") {
        body.push(small("Runs directly in the project repository."));
        if project.is_some_and(|p| p.is_git) {
            body.push(ui::check_box("details/worktree/use", "Use a worktree", false).on_press(uses(true)));
        }
        return section("Worktree", body);
    }
    let (state, ink) = worktree_said(task);
    body.push(fact("State", said(state).color(ink)));
    body.extend(task.branch.clone().map(|b| fact("Branch", mono(b).w(0.0).grow(1.0).wrap_anywhere())));
    body.extend(badges::work_line(s, task).map(|w| fact("To merge", w)));
    body.extend(task.base_branch.clone().filter(|b| !b.is_empty()).map(|b| fact("Base", mono(b).w(0.0).grow(1.0).wrap_anywhere())));
    let begun = task.branch.is_some() || !matches!(task.worktree_state.as_str(), "none" | "" | "error");
    if task.parent_id.is_none() {
        if begun {
            body.extend(rules::start_said(&s.board, task).map(|from| fact("Started from", said(from))));
        } else {
            let base = task.base_branch.clone().filter(|b| !b.is_empty()).unwrap_or_else(|| base_of(s, task, "the base branch"));
            let write = field(s, t, Field::StartFrom, "Starts from", &format!("{base}, or a task, branch, #PR or commit"));
            body.push(fact("Starts from", write));
        }
    }
    if let Some(path) = task.worktree_path.clone() {
        let copies = path.clone();
        let copy =
            ui::icon_button("details/worktree/copy", "Copy path", &icons::COPY, 22.0).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copies.clone()));
        body.push(fact("Path", row().w(0.0).grow(1.0).gap(4.0).child(mono(path).w(0.0).grow(1.0).wrap_anywhere()).child(copy)));
    }
    body.extend(task.worktree_error.as_deref().map(|why| ui::error_text(why).key("why")));
    let look = Look { busy: now.is_some_and(Action::busy), disabled: task.running, ..Look::default() };
    let who = (*t).clone();
    let first = if task.worktree_state == "ready" {
        small_button("details/worktree/down", "Tear down…", Kind::Secondary, look)
            .on_press(move |s: &mut State, tx: &mut Tx| dialogs::open(s, Ask::Teardown(who.clone()), tx))
    } else {
        small_button("details/worktree/up", "Set up", Kind::Secondary, look)
            .on_press(move |s: &mut State| task::act(s, &who, "worktree", "git.setupWorktree", json!({ "id": who.id }), |_, _| {}))
    };
    let none = matches!(task.worktree_state.as_str(), "none" | "")
        .then(|| small_button("details/worktree/none", "Don't use a worktree", Kind::Ghost, Look::default()).on_press(uses(false)));
    body.push(row().key("does").w_full().flex_wrap().gap(6.0).child(first).children(none));
    body.extend(error_of(now, ""));
    section("Worktree", body)
}

fn agent(of: &Of) -> Vec<El> {
    let Of { s, t, task, .. } = of;
    let none = || "—".to_owned();
    let mut body = Vec::new();
    if s.board.hosts.len() > 1 {
        body.push(fact("Host", said(s.host(&t.host).map_or_else(|| t.host.chars().take(8).collect(), |h| h.name.clone()))));
    }
    body.push(fact("Session", task.session_id.clone().map_or_else(|| said(none()), |id| mono(id).w(0.0).grow(1.0).wrap_anywhere())));
    if let Some(since) = task.run_started_at.as_deref().filter(|_| task.running).and_then(epoch_ms) {
        body.push(fact("Working", said(duration(s.now - since))));
    }
    body.extend(agent_waiting(task).map(|w| fact("Waiting", said(wait_title(w, &s.zone)))));
    body.push(fact("Cost", said(board::cost(task.cost_usd).unwrap_or_else(none))));
    let all = configs(s, task);
    let now = all.iter().find(|c| Some(&c.id) == task.claude_config_id.as_ref());
    if let Some(now) = now {
        let what = if task.session_id.is_none() && !task.running && all.len() > 1 {
            pick::button(Pick::Config((*t).clone()), "Config", &now.name, "The login its agent runs with")
        } else {
            let mark = ui::icon(icons::agent(&now.agent), 12.0, theme::muted());
            let named = row().items_center().gap(6.0).child(text(now.name.clone()).font(type_::SMALL).color(theme::muted())).child(mark);
            match &now.config_dir {
                Some(dir) => named.help(dir.clone()),
                None => named,
            }
        };
        body.push(fact("Config", what));
    } else if task.session_id.is_some() {
        body.push(fact("Config", said("Claude's default config")));
    }
    if !task.auto_allow.is_empty() {
        body.push(fact("Allowed", said(task.auto_allow.join(", "))));
    }
    body.push(fact("Created", said(format!("{} ago", ago(&task.created_at, s.now)).replace("now ago", "just now")).help(s.zone.date_time(&task.created_at))));
    body
}
