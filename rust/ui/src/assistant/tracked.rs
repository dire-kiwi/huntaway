//! An assistant's tracked work in its key items and details (`view/details/TrackedWork.tsx`): what it's doing or
//! following for the user, as its `track_work` tool keeps it on its task (`Task.tracked`), so task events keep it live.
//! An item that follows a board task shows that task's key and status, and shows as done once it is. Items come off
//! the list with `tasks.removeTracked`: the done ones together, or one from its menu (a right click, or a long press).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FontWeight, Hsla, IntoElement, MouseButton, ParentElement, Pixels,
    Point, SharedString, Styled, WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_protocol::contracts::{TrackedItem, TrackedItemStatus};
use huntaway_protocol::domain::{Status, Task};
use huntaway_widgets::menu::{ContextMenu, MenuClosed, MenuItem};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use crate::parts::Places;
use crate::task::model;
use crate::task::section::collapsible_heading;

const HIDE_DONE: &str = "ia.details.trackedHideDone";
const COLLAPSED_KEY: &str = "ia.details.collapsed";

/// `trackedStatus`: done once the task it follows is done (unless it failed); waiting on the user while it says it's
/// working or waiting on that task and the task needs their attention or is in review.
pub fn tracked_status(item: TrackedItemStatus, task: Option<Status>) -> TrackedItemStatus {
    use TrackedItemStatus as T;
    let Some(task) = task else { return item };
    if matches!(item, T::Failed | T::Done) {
        return item;
    }
    if task == Status::Done {
        return T::Done;
    }
    if matches!(item, T::Working | T::WaitingTask)
        && matches!(task, Status::NeedsAttention | Status::InReview)
    {
        return T::WaitingUser;
    }
    item
}

fn look(s: TrackedItemStatus) -> (Icon, Hsla, &'static str) {
    use TrackedItemStatus as T;
    match s {
        T::Working => (Icon::CircleDot, tw::sky_400().into(), "Working on it"),
        T::WaitingUser => (
            Icon::MessageCircleQuestion,
            tw::amber_300().into(),
            "Waiting on you",
        ),
        T::WaitingTask => (
            Icon::Hourglass,
            tw::violet_300().into(),
            "Waiting on a task",
        ),
        T::Done => (Icon::CircleCheck, tw::emerald_400().into(), "Done"),
        T::Failed => (Icon::CircleX, tw::red_400().into(), "Failed"),
    }
}

fn status_label(t: &Task) -> String {
    if t.status == Status::Done {
        if model::is_merged(t) {
            "merged"
        } else {
            "closed"
        }
        .into()
    } else {
        model::status_label(t.status).into()
    }
}

/// What the section keeps while it shows.
#[derive(Default)]
struct Local {
    open: Option<bool>,
    error: Option<String>,
    /// An item's menu, while it's open.
    menu: Option<Entity<ContextMenu>>,
}

/// Takes the items with these ids off the list.
type Remove = Rc<dyn Fn(Vec<String>, &mut App)>;

/// An item's menu at `at` (`itemMenu`): its task and its link, if it has them, and taking it off the list.
fn item_menu(
    item: &TrackedItem,
    at: Point<Pixels>,
    local: &WeakEntity<Local>,
    router: Option<&Router>,
    remove: Remove,
    window: &mut Window,
    cx: &mut App,
) {
    let mut items = vec![];
    if let (Some(id), Some(router)) = (item.task_id.clone(), router.cloned()) {
        let key = item.task_key.as_deref().unwrap_or("the task");
        let open = move |_: &mut Window, _: &mut App| router.open_task_modal(&id);
        items.push(MenuItem::new(format!("Open {key}")).on_select(open));
    }
    if let Some(url) = item.url.clone() {
        let open = move |_: &mut Window, cx: &mut App| huntaway_widgets::links::open_url(cx, &url);
        items.push(MenuItem::new("Open link").on_select(open));
    }
    let id = item.id.clone();
    let last = MenuItem::new("Remove from the list")
        .on_select(move |_, cx: &mut App| remove(vec![id.clone()], cx));
    items.push(if items.is_empty() {
        last
    } else {
        last.divider()
    });
    let title = Some(item.title.clone().into());
    let menu = cx.new(|cx| ContextMenu::new(at, title, items, window, cx));
    let closed = local.clone();
    cx.subscribe(&menu, move |_, _: &MenuClosed, cx| {
        let _ = closed.update(cx, |l, cx| {
            l.menu = None;
            cx.notify();
        });
    })
    .detach();
    let _ = local.update(cx, |l, cx| {
        l.menu = Some(menu);
        cx.notify();
    });
}

/// The "Working on" section of assistant `task` (`TrackedWork`).
pub fn section_of(
    task: &HostItem<Task>,
    board: &Board,
    client: &Client,
    store: Option<&Store>,
    router: Option<&Router>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let local = window.use_keyed_state(
        SharedString::from(format!("tracked:{}:{}", task.host_id, task.id)),
        cx,
        |_, _| Local::default(),
    );
    let open = local.read(cx).open.unwrap_or_else(|| {
        store
            .and_then(|s| s.raw(COLLAPSED_KEY))
            .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
            .and_then(|v| v.get("tracked").and_then(serde_json::Value::as_bool))
            .is_none_or(|collapsed| !collapsed)
    });
    let hide_done = store.and_then(|s| s.raw(HIDE_DONE)).as_deref() == Some("1");
    let rows: Vec<(TrackedItem, Option<HostItem<Task>>, TrackedItemStatus)> = task
        .tracked
        .iter()
        .map(|item| {
            let linked = item
                .task_id
                .as_ref()
                .and_then(|id| board.tasks.get(id))
                .cloned();
            let status = tracked_status(item.status, linked.as_ref().map(|t| t.status));
            (item.clone(), linked, status)
        })
        .collect();
    let done: Vec<String> = rows
        .iter()
        .filter(|r| r.2 == TrackedItemStatus::Done)
        .map(|r| r.0.id.clone())
        .collect();
    let waiting = rows
        .iter()
        .filter(|r| r.2 == TrackedItemStatus::WaitingUser)
        .count();
    let title = if rows.is_empty() {
        "Working on".to_owned()
    } else {
        format!("Working on · {}", rows.len() - done.len())
    };
    let toggle = {
        let (local, store) = (local.clone(), store.cloned());
        div()
            .id("tracked-toggle")
            .hover(|s| s.text_color(theme::muted()))
            .child(collapsible_heading(&title, open))
            .on_click(move |_, _, cx| {
                let on = !open;
                local.update(cx, |l, cx| {
                    l.open = Some(on);
                    cx.notify();
                });
                if let Some(s) = &store {
                    let mut kept = s
                        .raw(COLLAPSED_KEY)
                        .and_then(|v| {
                            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&v)
                                .ok()
                        })
                        .unwrap_or_default();
                    kept.insert("tracked".into(), json!(!on));
                    s.set_raw(
                        COLLAPSED_KEY,
                        Some(&serde_json::Value::Object(kept).to_string()),
                    );
                }
            })
    };
    let right = (waiting > 0).then(|| {
        div()
            .id("tracked-waiting")
            .rounded_full()
            .bg(theme::alpha(
                theme::status(huntaway_widgets::Status::NeedsAttention),
                0.2,
            ))
            .px(px(6.))
            .text_px(10.5)
            .line_height(px(16.))
            .font_weight(FontWeight::BOLD)
            .text_color(tw::amber_300())
            .tooltip(huntaway_widgets::tooltip::text(format!(
                "{waiting} waiting on you"
            )))
            .child(huntaway_a11y::text(format!("{waiting} waiting on you")))
    });
    let remove: Remove = {
        let (client, host, id, local) = (
            client.clone(),
            task.host_id.to_string(),
            task.id.clone(),
            local.clone(),
        );
        Rc::new(move |ids: Vec<String>, cx: &mut App| {
            let (client, host, id, local) =
                (client.clone(), host.clone(), id.clone(), local.clone());
            cx.spawn(async move |cx| {
                let r = client
                    .mutate(&host, "tasks.removeTracked", json!({"id": id, "ids": ids}))
                    .await;
                let err = r.err().and_then(|e| model::error_text(&e));
                local.update(cx, |l, cx| {
                    l.error = err;
                    cx.notify();
                });
            })
            .detach();
        })
    };
    let body = open.then(|| {
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .mx(px(-6.))
            .child(huntaway_a11y::open(Node::new(Role::Group).name("Tracked work")));
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(6.))
                    .text_px(12.5)
                    .line_height(px(18.75))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("Nothing yet: the assistant lists here what it's doing or following for you.")),
            );
        }
        for (item, linked, status) in rows.iter().filter(|r| !(hide_done && r.2 == TrackedItemStatus::Done)) {
            let (ic, tone, label) = look(*status);
            let behind = linked.is_some() && *status != item.status;
            let note = if behind {
                Some(format!(
                    "{} is {}",
                    item.task_key.clone().unwrap_or_else(|| "Its task".into()),
                    linked.as_ref().map(|t| status_label(t).to_lowercase()).unwrap_or_default()
                ))
            } else {
                item.note.clone()
            };
            let tip: Vec<String> = [
                Some(label.to_owned()),
                (behind && item.note.is_some())
                    .then(|| format!("The assistant's last note: {}", item.note.clone().unwrap_or_default())),
                item.task_key.as_ref().map(|k| match linked {
                    Some(t) => format!("{k}: {} ({})", t.title, status_label(t)),
                    None => k.clone(),
                }),
                item.url.clone(),
                Some(format!("Updated {}", crate::automations::text::locale_string(&item.updated_at))),
            ]
            .into_iter()
            .flatten()
            .collect();
            let clickable = item.task_id.is_some() || item.url.is_some();
            let modal = item.task_id.is_some() && router.and_then(Router::task_modal) == item.task_id;
            let tip = tip.join("\n");
            let state = serde_json::to_value(status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let menu = {
                let (item, local, router, remove) =
                    (item.clone(), local.downgrade(), router.cloned(), remove.clone());
                Rc::new(move |at: Point<Pixels>, window: &mut Window, cx: &mut App| {
                    item_menu(&item, at, &local, router.as_ref(), remove.clone(), window, cx);
                })
            };
            let pressed = menu.clone();
            let (router, task_id, url) = (router.cloned(), item.task_id.clone(), item.url.clone());
            list = list.child(
                div()
                    .id(SharedString::from(format!("tracked-{}", item.id)))
                    .relative()
                    .flex()
                    .w_full()
                    .items_start()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .px(px(6.))
                    .py(px(4.))
                    .map(|d| match modal {
                        true => d.bg(theme::raised()).text_color(theme::fg()),
                        false => d
                            .text_color(theme::muted())
                            .hover(|s| s.bg(white(0.04)).text_color(theme::fg())),
                    })
                    .when(clickable, |d| d.cursor_pointer())
                    .when(*status == TrackedItemStatus::Done, |d| d.opacity(0.6))
                    .when(local.read(cx).menu.is_none(), |d| {
                        // Not beside its open menu.
                        d.tooltip(huntaway_widgets::tooltip::text(tip.clone()))
                    })
                    .on_click(move |_, _, cx| {
                        if let (Some(id), Some(r)) = (&task_id, &router) {
                            r.open_task_modal(id);
                        } else if let Some(u) = &url {
                            huntaway_widgets::links::open_url(cx, u);
                        }
                    })
                    .on_mouse_down(MouseButton::Right, move |e, window, cx| {
                        cx.stop_propagation();
                        menu(e.position, window, cx);
                    })
                    .child(Places::long_press(move |at, window, cx| pressed(at, window, cx)))
                    .child(huntaway_a11y::open(
                        Node::new(Role::Button).title(tip).attr("data-status", state),
                    ))
                    .child(div().mt(px(3.)).flex_none().child(icon(ic, 13., tone).a11y(Node::new(Role::Image).name(label))))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_px(12.5).line_height(px(20.)).child(huntaway_a11y::text(item.title.clone())))
                            .children(note.map(|n| {
                                div().text_px(11.5).line_height(px(16.)).text_color(theme::faint()).child(huntaway_a11y::text(n))
                            })),
                    )
                    .children(item.task_key.clone().map(|k| {
                        div()
                            .mt(px(3.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .mono()
                            .text_px(10.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(k))
                            .children(linked.as_ref().map(|t| {
                                huntaway_widgets::status::status_icon(model::widget_status(t.status), 11)
                            }))
                    }))
                    .child(huntaway_a11y::close()),
            );
        }
        if !done.is_empty() {
            let (store, remove, done2) = (store.cloned(), remove.clone(), done.clone());
            let hide = format!("{} {} done", if hide_done { "Show" } else { "Hide" }, done.len());
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .pt(px(4.))
                    .text_px(11.)
                    .text_color(theme::faint())
                    .child(
                        div()
                            .id("tracked-hide-done")
                            .hover(|s| s.text_color(theme::muted()))
                            .on_click(move |_, _, _| {
                                if let Some(s) = &store {
                                    s.set_raw(HIDE_DONE, Some(if hide_done { "0" } else { "1" }));
                                }
                            })
                            .child(huntaway_a11y::text(hide.clone()))
                            .a11y(huntaway_a11y::button(hide)),
                    )
                    .child(huntaway_a11y::text("·"))
                    .child(
                        div()
                            .id("tracked-clear-done")
                            .hover(|s| s.text_color(theme::muted()))
                            .tooltip(huntaway_widgets::tooltip::text("Take the done items off the assistant's list"))
                            .on_click(move |_, _, cx| remove(done2.clone(), cx))
                            .child(huntaway_a11y::text("Clear done"))
                            .a11y(
                                huntaway_a11y::button("Clear done")
                                    .title("Take the done items off the assistant's list"),
                            ),
                    ),
            );
        }
        let (err, menu) = (local.read(cx).error.clone(), local.read(cx).menu.clone());
        div()
            .child(list.child(huntaway_a11y::close()))
            .children(err.map(|e| {
                div().pt(px(4.)).text_px(11.5).text_color(tw::red_400()).child(huntaway_a11y::text(e))
            }))
            .children(menu.as_ref().map(|m| ContextMenu::overlay(m, cx)))
            .into_any_element()
    });
    // `Section` with its title the toggle (`collapsible`), as `section` draws one.
    div()
        .flex_none()
        .border_b_1()
        .border_color(theme::line())
        .px(px(16.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(16.5))
                .when(open, |d| d.mb(px(10.)))
                .child(toggle)
                .children(right),
        )
        .children(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use TrackedItemStatus as T;

    #[test]
    fn tracked_status_follows_its_task() {
        assert_eq!(tracked_status(T::Working, None), T::Working);
        assert_eq!(tracked_status(T::Working, Some(Status::Done)), T::Done);
        assert_eq!(tracked_status(T::Failed, Some(Status::Done)), T::Failed);
        assert_eq!(
            tracked_status(T::WaitingTask, Some(Status::InReview)),
            T::WaitingUser
        );
        assert_eq!(
            tracked_status(T::Working, Some(Status::InProgress)),
            T::Working
        );
        assert_eq!(
            tracked_status(T::WaitingUser, Some(Status::Todo)),
            T::WaitingUser
        );
    }
}
