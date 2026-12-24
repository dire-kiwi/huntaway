//! The small marks of a card and a row: what a task is, what it waits for, and what it has made. The rules are in
//! `huntaway_client::logic::badges`.

use std::time::Duration;

use huntaway_client::logic::badges::{Badge, Goes, Mark, Tone, plural, state_title};
use huntaway_client::logic::board::{agent_waiting, background_idle};
use huntaway_client::logic::query::failed_checks;
use huntaway_client::model::{Status, Task};
use rune::{Color, El, Icon, Tx, el, row, text};
use serde_json::{Value, json};

use crate::board::pr_label;
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::{icons, ui};

/// From this width of its inside a card has room for a badge's words.
const WIDE: f32 = 254.0;

pub fn is_wide(inside: f32) -> bool {
    inside >= WIDE
}

pub fn ink(tone: Tone) -> Color {
    match tone {
        Tone::Muted => theme::muted(),
        Tone::Faint => theme::faint(),
        Tone::Accent => theme::accent(),
        Tone::Attention => theme::status(Status::NeedsAttention),
        Tone::Amber => theme::amber(),
        Tone::Good => theme::status(Status::Done),
        Tone::Review => theme::status(Status::InReview),
    }
}

/// A mark's icon, and whether it is drawn upside down: what comes in, rather than what goes out.
fn glyph(mark: Mark) -> (&'static Icon, bool) {
    match mark {
        Mark::Group => (&icons::FOLDER, false),
        Mark::Scratch => (&icons::NOTEBOOK_PEN, false),
        Mark::Plan => (&icons::CLIPBOARD_LIST, false),
        Mark::Artifact => (&icons::SPARKLES, false),
        Mark::Diagram => (&icons::WORKFLOW, false),
        Mark::SetWaits => (&icons::BOXES, false),
        Mark::Queued => (&icons::CLOCK, false),
        Mark::Approval => (&icons::SHIELD_QUESTION_MARK, false),
        Mark::MergesInto => (&icons::GIT_MERGE, false),
        Mark::MergesHere => (&icons::GIT_MERGE, true),
        Mark::Limit => (&icons::HOURGLASS, false),
        Mark::Fallback => (&icons::SHIELD_ALERT, false),
        Mark::DependsOn => (&icons::LINK_2, false),
        Mark::LandsAfter => (&icons::ARROW_UP_FROM_LINE, false),
        Mark::LandHere => (&icons::ARROW_UP_FROM_LINE, true),
        Mark::StackedOn | Mark::InSet => (&icons::LAYERS, false),
        Mark::StackedHere => (&icons::LAYERS, true),
        Mark::Fanout => (&icons::CPU, false),
        Mark::Lead => (&icons::CROWN, false),
        Mark::Reviewing => (&icons::CLOCK, false),
        Mark::Reviewed => (&icons::CIRCLE_CHECK, false),
        Mark::Issues => (&icons::TRIANGLE_ALERT, false),
        Mark::ReviewEnded => (&icons::CIRCLE_SLASH, false),
        Mark::Star => (&icons::STAR_ON, false),
        Mark::Reminder => (&icons::BELL, false),
        Mark::ReminderDue => (&icons::BELL_RING, false),
    }
}

/// A badge on `t`'s card or row, whose automation id starts with `at`.
pub fn badge(at: &str, t: &Task, b: &Badge, wide: bool) -> El {
    let color = ink(b.tone);
    let said = if wide { &b.words } else { &b.short };
    let (icon, down) = glyph(b.mark);
    let mark = if b.mark == Mark::Reviewing {
        ui::dot(6.0, color)
    } else {
        let mark = ui::icon(icon, 11.0, color);
        if down { mark.rotate(std::f32::consts::PI) } else { mark }
    };
    let key = format!("{at}/{:?}", b.mark);
    let label = if b.words.is_empty() { b.title.clone() } else { b.words.clone() };
    let shape = match &b.goes {
        Goes::Nowhere => row().key(key).role("img").label(label).items_center(),
        goes => {
            let (goes, t) = (goes.clone(), TaskRef::of(t));
            ui::tap(key, label).hover_brightness(1.4).on_press(move |s: &mut State| match &goes {
                Goes::Task(id) => s.open_task(TaskRef { host: t.host.clone(), id: id.clone() }),
                Goes::Compare => crate::compare::open(s, t.clone()),
                Goes::Nowhere => {}
            })
        }
    };
    let words = (!said.is_empty()).then(|| text(said.clone()).font(type_::FAINT).color(color));
    shape.gap(4.0).help(b.title.clone()).child(mark).children(words)
}

fn resolution(t: &Task) -> Option<(&'static Icon, Color)> {
    match t.resolution.as_deref().filter(|_| t.status == Status::Done)? {
        "not_done" => Some((&icons::CIRCLE_SLASH, theme::amber())),
        "wont_fix" => Some((&icons::BAN, theme::faint())),
        _ => Some((&icons::CIRCLE_CHECK, theme::status(Status::Done))),
    }
}

/// A card's corner: what its agent is at, and since when.
pub fn state(s: &State, t: &Task, when: &str, wide: bool) -> El {
    let (mark, color) = if t.status == Status::NeedsAttention {
        (Some(&icons::CIRCLE_ALERT), theme::status(t.status))
    } else if agent_waiting(t).is_some() {
        (Some(&icons::HOURGLASS), theme::muted())
    } else if background_idle(t) {
        (Some(&icons::MONITOR_PLAY), theme::muted())
    } else if t.running {
        (None, theme::status(Status::InProgress))
    } else {
        resolution(t).map_or((None, theme::faint()), |(mark, color)| (Some(mark), color))
    };
    let mark = mark.map(|m| ui::icon(m, 11.0, color)).or_else(|| t.running.then(|| ui::dot(6.0, color)));
    let ended = t.resolution.as_deref().filter(|_| wide && !t.running && t.status == Status::Done);
    let said = ended.map_or_else(|| when.to_owned(), |how| format!("{} · {when}", huntaway_client::logic::badges::resolution_label(how)));
    row().items_center().gap(4.0).help(state_title(t, &s.zone)).children(mark).child(text(said).font(type_::FAINT).color(color))
}

/// What of an answer about a task's work a card says: its icons and words, their colour, and all of it in a line.
struct Work {
    parts: Vec<(&'static Icon, String)>,
    ink: Color,
    all: String,
}

fn merge_work(w: &Value) -> Option<Work> {
    let base = w["base"].as_str().unwrap_or("its base branch");
    let (commits, files) = (w["commits"].as_u64(), w["uncommitted"].as_u64().unwrap_or(0) as usize);
    let made = commits.unwrap_or(0) as usize;
    let (lost, gone) = (w["worktree"] == "gone", w["branch"] == "gone");
    let uncommitted = || format!("{} with uncommitted changes", plural(files, "file"));
    if gone {
        let also = if lost { ", and so is its worktree" } else { "" };
        let left = if files > 0 { format!("; its worktree has {}", uncommitted()) } else { String::new() };
        return Some(Work { parts: vec![(&icons::UNLINK, "branch gone".into())], ink: theme::amber(), all: format!("Its branch is gone{also}{left}") });
    }
    if made > 0 || files > 0 {
        let mut said = Vec::new();
        let mut parts: Vec<(&'static Icon, String)> = Vec::new();
        if made > 0 {
            said.push(format!("{} not on {base}", plural(made, "commit")));
            parts.push((&icons::GIT_MERGE, made.to_string()));
        }
        if files > 0 {
            said.push(uncommitted());
            parts.push((&icons::FILE_PEN, files.to_string()));
        }
        if lost {
            parts.push((&icons::FOLDER_X, String::new()));
        }
        let lost = if lost { "; its worktree's folder is gone" } else { "" };
        return Some(Work { parts, ink: theme::status(Status::ReadyForMerge), all: format!("To merge: {}{lost}", said.join(", ")) });
    }
    commits?;
    if lost {
        let all = format!("Nothing to merge into {base}, but its worktree's folder is gone");
        return Some(Work { parts: vec![(&icons::FOLDER_X, "worktree gone".into())], ink: theme::amber(), all });
    }
    let all = format!("Nothing to merge: {base} has all of its commits, and nothing is uncommitted");
    Some(Work { parts: vec![(&icons::CHECK, "nothing to merge".into())], ink: theme::faint(), all })
}

/// What a card asks the board about its task. Read outside the card's memo, which goes by it.
#[derive(Clone, Default)]
pub struct Asked {
    work: Option<Value>,
    up: bool,
}

impl Asked {
    pub fn of(s: &State, t: &Task) -> Self {
        let every = |seconds| Some(Duration::from_secs(seconds));
        let marks = t.status == Status::InReview && t.kind == "task" && t.project_id.is_some() && t.branch.is_some();
        let work = marks.then(|| s.read(&t.host_id, "git.mergeWork", json!({ "id": t.id }), every(60))).and_then(|a| a.value().cloned());
        let up =
            preview(t).is_some_and(|url| s.read(&t.host_id, "board.previewStatus", json!({ "url": url }), every(2)).value().is_some_and(|v| v["up"] == true));
        Self { work, up }
    }

    /// What a memo goes by.
    pub fn key(&self) -> String {
        format!("{:?}{}", self.work, self.up)
    }
}

/// What is left to merge of the task, in words.
pub fn work_line(s: &State, t: &Task) -> Option<El> {
    let marks = t.status == Status::InReview && t.kind == "task" && t.project_id.is_some() && t.branch.is_some();
    let answer = marks.then(|| s.read(&t.host_id, "git.mergeWork", json!({ "id": t.id }), Some(Duration::from_secs(60))))?;
    let work = merge_work(answer.value()?)?;
    let mark = work.parts.first().map(|(mark, _)| ui::icon(mark, 11.0, work.ink));
    let said = text(work.all).font(type_::SMALL).color(work.ink).w(0.0).grow(1.0).wrap();
    Some(row().key("work").w_full().gap(6.0).children(mark).child(said))
}

/// The page a task in review is looked at on.
fn preview(t: &Task) -> Option<&str> {
    t.preview_url.as_deref().filter(|url| t.status == Status::InReview && !url.is_empty())
}

/// A mark that opens `url` in the browser.
pub fn link(key: String, label: String, url: &str, help: String, inside: Vec<El>) -> El {
    let url = url.to_owned();
    ui::tap(key, label).role("link").gap(4.0).hover_brightness(1.4).help(help).children(inside).on_press(move |s: &mut State, tx: &mut Tx| {
        if let Err(why) = tx.open_url(&url) {
            s.kanban.error = Some(format!("That link can't be opened: {why:?}"));
        }
    })
}

/// What a task has made: its preview, branch, pull request, failed checks, what is left to merge and the pages it is linked to.
pub fn artifacts(at: &str, t: &Task, asked: &Asked, copied: bool) -> Vec<El> {
    let small = |said: String, ink: Color| text(said).font(type_::FAINT).color(ink);
    let mut all = Vec::new();
    if let Some(url) = preview(t) {
        let (ink, said) = if asked.up { (theme::green(), "Preview is up") } else { (theme::amber(), "Preview isn't running yet") };
        all.push(link(
            format!("{at}/preview"),
            "Open the preview".into(),
            url,
            format!("{said}: {url}"),
            vec![ui::dot(8.0, ink), small("preview".into(), theme::faint())],
        ));
    }
    if let Some(branch) = &t.branch {
        let ink = if t.worktree_state == "ready" { theme::muted() } else { theme::faint() };
        let (mark, ink) = if copied { (&icons::CHECK, theme::status(Status::Done)) } else { (&icons::GIT_BRANCH, ink) };
        let (title, name, who) = (if copied { format!("Copied {branch}") } else { format!("{branch} (click to copy)") }, branch.clone(), TaskRef::of(t));
        let copy = ui::tap(format!("{at}/branch"), format!("Copy {branch}")).hover_brightness(1.4).help(title).child(ui::icon(mark, 11.0, ink));
        all.push(copy.on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(name.clone());
            s.copied(who.clone(), tx);
        }));
    }
    if let Some(url) = &t.pr_url {
        let label = pr_label(url);
        let inside = vec![ui::icon(&icons::GIT_PULL_REQUEST, 11.0, theme::muted())];
        all.push(link(format!("{at}/pr"), format!("Open pull request {label}"), url, format!("Pull request {label}: {url}"), inside));
    }
    if let Some(c) = failed_checks(t) {
        let n = c.failed.len() + c.more_failed as usize;
        let mut names = c.failed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
        if c.more_failed > 0 {
            names += &format!(" and {} more", c.more_failed);
        }
        let title = format!("{} failed on {}: {names}", plural(n, "check"), pr_label(&c.url));
        all.push(row().role("img").label(title.clone()).help(title).child(ui::icon(&icons::CIRCLE_X, 11.0, theme::red())));
    }
    if let Some(w) = asked.work.as_ref().and_then(merge_work) {
        let parts = w.parts.into_iter().map(|(mark, said)| {
            let words = (!said.is_empty()).then(|| small(said, w.ink));
            row().items_center().gap(2.0).child(ui::icon(mark, 11.0, w.ink)).children(words)
        });
        all.push(row().key(format!("{at}/work")).role("img").label(w.all.clone()).help(w.all).items_center().gap(4.0).children(parts));
    }
    for (i, l) in t.external_links.iter().enumerate() {
        let named = if l.title.is_empty() { &l.url } else { &l.title };
        all.push(link(format!("{at}/link/{i}"), format!("Open {named}"), &l.url, format!("Asana: {named}"), vec![rune::icon(&icons::ASANA, 11.0)]));
    }
    all
}

/// How far the tasks that `t` made have come, along the bottom of its card.
pub fn progress(done: usize, total: usize, width: f32) -> El {
    let share = done as f32 / total.max(1) as f32;
    let ink = if done == total { theme::status(Status::Done) } else { theme::accent() };
    el().w(width).h(3.0).fill(theme::line()).help(format!("{done} of {total} tasks done")).child(el().h(3.0).w(width * share).fill(ink))
}
