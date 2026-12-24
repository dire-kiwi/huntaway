//! A task's automatic review, the rounds of fixes after it, and what was written of its changes
//! (apps/web/src/components/task/Review.tsx).

use std::sync::Arc;

use huntaway_client::logic::badges::{Said, Tone, describe_review, review_said, review_thread};
use huntaway_client::logic::patch;
use huntaway_client::logic::review as rules;
use huntaway_client::logic::turns::{Round, TurnStats, Turns, fix_rounds, has_turns, stats_said, turn_said};
use huntaway_client::model::{ChangeSummary, ReviewerRun, Task};
use rune::tok::TextStyle;
use rune::{Color, El, col, row, spacer, text};
use serde::{Deserialize, Deserializer};
use serde_json::json;

use crate::action::Action;
use crate::details::{error_of, faint, small, small_button};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{badges, icons, markdown, task};

const HEAD: TextStyle = TextStyle::new(13.0, 500.0);

fn mark(tone: Tone, size: f32) -> El {
    match tone {
        Tone::Review => ui::spinner(size, badges::ink(tone)),
        Tone::Good => ui::icon(&icons::CIRCLE_CHECK, size, badges::ink(tone)),
        Tone::Attention => ui::icon(&icons::TRIANGLE_ALERT, size, badges::ink(tone)),
        _ => ui::icon(&icons::CIRCLE_SLASH, size, badges::ink(tone)),
    }
}

fn thread_of<'a>(s: &'a State, t: &TaskRef, id: &str) -> Option<&'a Arc<Task>> {
    s.task(&TaskRef { host: t.host.clone(), id: id.to_owned() })
}

fn opens(t: &TaskRef, id: &str) -> impl Fn(&mut State) + 'static {
    let to = TaskRef { host: t.host.clone(), id: id.to_owned() };
    move |s: &mut State| s.open_task(to.clone())
}

fn thread_button(key: String, title: &str, t: &TaskRef, id: &str) -> El {
    ui::button(key, title, Kind::Ghost, Look { icon: Some(&icons::MESSAGE_SQUARE_TEXT), ..Look::default() }).h(26.0).px(8.0).on_press(opens(t, id))
}

/// What was found, in the reviewer's words.
fn findings(summary: Option<&str>, issues: &[String], running: bool, width: f32) -> Vec<El> {
    let said = summary.filter(|said| !running && !said.is_empty()).map(|said| markdown::view(said, width, false).key("summary"));
    let issue = |(i, said): (usize, &String)| {
        let number = text(format!("{}.", i + 1)).font(type_::SMALL.lh(22.4)).color(theme::faint()).w(20.0);
        row().w_full().child(number).child(col().w(0.0).grow(1.0).child(markdown::view(said, width - 20.0, false)))
    };
    let list = (!issues.is_empty()).then(|| col().key("issues").w_full().gap(8.0).children(issues.iter().enumerate().map(issue)));
    said.into_iter().chain(list).collect()
}

fn said_of(part: &ReviewerRun, thread: Option<&Arc<Task>>) -> Said {
    describe_review(&part.state, part.summary.as_deref(), part.issues.len(), thread.as_slice(), 0, 1)
}

/// One reviewer of several, on a ground of its own. `now` is whether its thread is the one that is open.
fn reviewer(s: &State, t: &TaskRef, part: &ReviewerRun, now: bool, width: f32) -> El {
    let said = said_of(part, thread_of(s, t, &part.thread_id));
    let name = if part.label.is_empty() { "Reviewer" } else { &part.label };
    let open = (!now).then(|| {
        ui::icon_button(format!("review/open/{}", part.thread_id), "Open this reviewer's thread", &icons::MESSAGE_SQUARE_TEXT, 22.0)
            .on_press(opens(t, &part.thread_id))
    });
    let head = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(mark(said.tone, 11.0))
        .child(text(name.to_owned()).font(type_::NAV).color(theme::fg()).shrink().truncate())
        .child(text(said.label).font(type_::FAINT).color(badges::ink(said.tone)))
        .child(spacer())
        .children(open);
    col()
        .key(format!("part/{}", part.thread_id))
        .w_full()
        .padding(10.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, if now { badges::ink(Tone::Review).alpha(0.4) } else { theme::line() })
        .child(head)
        .children(findings(part.summary.as_deref(), &part.issues, part.state == "running", width - 22.0))
}

/// Has the issues sent to the agent once more, when that was done as often as the project lets it.
pub fn more_rounds(s: &State, t: &TaskRef, task: &Task) -> Option<El> {
    let (label, all) = rules::more_rounds(task, s.project_of(task))?;
    let (who, now) = (t.clone(), s.task.of(t, "rounds"));
    let help = format!("Send what the review found to the agent to fix, and review its changes again after each round, up to {all} rounds in all");
    let look = Look { icon: Some(&icons::ROTATE_CW), busy: now.is_some_and(Action::busy), disabled: false };
    let go = small_button("review/more", &label, Kind::Secondary, look)
        .help(help)
        .on_press(move |s: &mut State| task::act(s, &who, "rounds", "tasks.extendReview", json!({ "id": who.id }), |_, _| {}));
    Some(col().key("more").gap(6.0).child(go).children(error_of(now, "")))
}

/// The review of `task`, as its tab and as what stands beside a reviewer's thread, `reading`.
pub fn view(s: &State, t: &TaskRef, task: &Arc<Task>, reading: Option<&str>, width: f32) -> Vec<El> {
    let project = s.project_of(task);
    let mut body = Vec::new();
    let Some(r) = &task.review else {
        body.push(faint("Not reviewed yet. The task's changes are reviewed when its agent finishes."));
        body.push(again(s, t, task, "Review now"));
        return body;
    };
    let said = review_said(&s.board, task, r);
    let ink = badges::ink(said.tone);
    let head = row()
        .key("head")
        .items_center()
        .gap(6.0)
        .child(if r.state == "running" { ui::spinner(12.0, ink) } else { ui::icon(&icons::SCAN_SEARCH, 13.0, ink) })
        .child(text(said.headline).font(HEAD).color(ink))
        .children(r.head.as_ref().map(|h| text(short(h)).font(type_::KEY).color(theme::faint())));
    body.push(head);
    let parts = rules::parts(r);
    if parts.len() > 1 {
        body.extend(parts.iter().map(|p| reviewer(s, t, p, reading == Some(&p.thread_id), width)));
    } else {
        body.extend(findings(r.summary.as_deref(), &r.issues, r.state == "running", width));
    }
    body.extend(rules::sent_said(r, project).map(|said| faint(said).key("sent")));
    let open = (reading.is_none() && parts.len() == 1).then(|| thread_button("review/thread".into(), "Review thread", t, review_thread(r)));
    let more = (r.state != "running" && task.kind == "task").then(|| again(s, t, task, "Review again"));
    body.push(row().key("does").w_full().flex_wrap().gap(8.0).children(open).children(more).children(more_rounds(s, t, task)));
    body.extend(error_of(s.task.of(t, "review"), ""));
    body
}

/// What the review of `task` came to, and what it found: for where tasks are beside each other.
pub fn verdict(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32) -> Vec<El> {
    let Some(r) = &task.review else { return vec![faint("Not reviewed yet")] };
    let said = review_said(&s.board, task, r);
    let ink = badges::ink(said.tone);
    let head = ui::tap(format!("review/verdict/{}", t.id), said.headline.clone())
        .gap(6.0)
        .hover_brightness(1.4)
        .help(format!("{}\n\nClick to open the review thread.", said.title))
        .child(if r.state == "running" { ui::spinner(12.0, ink) } else { ui::icon(&icons::SCAN_SEARCH, 12.0, ink) })
        .child(text(said.headline).font(type_::SMALL).color(ink))
        .on_press(opens(t, review_thread(r)));
    let parts = rules::parts(r);
    let found = if parts.len() > 1 {
        parts.iter().map(|p| reviewer(s, t, p, false, width)).collect()
    } else {
        findings(r.summary.as_deref(), &r.issues, r.state == "running", width)
    };
    std::iter::once(head).chain(found).collect()
}

fn again(s: &State, t: &TaskRef, task: &Task, title: &str) -> El {
    let who = t.clone();
    let look = Look { icon: Some(&icons::SCAN_SEARCH), busy: s.task.of(t, "review").is_some_and(Action::busy), disabled: task.running };
    let go = small_button("review/again", title, Kind::Secondary, look);
    let go = if task.running { go.help("Wait for the agent to finish") } else { go };
    go.on_press(move |s: &mut State| task::act(s, &who, "review", "tasks.review", json!({ "id": who.id }), |_, _| {}))
}

pub fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// The Review tab.
pub fn tab(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32) -> El {
    let inner = width.min(760.0) - 48.0;
    ui::scroller("review")
        .w_full()
        .grow(1.0)
        .items_center()
        .child(col().w(inner + 48.0).padding(24.0).gap(14.0).children(view(s, t, task, None, inner)).children(rounds(s, t, task, inner)))
}

// The rounds of fixes

/// What each round of fixes changed.
fn rounds(s: &State, t: &TaskRef, task: &Task, width: f32) -> Option<El> {
    if !has_turns(task) {
        return None;
    }
    let turns = s.read_as::<Turns>(&t.host, "checkpoints.turns", json!({ "task_id": t.id }), None);
    let all = fix_rounds(&turns.is()?.turns);
    let title = text("What each round of fixes changed").font(HEAD).color(theme::fg());
    (!all.is_empty()).then(|| col().key("rounds").w_full().pt(8.0).gap(8.0).child(title).children(all.iter().map(|r| round(s, t, r, width))))
}

/// The files of a diff that came as text.
fn files<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<patch::File>, D::Error> {
    Ok(patch::parse(&String::deserialize(from)?))
}

/// The answer of `checkpoints.turnDiff`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct TurnDiff {
    #[serde(deserialize_with = "files")]
    patch: Vec<patch::File>,
    too_large: bool,
    stats: TurnStats,
    excluded: Vec<String>,
}

fn round(s: &State, t: &TaskRef, r: &Round, _: f32) -> El {
    let at = format!("round/{}", r.first.n);
    let from = r.first.before_n.filter(|_| r.first.diff && r.last.diff);
    let open = from.is_some() && s.task.toggled.contains(&at);
    let read = from.filter(|_| open).map(|from| {
        let what = json!({ "task_id": t.id, "from": from, "to": r.last.n });
        s.read_as::<TurnDiff>(&t.host, "checkpoints.turnDiff", what, None)
    });
    let diff = read.as_ref().and_then(|d| d.is());
    let stat = match diff {
        Some(diff) => stats_said(&diff.stats),
        None if r.turns == 1 => turn_said(&r.last),
        None => format!("{} turns", r.turns),
    };
    let stat = if r.last.stale { format!("{stat} · rewound") } else { stat };
    let toggles = at.clone();
    let head = ui::tap(at.clone(), format!("Round {}", r.round))
        .a11y_selected(open)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .hover(theme::hover())
        .disabled(from.is_none())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .child(text(format!("Round {}", r.round)).font(type_::NAV).color(theme::fg()))
        .child(text(stat).font(type_::FAINT).color(theme::faint()).w(0.0).grow(1.0).truncate())
        .child(text(s.zone.date_time(&r.last.at)).font(type_::FAINT).color(theme::faint()))
        .on_press(move |s: &mut State| s.task.toggle(&toggles));
    let head = if from.is_none() { head.help("There are no checkpoints from around this round") } else { head };
    let shape = col().key(format!("of/{at}")).w_full().radius(8.0).clip_rounded(8.0).border(1.0, theme::line()).border_layout().child(head);
    if !open {
        return shape;
    }
    let body = match (diff, read.as_ref().and_then(|d| d.refused())) {
        (Some(d), _) => {
            let out = (!d.excluded.is_empty()).then(|| {
                let n = huntaway_client::logic::badges::plural(d.excluded.len(), "file");
                faint(format!("Left out: {n} git brought in (a merge, pull or rebase).")).help(d.excluded.join("\n"))
            });
            let shown = if d.too_large { faint("The diff is too big to show here.") } else { crate::patch::view(s, &at, &d.patch, "No changes in this round") };
            col().w_full().gap(8.0).children(out).child(shown)
        }
        (None, Some(why)) => ui::error_text(why),
        (None, None) => ui::spinner(12.0, theme::faint()),
    };
    shape.child(ui::line()).child(col().key("diff").w_full().padding(10.0).child(body))
}

// What was written of the changes

fn summary(s: &State, t: &TaskRef, task: &Task, one: &ChangeSummary, several: bool, link: bool, width: f32) -> El {
    let running = one.state == "running";
    let waits = running && thread_of(s, t, &one.thread_id).is_some_and(|t| t.running && t.attention_reason.is_some());
    let (said, ink) = match one.state.as_str() {
        "running" if waits => ("The summarizer is waiting for you", badges::ink(Tone::Review)),
        "running" => ("Summarising the changes…", badges::ink(Tone::Review)),
        "done" => ("Summary of the changes", theme::muted()),
        "failed" => ("Summary failed", theme::faint()),
        _ => ("Summary stopped", theme::faint()),
    };
    let dim = |what: String| text(what).font(type_::FAINT).color(theme::faint());
    let names = [one.name.as_ref(), Some(&one.label)].into_iter().flatten().filter(|n| !n.is_empty()).map(|n| dim(format!("· {n}")));
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(if running { ui::spinner(12.0, ink) } else { ui::icon(&icons::FILE_TEXT, 12.0, ink) })
        .child(text(said).font(HEAD).color(ink))
        .children(names)
        .children(one.head.as_ref().map(|h| text(short(h)).font(type_::KEY).color(theme::faint())));
    let tags = one.skills.iter().map(String::as_str).chain(one.custom_prompt.then_some("own prompt"));
    let tags: Vec<El> = tags.map(|k| ui::tag(k, theme::muted(), theme::hover())).collect();
    let stale = rules::is_stale(task, one)
        .then(|| text("The agent has changed the work since this summary was written.").font(type_::SMALL).color(theme::amber_ink()).w_full().wrap());
    let inside = if several { width - 22.0 } else { width };
    let words = one.text.as_ref().filter(|said| !running && !said.is_empty()).map(|said| markdown::view(said, inside, false).key("said"));
    let shape = col()
        .key(format!("summary/{}", one.thread_id))
        .w_full()
        .gap(8.0)
        .child(head)
        .children((!tags.is_empty()).then(|| row().key("tags").flex_wrap().gap(6.0).children(tags)))
        .children(stale.map(|e| e.key("stale")))
        .children(words)
        .children(link.then(|| row().key("open").child(thread_button(format!("summary/open/{}", one.thread_id), "Summary thread", t, &one.thread_id))));
    if several { shape.padding(10.0).radius(8.0).border(1.0, theme::line()) } else { shape }
}

/// What was written of the changes of `task`: by the summarizer whose thread is `reading`, or by all.
pub fn summaries(s: &State, t: &TaskRef, task: &Arc<Task>, reading: Option<&str>, width: f32) -> Vec<El> {
    let all = &task.summaries;
    let several = all.len() > 1 && reading.is_none();
    let mut body: Vec<El> =
        all.iter().filter(|one| reading.is_none_or(|id| one.thread_id == id)).map(|one| summary(s, t, task, one, several, reading.is_none(), width)).collect();
    if body.is_empty() {
        let auto = s.project_of(task).and_then(|p| p.auto_summary) != Some(false);
        body.push(faint(if auto {
            "No summary yet. An agent summarises the changes here once the task's review passes."
        } else {
            "No summary yet. This project doesn't summarise changes automatically (Settings → Review)."
        }));
    }
    if !all.iter().any(|one| one.state == "running") && task.kind == "task" {
        let who = t.clone();
        let look = Look { icon: Some(&icons::FILE_TEXT), busy: s.task.of(t, "summary").is_some_and(Action::busy), disabled: task.running };
        let title = match all.len() {
            0 => "Summarise now",
            1 => "Summarise again",
            _ => "Summarise all again",
        };
        let go = small_button("summary/again", title, Kind::Secondary, look);
        let go = if task.running { go.help("Wait for the agent to finish") } else { go };
        body.push(
            row().key("again").child(go.on_press(move |s: &mut State| task::act(s, &who, "summary", "tasks.summarize", json!({ "id": who.id }), |_, _| {}))),
        );
    }
    body.extend(error_of(s.task.of(t, "summary"), ""));
    body
}

/// The line over a thread that says what was written of the changes, and unfolds it.
pub fn summary_bar(s: &State, t: &TaskRef, task: &Arc<Task>, width: f32) -> Option<El> {
    const AT: &str = "summary/bar";
    if !rules::has_summary(task, s.project_of(task)) {
        return None;
    }
    let open = s.task.toggled.contains(AT);
    let (said, stale, first) = rules::summary_said(task);
    let running = task.summaries.iter().any(|one| one.state == "running");
    let ink = if running { badges::ink(Tone::Review) } else { theme::muted() };
    let dim = |what: String| text(what).font(type_::SMALL).color(theme::faint());
    let head = ui::tap(AT, if open { "Fold the summary" } else { "Show the summary of the changes" })
        .a11y_selected(open)
        .w_full()
        .h(32.0)
        .px(16.0)
        .gap(6.0)
        .hover(theme::hover())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()))
        .child(if running { ui::spinner(12.0, ink) } else { ui::icon(&icons::FILE_TEXT, 12.0, ink) })
        .child(text(said).font(type_::SMALL).color(if first.is_empty() { ink } else { theme::fg() }))
        .children(stale.then(|| text("· out of date").font(type_::SMALL).color(theme::amber_ink())))
        .children((!open && !first.is_empty()).then(|| dim(format!("· {first}")).w(0.0).grow(1.0).truncate()))
        .on_press(|s: &mut State| s.task.toggle(AT));
    let inner = width.min(760.0) - 48.0;
    let body = open.then(|| {
        let all = col().w(inner).py(12.0).gap(12.0).children(summaries(s, t, task, None, inner));
        ui::scroller("summary/scroll").w_full().max_h(360.0).items_center().child(all)
    });
    Some(col().key("summary").w_full().fill(theme::panel().alpha(0.5)).child(head).children(body).child(ui::line()))
}

// A reviewer's own thread

/// What a thread of a task is for: a review of it, a summary of it, or a workflow's step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Review,
    Summary,
    Step,
}

pub fn kind(t: &Task) -> Option<Of> {
    (t.kind == "review").then_some(match t.task_type.as_deref() {
        Some("summary") => Of::Summary,
        Some("workflow") => Of::Step,
        _ => Of::Review,
    })
}

pub fn parent(s: &State, t: &Task) -> Option<Arc<Task>> {
    s.task(&TaskRef { host: t.host_id.clone(), id: t.parent_id.clone()? }).cloned()
}

/// What stands in the header of such a thread, in place of its title.
pub fn title(s: &State, t: &Task) -> String {
    match kind(t) {
        Some(Of::Summary) => "Summary".into(),
        Some(Of::Review) => {
            let of = parent(s, t).and_then(|p| p.review.clone()).filter(|r| r.reviewers.len() > 1);
            let label = of.and_then(|r| r.reviewers.into_iter().find(|p| p.thread_id == t.id)).map(|p| p.label);
            label.filter(|l| !l.is_empty()).map_or_else(|| "Review".into(), |l| format!("Review · {l}"))
        }
        _ => t.title.clone(),
    }
}

/// Beside such a thread: the task it is of, and what came of it.
pub fn aside(s: &State, task: &Arc<Task>, width: f32) -> Option<El> {
    let of = kind(task)?;
    let parent = parent(s, task)?;
    let to = TaskRef::of(&parent);
    let (over, latest, by) = match of {
        Of::Review => ("Reviewing", "Latest review", "Reviewer"),
        Of::Summary => ("Summarising", "Latest summary", "Summarizer"),
        Of::Step => ("Working on", "", "Agent"),
    };
    let inner = width - 32.0;
    let go = to.clone();
    let of_what = ui::tap("review/parent", format!("{} {}", parent.key, parent.title))
        .w_full()
        .gap(6.0)
        .items_start()
        .hover_brightness(1.4)
        .child(text(parent.key.clone()).font(type_::KEY.lh(18.0)).color(theme::faint()))
        .child(text(parent.title.clone()).font(type_::BODY).color(theme::fg()).w(0.0).grow(1.0).wrap())
        .on_press(move |s: &mut State| s.open_task(go.clone()));
    let branch = parent.branch.as_ref().map(|b| {
        let name = text(b.clone()).font(type_::KEY).color(theme::muted()).w(0.0).grow(1.0).truncate();
        row().w_full().items_center().gap(5.0).child(ui::icon(&icons::GIT_BRANCH, 11.0, theme::faint())).child(name)
    });
    let found = match of {
        Of::Review => view(s, &to, &parent, Some(&task.id), inner),
        Of::Summary => summaries(s, &to, &parent, Some(&task.id), inner),
        Of::Step => Vec::new(),
    };
    let cost = if task.cost_usd > 0.0 { format!("${:.2}", task.cost_usd) } else { "—".into() };
    let session = task.session_id.clone().unwrap_or_else(|| "—".into());
    Some(
        ui::scroller("review/aside")
            .w(width)
            .h_full()
            .fill(theme::panel().alpha(0.5))
            .child(crate::details::section(over, std::iter::once(of_what).chain(branch).collect()))
            .children((!found.is_empty()).then(|| crate::details::section(latest, found)))
            .children(crate::agents::section(s, &TaskRef::of(task)))
            .child(crate::details::section(
                by,
                vec![crate::details::fact("Cost", small(cost)), crate::details::fact("Session", small(session).wrap_anywhere().selectable(true))],
            )),
    )
}

/// The dot on the tab while a review goes on or once it found something.
pub fn dot(s: &State, task: &Task) -> Option<Color> {
    let r = task.review.as_ref().filter(|_| huntaway_client::logic::badges::shows_review(task))?;
    let tone = review_said(&s.board, task, r).tone;
    matches!(tone, Tone::Review | Tone::Attention).then(|| badges::ink(tone))
}
