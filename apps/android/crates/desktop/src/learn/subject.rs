//! A subject's own page (apps/web/src/components/learning/SubjectPage.tsx): its thread with its objectives beside it, or
//! what was asked and answered once the thread is gone.

use std::rc::Rc;

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::learning::{Detail, Objective, Question, Subject, kind_said};
use huntaway_client::logic::models as rules;
use huntaway_client::logic::sidebar::profile_of;
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Tx, col, el, row, spacer, text};
use serde_json::json;

use super::{Whose, bar, detail, facts, guide, is_on, level_ink, new, pill, status, visit};
use crate::cards::{self, Marked};
use crate::confirm::{self, Confirm};
use crate::form::{At, Named};
use crate::gallery::{crumb, frame};
use crate::page::Page;
use crate::reads::{Answer, Got};
use crate::settings::{self, help};
use crate::state::{State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown, tools};

const DONT_KNOW: &str = "I don't know";
const BUILD: &str = "subject/build-model";

#[derive(Default)]
pub struct Ui {
    /// What the model of a subject's guide was changed to, until its host has it.
    building: Option<Building>,
}

struct Building {
    host: String,
    subject: String,
    was: Named,
    now: Named,
    /// It is being written: the field was asked for, and was in it.
    asked: bool,
    entered: bool,
}

/// Whether the page is the one of the subject that `task` teaches.
pub fn is_shown(s: &State, task: &Task) -> bool {
    matches!(&s.page, Page::Subject { host, id, .. } if *host == task.host_id && task.learning_subject_id.as_ref() == Some(id))
}

/// The guide, on the tab that its thread has for it.
pub fn guide(s: &State, task: &Task, width: f32, cx: &mut Cx<State>) -> El {
    let Page::Subject { guide: page, .. } = &s.page else { return col() };
    let id = task.learning_subject_id.as_deref().unwrap_or_default();
    match detail(s, &task.host_id, id) {
        Got::Is(of) => guide::view(s, &task.host_id, &of.subject, page.as_deref().unwrap_or_default(), width, cx),
        Got::Refused(why) => col().padding(24.0).child(ui::error_text(&why)),
        Got::Asking => col().w(width).padding(24.0).items_center().child(ui::spinner(16.0, theme::accent())),
    }
}

/// Beside its thread, or in the tab that has it in a narrow window.
pub fn beside(s: &State, task: &Task, width: f32) -> El {
    let id = task.learning_subject_id.as_deref().unwrap_or_default();
    let body = match detail(s, &task.host_id, id) {
        Got::Is(of) => aside(s, &task.host_id, &of, width),
        Got::Refused(why) => col().padding(16.0).child(ui::error_text(&why)),
        Got::Asking => col().w_full().padding(24.0).items_center().child(ui::spinner(16.0, theme::accent())),
    };
    ui::scroller("subject/aside").w(width).h_full().child(body)
}

/// The page while there is no thread to show.
pub fn view(s: &State, whose: &Whose, host: &str, id: &str, page: Option<&str>, width: f32, cx: &mut Cx<State>) -> El {
    let got = detail(s, host, id);
    // Refused, a subject that isn't there is told from others by its tag.
    let gone =
        matches!(s.read(host, "learning.subject", json!({ "id": id }), None), Answer::Got(a) if a.as_ref().as_ref().is_err_and(|why| why.tag == "NotFound"));
    let of = got.is().filter(|_| is_on(s) && !gone);
    let crumb_said = match whose {
        Whose::Project { host, id } => s.project(host, id).map_or("Project", |p| p.name.as_str()),
        Whose::Profile(name) => name.as_str(),
    };
    let back = whose.page();
    let title = of.map_or("Subject", |d| d.subject.name.as_str());
    let head = crumb(&format!("{crumb_said} · Learn"), move |s| s.visit(back.clone()), &icons::GRADUATION_CAP, title);
    let asked = of.filter(|_| page.is_some()).map(|_| {
        let (whose, host, id) = (whose.clone(), host.to_owned(), id.to_owned());
        ui::button("subject/asked", "What was asked", Kind::Ghost, Look::default()).on_press(move |s: &mut State| visit(s, &whose, &host, &id, None))
    });
    if let (Some(of), Some(page)) = (of, page) {
        return frame(head, Vec::from_iter(asked), guide::view(s, host, &of.subject, page, width, cx), width);
    }
    let said = |said: &str| text(said.to_owned()).font(type_::BODY).color(theme::muted()).w_full().wrap();
    let wide = (width - 48.0).min(576.0);
    let body = match &got {
        _ if !is_on(s) => vec![said("Learning is an experiment: switch it on in Settings → Experiments.")],
        _ if gone => {
            let back = whose.page();
            let to =
                ui::button("subject/back", "Back to the Learn page", Kind::Secondary, Look::default()).on_press(move |s: &mut State| s.visit(back.clone()));
            vec![said("This subject isn't there any more."), to]
        }
        Got::Refused(why) => vec![ui::error_text(why)],
        Got::Asking => vec![said("Loading the subject…")],
        Got::Is(of) if of.subject.task_id.is_some() => vec![said("Loading the subject…")],
        Got::Is(of) => vec![said("Its thread was deleted: what was asked and answered is kept here."), aside(s, host, of, wide)],
    };
    let body = ui::scroller("subject").items_center().child(col().w(wide).py(24.0).gap(16.0).items_start().children(body));
    frame(head, Vec::new(), body, width)
}

fn section(title: &str, lines: impl IntoIterator<Item = El>) -> El {
    let name = ui::group(title);
    col().key(format!("section/{title}")).role("region").label(title.to_owned()).w_full().gap(4.0).child(name).children(lines)
}

fn small(said: impl Into<String>, ink: Color) -> El {
    text(said.into()).font(type_::FAINT).color(ink)
}

/// Something that is folded away under what it is called.
fn folded(s: &State, key: String, title: &str, body: impl FnOnce() -> El) -> El {
    let open = s.learn.open.contains(&key);
    let glyph = if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT };
    let turned = key.clone();
    let head = ui::tap(format!("{key}/turn"), title.to_owned()).expanded(open).gap(4.0).hover_brightness(1.3);
    let head = head.child(ui::icon(glyph, 12.0, theme::faint())).child(text(title.to_owned()).font(type_::SMALL).color(theme::faint()));
    let head = head.on_press(move |s: &mut State| s.learn.turn(&turned));
    col().key(key).w_full().items_start().gap(6.0).child(head).children(open.then(body))
}

fn aside(s: &State, host: &str, of: &Detail, width: f32) -> El {
    let subject = &of.subject;
    let inner = width - 32.0;
    let whose = match &subject.project_id {
        Some(id) => Whose::Project { host: host.to_owned(), id: id.clone() },
        None => Whose::Profile(profile_of(&s.board, host, &subject.profile_id).unwrap_or_default().to_owned()),
    };
    let name = text(subject.name.clone()).role("heading").font(type_::TITLE).color(theme::fg()).w(0.0).grow(1.0).truncate().help(subject.name.clone());
    let covers = (!subject.scope.is_empty()).then(|| {
        folded(s, format!("covers/{}", subject.id), "What it covers", || {
            text(subject.scope.clone()).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::muted()).w_full().wrap().selectable(true)
        })
    });
    let summary = subject.summary.as_ref().filter(|said| !said.is_empty()).map(|said| {
        let title = if subject.is_known() { "How you finished" } else { "Where you stopped" };
        let card = col().key("summary").w_full().px(12.0).py(8.0).gap(4.0).radius(6.0).border(1.0, theme::line());
        card.child(small(title, theme::faint())).child(markdown::view(said, inner - 26.0, false))
    });
    let top = col()
        .key("about")
        .w_full()
        .gap(8.0)
        .child(row().w_full().items_center().gap(8.0).child(name).child(status(subject)))
        .child(bar(subject.levels, inner))
        .child(row().key("facts").w_full().flex_wrap().items_center().gap(12.0).children(facts(s, &whose, host, subject)))
        .children(build_model(s, host, subject))
        .children(covers)
        .children(summary);
    let (retired, current): (Vec<_>, Vec<_>) = of.objectives.iter().partition(|o| o.retired);
    let line = |o: &&Objective| objective(s, o, &of.questions, inner);
    let objectives = if current.is_empty() {
        vec![text("None yet: the agent proposes them at the first sitting.").font(type_::SMALL).color(theme::faint()).w_full().wrap()]
    } else {
        current.iter().map(line).collect()
    };
    let finals: Vec<El> = of.questions.iter().filter(|q| q.last).map(|q| question(s, q, false, inner)).collect();
    let finals = (!finals.is_empty()).then(|| section("Final task", finals));
    let old = (!retired.is_empty()).then(|| {
        folded(s, format!("retired/{}", subject.id), &format!("Retired ({})", retired.len()), || {
            col().w_full().gap(4.0).opacity(0.7).children(retired.iter().map(line))
        })
    });
    let (of, on) = (subject.clone(), host.to_owned());
    let remove = ui::button("subject/remove", "Remove subject", Kind::Danger, Look { icon: Some(&icons::TRASH_2), ..Look::default() })
        .on_press(move |s: &mut State| remove(s, &on, &of, &whose));
    col()
        .key("subject")
        .w(width)
        .padding(16.0)
        .gap(16.0)
        .child(top)
        .child(section("Objectives", objectives))
        .children(finals)
        .children(old)
        .child(ui::line().key("end"))
        .child(row().key("foot").child(remove))
}

fn remove(s: &mut State, host: &str, of: &Subject, whose: &Whose) {
    let more = if of.guide_at.is_some() { "\n\nIts guide, and what you asked on it, go with it." } else { "" };
    let to = whose.page();
    confirm::ask(
        s,
        Confirm {
            title: format!("Remove {}?", of.name),
            body: format!("Its thread, its objectives and every question asked on it are deleted. The other subjects are left as they are.{more}"),
            does: "Remove",
            host: host.to_owned(),
            method: "learning.remove",
            payload: json!({ "id": of.id }),
            then: Box::new(move |s, _| {
                s.reread(&["learning.subjects"]);
                s.visit(to.clone());
            }),
        },
    );
}

/// With what its guide and its questions are made: another model than its thread's, where the agent can hand it that.
fn build_model(s: &State, host: &str, of: &Subject) -> Option<El> {
    let task = s.task(&TaskRef { host: host.to_owned(), id: of.task_id.clone()? })?;
    if !new::builds(rules::config_of(&s.board, task)) {
        return None;
    }
    let kept = Named::of(of.build_model.as_deref().unwrap_or_default());
    let now = s.learn.subject.building.as_ref().filter(|b| b.subject == of.id).map_or(&kept, |b| &b.now);
    let (on, id, was) = (host.to_owned(), of.id.clone(), kept.clone());
    let at: At<Named> = Rc::new(move |s| {
        let building = &mut s.learn.subject.building;
        if building.as_ref().is_none_or(|b| b.subject != id) {
            let (was, now) = (was.clone(), was.clone());
            *building = Some(Building { host: on.clone(), subject: id.clone(), was, now, asked: false, entered: false });
        }
        building.as_mut().map(|b| &mut b.now)
    });
    let picker = new::build_model(BUILD, now, at);
    let label = text("Guide and questions").font(type_::SMALL).color(theme::muted());
    let said = format!("{} A change applies from the thread's next turn.", new::BUILD_MODEL);
    let line = row().w_full().items_center().gap(6.0).child(label).child(picker.w(0.0).grow(1.0)).child(help("Guide and questions", said));
    let failed = settings::refused(s, BUILD);
    Some(col().key("build").w_full().gap(4.0).child(line).children(failed))
}

/// Saves the model once it is picked, or once the field it is written in is left.
pub fn follow(s: &mut State, tx: &mut Tx) -> bool {
    let Some(b) = s.learn.subject.building.as_mut() else { return false };
    if b.now.is_written() {
        if !b.asked {
            b.asked = true;
            tx.focus_when_shown(format!("{BUILD}/name"), true);
            return false;
        }
        let on = tx.text_focused();
        b.entered |= on;
        if on || !b.entered {
            return false;
        }
    }
    if settings::busy(s, BUILD) {
        return false;
    }
    let Some(b) = &s.learn.subject.building else { return false };
    if b.now.value() == b.was.value() {
        s.learn.subject.building = None;
        return true;
    }
    let (host, payload) = (b.host.clone(), json!({ "id": b.subject, "patch": { "build_model": b.now.value() } }));
    settings::act(s, BUILD, &host, "learning.update", payload, |s, answer, _| {
        s.learn.subject.building = None;
        if answer.is_some() {
            s.reread(&["learning.subject"]);
        }
    });
    true
}

fn objective(s: &State, of: &Objective, questions: &[Question], width: f32) -> El {
    let key = format!("objective/{}", of.id);
    let open = s.learn.open.contains(&key);
    let asked = questions.iter().filter(|q| q.objectives.contains(&of.id) && !q.last);
    let mark = |glyph| row().h(18.0).items_center().child(ui::icon(glyph, 12.0, theme::faint()));
    let number = text(format!("O{}", of.number)).font(TextStyle::new(11.5, 400.0).lh(18.0).mono()).color(theme::faint());
    let extra = if of.core { "" } else { " (extra)" };
    let said = text(format!("{}{extra}", of.text)).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::fg()).w(0.0).grow(1.0).wrap();
    let turned = key.clone();
    let head = ui::tap(format!("{key}/turn"), of.text.clone())
        .expanded(open)
        .w_full()
        .items_start()
        .gap(8.0)
        .px(8.0)
        .py(6.0)
        .radius(6.0)
        .hover(theme::hover())
        .child(mark(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }))
        .child(number)
        .child(said)
        .child(pill(&of.level, level_ink(&of.level)))
        .on_press(move |s: &mut State| s.learn.turn(&turned));
    let more = open.then(|| {
        let inner = width - 38.0;
        let needs = of.needs.as_ref().map(|n| text(format!("Needs {}.", n.said())).font(type_::SMALL).color(theme::muted()).w_full().wrap());
        let refs = (!of.refs.is_empty()).then(|| row().key("refs").w_full().flex_wrap().gap(4.0).children(of.refs.iter().map(|r| reference(r))));
        let mut rows: Vec<El> = asked.map(|q| question(s, q, of.counting.contains(&q.id), inner)).collect();
        if rows.is_empty() {
            rows.push(text("Not asked yet.").font(type_::SMALL).color(theme::faint()));
        }
        col().key("more").w_full().pl(28.0).pr(8.0).pb(8.0).gap(8.0).children(needs).children(refs).children(rows)
    });
    col().key(key).w_full().radius(6.0).border(1.0, if open { theme::line() } else { Color::TRANSPARENT }).child(head).children(more)
}

/// Where an objective comes from: a file, or a page of the web.
fn reference(at: &str) -> El {
    let words = |ink| text(at.to_owned()).font(TextStyle::new(11.0, 400.0).mono()).color(ink).shrink().wrap_anywhere();
    let look = |e: El| e.max_w_full().px(4.0).py(2.0).radius(4.0).fill(theme::hover());
    let web = (at.starts_with("https://") || at.starts_with("http://")) && !at.contains(char::is_whitespace);
    if !web {
        return look(row().key(at.to_owned()).child(words(theme::muted()).selectable(true)));
    }
    let to = at.to_owned();
    look(ui::tap(format!("ref/{at}"), at.to_owned()).role("link").child(words(theme::accent()))).on_press(move |_: &mut State, tx: &mut Tx| {
        let _opened = tx.open_url(&to);
    })
}

fn question(s: &State, q: &Question, counts: bool, width: f32) -> El {
    let inner = width - 22.0;
    let part = |said: String| small(said, theme::faint());
    let marked = Marked { id: q.id.clone(), mark: q.mark.clone(), hinted: q.hinted, feedback: q.feedback.clone(), expected: q.expected.clone() };
    let outcome = if q.mark.is_some() {
        let (said, ink) = cards::mark_said(&marked);
        pill(said, ink)
    } else {
        part(if q.answer.is_none() { "waiting for your answer" } else { "waiting for the mark" }.to_owned())
    };
    let head = row()
        .key("head")
        .w_full()
        .items_center()
        .gap(6.0)
        .child(text(format!("Q{}", q.number)).font(TextStyle::new(11.5, 400.0).mono()).color(theme::muted()))
        .child(part(format!("· {}", kind_said(&q.kind))))
        .children(q.hinted.then(|| part("· hinted".to_owned())))
        .children(counts.then(|| part("· counts".to_owned()).help("It counts towards the objective's level")))
        .child(spacer().key("space"))
        .child(outcome.key("outcome"))
        .flex_wrap();
    let answer = q.answer.as_ref().map(|said| {
        let said = if q.is_code() && said != DONT_KNOW {
            tools::code(said, false)
        } else {
            let words = text(said.clone()).font(type_::BODY).color(theme::muted()).w(0.0).grow(1.0).wrap().selectable(true);
            row().w_full().gap(8.0).child(el().w(2.0).fill(theme::line_strong())).child(words).items_stretch()
        };
        col().key("answer").w_full().gap(4.0).child(small("Your answer", theme::faint())).child(said)
    });
    let feedback = q.mark.as_deref().filter(|m| *m != "unanswered").map(|_| cards::feedback(&marked, q.is_code(), q.language.as_deref(), inner));
    let asked = q.asked_at.as_ref().map(|at| small(format!("Asked {}", time_ago(at, s.now)), theme::faint()).key("asked"));
    col()
        .key(format!("question/{}", q.id))
        .role("group")
        .label(format!("Q{}", q.number))
        .w(width)
        .padding(10.0)
        .gap(6.0)
        .radius(6.0)
        .border(1.0, theme::line())
        .fill(theme::panel())
        .child(head)
        .child(markdown::view(&q.prompt, inner, false).key("prompt"))
        .children(answer)
        .children(feedback.into_iter().flatten())
        .children(asked)
}
