//! What an agent asks in its thread (apps/web/src/components/task/thread/requestCards.tsx). What is typed and picked is
//! kept by the request's id, so a card that scrolls away or is drawn again loses nothing.

use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use huntaway_client::logic::thread::{asked_tool, input_text, is_board_question, is_open};
use huntaway_client::logic::timeline::{Line, answer_of, plan_parts, request_status, timeline};
use huntaway_client::model::{Question, Request, Status, Task};
use rune::tok::TextStyle;
use rune::{Color, El, Key, KeyEvent, TextEdit, Tx, col, edit_access, el, row, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::composer::{self, MODES, mode_label};
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, markdown, tools};

const DISMISSED: &str = "The user dismissed these questions without answering them.";
/// The modes an approved plan can go on in.
const AFTER_PLAN: [&str; 4] = ["default", "acceptEdits", "auto", "bypassPermissions"];

#[derive(Default)]
pub struct Ui {
    forms: HashMap<String, Form>,
}

/// How far the person is with an answer.
#[derive(Default, Hash)]
struct Form {
    action: Action,
    /// The board took the answer: nothing more is asked until news of it settles the request.
    taken: bool,
    /// What a plan should change, once they keep planning.
    feedback: Option<TextEdit>,
    /// The mode a plan goes on in, when it isn't the thread's.
    mode: Option<String>,
    /// Each question's picks and own words, and the one the digits answer.
    picked: Vec<Vec<String>>,
    typed: Vec<TextEdit>,
    current: usize,
    /// A settled plan is unfolded.
    unfolded: bool,
}

impl Form {
    fn busy(&self) -> bool {
        self.taken || self.action.busy()
    }

    fn typed(&mut self, i: usize) -> &mut TextEdit {
        slot(&mut self.typed, i)
    }

    fn own(&self, i: usize) -> Option<String> {
        self.typed.get(i).map(|t| t.text.trim().to_owned()).filter(|t| !t.is_empty())
    }

    /// What is picked for a question: nothing once own words take a single choice's place.
    fn picks(&self, i: usize, q: &Question) -> &[String] {
        if !q.multi_select && self.own(i).is_some() { &[] } else { self.picked.get(i).map_or(&[], Vec::as_slice) }
    }

    /// The answers as they stand: what is picked, then what is typed.
    fn answers(&self, r: &Request) -> Vec<Vec<String>> {
        r.questions.iter().enumerate().map(|(i, q)| self.picks(i, q).iter().cloned().chain(self.own(i)).collect()).collect()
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
}

/// Answers a request with a `PermissionAnswer`, once.
fn reply(s: &mut State, t: &TaskRef, id: &str, answer: Value) {
    if s.requests.form(id).busy() {
        return;
    }
    let (at, asked) = (id.to_owned(), id.to_owned());
    let taken = move |s: &mut State, answer: Option<Value>, _: &mut Tx| s.requests.form(&asked).taken = answer.is_some();
    let payload = json!({ "id": id, "answer": answer });
    action::run(s, &t.host, "permissions.answer", payload, move |s| &mut s.requests.form(&at).action, taken);
}

/// Who asks: the agent by its name, where it has one.
fn asker(s: &State, t: &TaskRef, r: &Request) -> &'static str {
    let said = r.metadata.get("agent").and_then(Value::as_str);
    match said.or_else(|| s.task(t).map(|task| s.agent_of(task))) {
        Some("codex") => "Codex",
        Some("acp") => "The agent",
        _ => "Claude",
    }
}

fn key(r: &Request, what: &str) -> String {
    format!("{}/{what}", r.id)
}

fn answers(t: &TaskRef, r: &Request, answer: Value) -> impl Fn(&mut State) + 'static {
    let (t, id) = (t.clone(), r.id.clone());
    move |s: &mut State| reply(s, &t, &id, answer.clone())
}

/// Changes with everything a request's card draws besides the request.
pub fn version(s: &State, t: &TaskRef, r: &Request) -> u64 {
    let nothing = Form::default();
    let form = s.requests.forms.get(&r.id).unwrap_or(&nothing);
    BuildHasherDefault::<DefaultHasher>::default().hash_one((form, asker(s, t, r), plan_mode(s, t, form)))
}

pub fn card(s: &State, t: &TaskRef, r: &Arc<Request>, width: f32) -> El {
    let nothing = Form::default();
    let form = s.requests.forms.get(&r.id).unwrap_or(&nothing);
    match r.kind_of.as_str() {
        "permission" => permission(asker(s, t, r), t, r, form),
        "plan" => plan(s, t, r, form, width),
        _ => questions(asker(s, t, r), t, r, form),
    }
}

/// The card around a request: a bar at its left while it waits for an answer.
fn frame(r: &Request, label: String, alarm: bool) -> El {
    let body = col().w_full().padding(12.0).role("group").label(label).radius(8.0);
    let attention = theme::status(Status::NeedsAttention);
    match () {
        () if !is_open(r) => body.fill(theme::panel().alpha(0.6)).border(1.0, theme::line()),
        () if alarm => body.fill(attention.alpha(0.06)).border(1.0, attention.alpha(0.5)),
        () => body
            .fill(theme::panel())
            .border(1.0, theme::line())
            .clip_rounded(8.0)
            .child(el().key("bar").pin(Some(0.0), Some(0.0), None, Some(0.0)).w(3.0).fill(attention)),
    }
}

fn head(r: &Request, glyph: &'static rune::Icon, said: Vec<El>, outcome: Option<(&str, Color)>) -> El {
    let ink = if is_open(r) { theme::status(Status::NeedsAttention) } else { theme::faint() };
    let chip = outcome.map(|(said, ink)| ui::tag(said, ink, ink.alpha(0.1)).key("outcome"));
    let words = row().w(0.0).grow(1.0).items_center().gap(6.0).children(said);
    row().key("head").w_full().items_center().gap(8.0).child(ui::icon(glyph, 14.0, ink)).child(words).children(chip)
}

fn small(said: impl Into<String>, ink: Color) -> El {
    text(said.into()).font(TextStyle::new(12.0, 400.0)).color(ink)
}

fn failure(form: &Form) -> Option<El> {
    form.action.error.as_deref().map(|why| ui::error_text(why).key("error").mt(8.0))
}

fn permission(asker: &str, t: &TaskRef, r: &Request, form: &Form) -> El {
    let open = is_open(r);
    let name = asked_tool(r);
    let mono = |ink| text(name.clone()).font(TextStyle::new(13.0, 400.0).mono()).color(ink).w(0.0).grow(1.0).wrap_anywhere();
    let plain = |said: String, ink| text(said).font(TextStyle::new(13.0, 400.0)).color(ink);
    let said = if open {
        vec![plain(format!("{asker} wants to use"), theme::fg()), mono(theme::fg())]
    } else {
        vec![plain("Permission for".into(), theme::muted()), mono(theme::muted())]
    };
    let outcome = match request_status(r) {
        "pending" => None,
        "allowed" => Some(("allowed", theme::green())),
        "denied" => Some(("denied", theme::red())),
        "expired" => Some(("not answered", theme::faint())),
        _ => Some(("settled", theme::faint())),
    };
    let mut card = frame(r, format!("Permission for {name}"), true).child(head(r, &icons::SHIELD_QUESTION_MARK, said, outcome));
    if !open {
        let what = input_text(&r.input);
        let what = what.lines().next().unwrap_or_default().to_owned();
        return card.children((!what.is_empty()).then(|| text(what).key("what").font(type_::TOOL_CODE).color(theme::faint()).w_full().truncate().mt(4.0)));
    }
    let given = tools::given(&name, &r.input).or_else(|| r.title.as_deref().map(|title| tools::code(title, false)));
    card = card.children(given.map(|e| e.key("given").mt(8.0)));
    let busy = form.busy();
    let off = Look { disabled: busy, ..Look::default() };
    let press = |what: &str, title: &str, kind, look, decision: &str| {
        ui::button(key(r, what), title, kind, look).on_press(answers(t, r, json!({ "decision": decision })))
    };
    let buttons = row()
        .key("buttons")
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .mt(12.0)
        .child(press("allow", "Allow", Kind::Primary, Look { icon: Some(&icons::CHECK), busy, disabled: false }, "allow"))
        .child(press("always", &format!("Always allow {name} for this thread"), Kind::Secondary, off, "allow_always").max_w_full())
        .child(press("deny", "Deny", Kind::Danger, off, "deny"));
    card.child(buttons).children(failure(form))
}

fn plan(s: &State, t: &TaskRef, r: &Arc<Request>, form: &Form, width: f32) -> El {
    let open = is_open(r);
    let (title, body) = plan_parts(&r.plan);
    let named =
        title.map(|title| text(title.to_owned()).font(TextStyle::new(12.0, 500.0)).color(if open { theme::fg() } else { theme::muted() }).shrink().truncate());
    let said = std::iter::once(small(if open { "Plan ready for approval" } else { "Plan" }, theme::faint())).chain(named).collect();
    let outcome = match request_status(r) {
        "pending" => None,
        "allowed" => Some(("approved", theme::green())),
        "denied" => Some(("kept planning", theme::faint())),
        _ => Some(("not answered", theme::faint())),
    };
    let card = frame(r, "Plan from the agent".into(), false).child(head(r, &icons::MAP, said, outcome));
    let box_ = |tall: f32| {
        let words = if body.trim().is_empty() { small("(The plan is empty.)", theme::faint()) } else { markdown::view(body, width - 24.0 - 30.0, false) };
        ui::scroller(key(r, "plan")).max_h(tall).mt(8.0).px(14.0).py(10.0).radius(6.0).fill(theme::panel2()).border(1.0, theme::line()).child(words)
    };
    if !open {
        let id = r.id.clone();
        let fold = ui::button(key(r, "unfold"), if form.unfolded { "Hide the plan" } else { "Show the plan" }, Kind::Ghost, Look::default())
            .on_press(move |s: &mut State| s.requests.form(&id).unfolded ^= true);
        return card.children(form.unfolded.then(|| box_(4000.0))).child(row().key("fold").w_full().child(fold));
    }
    let busy = form.busy();
    let off = Look { disabled: busy, ..Look::default() };
    let id = r.id.clone();
    let Some(feedback) = &form.feedback else {
        let mode = plan_mode(s, t, form);
        let menu = id.clone();
        let (approve, keep) = (json!({ "decision": "allow", "mode": mode }), id.clone());
        let select = composer::select(format!("{menu}/modes-trigger"), "Mode to continue in", mode_label(&mode), None)
            .disabled(busy)
            .on_press(move |s: &mut State| s.over = Some(Over::PlanModes(menu.clone())));
        let choices = row()
            .key("choices")
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(8.0)
            .mt(12.0)
            .child(
                ui::button(key(r, "approve"), "Approve", Kind::Primary, Look { icon: Some(&icons::CHECK), busy, disabled: false })
                    .on_press(answers(t, r, approve)),
            )
            .child(small("and continue in", theme::faint()))
            .child(select)
            .child(ui::button(key(r, "keep"), "Keep planning", Kind::Secondary, off).on_press(move |s: &mut State, tx: &mut Tx| {
                s.requests.form(&keep).feedback = Some(TextEdit::new(""));
                tx.focus_when_shown(format!("{keep}/feedback"), false);
            }));
        return card.child(box_(448.0)).child(choices).children(failure(form));
    };
    let (at, back, sender, by_key) = (id.clone(), id.clone(), t.clone(), (t.clone(), id.clone()));
    let send = move |s: &mut State, t: &TaskRef, id: &str| {
        let said = s.requests.form(id).feedback.as_ref().map_or_else(String::new, |f| f.text.trim().to_owned());
        reply(s, t, id, json!({ "decision": "deny", "feedback": said }));
    };
    let field = ui::input(key(r, "feedback"), "What should change in the plan", "What should change? (optional)", feedback)
        .min_h(62.0)
        .on_edit_opt(move |s: &mut State| s.requests.forms.get_mut(&at)?.feedback.as_mut());
    let keys = move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
        match k.key {
            Key::Enter if k.mods.cmd => send(s, &by_key.0, &by_key.1),
            Key::Escape => s.requests.form(&by_key.1).feedback = None,
            _ => return false,
        }
        true
    };
    let buttons = row()
        .key("back")
        .w_full()
        .gap(8.0)
        .child(
            ui::button(key(r, "send-back"), "Keep planning", Kind::Primary, Look { icon: Some(&icons::SEND), busy, disabled: false })
                .on_press(move |s: &mut State| send(s, &sender, &id)),
        )
        .child(ui::button(key(r, "cancel"), "Cancel", Kind::Ghost, off).on_press(move |s: &mut State| s.requests.form(&back).feedback = None));
    let form_view =
        col().key("form").w_full().mt(12.0).gap(8.0).on_key_preview(keys).child(composer::growing(field, 8.0, 160.0).key("field").w_full()).child(buttons);
    card.child(box_(448.0)).child(form_view).children(failure(form))
}

/// The mode a plan goes on in: what was picked, else the thread's own, else what it takes from its project and host.
fn plan_mode(s: &State, t: &TaskRef, form: &Form) -> String {
    let task = s.task(t);
    let own = task.and_then(|t| t.permission_mode.clone()).filter(|m| m != "plan");
    let from = || Some(inherited(s, task?)).filter(|m| m != "plan");
    form.mode.clone().or(own).or_else(from).unwrap_or_else(|| "default".into())
}

/// The mode a task has when it doesn't say.
pub fn inherited(s: &State, task: &Task) -> String {
    let project = s.project_of(task).and_then(|p| p.permission_mode.clone());
    project.or_else(|| s.host(&task.host_id)?.default_permission_mode.clone()).unwrap_or_else(|| "default".into())
}

/// The menu of the modes an approved plan can go on in.
pub fn modes_menu(s: &State, id: &str, layer: &mut Vec<El>) {
    let Some(t) = s.open.as_ref() else { return };
    let nothing = Form::default();
    let now = plan_mode(s, t, s.requests.forms.get(id).unwrap_or(&nothing));
    let from = s.task(t).map(|task| inherited(s, task));
    let menu = Menu::new(format!("{id}/modes")).label("Mode to continue in").min_width(300.0);
    let all = AFTER_PLAN.into_iter().filter_map(|m| MODES.iter().find(|x| x.0 == m)).map(|(mode, label, about)| {
        let id = id.to_owned();
        let said = if from.as_deref() == Some(*mode) { format!("{label} (thread default)") } else { (*label).to_owned() };
        MenuItem::new(said).key(format!("mode/{mode}")).description(*about).radio(now == *mode).on_select_tx(move |s: &mut State, _: &mut Tx| {
            s.over = None;
            s.requests.form(&id).mode = Some((*mode).to_owned());
        })
    });
    composer::menu(all.fold(menu, Menu::item), layer);
}

/// The circle or box at the start of a choice: its digit, or a tick.
fn marker(on: bool, many: bool, digit: Option<usize>) -> El {
    let shape = row().center().size(18.0, 18.0).radius(if many { 4.0 } else { 9.0 });
    if on {
        return shape.fill(theme::accent_strong()).child(ui::icon(&icons::CHECK, 11.0, Color::WHITE));
    }
    shape.border(1.0, theme::line_strong()).children(digit.map(|n| text(n.to_string()).font(type_::KEY).color(theme::faint())))
}

fn questions(asker: &str, t: &TaskRef, r: &Arc<Request>, form: &Form) -> El {
    let (open, board) = (is_open(r), is_board_question(r));
    let count = r.questions.len();
    let merge = r.metadata.get("merge_approval") == Some(&Value::Bool(true));
    let title = match (board, open) {
        _ if merge => "Merge approval".to_owned(),
        (true, true) => "The agent asks".to_owned(),
        (true, false) => "The agent asked".to_owned(),
        (false, true) => format!("{asker} {}", if count == 1 { "asks".to_owned() } else { format!("asks {count} questions") }),
        (false, false) => format!("{asker} asked {}", if count == 1 { "a question".to_owned() } else { format!("{count} questions") }),
    };
    let outcome = match request_status(r) {
        "pending" => None,
        "allowed" | "answered" => Some(("answered", theme::green())),
        "denied" => Some(("dismissed", theme::red())),
        "replied" => Some(("answered in the thread", theme::faint())),
        _ => Some(("not answered", theme::faint())),
    };
    let card = frame(r, if board { "Question from the agent".into() } else { format!("Questions from {asker}") }, false);
    let card = card.child(head(r, &icons::MESSAGE_CIRCLE_QUESTION_MARK, vec![small(title, theme::faint())], outcome));
    let asked = r.questions.iter().enumerate().map(|(i, q)| question(t, r, form, i, q));
    let card = card.child(col().key("questions").w_full().mt(8.0).gap(12.0).children(asked));
    if !open {
        return card;
    }
    let busy = form.busy();
    let missing = form.answers(r).iter().any(Vec::is_empty);
    let (sender, asked) = (t.clone(), r.clone());
    let words = if count == 1 { if board { "Send answer" } else { "Answer" } } else { "Submit answers" };
    let send = ui::button(key(r, "send"), words, Kind::Primary, Look { icon: Some(&icons::SEND), busy, disabled: missing })
        .on_press(move |s: &mut State| submit(s, &sender, &asked));
    let dismiss = (!board).then(|| {
        ui::button(key(r, "dismiss"), "Dismiss", Kind::Secondary, Look { icon: Some(&icons::X), busy: false, disabled: busy })
            .help("Tell the agent you won't answer these")
            .on_press(answers(t, r, json!({ "decision": "deny", "message": DISMISSED })))
    });
    let digits = r.questions.get(form.current).is_some_and(|q| !q.options.is_empty());
    let hint = match (board, digits) {
        (true, true) => "Pick an answer (keys 1–9), or reply below in your own words.",
        (true, false) => "Reply below to answer it.",
        (false, true) => "Keys 1–9 pick an answer.",
        (false, false) => "",
    };
    let foot = row().key("foot").w_full().flex_wrap().items_center().gap(8.0).mt(12.0).child(send).children(dismiss).child(small(hint, theme::faint()));
    card.child(foot).children(failure(form))
}

fn question(t: &TaskRef, r: &Arc<Request>, form: &Form, i: usize, q: &Question) -> El {
    let (open, several) = (is_open(r), r.questions.len() > 1);
    let given = if open { Vec::new() } else { answer_of(r, i) };
    let picked: &[String] = if open { form.picks(i, q) } else { &given };
    let current = open && form.current == i;
    let title = row()
        .w_full()
        .items_start()
        .gap(8.0)
        .children(q.header.as_ref().filter(|h| !h.is_empty()).map(|h| ui::tag(h, theme::muted(), theme::hover())))
        .child(
            text(q.question.clone())
                .font(TextStyle::new(13.5, 600.0).lh(19.0))
                .color(if open { theme::fg() } else { theme::muted() })
                .w(0.0)
                .grow(1.0)
                .wrap()
                .selectable(true),
        )
        .children((q.multi_select && open).then(|| text("pick any").font(type_::FAINT).color(theme::faint())));
    let choices = q.options.iter().enumerate().map(|(nth, o)| {
        let on = picked.contains(&o.label);
        let about = o.description.as_ref().filter(|d| !d.is_empty() && **d != o.label);
        let words = col()
            .w(0.0)
            .grow(1.0)
            .child(text(o.label.clone()).font(type_::BODY).color(theme::fg()).w_full().wrap())
            .children(about.map(|d| text(d.clone()).font(type_::SMALL).color(theme::muted()).w_full().wrap()));
        let digit = (current && nth < 9).then_some(nth + 1);
        let shape = |e: El| {
            e.w_full()
                .items_start()
                .gap(10.0)
                .px(10.0)
                .py(6.0)
                .radius(6.0)
                .fill(if on { theme::accent().alpha(0.1) } else { theme::panel2() })
                .border(1.0, if on { theme::accent().alpha(0.6) } else { theme::line() })
                .child(marker(on, q.multi_select, digit))
                .child(words)
        };
        if !open {
            return shape(row().key(o.label.clone()));
        }
        let (t, asked, label) = (t.clone(), r.clone(), o.label.clone());
        shape(ui::tap(key(r, &format!("{}/{}", q.id, o.label)), &o.label))
            .role(if q.multi_select { "checkbox" } else { "radio" })
            .a11y_selected(on)
            .disabled(form.busy())
            .hover(theme::hover())
            .on_press(move |s: &mut State| pick(s, &t, &asked, i, &label))
    });
    let own = (open && (q.options.is_empty() || q.allow_other)).then(|| {
        let hint = match (q.options.is_empty(), q.multi_select) {
            (true, _) => "Your answer",
            (_, true) => "Something else too (optional)",
            _ if is_board_question(r) => "Or write your own answer",
            _ => "Other: your own answer",
        };
        let nothing = TextEdit::new("");
        let (id, at, sender, asked) = (r.id.clone(), r.id.clone(), t.clone(), r.clone());
        let field = ui::input(key(r, &format!("{}/own", q.id)), &format!("Your own answer to: {}", q.question), hint, form.typed.get(i).unwrap_or(&nothing))
            .single_line()
            .on_edit(edit_access(move |s: &mut State| s.requests.form(&id).typed(i)))
            .on_input_change(move |s: &mut State, _: &mut Tx| s.requests.form(&at).current = i)
            .on_submit(move |s: &mut State, _: &mut Tx| submit(s, &sender, &asked));
        if q.secret { field.secure() } else { field }
    });
    let extra: Vec<&str> = given.iter().filter(|a| !q.options.iter().any(|o| o.label == **a)).map(String::as_str).collect();
    let note =
        (!extra.is_empty()).then(|| text(extra.join(", ")).key("extra").font(type_::BODY).color(theme::muted()).w_full().wrap().selectable(true).px(10.0));
    let body = col().key(q.id.clone()).w_full().gap(6.0).child(title).children(choices).children(own).children(note);
    if several { body.pl(10.0).border_sides([0.0, 0.0, 0.0, 2.0], if current { theme::accent() } else { theme::line() }) } else { body }
}

/// A choice is taken. The only choice of a card with one question is its answer.
fn pick(s: &mut State, t: &TaskRef, r: &Request, i: usize, label: &str) {
    let many = r.questions[i].multi_select;
    let form = s.requests.form(&r.id);
    if form.busy() {
        return;
    }
    let picked = slot(&mut form.picked, i);
    if many {
        match picked.iter().position(|p| p == label) {
            Some(at) => drop(picked.remove(at)),
            None => picked.push(label.to_owned()),
        }
        form.current = i;
        return;
    }
    *picked = vec![label.to_owned()];
    *form.typed(i) = TextEdit::default();
    if r.questions.len() == 1 {
        return submit(s, t, r);
    }
    let answers = form.answers(r);
    form.current = (i + 1..answers.len()).find(|j| answers[*j].is_empty()).unwrap_or(i);
}

/// The digit `nth` (from 0) on the newest question that waits in the open thread. False without one.
pub fn pick_nth(s: &mut State, nth: usize) -> bool {
    let Some(t) = s.open.clone() else { return false };
    let Some(view) = s.threads.get(&t) else { return false };
    let newest = timeline(&view.items, &view.requests).into_iter().rev().find_map(|l| match l {
        Line::Request(r) if is_open(&r) && r.kind_of == "question" => Some(r),
        _ => None,
    });
    let Some(r) = newest else { return false };
    let at = s.requests.form(&r.id).current.min(r.questions.len().saturating_sub(1));
    let Some(label) = r.questions.get(at).and_then(|q| q.options.get(nth)).map(|o| o.label.clone()) else { return false };
    pick(s, &t, &r, at, &label);
    true
}

fn submit(s: &mut State, t: &TaskRef, r: &Request) {
    let form = s.requests.form(&r.id);
    let answers = form.answers(r);
    if form.busy() || answers.iter().any(Vec::is_empty) {
        return;
    }
    if !is_board_question(r) {
        return reply(s, t, &r.id, json!({ "decision": "allow", "answers": answers }));
    }
    let choices = r.questions.first().map_or(&[][..], |q| form.picks(0, q));
    let payload = json!({ "task_id": t.id, "request_id": r.id, "choices": choices, "text": form.own(0) });
    let (at, asked) = (r.id.clone(), r.id.clone());
    let taken = move |s: &mut State, answer: Option<Value>, _: &mut Tx| s.requests.form(&asked).taken = answer.is_some();
    action::run(s, &t.host, "threads.answerQuestion", payload, move |s| &mut s.requests.form(&at).action, taken);
}
