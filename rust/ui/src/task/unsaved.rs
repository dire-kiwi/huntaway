//! What an open task holds that closing its side panel would lose (React's `data-draft`, which TaskView.tsx's
//! `TaskPanel` looks for as the page is clicked outside it).

use gpui::App;

use super::{TaskView, model};

impl TaskView {
    /// Whether a field of the tab shown holds something unsaved: the title or the description being edited and changed,
    /// a message being written, a mail, an event or a quiz answer in the thread, or a comment on a line of the changes.
    pub(crate) fn has_draft(&self, cx: &App) -> bool {
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return false;
        };
        let edited = self
            .details
            .title
            .as_ref()
            .is_some_and(|i| i.read(cx).text() != task.title)
            || self
                .details
                .desc
                .as_ref()
                .is_some_and(|(i, _)| i.read(cx).text() != task.description);
        if edited {
            return true;
        }
        // A terminal has no composer under it, and a document's own isn't the thread's.
        let composer = !model::is_terminal_tab(&self.shown)
            && !model::LABELS
                .iter()
                .any(|l| model::label_id(*l) == self.shown);
        composer && crate::composer::draft::held(&task.host_id, &task.id, cx)
            || self.shown == "thread"
                && self
                    .shown_thread(cx)
                    .is_some_and(|t| t.read(cx).has_unsaved(cx))
            || self.shown == "changes" && crate::composer::commenting(&task.host_id, &task.id)
    }
}
