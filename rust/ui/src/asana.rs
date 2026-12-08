//! Asana links (task/ExternalLinks.tsx, HE-141): the dialog that finds an Asana task with the profile's token on the
//! host (`profiles.asanaTasks`), by its name or a pasted link, and picks it (`AsanaPicker`); a profile not connected
//! yet connects first (`profiles.update`'s `asana_token`, which the host checks with Asana). The task's sidebar and the
//! new task dialog link what's picked.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_editor::{EnterKey, InputEvent, InputStyle, Keys, TextInput};
use huntaway_protocol::contracts::ExternalLink;
use huntaway_protocol::rpc::asana::AsanaTask;
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::Modal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use crate::code::held::Held;

/// The link to an Asana task, as a task keeps it (`asanaLink`).
pub fn asana_link(t: &AsanaTask) -> ExternalLink {
    serde_json::from_value(
        json!({ "provider": "asana", "id": t.gid, "url": t.url, "title": t.name }),
    )
    .expect("an Asana link")
}

/// What removes link `i`.
pub type OnRemove = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Links, each removable (`LinkList`): as chips (the new task dialog) or a list (the task's sidebar).
pub fn link_list(links: &[ExternalLink], chips: bool, on_remove: OnRemove) -> AnyElement {
    let mut out = div()
        .flex()
        .gap(px(6.))
        .when(chips, |d| d.flex_wrap())
        .when(!chips, |d| d.flex_col().gap(px(4.)));
    for (i, l) in links.iter().enumerate() {
        let url = l.url.clone();
        let title = if l.title.is_empty() {
            l.url.clone()
        } else {
            l.title.clone()
        };
        let group = SharedString::from(format!("asana-link-{i}"));
        let remove = on_remove.clone();
        out = out.child(
            div()
                .id(group.clone())
                .group(group.clone())
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .text_px(12.5)
                .text_color(theme::muted())
                .when(chips, |d| {
                    d.max_w_full()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::line())
                        .bg(theme::raised())
                        .py(px(2.))
                        .pr(px(2.))
                        .pl(px(8.))
                })
                .when(!chips, |d| d.py(px(2.)))
                .child(
                    div()
                        .id(SharedString::from(format!("asana-open-{i}")))
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.text_color(theme::fg()))
                        .on_click(move |_, _, cx| huntaway_widgets::links::open_url(cx, &url))
                        .child(huntaway_widgets::agent::asana_mark(11.))
                        .child(div().truncate().child(huntaway_a11y::text(title.clone())))
                        .a11y(
                            Node::new(Role::Link)
                                .title(format!("Asana: {title}"))
                                .attr("href", l.url.clone())
                                .attr("target", "_blank"),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("asana-unlink-{i}")))
                        .flex()
                        .flex_none()
                        .size(px(20.))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(!chips, |d| {
                            d.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.))
                        })
                        .hover(|s| s.bg(theme::white(0.05)))
                        .tooltip(huntaway_widgets::tooltip::text("Unlink"))
                        .on_click(move |_, w, cx| remove(i, w, cx))
                        .child(icon(Icon::X, 11., theme::faint()))
                        .a11y(
                            Node::new(Role::Button)
                                .title("Unlink")
                                .name(format!("Unlink {}", l.title)),
                        ),
                ),
        );
    }
    out.into_any_element()
}

type OnPick = Rc<dyn Fn(AsanaTask, &mut Window, &mut App)>;
type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// What was last found, and for what typed.
struct Found {
    q: String,
    tasks: Rc<Vec<AsanaTask>>,
}

/// `AsanaPicker`, with `ConnectAsana` and `AsanaSearch` in it.
pub struct AsanaPicker {
    client: Client,
    host: String,
    profile_id: String,
    linked: Vec<ExternalLink>,
    on_pick: OnPick,
    on_close: OnClose,
    /// Asana turned the token down since it was saved: connect again.
    reconnect: bool,
    token: Entity<TextInput>,
    connecting: bool,
    connect_err: Option<String>,
    search: Entity<TextInput>,
    searched: String,
    timer: Option<gpui::Task<()>>,
    read: Option<(String, Held<Vec<AsanaTask>>)>,
    found: Option<Found>,
    active: usize,
    focused: Option<bool>,
    _subs: Vec<gpui::Subscription>,
}

impl AsanaPicker {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        host: String,
        profile_id: String,
        linked: Vec<ExternalLink>,
        on_pick: impl Fn(AsanaTask, &mut Window, &mut App) + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Enter and Ctrl+Enter are the dialog's own: the form under it doesn't take them.
        let keys = Keys {
            enter: EnterKey::Emit,
            shift_enter: EnterKey::Emit,
            secondary_enter: EnterKey::Emit,
            alt_enter: EnterKey::Emit,
            escape: EnterKey::Propagate,
        };
        let token = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(InputStyle::field())
                .with_password(true)
                .with_placeholder("Asana personal access token")
                .with_keys(keys)
        });
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(InputStyle::field())
                .with_placeholder("Search Asana tasks, or paste a task's link")
                .with_keys(keys)
        });
        let subs = vec![
            cx.subscribe(&token, |v, _, e: &InputEvent, cx| match e {
                InputEvent::Submit(_) => v.connect(cx),
                InputEvent::Changed => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(
                &search,
                window,
                |v, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Submit(_) => v.pick_active(window, cx),
                    InputEvent::Changed => v.typed(cx),
                    _ => {}
                },
            ),
        ];
        Self {
            client,
            host,
            profile_id,
            linked,
            on_pick: Rc::new(on_pick),
            on_close: Rc::new(on_close),
            reconnect: false,
            token,
            connecting: false,
            connect_err: None,
            search,
            searched: String::new(),
            timer: None,
            read: None,
            found: None,
            active: 0,
            focused: None,
            _subs: subs,
        }
    }

    fn is_linked(&self, t: &AsanaTask) -> bool {
        self.linked.iter().any(|l| {
            l.id == t.gid
                && serde_json::to_value(l.provider)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .as_deref()
                    == Some("asana")
        })
    }

    /// What's searched for: what's typed, once typing pauses (250 ms; at once for nothing).
    fn typed(&mut self, cx: &mut Context<Self>) {
        let q = self.search.read(cx).text();
        let wait = if q.is_empty() { 0 } else { 250 };
        self.timer = Some(cx.spawn(async move |this, cx| {
            if wait > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(wait))
                    .await;
            }
            this.update(cx, |v, cx| {
                v.searched = q;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let token = self.token.read(cx).text().trim().to_owned();
        if token.is_empty() || self.connecting {
            return;
        }
        self.connecting = true;
        self.connect_err = None;
        cx.notify();
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.profile_id.clone(),
        );
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(
                    &host,
                    "profiles.update",
                    json!({ "id": id, "patch": { "asana_token": token } }),
                )
                .await;
            this.update(cx, |v, cx| {
                v.connecting = false;
                match r {
                    Ok(_) => {
                        v.reconnect = false;
                        v.read = None;
                        v.focused = None;
                    }
                    Err(e) => {
                        v.connect_err = Some(crate::task::model::error_text(&e).unwrap_or_default())
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn current(&self, cx: &App) -> bool {
        let q = self.search.read(cx).text();
        self.found.as_ref().is_some_and(|f| f.q == q)
    }

    fn pick_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.current(cx) {
            return;
        }
        let Some(t) = self
            .found
            .as_ref()
            .and_then(|f| f.tasks.get(self.active).cloned())
        else {
            return;
        };
        if self.is_linked(&t) {
            return;
        }
        (self.on_pick)(t, window, cx);
    }
}

impl Render for AsanaPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = self.client.board().with(|b| {
            b.profiles
                .iter()
                .find(|p| *p.host_id == *self.host && p.id == self.profile_id)
                .cloned()
        });
        let connected = profile.as_ref().is_some_and(|p| p.asana_user.is_some()) && !self.reconnect;
        // The field shown takes the keys (`autoFocus`), once.
        if self.focused != Some(connected) {
            self.focused = Some(connected);
            let f = if connected {
                self.search.clone()
            } else {
                self.token.clone()
            };
            f.update(cx, |i, cx| i.focus(window, cx));
        }
        let on_close = self.on_close.clone();
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(huntaway_widgets::agent::asana_mark(15.))
            .child(huntaway_a11y::text("Link an Asana task"));
        let body: AnyElement = match &profile {
            None => div()
                .text_px(12.5)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(
                    "This task's profile isn't on this host.",
                ))
                .into_any_element(),
            Some(p) if !connected => {
                let this = cx.entity().downgrade();
                let empty = self.token.read(cx).text().trim().is_empty();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_px(12.5)
                            .line_height(px(20.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!(
                                "{}Connect the {} profile to Asana with a personal access token, which you can create in Asana's developer console. It's kept on this host, and used to find the tasks you link.",
                                if self.reconnect { "Asana no longer accepts this profile's token. " } else { "" },
                                p.name
                            ))),
                    )
                    .child(self.token.clone())
                    .children(self.connect_err.clone().map(|e| {
                        div()
                            .rounded(px(4.))
                            .bg(alpha(tw::red_500(), 0.1))
                            .p(px(8.))
                            .text_px(11.5)
                            .text_color(tw::red_300())
                            .child(huntaway_a11y::text(e))
                    }))
                    .child(
                        div().flex().justify_end().child(
                            Button::new("asana-connect")
                                .primary()
                                .disabled(empty || self.connecting)
                                .when(self.connecting, |b| b.icon(Icon::Loader2, 12.))
                                .label("Connect")
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |v, cx| v.connect(cx)).ok();
                                }),
                        ),
                    )
                    .into_any_element()
            }
            Some(p) => {
                self.search_view(p.name.clone(), p.asana_user.clone().unwrap_or_default(), cx)
            }
        };
        Modal::new("asana-picker", title, move |w, cx| on_close(w, cx))
            .max_width(576.)
            .child(body)
    }
}

impl AsanaPicker {
    fn search_view(&mut self, profile: String, user: String, cx: &mut Context<Self>) -> AnyElement {
        if self.read.as_ref().is_none_or(|(q, _)| *q != self.searched) {
            let held = Held::new(
                &self.client,
                &self.host,
                "profiles.asanaTasks",
                json!({ "profile_id": self.profile_id, "q": self.searched }),
                Default::default(),
                cx,
            );
            self.read = Some((self.searched.clone(), held));
        }
        let (held_q, held) = self.read.as_ref().expect("asked above");
        let held_q = held_q.clone();
        let loaded = held.loaded();
        let waiting = held.waiting();
        let q = self.search.read(cx).text();
        let mut err = None;
        match &loaded {
            huntaway_widgets::loading::Loaded::Done(tasks) => {
                if self
                    .found
                    .as_ref()
                    .is_none_or(|f| !Rc::ptr_eq(&f.tasks, tasks))
                {
                    let first = tasks.iter().position(|t| !self.is_linked(t)).unwrap_or(0);
                    self.found = Some(Found {
                        q: held_q.clone(),
                        tasks: tasks.clone(),
                    });
                    self.active = first;
                }
            }
            huntaway_widgets::loading::Loaded::Failed(e) => {
                // The token was refused, or is gone: connect again.
                if e.contains("didn't accept the token")
                    || e.contains("isn't connected")
                    || e.contains("Unavailable")
                {
                    self.reconnect = true;
                    self.focused = None;
                    cx.notify();
                }
                err = Some(e.clone());
            }
            huntaway_widgets::loading::Loaded::Waiting => {}
        }
        let loading = self.searched != q
            || waiting
            || matches!(loaded, huntaway_widgets::loading::Loaded::Waiting);
        let current = self.found.as_ref().is_some_and(|f| f.q == q);
        let this = cx.entity().downgrade();
        let list: AnyElement = match (&err, &self.found) {
            (Some(e), _) => div()
                .rounded(px(4.))
                .bg(alpha(tw::red_500(), 0.1))
                .p(px(8.))
                .text_px(11.5)
                .text_color(tw::red_300())
                .child(huntaway_a11y::text(e.clone()))
                .into_any_element(),
            (None, Some(f)) if f.tasks.is_empty() && current => div()
                .py(px(24.))
                .flex()
                .justify_center()
                .text_px(12.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(if q.trim().is_empty() {
                    "No recent Asana tasks."
                } else {
                    "No Asana tasks found."
                }))
                .into_any_element(),
            (None, Some(f)) => {
                let mut l = div()
                    .id("asana-tasks")
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .mx(px(-4.))
                    .max_h(px(400.))
                    .overflow_y_scroll()
                    .when(!current, |d| d.opacity(0.5))
                    .child(huntaway_a11y::open(
                        Node::new(Role::ListBox)
                            .name("Asana tasks")
                            .attr("aria-busy", (!current).to_string()),
                    ));
                for (i, t) in f.tasks.iter().enumerate() {
                    let done = self.is_linked(t);
                    let on = i == self.active;
                    let where_: Vec<String> = [
                        Some(t.projects.join(", ")),
                        t.workspace.clone(),
                        t.assignee.clone(),
                    ]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .collect();
                    let (w, w2, task) = (this.clone(), this.clone(), t.clone());
                    let name = if t.name.is_empty() {
                        "(untitled)".to_string()
                    } else {
                        t.name.clone()
                    };
                    l = l.child(
                        div()
                            .id(SharedString::from(format!("asana-task-{}", t.gid)))
                            .map(huntaway_widgets::focus::button)
                            .flex()
                            .w_full()
                            .items_start()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .px(px(8.))
                            .py(px(6.))
                            .when(on && !done, |d| d.bg(theme::raised()))
                            .when(done, |d| d.opacity(0.6))
                            .on_hover(move |h, _, cx| {
                                if *h {
                                    w.update(cx, |v, cx| {
                                        v.active = i;
                                        cx.notify();
                                    })
                                    .ok();
                                }
                            })
                            .on_click(move |_, window, cx| {
                                let t = task.clone();
                                w2.update(cx, |v, cx| {
                                    if v.current(cx) && !v.is_linked(&t) {
                                        (v.on_pick)(t, window, cx);
                                    }
                                })
                                .ok();
                            })
                            .child(div().mt(px(2.)).child(if t.completed {
                                icon(Icon::CircleCheck, 13., crate::board::reads::st_done())
                            } else {
                                icon(Icon::Circle, 13., theme::faint())
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_px(13.)
                                            .text_color(if t.completed {
                                                theme::muted()
                                            } else {
                                                theme::fg()
                                            })
                                            .child(huntaway_a11y::text(name.clone())),
                                    )
                                    .when(!where_.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .text_px(11.5)
                                                .text_color(theme::faint())
                                                .child(huntaway_a11y::text(where_.join(" · "))),
                                        )
                                    }),
                            )
                            .when(done, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_px(11.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text("Linked")),
                                )
                            })
                            .a11y(
                                Node::new(Role::Option)
                                    .selected(on)
                                    .disabled(done || !current)
                                    .attr("data-index", i.to_string()),
                            ),
                    );
                }
                l.child(huntaway_a11y::close()).into_any_element()
            }
            (None, None) => div().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .relative()
                    .child(self.search.clone())
                    .when(loading, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(9.))
                                .right(px(10.))
                                .child(huntaway_widgets::loading::spinner(13., theme::faint())),
                        )
                    }),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(theme::line())
                    .pt(px(10.))
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(huntaway_a11y::text(format!("Searching as {user}")))
                            .a11y(
                                Node::new(Role::Text)
                                    .title(format!("The {profile} profile's Asana account")),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(huntaway_a11y::text("↑↓ to move, Enter to link")),
                    ),
            )
            .capture_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
                let k = e.keystroke.key.as_str();
                if k == "down" || k == "up" {
                    let by: isize = if k == "down" { 1 } else { -1 };
                    this.update(cx, |v, cx| {
                        if let Some(n) = v.found.as_ref().map(|f| f.tasks.len()).filter(|n| *n > 0)
                        {
                            v.active = ((v.active as isize + by).rem_euclid(n as isize)) as usize;
                            cx.notify();
                        }
                    })
                    .ok();
                    cx.stop_propagation();
                }
            })
            .into_any_element()
    }
}

thread_local! {
    static PICKER: std::cell::RefCell<Option<Entity<AsanaPicker>>> = const { std::cell::RefCell::new(None) };
}

/// The picker, while it's open (the shell draws it over the page, so its keys are its own).
pub fn picker() -> Option<Entity<AsanaPicker>> {
    PICKER.with(|p| p.borrow().clone())
}

/// Opens the picker for a task of `profile_id` on `host`, `linked` already; `on_pick` is called with the task picked,
/// after the picker has closed.
#[allow(clippy::too_many_arguments)]
pub fn open_picker(
    client: &Client,
    host: &str,
    profile_id: &str,
    linked: Vec<ExternalLink>,
    on_pick: impl Fn(AsanaTask, &mut Window, &mut App) + 'static,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_close = Rc::new(on_close);
    let closing = on_close.clone();
    let p = cx.new(|cx| {
        AsanaPicker::new(
            client.clone(),
            host.to_owned(),
            profile_id.to_owned(),
            linked,
            move |t, w, cx| {
                close_picker(w);
                on_pick(t, w, cx);
            },
            move |w, cx| {
                close_picker(w);
                closing(w, cx);
            },
            window,
            cx,
        )
    });
    PICKER.with(|x| *x.borrow_mut() = Some(p));
    window.refresh();
}

/// Closes the picker.
pub fn close_picker(window: &mut Window) {
    PICKER.with(|x| *x.borrow_mut() = None);
    window.refresh();
}
