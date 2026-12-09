//! Where an open task is, in its header (TaskView.tsx's `toProject`, its button and `back`): the crumb before the task's
//! key, which goes to its group, profile, assistant, Learn page or board, and the way back of a task that is a page of
//! its own (a routine's thread, a learning subject's, the assistant's).

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::{self as r, Route};
use huntaway_protocol::domain::Task;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::{Icon, icon, theme, tooltip};

use super::model::{self, facts};
use super::{Mode, TaskView};

/// The name of the task's profile (`useProfileName`).
fn profile_name(board: &Board, task: &HostItem<Task>) -> Option<String> {
    board
        .profiles
        .iter()
        .find(|p| p.host_id == task.host_id && p.id == task.profile_id)
        .map(|p| p.name.clone())
}

/// The crumb's words, what its tooltip says, and whether it's a group's (which has a folder before it).
#[derive(Debug, PartialEq)]
pub(super) struct Crumb {
    label: String,
    title: Option<String>,
    group: bool,
}

pub(super) fn crumb(board: &Board, task: &HostItem<Task>) -> Crumb {
    let project = model::project_of(board, &task.host_id, task).map(|p| p.name.clone());
    let profile = profile_name(board, task).unwrap_or_default();
    let fx = facts(task);
    let of = |label: String, title: &str| Crumb {
        label,
        title: Some(title.to_owned()),
        group: false,
    };
    if fx.group_task {
        Crumb {
            group: true,
            ..of(
                task.group_name.clone().unwrap_or_default(),
                "A group task: it plans the work of the group's projects",
            )
        }
    } else if fx.scratch && task.project_id.is_none() {
        of(
            profile,
            "A scratch task: in no project, on its profile's board",
        )
    } else if fx.assistant {
        of(
            profile,
            "The profile's assistant: in no project, and off the board",
        )
    } else if model::is_routine(task) {
        of(
            format!("{profile}'s assistant"),
            "A routine's run of the profile's assistant: back to the assistant",
        )
    } else if fx.learning_thread {
        let whose = if project.is_some() {
            "project"
        } else {
            "profile"
        };
        of(
            format!("{} · Learn", project.unwrap_or(profile)),
            &format!("A learning subject's thread: back to the {whose}'s Learn page"),
        )
    } else {
        Crumb {
            label: project.unwrap_or_default(),
            title: None,
            group: false,
        }
    }
}

/// Where Back goes from the task's own page; `None` is back in the page's history.
pub(super) fn back_to(board: &Board, task: &HostItem<Task>) -> Option<Route> {
    let fx = facts(task);
    if let Some(p) = model::project_of(board, &task.host_id, task) {
        let project_id = p.id.clone();
        return Some(if fx.learning_thread {
            Route::Learn {
                project_id,
                subject: None,
                guide: None,
            }
        } else {
            Route::Board { project_id }
        });
    }
    if fx.group_task {
        return Some(Route::Group {
            host_id: task.host_id.to_string(),
            group: task.group_name.clone().unwrap_or_default(),
        });
    }
    let profile = profile_name(board, task)?;
    if fx.learning_thread {
        Some(Route::ProfileLearn {
            profile,
            subject: None,
            guide: None,
        })
    } else if fx.scratch || fx.assistant {
        Some(Route::Profile { profile })
    } else {
        None
    }
}

/// `TaskTypeBadge`, of a scratch task: `flex items-center gap-1 text-accent` at 11.5px.
pub(super) fn scratch_badge() -> AnyElement {
    let hint = "Its agent works in its own folder, with no worktree, on whatever you ask: in a project it reads the repository, in no project it has none";
    div()
        .id("scratch-badge")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .text_px(11.5)
        .line_height(px(17.25))
        .text_color(theme::accent())
        .tooltip(tooltip::text(hint))
        .child(icon(Icon::NotebookPen, 12., theme::accent()))
        .child(huntaway_a11y::text("scratch"))
        .a11y(Node::new(Role::Generic).title(hint))
        .into_any_element()
}

impl TaskView {
    /// Closes the dialog or the side panel it's in; a page of its own goes back (TaskView.tsx's `back`).
    pub(super) fn close(&self) {
        let Some(r) = &self.router else { return };
        match self.mode {
            Mode::Modal => r.close_task_modal(false),
            Mode::Page => {
                let board = self.client.board().get();
                match self.task(&board).and_then(|t| back_to(&board, &t)) {
                    Some(route) => r.go(&route),
                    None => r.back(),
                }
            }
            _ => r.close_task(false),
        }
    }

    /// The header's crumb (TaskView.tsx' `toProject`): to the task's group, profile, assistant, Learn page or board,
    /// with the task still open over it where it's in a dialog or the side panel.
    fn to_project(&self, host: &str, task: &Task) {
        let Some(router) = &self.router else { return };
        let board = self.client.board().get();
        let project = model::project_of(&board, host, task);
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *host && p.id == task.profile_id)
            .map(|p| p.name.clone());
        let fx = facts(task);
        let page = self.mode == Mode::Page;
        let with_task = |route: Route| {
            if page {
                r::href(&route)
            } else {
                format!("{}?task={}", r::href(&route), r::encode_component(&task.id))
            }
        };
        let url = if model::is_group_task(task) {
            with_task(Route::Group {
                host_id: host.to_owned(),
                group: task.group_name.clone().unwrap_or_default(),
            })
        } else if let (true, Some(p)) = (fx.learning_thread, project) {
            r::href(&Route::Learn {
                project_id: p.id.clone(),
                subject: None,
                guide: None,
            })
        } else if let (true, Some(p)) = (fx.learning_thread, &profile) {
            r::href(&Route::ProfileLearn {
                profile: p.clone(),
                subject: None,
                guide: None,
            })
        } else if let (true, Some(p)) = (fx.scratch && task.project_id.is_none(), &profile) {
            with_task(Route::Profile { profile: p.clone() })
        } else if let (true, Some(p)) = (fx.assistant, &profile) {
            r::href(&Route::Profile { profile: p.clone() })
        } else if let (true, Some(p)) = (model::is_routine(task), &profile) {
            r::href(&Route::Assistant { profile: p.clone() })
        } else if let Some(p) = project {
            with_task(Route::Board {
                project_id: p.id.clone(),
            })
        } else {
            return;
        };
        router.navigate(&url, false);
    }

    /// The crumb as the header has it: a button before the task's key.
    pub(super) fn crumb_button(
        &self,
        crumb: Crumb,
        task: &HostItem<Task>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let task = task.clone();
        let mut node = huntaway_a11y::button(crumb.label.clone());
        if let Some(t) = &crumb.title {
            node = node.title(t.clone());
        }
        div()
            .id("where")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .when(self.mode != Mode::Page, |d| d.pl(px(4.)))
            .text_px(12.5)
            .line_height(px(18.75))
            .text_color(theme::muted())
            .hover(|s| s.text_color(theme::fg()))
            .cursor_pointer()
            .when_some(crumb.title, |d, t| d.tooltip(tooltip::text(t)))
            .on_click(move |_, _, cx| this.read(cx).to_project(&task.host_id, &task))
            .when(crumb.group, |d| {
                d.child(icon(Icon::Folder, 12., theme::muted()))
            })
            .child(sized_text(
                window,
                crumb.label,
                theme::SANS,
                12.5,
                FontWeight::NORMAL,
            ))
            .a11y(node)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// The demo board, and its DEMO-2 with `patch` over it.
    fn demo(patch: Value) -> (Board, HostItem<Task>) {
        let board = crate::data::Fixture::parse(crate::DEMO_FIXTURE)
            .unwrap()
            .board;
        let mut task = board
            .tasks
            .values()
            .find(|t| t.number == 2)
            .unwrap()
            .clone();
        let mut t = serde_json::to_value(&*task.item).unwrap();
        for (k, v) in patch.as_object().unwrap() {
            t[k] = v.clone();
        }
        task.item = Arc::new(serde_json::from_value(t).unwrap());
        (board, task)
    }

    /// Where Back goes, as a path.
    fn back(patch: Value) -> Option<String> {
        let (board, task) = demo(patch);
        back_to(&board, &task).map(|route| r::href(&route))
    }

    #[test]
    fn a_page_goes_back_to_where_its_task_is() {
        let (board, task) = demo(json!({}));
        let project = task.project_id.clone().unwrap();
        let profile = r::encode_component(&profile_name(&board, &task).unwrap());
        let host = task.host_id.to_string();
        assert_eq!(back(json!({})), Some(format!("/p/{project}")));
        assert_eq!(
            back(json!({ "task_type": "learning" })),
            Some(format!("/p/{project}/learn"))
        );
        let no_project = |mut patch: Value| {
            patch["project_id"] = Value::Null;
            back(patch)
        };
        assert_eq!(
            no_project(json!({ "task_type": "learning" })),
            Some(format!("/profile/{profile}/learn"))
        );
        for ty in ["scratch", "assistant"] {
            assert_eq!(
                no_project(json!({ "task_type": ty })),
                Some(format!("/profile/{profile}")),
                "{ty}"
            );
        }
        assert_eq!(
            no_project(json!({ "group_name": "Site" })),
            Some(format!("/g/{}/Site", r::encode_component(&host)))
        );
        // A routine's thread: back in the page's history.
        assert_eq!(no_project(json!({ "task_type": "routine" })), None);
    }

    #[test]
    fn the_crumb_says_what_the_task_is_of() {
        let of = |patch: Value| {
            let (board, task) = demo(patch);
            let c = crumb(&board, &task);
            (c.label, c.title)
        };
        let (board, task) = demo(json!({}));
        let project = model::project_of(&board, &task.host_id, &task)
            .unwrap()
            .name
            .clone();
        let profile = profile_name(&board, &task).unwrap();
        assert_eq!(of(json!({})), (project.clone(), None));
        assert_eq!(
            of(json!({ "task_type": "learning" })),
            (
                format!("{project} · Learn"),
                Some("A learning subject's thread: back to the project's Learn page".into())
            )
        );
        assert_eq!(
            of(json!({ "task_type": "routine", "project_id": null })),
            (
                format!("{profile}'s assistant"),
                Some("A routine's run of the profile's assistant: back to the assistant".into())
            )
        );
    }
}
