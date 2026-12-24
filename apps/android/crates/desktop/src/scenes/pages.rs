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

/// A project whose folder can't have worktrees yet.
pub(crate) fn unready(s: &mut State) {
    arranged(s);
    let all = Arc::make_mut(&mut s.board);
    let p = all.projects.iter_mut().find(|p| p.id == "p-site").expect("the scene's project");
    (p.use_worktrees, p.is_git, p.has_commits) = (true, false, false);
    s.picked = Some(Scope::Project { host: STUDIO.into(), id: "p-site".into() });
}

/// Its thread is at work on that.
pub(crate) fn readying(s: &mut State) {
    unready(s);
    let mut t = task([STUDIO, "s-1", "WEB-1", "p-site"], "in_progress", 2, "Get Website ready for worktrees", json!({ "running": true }));
    t.kind = "setup".into();
    let all = Arc::make_mut(&mut s.board);
    all.projects.iter_mut().find(|p| p.id == "p-site").expect("the scene's project").setup_task_id = Some("s-1".into());
    all.tasks.insert((STUDIO.into(), "s-1".into()), Arc::new(t));
    s.threads.insert(task_ref("s-1"), Arc::new(super::talk()));
}

/// The page of a plugin, and what another says of a task.
pub(crate) fn plugin(s: &mut State) {
    arranged(s);
    let plugin = |id: &str, name: &str, nav: serde_json::Value, task: bool, error: serde_json::Value| json!({ "id": id, "name": name, "version": "1", "description": null, "nav": nav, "settings": null, "task": task, "mcp": null, "error": error });
    let all = json!([
        plugin("costs", "Costs", json!({ "title": "Costs" }), true, json!(null)),
        plugin("broken", "Broken", json!({ "title": "Broken" }), false, json!("its server.js threw")),
    ]);
    s.reads.put(STUDIO, "plugins.list", serde_json::Value::Null, all);
    let html = "<h2>This month</h2><p>Agents spent <b>$41.20</b> on 32 tasks.</p><ul><li>Huntaway: $30.10</li><li>Website: $11.10</li></ul><canvas></canvas>";
    let page = json!({ "plugin": "costs", "slot": "page", "path": "", "query": {}, "task_id": null });
    s.reads.put(STUDIO, "plugins.page", page, json!({ "type": "html", "title": "Costs", "html": html, "empty": false }));
    let part = json!({ "plugin": "costs", "slot": "task", "path": "", "query": {}, "task_id": TASK });
    s.reads.put(STUDIO, "plugins.page", part, json!({ "type": "html", "title": null, "html": "<p>$4.20 of $10 this week</p>", "empty": false }));
    s.visit(Page::Plugin { id: "costs".into(), path: String::new() });
}
