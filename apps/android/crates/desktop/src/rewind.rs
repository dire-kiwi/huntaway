//! Going back to before a message: the worktree's files, and the agent's conversation where it can
//! (apps/web/src/components/task/Rewind.tsx).

use huntaway_client::logic::kanban::time_ago;
use huntaway_client::logic::turns::{Turn, Turns, has_turns, rewind_choices, turn_said};
use huntaway_client::model::Task;
use rune::{El, TextEdit, Tx, col, row, text};
use serde_json::json;

use crate::action::{self, Action};
use crate::reads::Got;
use crate::state::{Over, State, TaskRef};
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{icons, task};

#[derive(Default)]
pub struct Ui {
    /// The message that was picked, by its id.
    picked: Option<i64>,
    /// Whether the agent's conversation goes back too, and the branch; as it is offered until something is said.
    conversation: Option<bool>,
    branch: bool,
    action: Action,
}

/// What `/rewind` alone in the composer asks for.
pub fn is_command(said: &str) -> bool {
    said.trim() == "/rewind"
}

/// Asks which message to go back to, or how to go back to before `message`.
pub fn open(s: &mut State, t: &TaskRef, message: Option<i64>) {
    s.rewind = Ui { picked: message, ..Ui::default() };
    s.reread(&["checkpoints.turns"]);
    s.over = Some(Over::Rewind(t.clone()));
}

pub fn turns(s: &State, t: &TaskRef) -> Got<Turns> {
    s.read_as(&t.host, "checkpoints.turns", json!({ "task_id": t.id }), None)
}

pub fn view(s: &State, t: &TaskRef) -> Option<El> {
    let task = s.task(t)?;
    let all = turns(s, t);
    let picked = all.is().and_then(|all| all.turns.iter().find(|one| s.rewind.picked.is_some() && one.message_id == s.rewind.picked));
    Some(match picked {
        Some(turn) => ask(s, t, turn, all.is().and_then(|all| all.head.as_deref())),
        None => choose(s, task, &all),
    })
}

fn choose(s: &State, task: &Task, all: &Got<Turns>) -> El {
    let intro = "Go back to before one of your messages to reword it: the message comes back here to change and send again, and the worktree's files go back \
                 to how they were before it.";
    let choices = all.is().map(|all| rewind_choices(&all.turns)).unwrap_or_default();
    let why = match all {
        _ if !has_turns(task) => Some("This thread has no checkpoints to go back to: only a task with a worktree of its own keeps them.".to_owned()),
        Got::Refused(why) => Some(format!("Couldn't read the task's turns: {why}")),
        Got::Is(all) if !all.available => Some(format!("There's nothing to rewind: {}.", all.reason)),
        Got::Is(_) if choices.is_empty() => Some("There are no messages to go back to yet.".into()),
        _ => None,
    };
    let body = match (why, all) {
        (Some(why), _) => ui::prose(why),
        (None, Got::Is(_)) => {
            let first = choices.iter().position(|t| t.rewind.ok);
            let lines = choices.iter().enumerate().map(|(i, turn)| line(s, turn, first == Some(i)));
            ui::scroller("rewind/turns").w_full().max_h(380.0).role("group").label("Messages to rewind to").children(lines)
        }
        _ => row().items_center().gap(6.0).child(ui::spinner(13.0, theme::faint())).child(ui::prose("Loading the messages…")),
    };
    let foot = row().w_full().justify_end().child(ui::button("rewind/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over));
    ui::dialog("rewind/which", "Rewind", 560.0, vec![ui::prose(intro), body.key("rewind/list")], foot, State::close_over)
}

fn line(s: &State, t: &Turn, first: bool) -> El {
    let dim = |said: String| text(said).font(type_::FAINT).color(theme::faint());
    let stat = turn_said(t);
    let head = row()
        .gap(8.0)
        .child(text(format!("Turn {}", t.turn)).font(type_::FAINT).color(theme::muted()))
        .child(dim(time_ago(&t.at, s.now)).help(s.zone.date_time(&t.at)))
        .children((!stat.is_empty()).then(|| dim(stat)))
        .children(t.auto.then(|| dim("from the board".into())));
    let said = if t.text.is_empty() { "(no message)".to_owned() } else { t.text.clone() };
    let words = text(said.clone()).font(type_::NAV).color(theme::fg()).w_full().truncate();
    let lines = col().w_full().gap(2.0).child(head).child(words).children((!t.rewind.ok).then(|| dim(t.rewind.reason.clone())));
    let shape = ui::tap(format!("rewind/to/{}", t.n), format!("Turn {}: {said}", t.turn)).w_full().px(10.0).py(6.0).radius(8.0).child(lines);
    if !t.rewind.ok {
        return shape.opacity(0.5).disabled(true);
    }
    let id = t.message_id;
    let shape = shape.hover(theme::hover()).help("Rewind to before this message").on_press(move |s: &mut State| s.rewind.picked = id);
    if first { shape.autofocus() } else { shape }
}

/// How `turn` is gone back to.
fn ask(s: &State, t: &TaskRef, turn: &Turn, head: Option<&str>) -> El {
    let can = &turn.rewind.conversation;
    let back = can.ok && s.rewind.conversation.unwrap_or(true);
    let said =
        text(if turn.text.is_empty() { "(no message)".to_owned() } else { turn.text.clone() }).font(type_::BODY).color(theme::fg()).w_full().max_lines(4);
    let said = col().w_full().px(12.0).py(8.0).radius(8.0).fill(theme::raised()).child(said);
    let intro = "The worktree's files go back to how they were before this message. Files git ignores (build output) are left alone, and the files as they \
                 are now are kept in a git ref, in case.";
    let title = match (can.ok, can.fresh) {
        (false, _) => "The agent's conversation can't go back",
        (_, true) => "Start the agent's conversation over: this message began it",
        _ => "Take the agent's conversation back too, so it carries on from before this message",
    };
    let more = if can.ok {
        "Your next message goes to it from there. The thread keeps what came after, marked as rewound.".to_owned()
    } else {
        format!("{}. Only the files are rewound; the agent still remembers what came after.", can.reason)
    };
    let box_ = |key: &str, title: String, more: String, on: bool| {
        let more = text(more).font(type_::SMALL).color(theme::faint()).w_full().wrap().pl(23.0);
        let check = ui::check_box(key, &title, on);
        (check, more)
    };
    let (check, note) = box_("rewind/conversation", title.into(), more, back);
    let check = if can.ok { check.on_press(move |s: &mut State| s.rewind.conversation = Some(!back)) } else { check.disabled(true).opacity(0.5) };
    let conversation = col().key("conversation").w_full().gap(3.0).child(check).child(note);
    let short = |sha: &str| sha.chars().take(8).collect::<String>();
    let moved = turn.before_head.as_deref().zip(head).filter(|(was, now)| was != now);
    let branch = moved.map(|(was, now)| {
        let on = s.rewind.branch;
        let more = format!(
            "It's at {} now. Moving it drops the commits made since from the branch (the reflog still has them); if they're pushed, the next push has to \
             force. Left as it is, those commits stay and the files show as changes undoing them.",
            short(now)
        );
        let (check, note) = box_("rewind/branch", format!("Move the branch back to {} too", short(was)), more, on);
        col().key("branch").w_full().gap(3.0).child(check.on_press(move |s: &mut State| s.rewind.branch = !on)).child(note)
    });
    let moves = moved.is_some() && s.rewind.branch;
    let why = s.rewind.action.error.as_deref().map(|why| ui::error_text(why).key("error"));
    let (who, message) = (t.clone(), turn.message_id);
    let look = Look { icon: Some(&icons::HISTORY), busy: s.rewind.action.busy(), disabled: false };
    let foot = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(ui::button("rewind/back", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_over))
        .child(ui::button("rewind/go", "Rewind", Kind::Danger, look).on_press(move |s: &mut State| go(s, &who, message, back, moves)));
    let body = [said, ui::prose(intro), conversation].into_iter().chain(branch).chain(why).collect();
    ui::dialog("rewind/how", &format!("Rewind to before turn {}", turn.turn), 560.0, body, foot, State::close_over)
}

fn go(s: &mut State, t: &TaskRef, message: Option<i64>, conversation: bool, branch: bool) {
    let Some(message) = message.filter(|_| !s.rewind.action.busy()) else { return };
    let to = t.clone();
    let what = json!({ "task_id": t.id, "message_id": message, "conversation": conversation, "branch": branch });
    action::run(
        s,
        &t.host,
        "checkpoints.rewind",
        what,
        |s| &mut s.rewind.action,
        move |s, answer, _: &mut Tx| {
            let Some(answer) = answer else { return };
            if s.over == Some(Over::Rewind(to.clone())) {
                s.over = None;
            }
            s.reread(&["checkpoints.turns"]);
            // A person's message comes back to be reworded, before what is written already.
            let said = answer["message"]["text"].as_str().map(str::trim).unwrap_or_default();
            if !conversation || said.is_empty() || answer["message"]["auto"] == true {
                return;
            }
            let draft = s.composer.draft(&to);
            let now = draft.edit.text.trim().to_owned();
            draft.edit = TextEdit::new(if now.is_empty() || is_command(&now) { said.to_owned() } else { format!("{said}\n\n{now}") });
            if s.open.as_ref() == Some(&to) {
                s.task.tab = Some(task::Tab::Thread);
            }
        },
    );
}

/// What stands over the composer until the rewound agent runs again.
pub fn note(s: &State, t: &TaskRef, task: &Task) -> Option<El> {
    let at = task.rewind.as_ref()?;
    let (who, now) = (t.clone(), s.task.of(t, "rewind"));
    let said = format!("The agent's next run carries on from before turn {}: its conversation won't have that message or what came after.", at.turn);
    let keep = ui::tap("rewind/keep", "Keep the conversation")
        .hover_brightness(1.4)
        .help("Keep the whole conversation: only the files were rewound")
        .child(text("Keep the conversation").font(type_::SMALL).color(theme::accent()))
        .on_press(move |s: &mut State| task::act(s, &who, "rewind", "checkpoints.cancelRewind", json!({ "task_id": who.id }), |_, _| {}));
    let why = now.and_then(|a| a.error.as_deref()).map(ui::error_text);
    let words = col().w(0.0).grow(1.0).child(text(said).font(type_::SMALL).color(theme::muted()).w_full().wrap()).children(why);
    Some(
        row()
            .key("rewound")
            .w_full()
            .items_center()
            .gap(8.0)
            .px(12.0)
            .py(8.0)
            .mb(8.0)
            .radius(8.0)
            .border(1.0, theme::line())
            .child(ui::icon(&icons::HISTORY, 13.0, theme::muted()))
            .child(words)
            .child(keep),
    )
}
