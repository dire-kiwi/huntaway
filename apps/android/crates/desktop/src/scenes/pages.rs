//! The sidebar as a person arranged it, the pages of assistants, and the threads workspace.

use std::sync::Arc;

use huntaway_client::logic::kanban::Scope;
use huntaway_client::model::Status;

use super::{STUDIO, TASK, ago, board, change, task, task_ref};
use crate::dialogs::{self, Ask};
use crate::page::{PROJECT_ASSISTANTS, Page};
use crate::state::{Over, State};
use serde_json::json;

/// Projects in and out of sight, a group that is folded and one that only has a task left.
pub(crate) fn arranged(s: &mut State) {
    board(s);
    let marks = &mut s.prefs.marks;
    marks.favorites.insert(format!("{STUDIO}:p-he"));
    marks.pinned.insert(format!("{STUDIO}:p-site"));
    marks.hidden.insert(format!("{STUDIO}:p-mail"));
    s.prefs.turned.insert(format!("{STUDIO}:Services"));
    let plan = |id: &str, key: &str, group: &str, title: &str| {
        let mut t = task([STUDIO, id, key, "p-he"], "needs_attention", 12, title, json!({ "group_name": group }));
        t.project_id = None;
        t
    };
    let made = [plan("g-1", "Services-1", "Services", "Plan the move to one queue"), plan("g-2", "Old tools-1", "Old tools", "What is left of them")];
    let all = Arc::make_mut(&mut s.board);
    all.tasks.extend(made.into_iter().map(|t| ((t.host_id.clone(), t.id.clone()), Arc::new(t))));
    for h in &mut all.hosts {
        h.capabilities = vec![PROJECT_ASSISTANTS.into()];
    }
    change(s, TASK, |t| t.starred = true);
    change(s, "t-178", |t| (t.remind_at, t.reminder) = (Some(ago(5)), Some("Ask about the date".into())));
    change(s, "t-179", |t| t.remind_at = Some(ago(-600)));
}

pub(super) fn group(s: &mut State, name: &str) {
    arranged(s);
    s.picked = Some(Scope::Group { host: STUDIO.into(), name: name.into() });
}

pub(super) fn project_menu(s: &mut State) {
    arranged(s);
    s.over = Some(Over::ProjectMenu(STUDIO.into(), "p-he".into(), [120.0, 420.0]));
}

pub(super) fn group_menu(s: &mut State) {
    arranged(s);
    s.over = Some(Over::GroupMenu(STUDIO.into(), "Services".into(), [120.0, 420.0]));
}

pub(super) fn group_name(s: &mut State) {
    arranged(s);
    dialogs::begin(s, Ask::Group { host: STUDIO.into(), was: Some("Services".into()), projects: vec!["p-api".into(), "p-mail".into()] });
}

/// The page of a profile's assistant, which could run on another computer too.
pub(crate) fn assistant(s: &mut State) {
    arranged(s);
    s.visit(Page::Assistant("Work".into()));
}

pub(super) fn assistant_away(s: &mut State) {
    board(s);
    let all = Arc::make_mut(&mut s.board);
    all.profiles[0].assistant_host = Some("mini".into());
    s.visit(Page::Assistant("Work".into()));
}

/// The threads of a profile, the first of them open.
pub(crate) fn threads(s: &mut State) {
    arranged(s);
    for id in ["t-160", "t-168"] {
        change(s, id, |t| t.settled_at = Some(ago(400)));
    }
    s.prefs.threads = true;
    s.threads.insert(task_ref(TASK), Arc::new(super::talk()));
    s.open_task(task_ref(TASK));
}

pub(super) fn threads_menu(s: &mut State) {
    threads(s);
    s.over = Some(Over::MarkedMenu(task_ref("t-170"), [140.0, 300.0]));
}

/// Everything is settled.
pub(crate) fn zero(s: &mut State) {
    board(s);
    for t in Arc::make_mut(&mut s.board).tasks.values_mut() {
        let t = Arc::make_mut(t);
        (t.settled_at, t.status) = (Some(ago(30)), Status::Done);
    }
    s.prefs.threads = true;
}
