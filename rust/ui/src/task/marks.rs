//! A task's marks in its header (task/Reminders.tsx): its star, and the bell that says when its reminder is and opens
//! the menu that sets or clears it.

use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, App, Context, Entity, Task as Running, Window, div, point, prelude::*, px};
use huntaway_client::board::HostItem;
use huntaway_protocol::domain::Task;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::menu::{ContextMenu, MenuClosed};
use huntaway_widgets::popover::Measured;
use serde_json::{Value, json};

use super::TaskView;
use crate::automations::text::locale_string;
use crate::board::dialogs::{self, ReminderDialog};
use crate::model;

/// The header's bell: where it is, the menu or Remind me at…'s dialog while one is open, and the clock its words go by.
#[derive(Default)]
pub struct Marks {
    bell: Measured,
    menu: Option<Entity<ContextMenu>>,
    picking: Option<Entity<ReminderDialog>>,
    /// The reminder the view is drawn again for, and the timer that does.
    clock: Option<(String, Running<()>)>,
}

/// How long until a reminder's words may change (`useReminderClock`): half a minute, or as it comes round.
fn next_look(remind_at: &str, now: i64) -> Duration {
    let left = model::parse_time(remind_at).map_or(0, |at| at - now);
    let ms = if (1..30_000).contains(&left) {
        left + 50
    } else {
        30_000
    };
    Duration::from_millis(ms as u64)
}

/// The bell's `title`: when, and what for.
fn bell_title(task: &Task) -> Option<String> {
    let at = locale_string(task.remind_at.as_deref()?);
    Some(
        match task.reminder.as_deref().filter(|note| !note.is_empty()) {
            Some(note) => format!("Reminder: {at} · {note}"),
            None => format!("Reminder: {at}"),
        },
    )
}

impl TaskView {
    /// Saves a change of its star or reminder, shown at once and put back if the save fails (`saveMarks`), which the
    /// header then says.
    fn save_marks(&mut self, task: &HostItem<Task>, patch: Value, cx: &mut Context<Self>) {
        let saving = self.client.save_marks(&task.host_id, &task.id, patch);
        cx.spawn(async move |this, cx| {
            if let Err(e) = saving.await {
                let _ = this.update(cx, |v, cx| {
                    v.mark_err = super::model::error_text(&e);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Its star, which stars or unstars it (`StarButton`). Filled in the button's own grey when it's on: the page's
    /// stylesheet puts `text-muted` after the star's `text-amber-300`.
    pub(super) fn star_button(
        &self,
        task: &HostItem<Task>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = task.clone();
        let this = cx.entity();
        let starred = task.starred;
        IconButton::new("star", Icon::Star, 14.)
            .filled(starred.then_some("filled/star.svg"))
            .title(if starred {
                "Unstar"
            } else {
                "Star (lists it in the sidebar)"
            })
            .pressed(starred)
            .on_click(move |_, _, cx| {
                this.update(cx, |v, cx| {
                    v.save_marks(&t, json!({ "starred": !starred }), cx)
                })
            })
    }

    /// Its bell (`ReminderButton`): when its reminder is, with an amber border once it has come round; pressed, the menu under it.
    pub(super) fn bell_button(
        &mut self,
        task: &HostItem<Task>,
        cx: &mut Context<Self>,
    ) -> impl Fn() -> AnyElement + use<> {
        let now = huntaway_widgets::time::now_ms();
        self.follow_reminder(task, cx);
        let at = task.remind_at.clone();
        let words = at.as_deref().map(|at| model::reminder_label(at, now));
        let due = model::is_due(task, now);
        let title = bell_title(task);
        let bell = self.marks.bell.clone();
        let (this, t) = (cx.entity(), task.clone());
        move || {
            let (this, t) = (this.clone(), t.clone());
            let open = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                let t = t.clone();
                this.update(cx, |v, cx| v.open_reminder_menu(&t, window, cx));
            };
            div()
                .relative()
                .flex_none()
                .child(bell.measure())
                .child(match &words {
                    Some(words) => Button::new("reminder")
                        .small()
                        .due(due)
                        .title(title.clone().unwrap_or_default())
                        .icon(if due { Icon::BellRing } else { Icon::Bell }, 12.)
                        .label(words.clone())
                        .on_click(open)
                        .into_any_element(),
                    None => IconButton::new("reminder", Icon::Bell, 14.)
                        .title("Remind me about this later")
                        .on_click(open)
                        .into_any_element(),
                })
                .into_any_element()
        }
    }

    /// Draws the view again when the reminder's words may have changed.
    fn follow_reminder(&mut self, task: &Task, cx: &mut Context<Self>) {
        let Some(at) = task.remind_at.clone() else {
            self.marks.clock = None;
            return;
        };
        if self.marks.clock.as_ref().is_some_and(|(of, _)| *of == at) {
            return;
        }
        let of = at.clone();
        let clock = cx.spawn(async move |this, cx| {
            loop {
                let wait = next_look(&at, huntaway_widgets::time::now_ms());
                cx.background_executor().timer(wait).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        self.marks.clock = Some((of, clock));
    }

    fn open_reminder_menu(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bell) = self.marks.bell.get() else {
            return;
        };
        let (save, pick, t) = (cx.entity(), cx.entity(), task.clone());
        let items = dialogs::reminder_items(
            task,
            huntaway_widgets::time::now_ms(),
            Rc::new(move |patch, cx| save.update(cx, |v, cx| v.save_marks(&t, patch, cx))),
            Rc::new(move |t, window, cx| pick.update(cx, |v, cx| v.pick_reminder(t, window, cx))),
        );
        let title = task.reminder.clone().or_else(|| bell_title(task));
        let at = point(bell.left(), bell.bottom() + px(4.));
        let menu = cx.new(|cx| ContextMenu::new(at, title.map(Into::into), items, window, cx));
        cx.subscribe(&menu, |v, _, _: &MenuClosed, cx| {
            v.marks.menu = None;
            cx.notify();
        })
        .detach();
        self.marks.menu = Some(menu);
        cx.notify();
    }

    /// Remind me at…: the dialog that picks the time.
    fn pick_reminder(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (client, task, this) = (self.client.clone(), task.clone(), cx.entity().downgrade());
        let now = huntaway_widgets::time::now_ms();
        self.marks.picking = Some(cx.new(|cx| {
            let close = move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |v, cx| {
                    v.marks.picking = None;
                    cx.notify();
                });
            };
            ReminderDialog::new(task, Some(client), now, close, window, cx)
        }));
        cx.notify();
    }

    /// The bell's menu and dialog, over the view.
    pub(super) fn mark_layers(&self, cx: &App) -> Vec<AnyElement> {
        let menu = self
            .marks
            .menu
            .as_ref()
            .map(|m| ContextMenu::overlay(m, cx).into_any_element());
        let picking = self
            .marks
            .picking
            .clone()
            .map(IntoElement::into_any_element);
        menu.into_iter().chain(picking).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bell_is_looked_at_again_every_half_minute_and_as_it_comes_round() {
        let at = "2026-12-01T09:00:00.000Z";
        let due = model::parse_time(at).unwrap();
        let wait = |left: i64| next_look(at, due - left).as_millis();
        assert_eq!(wait(3_600_000), 30_000);
        assert_eq!(wait(12_000), 12_050);
        assert_eq!(wait(0), 30_000);
        assert_eq!(wait(-5_000), 30_000);
    }
}
