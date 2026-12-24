//! Where a message to an agent is written (apps/web/src/components/task/thread/Composer.tsx). A draft is its task's, kept
//! while another task is open.

use std::collections::HashMap;

use huntaway_client::logic::board::background_idle;
use huntaway_client::logic::kanban::can_run_agents;
use huntaway_client::logic::query::dependency_queued;
use huntaway_client::logic::thread::after_send;
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, edit_access, el, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::requests::inherited;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::thread::{self, COLUMN};
use crate::{icons, review, rewind, ui};

/// What an agent may do without asking: each mode, its name and what it means (`PERMISSION_MODES` in packages/client).
pub const MODES: [(&str, &str, &str); 6] = [
    ("default", "Ask", "Approve each tool call in the thread"),
    ("acceptEdits", "Accept edits", "Approve file edits automatically, ask for the rest"),
    ("auto", "Auto", "Claude's classifier approves routine actions and blocks risky ones"),
    ("plan", "Plan", "Explore read-only and propose a plan for approval first"),
    ("dontAsk", "Don't ask", "Never prompt; deny anything not already allowed"),
    ("bypassPermissions", "Bypass", "Approve everything without asking"),
];
/// The modes Shift+Tab goes round.
const ROUND: [&str; 4] = ["default", "acceptEdits", "auto", "plan"];

pub fn mode_label(mode: &str) -> &str {
    MODES.iter().find(|m| m.0 == mode).map_or(mode, |m| m.1)
}

#[derive(Default)]
pub struct Ui {
    drafts: HashMap<TaskRef, Draft>,
}

#[derive(Default)]
pub struct Draft {
    pub edit: TextEdit,
    sending: Action,
    stopping: Action,
    unqueueing: Action,
}

impl Ui {
    pub fn draft(&mut self, t: &TaskRef) -> &mut Draft {
        self.drafts.entry(t.clone()).or_default()
    }

    #[cfg(test)]
    pub fn text(&self, t: &TaskRef) -> &str {
        self.drafts.get(t).map_or("", |d| &d.edit.text)
    }
}

pub fn owner(t: &TaskRef) -> String {
    format!("composer/{}/{}", t.host, t.id)
}

/// Its agent is in a turn: what is sent now steers it or waits for the turn's end.
fn working(task: &Task) -> bool {
    task.running && !background_idle(task)
}

/// A task no agent has worked on starts with no more words than its description.
fn starts_empty(s: &State, task: &Task) -> bool {
    let lasts = matches!(task.task_type.as_deref(), Some("assistant" | "pens" | "pen" | "stack"));
    task.kind == "task" && !lasts && task.session_id.is_none() && !task.running && s.host(&task.host_id).is_some_and(can_run_agents)
}

fn send(s: &mut State, t: &TaskRef, queue: bool) {
    let Some(task) = s.task(t).cloned() else { return };
    let empty = starts_empty(s, &task);
    let draft = s.composer.draft(t);
    if rewind::is_command(&draft.edit.text) {
        draft.edit = TextEdit::default();
        return rewind::open(s, t, None);
    }
    let sent = draft.edit.text.clone();
    if draft.sending.busy() || (sent.trim().is_empty() && !empty) || s.client.is_none() {
        return;
    }
    let mut payload = json!({ "id": t.id, "text": sent.trim() });
    if queue && working(&task) && task.steerable {
        payload["queue"] = true.into();
    }
    let (at, to) = (t.clone(), t.clone());
    let done = move |s: &mut State, answer: Option<Value>, tx: &mut Tx| {
        if answer.is_some() {
            let draft = s.composer.draft(&to);
            let left = after_send(&draft.edit.text, &sent).to_owned();
            if left != draft.edit.text {
                draft.edit.replace_text(left);
            }
            tx.scroll_to_bottom(thread::list_key(&to));
        }
    };
    action::run(s, &t.host, "tasks.send", payload, move |s| &mut s.composer.draft(&at).sending, done);
}

fn stop(s: &mut State, t: &TaskRef) {
    if !s.composer.draft(t).stopping.busy() {
        let at = t.clone();
        action::run(s, &t.host, "tasks.stop", json!({ "id": t.id }), move |s| &mut s.composer.draft(&at).stopping, |_, _, _| {});
    }
}

/// Takes the queued message back into the field, before what is typed there: the one the host says it dropped, for the
/// agent may have been given it just before.
fn unqueue(s: &mut State, t: &TaskRef) {
    if s.composer.draft(t).unqueueing.busy() {
        return;
    }
    let (at, to) = (t.clone(), t.clone());
    let done = move |s: &mut State, answer: Option<Value>, tx: &mut Tx| {
        let Some(task) = answer else { return };
        let Some(said) = task["queued_message"].as_str().map(str::trim).filter(|said| !said.is_empty()) else { return };
        let edit = &mut s.composer.draft(&to).edit;
        let typed = edit.text.clone();
        edit.replace_text(if typed.trim().is_empty() { said.to_owned() } else { format!("{said}\n\n{typed}") });
        tx.focus(owner(&to), false);
    };
    action::run(s, &t.host, "tasks.dropQueued", json!({ "id": t.id }), move |s| &mut s.composer.draft(&at).unqueueing, done);
}

fn mode_of(s: &State, task: &Task) -> String {
    task.permission_mode.clone().unwrap_or_else(|| inherited(s, task))
}

fn cycle(s: &mut State, t: &TaskRef) {
    let Some(task) = s.task(t) else { return };
    let now = mode_of(s, task);
    let next = ROUND.iter().position(|m| *m == now).map_or(ROUND[0], |i| ROUND[(i + 1) % ROUND.len()]);
    s.update_task(t, json!({ "permission_mode": next }));
}

/// The menu of what the agent may do without asking.
pub fn modes_menu(s: &State, t: &TaskRef, layer: &mut Vec<El>) {
    let Some(task) = s.task(t) else { return };
    let (now, from) = (task.permission_mode.as_deref(), inherited(s, task));
    let set = |t: &TaskRef, to: Value| {
        let t = t.clone();
        move |s: &mut State, _: &mut Tx| {
            s.over = None;
            s.update_task(&t, json!({ "permission_mode": to }));
        }
    };
    let own = MenuItem::new(format!("{} (default)", mode_label(&from))).key("mode/none").description("As the project has it").radio(now.is_none());
    let first = Menu::new("modes").label("Permission mode").min_width(300.0).item(own.on_select_tx(set(t, Value::Null))).separator();
    let all = MODES.iter().map(|(mode, label, about)| {
        MenuItem::new(*label).key(format!("mode/{mode}")).description(*about).radio(now == Some(*mode)).on_select_tx(set(t, (*mode).into()))
    });
    menu(all.fold(first, Menu::item), layer);
}

/// Shows a menu that closes whatever [`Over`] had opened it.
pub fn menu(menu: Menu, layer: &mut Vec<El>) {
    let closes = |s: &mut State, _: &mut Tx| {
        if matches!(s.over, Some(Over::Modes(_) | Over::PlanModes(_))) {
            s.over = None;
        }
    };
    menu.open(true).on_close_tx(closes).build_overlay(&ui::kit(), layer);
}

/// A button that says what is picked and opens a menu of the rest.
pub fn select(key: String, label: &str, now: &str, glyph: Option<&'static Icon>) -> El {
    ui::tap(key, format!("{label}: {now}"))
        .h(24.0)
        .px(7.0)
        .gap(5.0)
        .radius(6.0)
        .border(1.0, theme::line())
        .hover(theme::hover())
        .help(label)
        .children(glyph.map(|g| ui::icon(g, 12.0, theme::muted())))
        .child(text(now.to_owned()).font(TextStyle::new(11.5, 400.0)).color(theme::muted()))
        .child(ui::icon(&icons::CHEVRON_DOWN, 11.0, theme::faint()))
}

/// A field of several lines that grows with what is written up to `tall`, then scrolls. Enter starts a line in it.
pub fn growing(field: El, round: f32, tall: f32) -> El {
    let clear = Color::TRANSPARENT;
    let bare = field.return_inserts_newline(true).fill(clear).border(0.0, clear).focus_border(clear);
    col()
        .max_h(tall)
        .radius(round)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .focus_visible_within_ring(1.0, -1.0, theme::accent())
        .child(col().key("scroll").w_full().shrink().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(bare))
}

fn round(key: String, label: &str, fill: Color, off: bool) -> El {
    let shape = ui::tap(key, label).center().size(28.0, 28.0).radius(14.0).fill(fill).hover(theme::hover()).help(label);
    if off { shape.disabled(true).opacity(0.45) } else { shape }
}

/// A message that waits, over the field.
fn waiting(mark: El, said: &str, how: &str, right: Option<El>) -> El {
    let lines = said.trim();
    let body = col()
        .w(0.0)
        .grow(1.0)
        .gap(2.0)
        .child(text(lines.to_owned()).font(TextStyle::new(12.5, 400.0).lh(18.0)).color(theme::fg()).w_full().max_lines(3))
        .child(text(how.to_owned()).font(type_::FAINT).color(theme::faint()).w_full().wrap());
    col()
        .w_full()
        .child(row().w_full().items_start().gap(8.0).pl(16.0).pr(8.0).py(8.0).child(el().pt(3.0).child(mark)).child(body).children(right))
        .child(ui::line())
}

fn placeholder(s: &State, task: &Task) -> &'static str {
    let typed = |of: &str| task.kind == "task" && task.task_type.as_deref() == Some(of);
    match () {
        () if working(task) && task.steerable => "Message the agent: it reads it after its current step, or Alt+Enter to queue it for after its turn…",
        () if working(task) && task.queued_message.is_some() => "Add to the queued message…",
        () if working(task) => "Queue a message for when the agent finishes…",
        () if dependency_queued(task) => "Queue a message for when its agent starts…",
        () if review::kind(task) == Some(review::Of::Review) => "Ask the reviewer about its findings…",
        () if review::kind(task) == Some(review::Of::Summary) => "Ask about the changes…",
        () if review::kind(task) == Some(review::Of::Step) => "Ask about its findings…",
        () if typed("assistant") => "Message your assistant…",
        () if typed("pens") => "What are you working on? E.g. today it's the pricing page and the footer fix",
        () if typed("pen") => "Ask about this pen's tasks, or what to do next: e.g. how's it going, or add a task for the footer fix",
        () if starts_empty(s, task) => "Add extra instructions, or press Enter to start",
        () => "Reply to the agent…",
    }
}

pub fn view(s: &State, t: &TaskRef, task: &Task) -> El {
    let fresh = Draft::default();
    let draft = s.composer.drafts.get(t).unwrap_or(&fresh);
    let me = owner(t);
    let (works, steers) = (working(task), task.steerable);
    let typed = !draft.edit.text.trim().is_empty();
    let busy = draft.sending.busy();
    let stopped = draft.stopping.error.as_ref().map(|why| format!("Couldn't stop the agent: {why}"));
    let errors = [draft.sending.error.clone(), stopped, draft.unqueueing.error.clone()].into_iter().flatten().enumerate();
    let errors = errors.map(|(i, why)| ui::error_text(&why).key(format!("error/{i}")).mb(8.0));

    let steering = task.steering.iter().map(|m| {
        let how = format!("{}the agent reads it once it finishes its current step", if m.from_agent { "From another agent: " } else { "Sent: " });
        waiting(ui::spinner(12.0, theme::faint()), &m.text, &how, None).key(format!("steer/{}", m.id))
    });
    let queued = task.queued_message.as_ref().filter(|q| !q.is_empty()).map(|q| {
        let to = t.clone();
        let how =
            if task.running { "Queued: sends when the agent finishes its turn, or press Stop to send it now" } else { "Queued: sends with the next message" };
        let back = ui::icon_button(format!("{me}/unqueue"), "Unqueue and edit", &icons::X, 24.0).on_press(move |s: &mut State| unqueue(s, &to));
        waiting(ui::icon(&icons::CLOCK, 12.0, theme::faint()), q, how, Some(back)).key("queued")
    });

    let (at, keys) = (t.clone(), t.clone());
    let hint = placeholder(s, task);
    let field = ui::input(me.clone(), "Message to the agent", hint, &draft.edit)
        .font(type_::BUBBLE)
        .px(16.0)
        .pt(12.0)
        .pb(4.0)
        .fill(Color::TRANSPARENT)
        .border(0.0, Color::TRANSPARENT)
        .focus_border(Color::TRANSPARENT)
        .on_edit(edit_access(move |s: &mut State| &mut s.composer.draft(&at).edit))
        .on_input_key(move |s: &mut State, k: &KeyEvent, _: &mut Tx| {
            match k.key {
                Key::Enter if !k.mods.shift => send(s, &keys, k.mods.alt),
                Key::Tab if k.mods.shift => cycle(s, &keys),
                _ => return false,
            }
            true
        });
    let field = col().key("scroll").w_full().max_h(260.0).scroll(ScrollSpec { stick_bottom: false }).child(field);

    let mode = mode_of(s, task);
    let to = t.clone();
    let modes = select("modes-trigger".into(), "Permission mode", mode_label(&mode), Some(&icons::SHIELD_QUESTION_MARK))
        .on_press(move |s: &mut State| s.over = Some(Over::Modes(to.clone())));
    let small = |said: String| text(said).font(type_::FAINT).color(theme::faint());
    let model = task.model.as_ref().filter(|m| !m.is_empty()).map(|m| small(m.clone()).key("model").help("The agent's model"));
    let session = task.session_id.as_ref().map_or_else(|| "new session".to_owned(), |id| format!("session {}", id.chars().take(8).collect::<String>()));

    let quiet = theme::fg().alpha(0.1);
    let main = |label: &str, off: bool| {
        let to = t.clone();
        let mark = if busy { ui::spinner(14.0, Color::WHITE) } else { ui::icon(&icons::ARROW_UP, 15.0, if off { theme::faint() } else { Color::WHITE }) };
        round(format!("{me}/send"), label, if off { quiet } else { theme::accent_strong() }, off || busy)
            .busy(busy)
            .child(mark)
            .on_press(move |s: &mut State| send(s, &to, false))
    };
    let mut buttons = Vec::new();
    if works && steers && typed {
        let to = t.clone();
        let later = round(format!("{me}/queue"), "Queue: send when the agent finishes its turn (Alt+Enter)", quiet, busy);
        buttons.push(later.child(ui::icon(&icons::LIST_END, 14.0, theme::fg())).on_press(move |s: &mut State| send(s, &to, true)));
    }
    if works && typed {
        buttons.push(main(if steers { "Send to the agent now (Enter)" } else { "Queue (Enter)" }, false));
    }
    if works {
        let to = t.clone();
        let stops = round(format!("{me}/stop"), "Stop the agent", quiet, draft.stopping.busy());
        buttons.push(stops.child(ui::icon(&icons::SQUARE, 11.0, theme::fg())).on_press(move |s: &mut State| stop(s, &to)));
    } else {
        buttons.push(main("Send (Enter)", !typed && !starts_empty(s, task)));
    }

    let bar = row()
        .key("bar")
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .pb(8.0)
        .pt(4.0)
        .child(modes)
        .children(model)
        .child(small(session).key("session"))
        .child(spacer().key("space"))
        .child(row().key("buttons").gap(6.0).children(buttons));
    let shape = col()
        .key("box")
        .w_full()
        .radius(16.0)
        .fill(theme::panel2())
        .border(1.0, theme::line_strong())
        .focus_visible_within_ring(1.0, -1.0, theme::accent().alpha(0.5))
        .children(steering)
        .children(queued)
        .child(field)
        .child(bar);
    let inner = col().w_full().max_w(COLUMN).children(rewind::note(s, t, task)).children(errors).child(shape);
    row().key("composer").w_full().justify_center().px(20.0).pb(16.0).pt(4.0).child(inner)
}
