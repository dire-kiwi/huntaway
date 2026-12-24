//! Where a message to an agent is written (apps/web/src/components/task/thread/Composer.tsx). A draft is its task's, kept
//! while another task is open.

use std::collections::HashMap;

use huntaway_client::logic::board::background_idle;
use huntaway_client::logic::comments::{Comment, with_comments};
use huntaway_client::logic::files::base_name;
use huntaway_client::logic::kanban::can_run_agents;
use huntaway_client::logic::message::{split_attachments, with_attachments};
use huntaway_client::logic::modes::{MODES, mode_label};
use huntaway_client::logic::query::{dependency_queued, limit_queued};
use huntaway_client::logic::thread::after_send;
use huntaway_client::model::Task;
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, edit_access, el, row, spacer, text};
use rune_kit::{Menu, MenuItem};
use serde_json::{Value, json};

use crate::action::{self, Action};
use crate::attach::{self, Files, Place};
use crate::complete::{self, Picker};
use crate::requests::inherited;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::thread::{self, COLUMN};
use crate::{changes, dictate, icons, models, review, rewind, task, ui};

/// The modes Shift+Tab goes round.
const ROUND: [&str; 4] = ["default", "acceptEdits", "auto", "plan"];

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
    pub files: Files,
    pub commands: Picker,
    pub refs: Picker,
    /// The model that is written by its id.
    pub naming: Option<TextEdit>,
    /// Escape was pressed last: Shift+Tab then leaves the field.
    leaves: bool,
}

impl Ui {
    pub fn draft(&mut self, t: &TaskRef) -> &mut Draft {
        self.drafts.entry(t.clone()).or_default()
    }

    /// Those with something in them.
    pub fn written(&self) -> impl Iterator<Item = (&TaskRef, &Draft)> {
        self.drafts.iter().filter(|(_, d)| !d.edit.text.is_empty() || !d.files.ready.is_empty())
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
    let comments = s.comments.get(t).map(|r| r.comments.clone()).unwrap_or_default();
    let draft = s.composer.draft(t);
    if rewind::is_command(&draft.edit.text) {
        draft.edit = TextEdit::default();
        return rewind::open(s, t, None);
    }
    let (sent, files) = (draft.edit.text.clone(), draft.files.paths());
    let body = with_attachments(&with_comments(&sent, &comments), &files);
    if draft.sending.busy() || draft.files.uploading() || (body.is_empty() && !empty) || s.client.is_none() {
        return;
    }
    let mut payload = json!({ "id": t.id, "text": body });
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
            draft.files.sent(&files);
            changes::comment(s, &to, |r| r.sent(&comments));
            tx.scroll_to_bottom(thread::list_key(&to));
        }
    };
    action::run(s, &t.host, "tasks.send", payload, move |s| &mut s.composer.draft(&at).sending, done);
    // What comes of it is in the thread.
    s.task.tab = Some(task::Tab::Thread);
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
        let (said, files) = split_attachments(said);
        let draft = s.composer.draft(&to);
        draft.files.ready.extend(files);
        let typed = draft.edit.text.clone();
        let parts = [said.trim(), typed.as_str()].into_iter().filter(|p| !p.trim().is_empty());
        draft.edit.replace_text(parts.collect::<Vec<_>>().join("\n\n"));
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
        if matches!(s.over, Some(Over::Modes(_) | Over::PlanModes(_) | Over::Model(_) | Over::Effort(_) | Over::Versions(..) | Over::Briefs(_))) {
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
        .child(text(now.to_owned()).font(TextStyle::new(11.5, 400.0)).color(theme::muted()).shrink().truncate())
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
fn waiting(s: &State, host: &str, mark: El, said: &str, how: &str, right: Option<El>) -> El {
    let (words, files) = split_attachments(said.trim());
    let words = (!words.is_empty()).then(|| text(words).key("said").font(TextStyle::new(13.0, 400.0).lh(18.0)).color(theme::muted()).w_full().max_lines(4));
    let body = col()
        .w(0.0)
        .grow(1.0)
        .gap(2.0)
        .children(words)
        .children(attach::list(s, host, &files))
        .child(text(how.to_owned()).font(type_::FAINT).color(theme::faint()).w_full().wrap());
    col()
        .w_full()
        .child(row().w_full().items_start().gap(8.0).pl(16.0).pr(8.0).py(8.0).child(el().pt(3.0).child(mark)).child(body).children(right))
        .child(ui::line())
}

/// What stopping the agent comes to.
fn stop_title(task: &Task) -> &'static str {
    match () {
        () if task.queued_message.is_some() => "Stop and send the queued message now",
        () if !task.steerable => "Stop the agent",
        () if !task.steering.is_empty() => "Stop: the agent ends its turn, then reads your message",
        () => "Stop: the agent ends its turn, and you can reply to carry on",
    }
}

fn placeholder(s: &State, task: &Task, comments: usize) -> &'static str {
    let typed = |of: &str| task.kind == "task" && task.task_type.as_deref() == Some(of);
    match () {
        () if comments == 1 => "Add a message to the comment, or press Enter to send it…",
        () if comments > 1 => "Add a message to the comments, or press Enter to send them…",
        () if working(task) && task.steerable => "Message the agent: it reads it after its current step, or Alt+Enter to queue it for after its turn…",
        () if working(task) && task.queued_message.is_some() => "Add to the queued message…",
        () if working(task) => "Queue a message for when the agent finishes…",
        () if dependency_queued(task) || limit_queued(task) => "Queue a message for when its agent starts…",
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

/// The comments on the changes that go with the message.
fn commented(comments: &[Comment]) -> Option<El> {
    let how = match comments.len() {
        0 => return None,
        1 => "A comment on the diff, sent with this message".to_owned(),
        n => format!("{n} comments on the diff, sent with this message"),
    };
    let chips = comments.iter().map(|c| {
        let at = format!("{}:{}", base_name(&c.on.path), c.on.at.line);
        let gone = c.id.clone();
        let close = ui::icon_button(format!("commented/{gone}/delete"), "Remove the comment", &icons::X, 18.0).on_press(move |s: &mut State| {
            if let Some(t) = s.open.clone() {
                changes::comment(s, &t, |r| r.remove(std::slice::from_ref(&gone)));
            }
        });
        row()
            .key(format!("commented/{}", c.id))
            .max_w(320.0)
            .items_center()
            .gap(6.0)
            .h(24.0)
            .pl(8.0)
            .pr(3.0)
            .radius(6.0)
            .fill(theme::raised())
            .help(format!("{}, {}: {}", c.on.path, c.on.range(), c.note))
            .child(text(at).font(type_::KEY).color(theme::muted()))
            .child(text(c.note.replace('\n', " ")).font(type_::SMALL).color(theme::fg()).shrink().truncate())
            .child(close)
    });
    let head =
        row().gap(6.0).items_center().child(ui::icon(&icons::MESSAGE_SQUARE, 11.0, theme::accent())).child(text(how).font(type_::FAINT).color(theme::faint()));
    let body = col().w_full().gap(6.0).px(16.0).py(8.0).child(head).child(row().w_full().flex_wrap().gap(6.0).children(chips));
    Some(col().key("commented").w_full().child(body).child(ui::line()))
}

pub fn view(s: &State, t: &TaskRef, task: &Task) -> El {
    let fresh = Draft::default();
    let draft = s.composer.drafts.get(t).unwrap_or(&fresh);
    let me = owner(t);
    let (works, steers) = (working(task), task.steerable);
    let comments = s.comments.get(t).map_or(&[][..], |r| &r.comments);
    let typed = !draft.edit.text.trim().is_empty() || !draft.files.is_empty() || !comments.is_empty();
    let place = Place::Message(t.clone());
    let busy = draft.sending.busy();
    let stopped = draft.stopping.error.as_ref().map(|why| format!("Couldn't stop the agent: {why}"));
    let errors = [draft.sending.error.clone(), stopped, draft.unqueueing.error.clone()].into_iter().flatten().enumerate();
    let errors = errors.map(|(i, why)| ui::error_text(&why).key(format!("error/{i}")).mb(8.0));

    let steering = task.steering.iter().map(|m| {
        let how = format!("{}the agent reads it once it finishes its current step", if m.from_agent { "From another agent: " } else { "Sent: " });
        waiting(s, &t.host, ui::spinner(12.0, theme::faint()), &m.text, &how, None).key(format!("steer/{}", m.id))
    });
    let queued = task.queued_message.as_ref().filter(|q| !q.is_empty()).map(|q| {
        let to = t.clone();
        let how = match () {
            () if task.running => "Queued: sends when the agent finishes its turn, or press Stop to send it now",
            () if dependency_queued(task) => "Queued: sends when the agent starts, once the tasks it depends on are merged",
            () if limit_queued(task) => "Queued: sends when the agent carries on, once its usage limit resets",
            () => "Queued: sends with the next message",
        };
        let back = ui::icon_button(format!("{me}/unqueue"), "Unqueue and edit", &icons::X, 24.0).on_press(move |s: &mut State| unqueue(s, &to));
        waiting(s, &t.host, ui::icon(&icons::CLOCK, 12.0, theme::faint()), q, how, Some(back)).key("queued")
    });

    let written = draft.edit.text.as_str();
    let owner = (t.host.clone(), task.profile_id.clone());
    let commands = complete::commands(s, t, task, written, &draft.commands);
    let help = if commands.is_some() { None } else { complete::hint(s, t, task, written) };
    let commands = commands.map(|menu| complete::commands_view(t, &menu, &draft.commands));
    let of = t.clone();
    let refs = complete::refs_view(s, &owner, &draft.edit, &draft.refs, &me, move |s| {
        let draft = s.composer.draft(&of);
        (&mut draft.edit, &mut draft.refs)
    });
    let pad = |e: El| e.px(16.0).pb(8.0);

    let (at, keys, changed, pastes) = (t.clone(), t.clone(), t.clone(), place.clone());
    let hint = placeholder(s, task, comments.len());
    let field = ui::input(me.clone(), "Message to the agent", hint, &draft.edit)
        .font(type_::BUBBLE)
        .px(16.0)
        .pt(12.0)
        .pb(4.0)
        .fill(Color::TRANSPARENT)
        .border(0.0, Color::TRANSPARENT)
        .focus_border(Color::TRANSPARENT)
        .on_edit(edit_access(move |s: &mut State| &mut s.composer.draft(&at).edit))
        .on_input_change(move |s: &mut State, _: &mut Tx| {
            let draft = s.composer.draft(&changed);
            complete::typed(&mut draft.commands, &mut draft.refs, &draft.edit.text);
        })
        .on_input_paste(move |s: &mut State, had, _| attach::paste(s, &pastes, had))
        .on_input_key(move |s: &mut State, k: &KeyEvent, tx: &mut Tx| {
            if dictate::on_key(s, &Place::Message(keys.clone()), k) || complete::on_key(s, &keys, k, tx) {
                return true;
            }
            let leaving = std::mem::replace(&mut s.composer.draft(&keys).leaves, k.key == Key::Escape);
            match k.key {
                Key::Enter if !k.mods.shift => send(s, &keys, k.mods.alt),
                Key::Tab if k.mods.shift && !leaving => cycle(s, &keys),
                _ => return false,
            }
            true
        })
        .chain_on_key_up(|s: &mut State, k: &KeyEvent, _: &mut Tx| dictate::on_key_up(s, k));
    let field = col().key("scroll").w_full().max_h(260.0).scroll(ScrollSpec { stick_bottom: false }).child(field);

    let mode = mode_of(s, task);
    let to = t.clone();
    let modes = select("modes-trigger".into(), "Permission mode", mode_label(&mode), Some(&icons::SHIELD_QUESTION_MARK))
        .on_press(move |s: &mut State| s.over = Some(Over::Modes(to.clone())));
    let small = |said: String| text(said).font(type_::FAINT).color(theme::faint());
    let session = task.session_id.as_ref().map_or_else(|| "new session".to_owned(), |id| format!("session {}", id.chars().take(8).collect::<String>()));

    let quiet = theme::fg().alpha(0.1);
    let main = |label: &str, off: bool| {
        let to = t.clone();
        let mark = if busy { ui::spinner(14.0, Color::WHITE) } else { ui::icon(&icons::ARROW_UP, 15.0, if off { theme::faint() } else { Color::WHITE }) };
        round(format!("{me}/send"), label, if off { quiet } else { theme::accent_strong() }, off || busy || draft.files.uploading())
            .busy(busy)
            .child(mark)
            .on_press(move |s: &mut State| send(s, &to, false))
    };
    let mut buttons = Vec::new();
    if works && steers && typed {
        let to = t.clone();
        let later = round(format!("{me}/queue"), "Queue: send when the agent finishes its turn (Alt+Enter)", quiet, busy || draft.files.uploading());
        buttons.push(later.child(ui::icon(&icons::LIST_END, 14.0, theme::fg())).on_press(move |s: &mut State| send(s, &to, true)));
    }
    if works && typed {
        buttons.push(main(if steers { "Send to the agent now (Enter)" } else { "Queue (Enter)" }, false));
    }
    if works {
        let to = t.clone();
        let stops = round(format!("{me}/stop"), stop_title(task), quiet, draft.stopping.busy());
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
        .children(models::pickers(s, t, task, draft.naming.as_ref()))
        .child(small(session).key("session").shrink().truncate())
        .child(spacer().key("space"))
        .children(dictate::view(s, &place, &me))
        .child(attach::button(format!("{me}/attach"), &place))
        .child(row().key("buttons").gap(6.0).children(buttons));
    let shape = col()
        .key("box")
        .w_full()
        .radius(16.0)
        .fill(theme::panel2())
        .border(1.0, if draft.files.over { theme::accent() } else { theme::line_strong() })
        .focus_visible_within_ring(1.0, -1.0, theme::accent().alpha(0.5))
        .children(steering)
        .children(queued)
        .children(commented(comments))
        .children(commands)
        .children(help)
        .children(refs)
        .child(field)
        .children(complete::mentions(s, &owner, written).map(pad))
        .children(attach::draft(s, &place, &draft.files).map(pad))
        .child(bar);
    let shape = attach::drops(shape, &place);
    let inner = col().w_full().max_w(COLUMN).children(rewind::note(s, t, task)).children(errors).child(shape);
    row().key("composer").w_full().justify_center().px(20.0).pb(16.0).pt(4.0).child(inner)
}
