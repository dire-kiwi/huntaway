//! The fields of a task's details that are saved when they're left (details/Section.tsx's `TextInput` over ui/hooks.ts'
//! `useDraft`): its preview, its pull request and what its worktree starts from.

use gpui::{App, AppContext as _, Context, Entity, Window};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use serde_json::json;

use super::TaskView;

/// One of the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Preview,
    Pr,
    Start,
}

impl Part {
    /// The task's field it sets, what's said of a failure under, and how it starts.
    fn saves(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Part::Preview => ("preview_url", "preview", ""),
            Part::Pr => ("pr_url", "pr", ""),
            Part::Start => (
                "start_from",
                "worktree",
                "Couldn't change where it starts from: ",
            ),
        }
    }
}

/// A field saved when it loses focus: it follows the task's value only while it's neither focused nor changed, so a
/// value the agent sets meanwhile doesn't overwrite what's being typed, nor a refused one what was typed.
pub(crate) struct SavedField {
    pub input: Entity<TextInput>,
    kept: Follow,
}

/// What a field follows (`useDraft`): a task's value, as it was when the text was last made from it.
#[derive(Default)]
struct Follow {
    task: Option<String>,
    base: String,
}

impl Follow {
    /// The text the field is given now that `task`'s value is `value`, if it's another than its `text`.
    fn next(&mut self, task: &str, value: &str, text: &str, focused: bool) -> Option<String> {
        if self.task.as_deref() != Some(task) {
            self.task = Some(task.to_owned());
        } else if self.base == value || focused {
            return None;
        } else if text != self.base {
            // Edited: the text stays, changed from the new value.
            self.base = value.to_owned();
            return None;
        }
        self.base = value.to_owned();
        (text != value).then(|| value.to_owned())
    }

    fn dirty(&self, text: &str) -> bool {
        self.task.is_some() && text != self.base
    }
}

impl SavedField {
    pub fn new(
        part: Part,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<TaskView>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(placeholder)
                // `h-7 text-[12px]` after the Input's own `h-8 text-[13px]`: the stylesheet's order keeps h-8 and 13px.
                .with_style(InputStyle::field())
        });
        cx.subscribe_in(
            &input,
            window,
            move |view, _, e: &InputEvent, window, cx| match e {
                InputEvent::Submit(_) => window.blur(cx),
                InputEvent::Blurred => {
                    view.save_field(part, cx);
                    // Left, it follows the task again.
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        Self {
            input,
            kept: Follow::default(),
        }
    }

    /// Follows `value`, `task`'s.
    pub fn follow(&mut self, task: &str, value: &str, window: &Window, cx: &mut App) {
        let (text, focused) = {
            let input = self.input.read(cx);
            (input.text(), input.is_focused(window))
        };
        if let Some(next) = self.kept.next(task, value, &text, focused) {
            self.input.update(cx, |i, cx| i.set_text(&next, cx));
        }
    }
}

impl TaskView {
    /// A field left: saved, trimmed, if it was changed.
    fn save_field(&mut self, part: Part, cx: &mut Context<Self>) {
        let field = self.details.field_mut(part);
        let input = field.input.clone();
        let text = input.read(cx).text();
        if !field.kept.dirty(&text) {
            return;
        }
        let v = text.trim().to_owned();
        if v != text {
            input.update(cx, |i, cx| i.set_text(&v, cx));
        }
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return;
        };
        let (key, under, failed) = part.saves();
        let value = if v.is_empty() { json!(null) } else { json!(v) };
        self.details.errs.remove(under);
        self.update_task(&task, json!({ key: value }), cx, move |view, r, _| {
            if let Err(Some(why)) = r {
                view.details.errs.insert(under, format!("{failed}{why}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_tasks_value_until_its_edited() {
        let mut f = Follow::default();
        assert_eq!(f.next("a", "main", "", false).as_deref(), Some("main"));
        assert!(!f.dirty("main"));
        // Set elsewhere.
        assert_eq!(f.next("a", "next", "main", false).as_deref(), Some("next"));
        // Not while it's focused, then once it's left.
        assert_eq!(f.next("a", "other", "next", true), None);
        assert_eq!(
            f.next("a", "other", "next", false).as_deref(),
            Some("other")
        );
        // Typed in: kept, whatever the task's value becomes, until that's what was typed.
        assert!(f.dirty("mine"));
        assert_eq!(f.next("a", "theirs", "mine", false), None);
        assert!(f.dirty("mine"));
        assert_eq!(f.next("a", "mine", "mine", false), None);
        assert!(!f.dirty("mine"));
        // Another task has its own.
        assert_eq!(f.next("b", "", "typed", false).as_deref(), Some(""));
    }
}
