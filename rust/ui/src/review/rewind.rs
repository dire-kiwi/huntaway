//! Rewinding a task to before one of its turns (task/Rewind.tsx, HE-101): its files go back to the checkpoint taken
//! before the turn (`checkpoints.rewind`), and optionally its branch and its agent's conversation (on the agent's next
//! run). One [`RewindFlow`] per task for the page's life ([`rewind_of`]), shared by what opens it (a user message's
//! mark in the thread, the composer's `/rewind`) and drawn by the composer, as the React composer draws `/rewind`'s:
//!
//! - `/rewind` lists the messages to go back to before (`RewindPicker`, newest first); picking one asks how far
//!   (`RewindDialog`), whose Cancel goes back to the list.
//! - A thread's mark asks how far straight away.
//! - Once it's done with the conversation, the message rewound to goes into the composer to reword
//!   ([`crate::composer::rewound`]).
//! - [`RewindFlow::note`] is the note over the composer while the agent's next run takes its conversation back
//!   (`RewindNote`), with "Keep the conversation" (`checkpoints.cancelRewind`).

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_client::query::QueryOptions;
use huntaway_protocol::domain::Task;
use huntaway_protocol::rpc::checkpoints::{
    RewindResult, Turn, TurnConversation, TurnRewind, Turns,
};
use huntaway_widgets::controls::{Button, Checkbox};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::modal::{Modal, error_box};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::tooltip::Titled as _;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::model;
use crate::code::held::Held;

thread_local! {
    static FLOWS: RefCell<HashMap<String, Entity<RewindFlow>>> = RefCell::default();
}

/// The task's rewinding, made the first time it's asked for on this page.
pub fn rewind_of(client: &Client, host: &str, task_id: &str, cx: &mut App) -> Entity<RewindFlow> {
    let key = format!("{host}:{task_id}");
    if let Some(f) = FLOWS.with(|m| m.borrow().get(&key).cloned()) {
        return f;
    }
    let flow = cx.new(|cx| RewindFlow {
        client: client.clone(),
        host: host.into(),
        task_id: task_id.into(),
        picking: false,
        picked: None,
        conversation: false,
        branch: false,
        busy: false,
        err: None,
        note_err: None,
        turns: None,
        focused: None,
        list_focus: cx.focus_handle(),
        want_focus: false,
    });
    FLOWS.with(|m| m.borrow_mut().insert(key, flow.clone()));
    flow
}

/// What the dialog was opened on: the turn, and the task's HEAD then.
struct Picked {
    turn: Turn,
}

pub struct RewindFlow {
    client: Client,
    host: String,
    task_id: String,
    /// `/rewind`'s list is open (under the dialog, once one is picked from it).
    picking: bool,
    picked: Option<Picked>,
    conversation: bool,
    branch: bool,
    busy: bool,
    err: Option<String>,
    note_err: Option<String>,
    turns: Option<Held<Turns>>,
    /// The list's message with the keyboard (Up and Down move it), by its turn's checkpoint.
    focused: Option<i64>,
    list_focus: FocusHandle,
    want_focus: bool,
}

impl RewindFlow {
    /// The task's turns, read while this lives (from the first time they're asked for).
    pub fn turns(&mut self, cx: &mut Context<Self>) -> Option<std::rc::Rc<Turns>> {
        if self.turns.is_none() {
            self.turns = Some(Held::new(
                &self.client,
                &self.host,
                "checkpoints.turns",
                json!({ "task_id": self.task_id }),
                QueryOptions::default(),
                cx,
            ));
        }
        self.turns.as_ref()?.value()
    }

    fn turns_error(&self) -> Option<String> {
        match self.turns.as_ref()?.loaded() {
            huntaway_widgets::loading::Loaded::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// `/rewind`: the messages to pick from.
    pub fn open_picker(&mut self, cx: &mut Context<Self>) {
        self.picking = true;
        self.picked = None;
        self.focused = None;
        self.want_focus = true;
        let _ = self.turns(cx);
        cx.notify();
    }

    /// How far to rewind to before `turn` (a thread's mark, or the list's pick).
    pub fn open_dialog(&mut self, turn: Turn, cx: &mut Context<Self>) {
        self.conversation = matches!(
            &turn.rewind,
            TurnRewind::Ok(ok) if matches!(ok.conversation, TurnConversation::Ok(_))
        );
        self.branch = false;
        self.err = None;
        self.picked = Some(Picked { turn });
        let _ = self.turns(cx);
        cx.notify();
    }

    /// Whether the picker or the dialog is open.
    pub fn is_open(&self) -> bool {
        self.picking || self.picked.is_some()
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        self.err = None;
        // Back to the list it was picked from.
        self.want_focus = self.picking;
        cx.notify();
    }

    fn close_all(&mut self, cx: &mut Context<Self>) {
        self.picked = None;
        self.picking = false;
        self.err = None;
        cx.notify();
    }

    /// The worktree's HEAD now, as the turns say it.
    fn head(&self) -> Option<String> {
        match &*self.turns.as_ref()?.value()? {
            Turns::Available(t) => t.head.clone(),
            Turns::NotAvailable(_) => None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.picked else { return };
        let Some(message_id) = p.turn.message_id else {
            return;
        };
        if self.busy {
            return;
        }
        let convo_ok = matches!(
            &p.turn.rewind,
            TurnRewind::Ok(ok) if matches!(ok.conversation, TurnConversation::Ok(_))
        );
        let back = self.conversation && convo_ok;
        let moved = moved(&p.turn, self.head().as_deref());
        let payload = json!({
            "task_id": self.task_id,
            "message_id": message_id,
            "conversation": back,
            "branch": moved && self.branch,
        });
        self.busy = true;
        self.err = None;
        let (client, host, task) = (self.client.clone(), self.host.clone(), self.task_id.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "checkpoints.rewind", payload).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(v) => {
                        if let Ok(result) = serde_json::from_value::<RewindResult>(v) {
                            crate::composer::rewound(&host, &task, &result, back, cx);
                        }
                        f.close_all(cx);
                    }
                    Err(e) => f.err = crate::task::model::error_text(&e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The note over the composer while the agent's next run takes its conversation back (`RewindNote`).
    pub fn note(&mut self, task: &Task, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = task.rewind.as_ref()?;
        let this = cx.entity().downgrade();
        Some(
            div()
                .mb(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .px(px(12.))
                .py(px(8.))
                .text_px(12.)
                .text_color(theme::muted())
                .child(div().flex_none().mt(px(2.)).child(icon(Icon::History, 13., theme::accent())))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(huntaway_a11y::text(format!(
                            "The agent's next run carries on from before turn {}: its conversation won't have that message or what came after.",
                            r.turn
                        )))
                        .when_some(self.note_err.clone(), |d, e| {
                            d.child(div().text_color(tw::red_400()).child(huntaway_a11y::text(e)))
                        }),
                )
                .child(
                    div()
                        .id("keep-conversation")
                        .flex_none()
                        .text_color(theme::faint())
                        .hover(|s| s.text_color(theme::fg()))
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |f, cx| f.keep_conversation(cx));
                        })
                        .child(huntaway_a11y::text("Keep the conversation"))
                        .titled(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button),
                            "Keep the whole conversation: only the files were rewound",
                        ),
                )
                .into_any_element(),
        )
    }

    fn keep_conversation(&mut self, cx: &mut Context<Self>) {
        self.note_err = None;
        let (client, host) = (self.client.clone(), self.host.clone());
        let payload = json!({ "task_id": self.task_id });
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "checkpoints.cancelRewind", payload)
                .await;
            let _ = this.update(cx, |f, cx| {
                if let Err(e) = r {
                    f.note_err = crate::task::model::error_text(&e);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The task as the board has it now.
    fn task(&self) -> Option<std::sync::Arc<Task>> {
        self.client
            .board()
            .get()
            .tasks
            .get(&self.task_id)
            .map(|t| t.item.clone())
    }

    /// `/rewind`'s list (`RewindPicker`).
    fn picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let task = self.task();
        let data = self.turns(cx);
        let error = self.turns_error();
        let choices = match data.as_deref() {
            Some(Turns::Available(t)) => model::rewind_choices(&t.turns),
            Some(Turns::NotAvailable(t)) => model::rewind_choices(&t.turns),
            None => vec![],
        };
        let why = if !task.as_deref().is_some_and(model::has_turns) {
            Some("This thread has no checkpoints to go back to: only a task with a worktree of its own keeps them.".to_owned())
        } else if let Some(e) = &error {
            Some(format!("Couldn't read the task's turns: {e}"))
        } else if let Some(Turns::NotAvailable(t)) = data.as_deref() {
            Some(format!("There's nothing to rewind: {}.", t.reason))
        } else if data.is_some() && choices.is_empty() {
            Some("There are no messages to go back to yet.".to_owned())
        } else {
            None
        };
        let ok: Vec<i64> = choices
            .iter()
            .filter(|t| model::rewind_reason(t).is_none())
            .map(|t| t.n)
            .collect();
        if self.focused.is_none_or(|f| !ok.contains(&f)) {
            self.focused = ok.first().copied();
        }
        if self.want_focus && self.picked.is_none() {
            self.want_focus = false;
            let f = self.list_focus.clone();
            window.defer(cx, move |window, cx| window.focus(&f, cx));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_px(13.)
            .child(div().text_color(theme::muted()).child(
                huntaway_a11y::text("Go back to before one of your messages to reword it: the message comes back here to change and send again, and the worktree's files go back to how they were before it."),
            ));
        if let Some(why) = why {
            body = body.child(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(why)),
            );
        } else if data.is_none() {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(theme::faint())
                    .child(spinner(13., theme::faint()))
                    .child(huntaway_a11y::text("Loading the messages…")),
            );
        } else {
            let now = huntaway_widgets::time::now_ms();
            let mut list = div()
                .id("rewind-choices")
                .track_focus(&self.list_focus)
                .mx(px(-4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .on_key_down(cx.listener(move |f, e: &KeyDownEvent, _, cx| {
                    let key = e.keystroke.key.as_str();
                    let at = f.focused.and_then(|n| ok.iter().position(|x| *x == n));
                    match key {
                        "down" | "up" if !ok.is_empty() => {
                            let len = ok.len();
                            let next = match (at, key) {
                                (None, _) => 0,
                                (Some(i), "down") => (i + 1) % len,
                                (Some(i), _) => (i + len - 1) % len,
                            };
                            f.focused = Some(ok[next]);
                            cx.stop_propagation();
                            cx.notify();
                        }
                        "enter" | "space" => {
                            let pick = f.focused.and_then(|n| {
                                f.turns.as_ref()?.value().and_then(|t| {
                                    let list = match &*t {
                                        Turns::Available(t) => t.turns.clone(),
                                        Turns::NotAvailable(t) => t.turns.clone(),
                                    };
                                    list.into_iter().find(|x| x.n == n)
                                })
                            });
                            if let Some(t) = pick {
                                cx.stop_propagation();
                                f.open_dialog(t, cx);
                            }
                        }
                        _ => {}
                    }
                }));
            let focused_here = self.list_focus.is_focused(window);
            for t in choices {
                let reason = model::rewind_reason(&t).map(str::to_owned);
                let can = reason.is_none();
                let lit = can && focused_here && self.focused == Some(t.n);
                let stat = model::turn_stat(&t);
                let at = crate::model::parse_time(&t.at).unwrap_or(now);
                let mut meta = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("Turn {}", t.turn)))
                    .child(huntaway_widgets::time::time_ago(at, now));
                if !stat.is_empty() {
                    meta = meta.child(huntaway_a11y::text(stat));
                }
                if t.auto {
                    meta = meta.child(huntaway_a11y::text("from the board"));
                }
                let text = if t.text.is_empty() {
                    "(no message)".to_owned()
                } else {
                    t.text.clone()
                };
                let this = cx.entity().downgrade();
                let turn = t.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("rewind-turn-{}", t.n)))
                        .w_full()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if lit {
                            alpha(theme::accent(), 0.6)
                        } else {
                            gpui::transparent_black()
                        })
                        .when(lit, |d| d.bg(white(0.05)))
                        .px(px(10.))
                        .py(px(6.))
                        .when(can, |d| {
                            d.hover(|s| s.bg(white(0.05))).on_click(move |_, _, cx| {
                                let t = turn.clone();
                                let _ = this.update(cx, |f, cx| f.open_dialog(t, cx));
                            })
                        })
                        .when(!can, |d| d.opacity(0.5))
                        .tooltip(huntaway_widgets::tooltip::text(
                            reason
                                .clone()
                                .unwrap_or_else(|| "Rewind to before this message".into()),
                        ))
                        .child(meta)
                        .child(
                            div()
                                .line_clamp(2)
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(text)),
                        )
                        .when_some(reason.clone(), |d, r| {
                            d.child(
                                div()
                                    .text_px(11.5)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(r)),
                            )
                        })
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                .title(
                                    reason
                                        .unwrap_or_else(|| "Rewind to before this message".into()),
                                )
                                .disabled(!can)
                                .key(format!("turn-{}", t.n)),
                        ),
                );
            }
            body = body.child(list.a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Messages to rewind to"),
            ));
        }
        let this = cx.entity().downgrade();
        Modal::new(
            "rewind-picker",
            huntaway_a11y::text("Rewind"),
            move |_, cx| {
                let _ = this.update(cx, |f, cx| f.close_all(cx));
            },
        )
        .child(body)
        .into_any_element()
    }

    /// How far to go back to before the turn picked (`RewindDialog`).
    fn dialog(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let turn = self.picked.as_ref()?.turn.clone();
        let head = self.head();
        let convo = match &turn.rewind {
            TurnRewind::Ok(ok) => Some(ok.conversation.clone()),
            TurnRewind::NotOk(_) => None,
        };
        let convo_ok = matches!(convo, Some(TurnConversation::Ok(_)));
        let moved = moved(&turn, head.as_deref());
        let this = cx.entity().downgrade();
        let quote = div()
            .line_clamp(4)
            .border_l_2()
            .border_color(theme::line_strong())
            .pl(px(10.))
            .text_color(theme::muted())
            .child(if turn.text.is_empty() {
                "(no message)".to_owned()
            } else {
                turn.text.clone()
            });
        let convo_text = match &convo {
            Some(TurnConversation::Ok(ok)) if ok.fresh => {
                "Start the agent's conversation over: this message began it"
            }
            Some(TurnConversation::Ok(_)) => {
                "Take the agent's conversation back too, so it carries on from before this message"
            }
            _ => "The agent's conversation can't go back",
        };
        let convo_hint = match &convo {
            Some(TurnConversation::NotOk(n)) => format!(
                "{}. Only the files are rewound; the agent still remembers what came after.",
                n.reason
            ),
            _ => "Your next message goes to it from there. The thread keeps what came after, marked as rewound.".into(),
        };
        let toggle = this.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_px(13.)
            .child(quote)
            .child(div().text_color(theme::muted()).child(
                huntaway_a11y::text("The worktree's files go back to how they were before this message. Files git ignores (build output) are left alone, and the files as they are now are kept in a git ref, in case."),
            ))
            .child(check_row(
                Checkbox::new("rewind-conversation", self.conversation && convo_ok)
                    .disabled(!convo_ok)
                    .on_change(move |v, _, cx| {
                        let _ = toggle.update(cx, |f, cx| {
                            f.conversation = v;
                            cx.notify();
                        });
                    }),
                div().child(huntaway_a11y::text(convo_text)).into_any_element(),
                convo_hint,
            ));
        if moved {
            let short = |s: &str| s.chars().take(8).collect::<String>();
            let before = short(turn.before_head.as_deref().unwrap_or(""));
            let now = short(head.as_deref().unwrap_or(""));
            let toggle = this.clone();
            body = body.child(check_row(
                Checkbox::new("rewind-branch", self.branch).on_change(move |v, _, cx| {
                    let _ = toggle.update(cx, |f, cx| {
                        f.branch = v;
                        cx.notify();
                    });
                }),
                div()
                    .flex()
                    .flex_wrap()
                    .child(huntaway_a11y::text("Move the branch back to "))
                    .child(div().mono().child(huntaway_a11y::text(before)))
                    .child(huntaway_a11y::text(" too"))
                    .into_any_element(),
                format!(
                    "It's at {now} now. Moving it drops the commits made since from the branch (the reflog still has them); if they're pushed, the next push has to force. Left as it is, those commits stay and the files show as changes undoing them."
                ),
            ));
        }
        if let Some(e) = &self.err {
            body = body.child(error_box(e.clone()).text_px(12.));
        }
        let (cancel, rewind) = (this.clone(), this.clone());
        let b = Button::new("rewind-go")
            .danger()
            .disabled(self.busy)
            .label("Rewind")
            .on_click(move |_, _, cx| {
                let _ = rewind.update(cx, |f, cx| f.submit(cx));
            });
        body = body.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .pt(px(4.))
                .child(
                    Button::new("rewind-cancel")
                        .ghost()
                        .label("Cancel")
                        .on_click(move |_, _, cx| {
                            let _ = cancel.update(cx, |f, cx| f.close_dialog(cx));
                        }),
                )
                .child(if self.busy {
                    b.child(spinner(13., tw::red_300()))
                } else {
                    b.icon(Icon::History, 13.)
                }),
        );
        let (close, submit) = (this.clone(), this);
        Some(
            Modal::new(
                SharedString::from(format!("rewind-dialog-{}", turn.n)),
                huntaway_a11y::text(format!("Rewind to before turn {}", turn.turn)),
                move |_, cx| {
                    let _ = close.update(cx, |f, cx| f.close_dialog(cx));
                },
            )
            .on_submit(move |_, cx| {
                let _ = submit.update(cx, |f, cx| f.submit(cx));
            })
            .child(body)
            .into_any_element(),
        )
    }
}

/// The branch has moved on since the turn started: commits were made (or pulled) after it.
fn moved(turn: &Turn, head: Option<&str>) -> bool {
    match (turn.before_head.as_deref(), head) {
        (Some(b), Some(h)) => !b.is_empty() && !h.is_empty() && b != h,
        _ => false,
    }
}

/// A checkbox with its label and a line under it (`<label className="flex items-start gap-2">`).
fn check_row(check: Checkbox, label: AnyElement, hint: String) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(div().flex_none().mt(px(3.)).child(check))
        .child(
            div().min_w_0().flex_1().child(label).child(
                div()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(hint)),
            ),
        )
        .into_any_element()
}

impl Render for RewindFlow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = (self.picking && self.picked.is_none()).then(|| self.picker(window, cx));
        let dialog = self.dialog(cx);
        div().children(picker).children(dialog)
    }
}
