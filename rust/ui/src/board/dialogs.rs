//! The dialogs a card's menu opens (taskBoard/Menus.tsx's): when to be reminded (task/Reminders.tsx's
//! `ReminderModal`), the title set by hand (layout/TitleModal.tsx), another project (layout/MoveTaskModal.tsx) and the
//! deletion (task/view/details/Modals.tsx's `DeleteTaskModal`). Each is told what closing it does, so the task's
//! details open them too.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::route::{Route, Router, href};
use huntaway_client::storage::AttachmentRef;
use huntaway_editor::TextInput;
use huntaway_protocol::domain::{Project, Status, Task};
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::{ConfirmModal, Modal, error_box, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles as _;
use huntaway_widgets::theme::{self, alpha, tw};
use serde_json::{Value, json};

use crate::model::{self, HTask};

type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

fn hint(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_px(12.)
        .line_height(px(18.))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(text))
}

fn failed(e: &huntaway_client::CallError) -> String {
    crate::task::model::error_text(e).unwrap_or_default()
}

fn buttons(
    cancel: OnClose,
    action: &'static str,
    disabled: bool,
    save: OnClose,
) -> impl IntoElement {
    div()
        .flex()
        .justify_end()
        .gap(px(8.))
        .child(
            Button::new("dialog-cancel")
                .ghost()
                .label("Cancel")
                .on_click(move |_, w, cx| cancel(w, cx)),
        )
        .child(
            Button::new("dialog-save")
                .primary()
                .label(action)
                .disabled(disabled)
                .on_click(move |_, w, cx| save(w, cx)),
        )
}

// ---- the marks' menu items (task/Reminders.tsx) ---------------------------------------------------------------------

/// Saves a change of a task's marks (its star, its reminder).
pub type SaveMarks = Rc<dyn Fn(Value, &mut App)>;
/// Opens Remind me at…'s dialog for a task.
pub type PickReminder = Rc<dyn Fn(&HTask, &mut Window, &mut App)>;

/// Star or Unstar (`starItem`).
pub fn star_item(task: &HTask, save: SaveMarks) -> huntaway_widgets::menu::MenuItem {
    let starred = task.starred;
    huntaway_widgets::menu::MenuItem::new(if starred { "Unstar" } else { "Star" })
        .on_select(move |_, cx| save(json!({ "starred": !starred }), cx))
}

/// Remind me, with the presets, At… and (when it has one) Clear reminder in its submenu (`reminderMenu`).
pub fn reminder_menu(
    task: &HTask,
    now: i64,
    save: SaveMarks,
    pick: PickReminder,
) -> huntaway_widgets::menu::MenuItem {
    use huntaway_widgets::menu::MenuItem;
    let mut items: Vec<MenuItem> = crate::board::toolbar::reminder_presets(now)
        .into_iter()
        .map(|(label, at)| {
            let save = save.clone();
            MenuItem::new(label)
                .on_select(move |_, cx| save(json!({ "remind_at": model::iso_of(at) }), cx))
        })
        .collect();
    {
        let t = task.clone();
        items.push(MenuItem::new("At…").on_select(move |window, cx| pick(&t, window, cx)));
    }
    if task.remind_at.is_some() {
        items.push(
            MenuItem::new("Clear reminder")
                .divider()
                .on_select(move |_, cx| save(json!({ "remind_at": null }), cx)),
        );
    }
    MenuItem::new("Remind me")
        .checked(task.remind_at.is_some())
        .submenu(items)
}

/// The same as items of their own, each saying what it does (`reminderItems`): "Remind me in 1 hour", "Remind me at…",
/// Clear reminder. For the Reminders bin and the task's bell.
pub fn reminder_items(
    task: &HTask,
    now: i64,
    save: SaveMarks,
    pick: PickReminder,
) -> Vec<huntaway_widgets::menu::MenuItem> {
    use huntaway_widgets::menu::MenuItem;
    let mut items: Vec<MenuItem> = crate::board::toolbar::reminder_presets(now)
        .into_iter()
        .map(|(label, at)| {
            let save = save.clone();
            let label = format!("Remind me {}{}", label[..1].to_lowercase(), &label[1..]);
            MenuItem::new(label)
                .on_select(move |_, cx| save(json!({ "remind_at": model::iso_of(at) }), cx))
        })
        .collect();
    let t = task.clone();
    items.push(MenuItem::new("Remind me at…").on_select(move |window, cx| pick(&t, window, cx)));
    if task.remind_at.is_some() {
        items.push(
            MenuItem::new("Clear reminder")
                .on_select(move |_, cx| save(json!({ "remind_at": null }), cx)),
        );
    }
    items
}

// ---- Remind me at… ----------------------------------------------------------------------------------------------

/// Sets a task's reminder to a time picked, with a note on what it's for (`ReminderModal`).
pub struct ReminderDialog {
    task: HTask,
    client: Option<Client>,
    at: Entity<TextInput>,
    note: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    on_close: OnClose,
    _open: huntaway_widgets::modal::Open,
}

impl ReminderDialog {
    pub fn new(
        task: HTask,
        client: Option<Client>,
        now: i64,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = task
            .remind_at
            .as_deref()
            .and_then(model::parse_time)
            .unwrap_or(crate::board::toolbar::reminder_presets(now)[2].1);
        let at = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(&crate::automations::draft::local_input_ms(start))
                .with_placeholder("YYYY-MM-DDTHH:MM")
                .with_label("Remind me at")
        });
        let note = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(task.reminder.as_deref().unwrap_or(""))
                .with_placeholder("What for (optional)")
                .with_label("What for")
                .with_max_len(Some(500))
        });
        at.update(cx, |i, cx| i.focus(window, cx));
        cx.observe(&at, |_, _, cx| cx.notify()).detach();
        Self {
            task,
            client,
            at,
            note,
            busy: false,
            error: None,
            on_close: Rc::new(on_close),
            _open: huntaway_widgets::modal::Open::new(),
        }
    }

    fn when(&self, cx: &App) -> Option<i64> {
        crate::automations::draft::input_millis(self.at.read(cx).text().trim())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(when) = self.when(cx) else {
            return;
        };
        if self.busy {
            return;
        }
        let note = self.note.read(cx).text().trim().to_string();
        let patch = json!({
            "remind_at": model::iso_of(when),
            "reminder": if note.is_empty() { Value::Null } else { Value::String(note) },
        });
        let Some(client) = self.client.clone() else {
            (self.on_close)(window, cx);
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let (host, id) = (self.task.host_id.to_string(), self.task.id.clone());
        let close = self.on_close.clone();
        let saving = client.save_marks(&host, &id, patch);
        cx.spawn_in(window, async move |this, cx| {
            let r = saving.await;
            let _ = this.update_in(cx, |d, window, cx| match r {
                Ok(_) => close(window, cx),
                Err(e) => {
                    d.busy = false;
                    d.error = Some(failed(&e));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for ReminderDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let save: OnClose = {
            let this = this.clone();
            Rc::new(move |w, cx| this.update(cx, |d, cx| d.save(w, cx)))
        };
        let close = self.on_close.clone();
        let disabled = self.busy || self.when(cx).is_none();
        Modal::new(
            "reminder-dialog",
            huntaway_a11y::text(format!("Remind me about “{}”", self.task.title)),
            {
                let close = close.clone();
                move |w, cx| close(w, cx)
            },
        )
        .max_width(384.)
        .on_submit({
            let save = save.clone();
            move |w, cx| save(w, cx)
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.at.clone())
                .child(self.note.clone())
                .child(
                    modal_footer()
                        .children(self.error.clone().map(|e| {
                            div()
                                .text_tw_xs()
                                .text_color(theme::tw::red_400())
                                .child(huntaway_a11y::text(e))
                        }))
                        .child(buttons(close, "Set reminder", disabled, save)),
                ),
        )
    }
}

// ---- Set title… -------------------------------------------------------------------------------------------------

/// Renames a task by hand, which pins its title (`TitleModal`).
pub struct TitleDialog {
    task: HTask,
    client: Option<Client>,
    input: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    on_close: OnClose,
    _open: huntaway_widgets::modal::Open,
}

impl TitleDialog {
    pub fn new(
        task: HTask,
        client: Option<Client>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(&task.title)
                .with_label("Title")
        });
        let len = task.title.len();
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select(
                huntaway_editor::Selection {
                    anchor: 0,
                    head: len,
                },
                cx,
            );
        });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        // Enter in the field saves (the field takes it before the dialog would).
        cx.subscribe_in(
            &input,
            window,
            |d, _, e: &huntaway_editor::InputEvent, window, cx| {
                if let huntaway_editor::InputEvent::Submit(_) = e {
                    d.save(window, cx);
                }
            },
        )
        .detach();
        Self {
            task,
            client,
            input,
            busy: false,
            error: None,
            on_close: Rc::new(on_close),
            _open: huntaway_widgets::modal::Open::new(),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.input.read(cx).text().trim().to_string();
        if title.is_empty() || self.busy {
            return;
        }
        let close = self.on_close.clone();
        let Some(client) = self.client.clone().filter(|_| title != self.task.title) else {
            close(window, cx);
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let (host, id) = (self.task.host_id.to_string(), self.task.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let r = client
                .mutate(
                    &host,
                    "tasks.update",
                    json!({"id": id, "patch": {"title": title}}),
                )
                .await;
            let _ = this.update_in(cx, |d, window, cx| match r {
                Ok(_) => close(window, cx),
                Err(e) => {
                    d.busy = false;
                    d.error = Some(format!("Couldn't rename the task: {}", failed(&e)));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for TitleDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let save: OnClose = Rc::new(move |w, cx| this.update(cx, |d, cx| d.save(w, cx)));
        let close = self.on_close.clone();
        let disabled = self.busy || self.input.read(cx).text().trim().is_empty();
        Modal::new("title-dialog", huntaway_a11y::text("Set title"), {
            let close = close.clone();
            move |w, cx| close(w, cx)
        })
        .max_width(448.)
        .on_submit({
            let save = save.clone();
            move |w, cx| save(w, cx)
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.input.clone())
                .child(hint(
                    "A title set by hand stays as it is, rather than following your messages.",
                ))
                .child(
                    modal_footer()
                        .children(self.error.clone().map(|e| {
                            div()
                                .text_tw_xs()
                                .text_color(theme::tw::red_400())
                                .child(huntaway_a11y::text(e))
                        }))
                        .child(buttons(close, "Save", disabled, save)),
                ),
        )
    }
}

// ---- Move to project… ---------------------------------------------------------------------------------------------

/// Whether a task can move to another project: a task of its own, not a thread that lasts (`movable`).
pub fn movable(t: &Task) -> bool {
    t.kind == huntaway_protocol::domain::TaskKind::Task && !crate::task::model::facts(t).lasting
}

/// Moves a task to another project by making a new one there with its title, prompt and labels, then, if asked,
/// deleting this one (`MoveTaskModal`).
pub struct MoveTaskDialog {
    task: HTask,
    client: Client,
    router: Option<huntaway_client::route::Router>,
    /// The project picked, as `<host>:<id>`.
    picked: SharedString,
    busy: bool,
    error: Option<String>,
    /// The task made, if deleting this one then failed: trying again only deletes.
    made: Option<(String, String, String)>,
    on_close: OnClose,
    _open: huntaway_widgets::modal::Open,
}

impl MoveTaskDialog {
    pub fn new(
        task: HTask,
        client: Client,
        router: Option<huntaway_client::route::Router>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            task,
            client,
            router,
            picked: SharedString::default(),
            busy: false,
            error: None,
            made: None,
            on_close: Rc::new(on_close),
            _open: huntaway_widgets::modal::Open::new(),
        }
    }

    fn choices(&self, _: &App) -> Vec<HostItem<Project>> {
        let board = self.client.board().get();
        let mut list: Vec<HostItem<Project>> = board
            .projects
            .iter()
            .filter(|p| {
                !(p.host_id == self.task.host_id && Some(&p.id) == self.task.project_id.as_ref())
            })
            .cloned()
            .collect();
        huntaway_client::board::sort_projects(&mut list);
        list
    }

    fn target(&self, cx: &App) -> Option<HostItem<Project>> {
        let choices = self.choices(cx);
        choices
            .iter()
            .find(|p| format!("{}:{}", p.host_id, p.id) == *self.picked)
            .or(choices.first())
            .cloned()
    }

    fn task_key(&self, _: &App) -> String {
        crate::board::card::key_of(&self.client.board().get(), &self.task)
    }

    fn go(&mut self, delete_original: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let client = self.client.clone();
        let target = self.target(cx);
        if self.made.is_none() && target.is_none() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = self.task.clone();
        let made = self.made.clone();
        let router = self.router.clone();
        let close = self.on_close.clone();
        cx.spawn_in(window, async move |this, cx| {
            let copy = match made {
                Some(m) => Ok(m),
                None => create_moved(&client, &task, target.as_ref().expect("a target")).await,
            };
            let copy = match copy {
                Ok(c) => c,
                Err(e) => {
                    let _ = this.update(cx, |d, cx| {
                        d.busy = false;
                        d.error = Some(format!("Couldn't move the task: {e}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |d, _| d.made = Some(copy.clone()));
            if delete_original {
                let r = client
                    .mutate(&task.host_id, "tasks.delete", json!({"id": task.id}))
                    .await;
                if let Err(e) = r
                    && !e.is_tagged("NotFound")
                {
                    let _ = this.update(cx, |d, cx| {
                        d.busy = false;
                        d.error = Some(format!(
                            "Made {}, but couldn't delete {}: {}",
                            copy.2,
                            d.task_key(cx),
                            failed(&e)
                        ));
                        cx.notify();
                    });
                    return;
                }
            }
            let _ = this.update_in(cx, |_, window, cx| {
                close(window, cx);
                if let Some(router) = &router {
                    let url = huntaway_client::route::href(&huntaway_client::route::Route::Task {
                        task_id: copy.1.clone(),
                    });
                    router.navigate(&url, delete_original);
                }
            });
        })
        .detach();
    }
}

/// Makes the moved task in `to`: its title, its prompt (with the files attached to it copied to `to`'s host when
/// that's another), its labels, in To do or Backlog (`createMoved`). Answers its host, id and key.
async fn create_moved(
    client: &Client,
    task: &HTask,
    to: &HostItem<Project>,
) -> Result<(String, String, String), String> {
    let description = task.description.clone();
    let description = {
        let (text, files) = crate::composer::model::split_attachments(&description);
        if *to.host_id == *task.host_id || files.is_empty() {
            description
        } else {
            let mut copies = Vec::new();
            for f in files {
                let a = client
                    .call(
                        &task.host_id,
                        "attachments.get",
                        json!({"id": f.id, "name": f.name}),
                    )
                    .await
                    .map_err(|e| failed(&e))?;
                let c = client
                    .mutate(
                        &to.host_id,
                        "attachments.upload",
                        json!({"name": a["name"], "data": a["data"]}),
                    )
                    .await
                    .map_err(|e| failed(&e))?;
                copies.push(AttachmentRef {
                    id: c["id"].as_str().unwrap_or_default().into(),
                    name: c["name"].as_str().unwrap_or_default().into(),
                    path: c["path"].as_str().unwrap_or_default().into(),
                });
            }
            crate::composer::model::with_attachments(&text, &copies)
        }
    };
    let labels: Vec<Value> = model::task_labels(task)
        .into_iter()
        .filter_map(|l| serde_json::to_value(l).ok())
        .collect();
    let mut fields = serde_json::Map::new();
    fields.insert("project_id".into(), json!(to.id));
    fields.insert("title".into(), json!(task.title));
    if !description.is_empty() {
        fields.insert("description".into(), json!(description));
    }
    fields.insert(
        "status".into(),
        json!(if task.status == Status::Backlog {
            "backlog"
        } else {
            "todo"
        }),
    );
    if !labels.is_empty() {
        fields.insert("labels".into(), Value::Array(labels));
    }
    if model::is_scratch(task) {
        fields.insert("task_type".into(), json!("scratch"));
    }
    let t = client
        .mutate(&to.host_id, "tasks.create", json!({ "task": fields }))
        .await
        .map_err(|e| failed(&e))?;
    let key = format!("{}-{}", to.key, t["number"].as_i64().unwrap_or_default());
    Ok((
        to.host_id.to_string(),
        t["id"].as_str().unwrap_or_default().to_string(),
        key,
    ))
}

impl Render for MoveTaskDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let close = self.on_close.clone();
        let key = self.task_key(cx);
        let choices = self.choices(cx);
        let target = self.target(cx);
        let board = self.client.board().get();
        // The profile's name beside each project, when any is another profile's.
        let named = choices
            .iter()
            .any(|p| p.host_id != self.task.host_id || p.profile_id != self.task.profile_id);
        let options: Vec<SelectOption> = choices
            .iter()
            .map(|p| {
                let profile = named
                    .then(|| {
                        board
                            .profiles
                            .iter()
                            .find(|x| x.host_id == p.host_id && x.id == p.profile_id)
                            .map(|x| x.name.clone())
                    })
                    .flatten();
                SelectOption::new(
                    format!("{}:{}", p.host_id, p.id),
                    match profile {
                        Some(n) => format!("{} ({n})", p.name),
                        None => p.name.clone(),
                    },
                )
            })
            .collect();
        let value = target
            .as_ref()
            .map(|p| format!("{}:{}", p.host_id, p.id))
            .unwrap_or_default();
        let to_column = if self.task.status == Status::Backlog {
            "Backlog"
        } else {
            "To do"
        };
        let para = |t: String| {
            div()
                .text_color(theme::muted())
                .child(huntaway_a11y::text(t))
        };
        let body = if choices.is_empty() {
            div().child(para("There's no other project to move it to.".into()))
        } else {
            let pick = this.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().text_color(theme::fg()).child(huntaway_a11y::text("Project")))
                        .child(
                            Select::new("move-project", value, options)
                                .aria_label("Project")
                                .disabled(self.busy || self.made.is_some())
                                .flex_1()
                                .min_w_0()
                                .on_change(move |v, _, cx| {
                                    let v = v.clone();
                                    pick.update(cx, |d, cx| {
                                        d.picked = v;
                                        cx.notify();
                                    })
                                }),
                        ),
                )
                .child(para(format!(
                    "A new task is made there with this one's title, prompt and labels, in {to_column}, with its agent not started. Its thread, branch and worktree stay with this one."
                )))
                .child(para(
                    "Delete the original to move it, or keep it to have both. Deleting it stops any running agent and removes its worktree.".into(),
                ))
        };
        let (keep, del) = match &self.made {
            Some(_) => (format!("Keep {key}"), format!("Delete {key}")),
            None => ("Keep original".into(), "Delete original".into()),
        };
        let has = !choices.is_empty();
        let busy = self.busy;
        Modal::new(
            "move-task",
            huntaway_a11y::text(format!("Move {key} to another project")),
            {
                let close = close.clone();
                move |w, cx| close(w, cx)
            },
        )
        .max_width(512.)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .text_px(13.)
                .child(body)
                .child(
                    modal_footer()
                        .children(self.error.clone().map(error_box))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    Button::new("move-cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, w, cx| close(w, cx)),
                                )
                                .when(has, |d| {
                                    let (a, b) = (this.clone(), this.clone());
                                    d.child(
                                        Button::new("move-keep")
                                            .label(keep)
                                            .disabled(busy)
                                            .on_click(move |_, w, cx| {
                                                a.update(cx, |d, cx| d.go(false, w, cx))
                                            }),
                                    )
                                    .child(
                                        Button::new("move-delete")
                                            .danger()
                                            .label(del)
                                            .disabled(busy)
                                            .on_click(move |_, w, cx| {
                                                b.update(cx, |d, cx| d.go(true, w, cx))
                                            }),
                                    )
                                }),
                        ),
                ),
        )
    }
}

// ---- Delete… --------------------------------------------------------------------------------------------------------

/// How a deletion leaves: what showed the task (`DeleteTaskModal`'s `mode`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// From a card's menu: the dialog or side panel open on it over the board closes, nothing else.
    Board,
    /// Its own view in a dialog, in the side panel, or as the page.
    Modal,
    Panel,
    Page,
}

impl Leave {
    /// Away from the deleted `t`: on a page of its own, to its board, its group or its profile's board.
    fn go(self, t: &HTask, board: &Board, router: &Router) {
        match self {
            Leave::Board => {
                if router.task_modal().as_deref() == Some(t.id.as_str()) {
                    router.close_task_modal(true);
                }
                if router.panel().is_some_and(|p| p.task_id == t.id) {
                    router.close_task(true);
                }
            }
            Leave::Modal => router.close_task_modal(true),
            Leave::Panel => router.close_task(true),
            Leave::Page => {
                if let Some(to) = page_after(t, board) {
                    router.navigate(&href(&to), true);
                }
            }
        }
    }
}

/// The page a deleted task's own page goes to.
fn page_after(t: &HTask, board: &Board) -> Option<Route> {
    if let Some(project_id) = t.project_id.clone() {
        return Some(Route::Board { project_id });
    }
    if let Some(group) = t.group_name.clone().filter(|_| model::is_group_task(t)) {
        return Some(Route::Group {
            host_id: t.host_id.to_string(),
            group,
        });
    }
    let profile = model::profile_of(board, &t.host_id, &t.profile_id)?;
    Some(Route::Profile { profile })
}

/// What a deletion says of the tasks whose work goes to the deleted one, `verb` ("merge" or "land") and where.
fn waits(keys: &str, count: usize, verb: &str, whither: &str) -> String {
    let (s, wait, they) = if count == 1 {
        ("s", "its merge waits", "it goes")
    } else {
        ("", "their merges wait", "they go")
    };
    format!("{keys} {verb}{s} {whither} it: {wait}, and you'll be asked where {they} now.")
}

/// Asks before deleting a task, and deletes it (`DeleteTaskModal`): a failure says why and keeps the dialog open.
pub fn delete_dialog(
    task: &HTask,
    client: Option<Client>,
    router: Option<Router>,
    leave: Leave,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) -> Entity<ConfirmModal> {
    let t = task.clone();
    let delete_branch = Rc::new(Cell::new(false));
    let (deleted, shown, said) = (delete_branch.clone(), client.clone(), task.clone());
    let branch = task.branch.clone().filter(|b| !b.is_empty());
    cx.new(|_| {
        let modal = ConfirmModal::new(
            "Delete task",
            vec!["This stops any running agent, deletes the thread, and removes its worktree, discarding any uncommitted changes.".into()],
            "Delete",
            move |window, cx| {
                let (client, router, t) = (client.clone(), router.clone(), t.clone());
                let payload = json!({ "id": t.id, "delete_branch": deleted.get() });
                window.spawn(cx, async move |cx| {
                    let Some(client) = client else {
                        return Err("Not connected to a server".to_string());
                    };
                    match client.mutate(&t.host_id, "tasks.delete", payload).await {
                        // Gone already (deleted from another window, say) is as good as deleted.
                        Err(e) if !e.is_tagged("NotFound") => Err(failed(&e)),
                        _ => {
                            if let Some(r) = &router {
                                let board = client.board().get();
                                cx.update(|_, _| leave.go(&t, &board, r)).ok();
                            }
                            Ok(())
                        }
                    }
                })
            },
            on_close,
        )
        .paragraphs(move |_| {
            let Some(client) = &shown else { return vec![] };
            let board = client.board().get();
            let (incoming, levels) = super::move_ask::left_behind(&board, &said);
            // The levels of a merged task go where it went.
            let stay = said.status == Status::Done && crate::stacks::is_merged(&said);
            let levels = if stay { vec![] } else { levels };
            [(incoming, "merge", "into"), (levels, "land", "after")]
                .into_iter()
                .filter(|(tasks, ..)| !tasks.is_empty())
                .map(|(tasks, verb, whither)| {
                    let keys = super::move_ask::key_list(&board, &tasks);
                    div()
                        .text_color(alpha(tw::amber_200(), 0.9))
                        .child(huntaway_a11y::text(waits(&keys, tasks.len(), verb, whither)))
                        .into_any_element()
                })
                .collect()
        })
        .danger()
        .wide(512.);
        match branch {
            Some(b) => modal.toggle(format!("Also delete branch {b}"), delete_branch),
            None => modal,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deletion_says_what_waits() {
        assert_eq!(
            waits("TES-2", 1, "merge", "into"),
            "TES-2 merges into it: its merge waits, and you'll be asked where it goes now."
        );
        assert_eq!(
            waits("TES-2 and TES-3", 2, "land", "after"),
            "TES-2 and TES-3 land after it: their merges wait, and you'll be asked where they go now."
        );
    }

    #[test]
    fn a_deleted_tasks_page_goes_to_its_board() {
        let mut t = crate::extras::tests::task("a", 1, "todo", None);
        let project_id = t.project_id.clone();
        assert_eq!(
            page_after(&t, &Board::default()),
            project_id.map(|project_id| Route::Board { project_id })
        );
        let mut item = (*t.item).clone();
        item.project_id = None;
        item.group_name = None;
        t.item = std::sync::Arc::new(item);
        assert_eq!(page_after(&t, &Board::default()), None);
    }
}
