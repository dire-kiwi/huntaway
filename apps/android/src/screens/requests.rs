//! What an agent asks in its thread (apps/mobile/src/components/requests.tsx). What is typed and picked is kept by the
//! request's id, so a card that scrolls away or is drawn again loses nothing.

use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use huntaway_client::logic::thread::{input_text, is_board_question, is_open, short_tool_name};
use huntaway_client::model::Request;
use rune::edit_access;
use rune::tok::TextStyle;
use rune::{El, TextEdit, col, row, text};
use serde_json::{Value, json};

use crate::icons;
use crate::screens::action::{self, Action};
use crate::screens::{composer, markdown};
use crate::state::{State, TaskRef};
use crate::theme::{self, radius, space, type_};
use crate::ui::{self, Kind, Look};

const DISMISSED: &str = "The user dismissed these questions without answering them.";

#[derive(Default)]
pub struct Ui {
    forms: HashMap<String, Form>,
}

/// How far the person is with an answer.
#[derive(Default, Hash)]
struct Form {
    action: Action,
    /// What a plan should change, once they keep planning.
    feedback: Option<TextEdit>,
    /// Each question's picks and own words.
    picked: Vec<Vec<String>>,
    typed: Vec<TextEdit>,
}

impl Form {
    fn typed(&mut self, i: usize) -> &mut TextEdit {
        slot(&mut self.typed, i)
    }

    /// The answers as they stand: what is picked, then what is typed.
    fn answers(&self, r: &Request) -> Vec<Vec<String>> {
        let own = |i: usize| self.typed.get(i).map(|t| t.text.trim().to_owned()).filter(|t| !t.is_empty());
        (0..r.questions.len()).map(|i| self.picked.get(i).cloned().unwrap_or_default().into_iter().chain(own(i)).collect()).collect()
    }
}

fn slot<T: Default>(list: &mut Vec<T>, i: usize) -> &mut T {
    if list.len() <= i {
        list.resize_with(i + 1, T::default);
    }
    &mut list[i]
}

impl Ui {
    fn form(&mut self, id: &str) -> &mut Form {
        self.forms.entry(id.to_owned()).or_default()
    }

    /// Changes with everything a request's card draws besides the request.
    pub fn version(&self, id: &str) -> u64 {
        self.forms.get(id).map_or(0, |f| BuildHasherDefault::<DefaultHasher>::default().hash_one(f))
    }
}

/// Answers a request with a `PermissionAnswer`.
fn reply(s: &mut State, t: &TaskRef, id: &str, answer: Value) {
    let at = id.to_owned();
    let payload = json!({ "id": id, "answer": answer });
    action::run(s, &t.host, "permissions.answer", payload, move |s| &mut s.requests.form(&at).action, |_, _, _| {});
}

fn title(r: &Request) -> String {
    match (r.kind_of.as_str(), &r.questions[..]) {
        ("permission", _) => format!("Allow {}?", short_tool_name(&r.name)),
        ("plan", _) => "The agent has a plan".into(),
        (_, [q]) => q.header.clone().unwrap_or_else(|| "A question".into()),
        (_, all) => format!("{} questions", all.len()),
    }
}

fn outcome(r: &Request) -> &'static str {
    let plan = r.kind_of == "plan";
    match r.resolution.as_ref().map(|o| o.outcome.as_str()) {
        Some("allow") if plan => "Plan approved",
        Some("allow") => "Allowed",
        Some("deny") if plan => "Sent back",
        Some("deny") => "Denied",
        Some("answer") => "Answered",
        _ => "Dismissed",
    }
}

pub fn card(s: &State, t: &TaskRef, r: &Arc<Request>, width: f32) -> El {
    if !is_open(r) {
        let denied = r.resolution.as_ref().is_some_and(|o| o.outcome == "deny");
        let glyph = if denied { icons::CLOSE_CIRCLE_OUTLINE } else { icons::CHECKMARK_CIRCLE_OUTLINE };
        let said = format!("{} · {}", title(r), outcome(r));
        return row()
            .w_full()
            .items_center()
            .gap(space::SM)
            .px(space::LG)
            .py(4.0)
            .child(ui::icon(glyph, 14.0, theme::faint()))
            .child(text(said).font(TextStyle::new(13.0, 400.0)).color(theme::faint()).grow(1.0).truncate());
    }
    let nothing = Form::default();
    let form = s.requests.forms.get(&r.id).unwrap_or(&nothing);
    let (glyph, body) = match r.kind_of.as_str() {
        "permission" => (icons::SHIELD_HALF_OUTLINE, permission(t, r, form)),
        "plan" => (icons::MAP_OUTLINE, plan(t, r, form, width - 2.0 * (space::MD + space::LG))),
        _ => (icons::HELP_CIRCLE_OUTLINE, questions(t, r, form)),
    };
    let head = row()
        .w_full()
        .items_center()
        .gap(space::SM)
        .child(ui::icon(glyph, 18.0, theme::amber()))
        .child(text(title(r)).role("heading").font(type_::TITLE).color(theme::fg()).grow(1.0).shrink().wrap());
    let card = ui::card()
        .key("card")
        .role("group")
        .label(title(r))
        .border(1.0, theme::amber().alpha(0.6))
        .padding(space::LG)
        .gap(space::SM)
        .child(head)
        .children(body)
        .children(form.action.error.as_deref().map(ui::error_text));
    col().w_full().child(card)
}

fn key(r: &Request, what: &str) -> String {
    format!("{}/{what}", r.id)
}

/// A button of a card: Rune's look for `kind`, busy or off while an answer is on its way.
fn button(r: &Request, what: &str, title: &str, kind: Kind, look: Look) -> El {
    ui::button(key(r, what), title, kind, look)
}

fn answers(t: &TaskRef, r: &Request, answer: Value) -> impl Fn(&mut State) + 'static {
    let (t, id) = (t.clone(), r.id.clone());
    move |s: &mut State| reply(s, &t, &id, answer.clone())
}

fn permission(t: &TaskRef, r: &Request, form: &Form) -> Vec<El> {
    let busy = form.action.busy();
    let mut said = input_text(&r.input);
    if said.is_empty() {
        said = r.title.clone().unwrap_or_default();
    }
    let says = (!said.is_empty()).then(|| {
        col()
            .w_full()
            .padding(space::SM)
            .radius(8.0)
            .fill(theme::raised())
            .child(text(said).font(type_::CODE).color(theme::muted()).w_full().wrap_anywhere().max_lines(8))
    });
    let allow = Look { icon: Some(icons::CHECKMARK), busy, ..Look::default() };
    let deny = Look { icon: Some(icons::CLOSE), disabled: busy, ..Look::default() };
    let always = Look { small: true, disabled: busy, ..Look::default() };
    let pair = row()
        .w_full()
        .gap(space::SM)
        .child(button(r, "allow", "Allow", Kind::Primary, allow).grow(1.0).on_press(answers(t, r, json!({ "decision": "allow" }))))
        .child(button(r, "deny", "Deny", Kind::Danger, deny).grow(1.0).on_press(answers(t, r, json!({ "decision": "deny" }))));
    let always = button(r, "always", "Always allow in this thread", Kind::Ghost, always).on_press(answers(t, r, json!({ "decision": "allow_always" })));
    says.into_iter().chain([pair, always]).collect()
}

fn plan(t: &TaskRef, r: &Arc<Request>, form: &Form, width: f32) -> Vec<El> {
    let busy = form.action.busy();
    let words = markdown::view(&r.plan, width, false);
    let off = Look { disabled: busy, ..Look::default() };
    let id = r.id.clone();
    let Some(feedback) = &form.feedback else {
        let approve = Look { icon: Some(icons::CHECKMARK), busy, ..Look::default() };
        let allow = |mode: &str| answers(t, r, json!({ "decision": "allow", "mode": mode }));
        let choices = row()
            .key("choices")
            .w_full()
            .flex_wrap()
            .gap(space::SM)
            .child(button(r, "approve", "Approve", Kind::Primary, approve).on_press(allow("default")))
            .child(button(r, "approve-edits", "Approve, accept edits", Kind::Secondary, off).on_press(allow("acceptEdits")))
            .child(button(r, "keep", "Keep planning", Kind::Ghost, off).on_press(move |s: &mut State| s.requests.form(&id).feedback = Some(TextEdit::new(""))));
        return vec![words, choices];
    };
    let at = id.clone();
    let field = ui::input(key(r, "feedback"), "What should change?", "What should change?", feedback)
        .on_edit_opt(move |s: &mut State| s.requests.forms.get_mut(&at)?.feedback.as_mut());
    let (back, sender) = (id.clone(), t.clone());
    let send = button(r, "send-back", "Send back", Kind::Primary, Look { busy, ..Look::default() }).on_press(move |s: &mut State| {
        let said = s.requests.form(&id).feedback.as_ref().map_or_else(String::new, |f| f.text.trim().to_owned());
        reply(s, &sender, &id, json!({ "decision": "deny", "feedback": said }));
    });
    let cancel = button(r, "cancel", "Cancel", Kind::Ghost, Look::default()).on_press(move |s: &mut State| s.requests.form(&back).feedback = None);
    vec![words, composer::growing(field, radius::MD, 160.0).key("field").w_full(), row().key("back").w_full().gap(space::SM).child(send).child(cancel)]
}

fn questions(t: &TaskRef, r: &Arc<Request>, form: &Form) -> Vec<El> {
    let busy = form.action.busy();
    let missing = form.answers(r).iter().any(Vec::is_empty);
    let nothing = TextEdit::new("");
    let asked = r.questions.iter().enumerate().map(|(i, q)| {
        let chips = q.options.iter().map(|o| {
            let on = form.picked.get(i).is_some_and(|p| p.contains(&o.label));
            let (t, asked, label) = (t.clone(), r.clone(), o.label.clone());
            ui::chip(key(r, &format!("{}/{}", q.id, o.label)), &o.label, on, None).on_press(move |s: &mut State| pick(s, &t, &asked, i, &label))
        });
        let own = (q.options.is_empty() || q.allow_other).then(|| {
            let hint = if q.options.is_empty() { "Your answer" } else { "Or type an answer" };
            let id = r.id.clone();
            let field = ui::input(key(r, &format!("{}/own", q.id)), &q.question, hint, form.typed.get(i).unwrap_or(&nothing))
                .single_line()
                .on_edit(edit_access(move |s: &mut State| s.requests.form(&id).typed(i)));
            if q.secret { field.secure() } else { field }
        });
        let picks = (!q.options.is_empty()).then(|| row().w_full().flex_wrap().gap(space::SM).children(chips));
        col()
            .key(q.id.clone())
            .w_full()
            .gap(6.0)
            .child(text(q.question.clone()).font(type_::BODY).color(theme::fg()).w_full().wrap())
            .children(picks)
            .children(own)
    });
    let (sender, asker) = (t.clone(), r.clone());
    let send =
        button(r, "send", "Send", Kind::Primary, Look { icon: Some(icons::ARROW_UP), busy, disabled: missing, small: false }).on_press(move |s: &mut State| {
            let answers = s.requests.form(&asker.id).answers(&asker);
            answer(s, &sender, &asker, answers);
        });
    let dismiss = (!is_board_question(r)).then(|| {
        let look = Look { disabled: busy, ..Look::default() };
        button(r, "dismiss", "Dismiss", Kind::Ghost, look).on_press(answers(t, r, json!({ "decision": "deny", "message": DISMISSED })))
    });
    let mut all: Vec<El> = asked.collect();
    all.push(row().w_full().gap(space::SM).child(send).children(dismiss));
    all
}

/// A tap on a choice. The only choice of a card with one question is its answer.
fn pick(s: &mut State, t: &TaskRef, r: &Request, i: usize, label: &str) {
    let many = r.questions[i].multi_select;
    if r.questions.len() == 1 && !many {
        return answer(s, t, r, vec![vec![label.to_owned()]]);
    }
    let picked = slot(&mut s.requests.form(&r.id).picked, i);
    if !many {
        *picked = vec![label.to_owned()];
    } else if let Some(at) = picked.iter().position(|p| p == label) {
        picked.remove(at);
    } else {
        picked.push(label.to_owned());
    }
}

fn answer(s: &mut State, t: &TaskRef, r: &Request, answers: Vec<Vec<String>>) {
    if s.requests.form(&r.id).action.busy() {
        return;
    }
    if !is_board_question(r) {
        return reply(s, t, &r.id, json!({ "decision": "allow", "answers": answers }));
    }
    let own = s.requests.form(&r.id).typed(0).text.trim().to_owned();
    let choices: Vec<String> = answers.into_iter().next().unwrap_or_default().into_iter().filter(|c| *c != own).collect();
    let said = (!own.is_empty()).then_some(own);
    let payload = json!({ "task_id": t.id, "request_id": r.id, "choices": choices, "text": said });
    let at = r.id.clone();
    action::run(s, &t.host, "threads.answerQuestion", payload, move |s| &mut s.requests.form(&at).action, |_, _, _| {});
}
