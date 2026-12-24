//! The subagents of a task's thread (apps/web/src/components/task/thread/subagents.tsx, layout/AgentsPill.tsx).

use std::rc::Rc;

use huntaway_client::logic::agents::{Fate, Subagent, counts_said, lineage, listed};
use huntaway_client::logic::timeline::Line;
use huntaway_client::model::Status;
use rune::tok::TextStyle;
use rune::{Align, El, Side, Tx, col, el, row, spacer, text};

use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::{details, icons, markdown, task, thread, tools, ui};

/// The subagents of the open task, once its thread is there.
pub fn of(s: &State, t: &TaskRef) -> Rc<Vec<Subagent>> {
    let running = s.task(t).is_some_and(|task| task.running);
    s.threads.get(t).map(|view| s.thread.subagents(view, running)).unwrap_or_default()
}

/// The one whose thread is read in place of the task's.
pub fn viewed(s: &State, t: &TaskRef) -> Option<Subagent> {
    let id = s.thread.viewing(t)?;
    of(s, t).iter().find(|a| a.id == id).cloned()
}

fn small(said: impl Into<String>) -> El {
    text(said.into()).font(TextStyle::new(11.5, 400.0)).color(theme::faint())
}

/// How it is getting on. `compact` leaves out what it is at.
pub fn badge(a: &Subagent, compact: bool) -> El {
    let busy = theme::status(Status::InProgress);
    let end = match a.fate {
        Fate::Running if a.asks => {
            let ink = theme::status(Status::NeedsAttention);
            vec![text("needs approval").font(TextStyle::new(11.5, 400.0)).color(ink), ui::icon(&icons::SHIELD_QUESTION_MARK, 12.0, ink)]
        }
        Fate::Running => {
            let at = a.activity.as_ref().filter(|_| !compact).map(|at| small(at.clone()).max_w(260.0).truncate());
            at.into_iter().chain([ui::spinner(12.0, busy)]).collect()
        }
        Fate::Completed => a.took().map(small).into_iter().chain([ui::icon(&icons::CHECK, 12.0, theme::green())]).collect(),
        Fate::Failed => vec![text("failed").font(TextStyle::new(11.5, 400.0)).color(theme::red()), ui::icon(&icons::X, 12.0, theme::red())],
        Fate::Stopped => vec![small("stopped"), ui::icon(&icons::SQUARE, 9.0, theme::faint())],
    };
    let back = a.background.then(|| ui::tag("background", theme::muted(), theme::hover()));
    row().key("badge").items_center().gap(6.0).children(back).children(end)
}

/// Reads its thread in place of the task's.
pub fn show(s: &mut State, t: &TaskRef, id: Option<&str>) {
    s.thread.view(t, id.map(str::to_owned));
    if s.open.as_ref() == Some(t) {
        s.task.tab = Some(task::Tab::Thread);
    }
}

fn lines(s: &State, t: &TaskRef, all: &[Subagent]) -> Vec<El> {
    let viewing = s.thread.viewing(t);
    let line = |a: &Subagent| {
        let on = viewing == Some(a.id.as_str());
        let more = [a.agent_type.clone(), a.model.clone(), a.activity.clone().filter(|_| a.running())];
        let more = more.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let words = col()
            .w(0.0)
            .grow(1.0)
            .child(text(a.title()).font(type_::SMALL).color(theme::fg()).w_full().truncate())
            .children((!more.is_empty()).then(|| text(more).font(type_::FAINT).color(theme::faint()).w_full().truncate()));
        let (t, id) = (t.clone(), a.id.clone());
        ui::tap(format!("agents/{}", a.id), a.title())
            .a11y_selected(on)
            .w_full()
            .px(8.0)
            .py(5.0)
            .gap(8.0)
            .radius(6.0)
            .fill(if on { theme::hover() } else { rune::Color::TRANSPARENT })
            .hover(theme::hover())
            .child(ui::icon(&icons::BOT, 13.0, theme::muted()))
            .child(words)
            .child(badge(a, true))
            .on_press(move |s: &mut State| {
                if matches!(s.over, Some(Over::Agents(_))) {
                    s.over = None;
                }
                show(s, &t, Some(&id));
            })
    };
    listed(all).into_iter().map(line).collect()
}

/// The subagents in the column of what matters.
pub fn section(s: &State, t: &TaskRef) -> Option<El> {
    let all = of(s, t);
    let count = small(counts_said(&all));
    (!all.is_empty()).then(|| details::folding(s, "subagents", "Subagents", true, Some(count), || vec![col().w_full().children(lines(s, t, &all))]))
}

const PILL: &str = "task/agents-trigger";

/// The header's button that lists them, where that column isn't.
pub fn pill(s: &State, t: &TaskRef) -> Option<El> {
    let all = of(s, t);
    let busy = all.iter().any(Subagent::running);
    let who = t.clone();
    let progress = theme::status(Status::InProgress);
    (!all.is_empty()).then(|| {
        ui::tap(PILL, "Agents")
            .h(26.0)
            .px(8.0)
            .gap(6.0)
            .radius(6.0)
            .border(1.0, if busy { progress.alpha(0.4) } else { theme::line() })
            .hover(theme::hover())
            .help("Subagents in this thread")
            .child(if busy { ui::spinner(12.0, progress) } else { ui::icon(&icons::BOT, 13.0, theme::muted()) })
            .child(text("Agents").font(type_::SMALL).color(if busy { theme::fg() } else { theme::muted() }))
            .child(small(counts_said(&all)))
            .child(ui::icon(&icons::CHEVRON_DOWN, 11.0, theme::faint()))
            .on_press(move |s: &mut State| s.over = Some(Over::Agents(who.clone())))
    })
}

pub fn menu(s: &State, t: &TaskRef) -> El {
    let list = ui::scroller("agents/list").max_h(384.0).children(lines(s, t, &of(s, t)));
    ui::popover("agents/menu", PILL, Side::Bottom, Align::End, 384.0).role("dialog").label("Subagents").modal_tx(true, State::close_over).child(list)
}

fn about(a: &Subagent, kind: bool) -> Option<El> {
    let bits: Vec<String> = [kind.then(|| a.kind().to_owned()), a.model.clone(), a.uses_said()].into_iter().flatten().collect();
    (!bits.is_empty()).then(|| text(bits.join(" · ")).key("about").font(type_::FAINT).color(theme::faint()))
}

/// What it did and what came of it, after its lines.
pub fn ending(a: &Subagent, spoke: bool, width: f32) -> Option<El> {
    let report = a.report().filter(|r| !r.trim().is_empty());
    let e = match a.fate {
        Fate::Running => thread::at_work(a.activity.as_deref().unwrap_or("Working…")),
        Fate::Failed if a.call.result.is_some() => tools::code(&a.call.result.as_ref()?.content, true),
        _ if !spoke && report.is_some() => markdown::view(&report?, width, false),
        Fate::Stopped if report.is_none() => text("Stopped before it finished.").font(type_::SMALL.italic()).color(theme::faint()),
        _ => return None,
    };
    Some(e.key("ending"))
}

pub fn spoke(lines: &[(Line, u64)]) -> bool {
    lines.iter().any(|(l, _)| matches!(l, Line::Text(_)))
}

/// What its own thread starts with: what it is, and what it was asked.
pub fn opening(a: &Subagent) -> El {
    let asked = (!a.prompt.is_empty()).then(|| {
        let words = text(a.prompt.clone()).font(type_::BUBBLE.italic()).color(theme::muted()).wrap_anywhere().selectable(true).shrink();
        let shape = row().max_w_frac(0.85).shrink().px(14.0).py(8.0).corners([16.0, 16.0, 6.0, 16.0]).border(1.0, theme::line()).child(words);
        row().key("asked").w_full().justify_end().child(shape)
    });
    col().w_full().gap(12.0).children(about(a, true)).children(asked)
}

/// Where its thread is: under the task's, and under those of the subagents that started it.
pub fn bar(s: &State, t: &TaskRef, a: &Subagent) -> El {
    let all = of(s, t);
    let to = |id: Option<String>| {
        let t = t.clone();
        move |s: &mut State| show(s, &t, id.as_deref())
    };
    let chevron = || ui::icon(&icons::CHEVRON_RIGHT, 12.0, theme::faint());
    let word = |key: String, label: String| {
        let words = text(label.clone()).font(type_::SMALL).color(theme::muted()).max_w(180.0).truncate();
        ui::tap(key, label).hover_brightness(1.4).child(words)
    };
    let outer: Vec<El> = lineage(&all, &a.id)
        .into_iter()
        .skip(1)
        .rev()
        .map(|o| {
            let go = word(format!("agent/to/{}", o.id), o.title()).on_press(to(Some(o.id.clone())));
            row().key(o.id.clone()).items_center().gap(6.0).child(chevron()).child(go)
        })
        .collect();
    let back = if a.parent.is_some() { "Back to the subagent that started it" } else { "Back to the main thread (Esc)" };
    let (who, id) = (t.clone(), a.id.clone());
    let find = ui::tap("agent/find", "Show in thread")
        .gap(4.0)
        .hover_brightness(1.4)
        .help("Show where it is in the main thread")
        .child(ui::icon(&icons::LOCATE_FIXED, 12.0, theme::muted()))
        .child(text("Show in thread").font(type_::SMALL).color(theme::muted()))
        .on_press(move |s: &mut State, tx: &mut Tx| reveal(s, &who, &id, tx));
    let line = row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .items_center()
        .child(ui::icon_button("agent/back", back, &icons::ARROW_LEFT, 24.0).on_press(to(a.parent.clone())))
        .child(word("agent/main".into(), "Main thread".into()).on_press(to(None)))
        .children(outer)
        .child(chevron())
        .child(ui::icon(&icons::BOT, 13.0, theme::muted()))
        .child(text(a.title()).key("title").font(type_::SMALL).color(theme::fg()).shrink().truncate())
        .child(spacer())
        .child(badge(a, true))
        .child(find);
    col().key("agent/bar").w_full().child(line).child(ui::line())
}

/// Shows where a subagent is in the task's thread, with those around it unfolded.
fn reveal(s: &mut State, t: &TaskRef, id: &str, tx: &mut Tx) {
    let all = of(s, t);
    show(s, t, None);
    let line = lineage(&all, id);
    let Some(outer) = line.last() else { return };
    let around = line.iter().skip(1).map(|a| a.id.clone());
    if let Some(at) = thread::unfold(s, t, &outer.id, around) {
        tx.scroll_center_highlight_in(thread::list_key(t), at, format!("tool/{id}"));
    }
}

/// Back from a subagent's thread to the one that started it. False when the task's own is read.
pub fn back(s: &mut State, t: &TaskRef) -> bool {
    let Some(a) = viewed(s, t).filter(|_| s.task.tab.as_ref().is_none_or(|tab| *tab == task::Tab::Thread)) else { return false };
    show(s, t, a.parent.as_deref());
    true
}

/// A subagent among the calls of the thread it was started in.
pub fn line(s: &State, t: &TaskRef, a: &Subagent, width: f32) -> El {
    let open = s.thread.open(t, &a.id);
    let (who, id) = (t.clone(), a.id.clone());
    let key = format!("tool/{}", a.id);
    let head = ui::tap(key.clone(), format!("{} {}", a.kind(), a.title()))
        .expanded(open)
        .w(0.0)
        .grow(1.0)
        .h(27.0)
        .gap(8.0)
        .px(8.0)
        .radius(4.0)
        .hover(theme::hover())
        .child(ui::icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 12.0, theme::faint()).key("fold"))
        .child(ui::icon(&icons::BOT, 13.0, theme::muted()).key("glyph"))
        .child(text(a.kind().to_owned()).font(type_::TOOL).color(theme::muted()))
        .child(text(a.title()).font(type_::TOOL).color(theme::fg()).w(0.0).grow(1.0).truncate())
        .child(badge(a, false))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.keep_on_screen(key.clone());
            thread::toggle(s, &who, &id);
        });
    let (who, id) = (t.clone(), a.id.clone());
    let go =
        ui::icon_button(format!("agent/open/{}", a.id), "Open its thread", &icons::MAXIMIZE_2, 22.0).on_press(move |s: &mut State| show(s, &who, Some(&id)));
    let head = row().w_full().items_center().gap(4.0).child(head).child(go);
    let body = open.then(|| {
        let inner = width - 44.0;
        let (lines, spoke) = thread::inside(s, t, a, inner);
        let prompt = (!a.prompt.is_empty()).then(|| {
            let at = format!("{}/prompt", a.id);
            thread::folded(t, &at, "Prompt", &icons::FILE_TEXT, &a.prompt, s.thread.open(t, &at)).key("prompt")
        });
        let inside = col().w(0.0).grow(1.0).gap(12.0).children(about(a, false)).children(prompt).children(lines).children(ending(a, spoke, inner));
        row().key("body").w_full().pl(14.0).pr(8.0).pt(4.0).pb(8.0).gap(12.0).child(el().w(2.0).radius(1.0).fill(theme::line())).child(inside)
    });
    col().key(a.id.clone()).w_full().px(4.0).child(head).children(body)
}
