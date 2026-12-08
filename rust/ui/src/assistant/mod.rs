//! The profile's assistant in GPUI (HE-141, G3.7 of docs/plan/rust/04-milestones.md): apps/web's
//! `task/AssistantPage.tsx`, `assistant.ts` and `AssistantHostPicker.tsx`, and the assistant's own tabs of the task
//! view: `Memory.tsx` ([`memory`]), `Brief.tsx` ([`brief`]), `Routines.tsx` ([`routines`]) and `ActionLog.tsx`
//! ([`actions`]), with the tracked work of its key items (`view/details/TrackedWork.tsx`, [`tracked`]).
//!
//! [`AssistantPage`] is `/assistant/<profile>`: it finds where the profile's assistant is ([`assistant_home`]), asks
//! that host for it (`assistant.get` with `here`, which makes it the first time), and once it's on the board shows its
//! task view full width (G3.1's [`TaskView`] in its page mode), whose Thread tab, composer and key items are G3.1's,
//! G3.2's and G3.4's. The task view draws the assistant's tabs through [`tab_view`].
//!
//! The Google card (`GoogleCard.tsx`) is Settings → Assistant's (rust/ui/src/settings/assistant.rs).

pub mod actions;
pub mod brief;
pub mod memory;
pub mod routines;
pub mod rules;
pub mod tracked;

use std::collections::HashMap;

use futures::StreamExt;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::route::{Route, Router};
use huntaway_client::storage::Store;
use huntaway_protocol::domain::Task;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::task::{Mode, TaskView};

pub use crate::settings::assistant::{Home, assistant_home};

/// `unavailableNote`: why a profile's assistant can't be opened on its host, as a sentence.
pub fn unavailable_note(profile: &str, host_name: &str, why: &str) -> String {
    if why == "offline" {
        format!(
            "{profile}'s assistant runs on {host_name}, which is offline. It's there again once the host reconnects."
        )
    } else {
        format!(
            "{profile}'s assistant runs on {host_name}, which has no {profile} profile yet. Add one there in Settings → Profiles."
        )
    }
}

/// The assistant of profile `profile_id` on `host`, if the board has it.
pub fn find_assistant<'a>(
    board: &'a Board,
    host: &str,
    profile_id: &str,
) -> Option<&'a HostItem<Task>> {
    board.tasks.values().find(|t| {
        crate::task::model::is_assistant(t) && *t.host_id == *host && t.profile_id == profile_id
    })
}

/// Reads held while a view asks for them in each frame (and let go in the first frame it doesn't), as the settings
/// page holds its own: what each has read so far, and the view drawn again as each changes.
pub(crate) struct Reads {
    client: Client,
    frame: u64,
    held: HashMap<String, (Query, u64, gpui::Task<()>)>,
}

impl Reads {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            frame: 0,
            held: HashMap::new(),
        }
    }

    /// A new frame: the reads not asked for again by [`Reads::end`] are let go.
    pub fn begin(&mut self) {
        self.frame += 1;
    }

    pub fn end(&mut self) {
        let frame = self.frame;
        self.held.retain(|_, (_, f, _)| *f == frame);
    }

    /// `method` on `host` with `payload`, as read so far.
    pub fn get<V: 'static>(
        &mut self,
        host: &str,
        method: &str,
        payload: Value,
        cx: &mut Context<V>,
    ) -> QueryState {
        let key = format!("{host}\u{0}{method}\u{0}{payload}");
        let frame = self.frame;
        let client = &self.client;
        let held = self.held.entry(key).or_insert_with(|| {
            let query = client.query(host, method, payload, QueryOptions::default());
            let state = query.state.clone();
            let follow = cx.spawn(async move |this, cx| {
                let mut changes = state.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            (query, frame, follow)
        });
        held.1 = frame;
        held.0.state.get()
    }

    /// Reads `method` again.
    pub fn refresh(&self, host: &str, method: &str) {
        self.client
            .invalidate(host, &[huntaway_client::query::group_of(method)]);
    }
}

/// What a read gave, decoded: its value, or why it failed (as `resultError` words it).
pub(crate) fn decoded<T: serde::de::DeserializeOwned>(
    state: &QueryState,
) -> (Option<T>, Option<String>) {
    match &state.value {
        None => (None, None),
        Some(Ok(v)) => match serde_json::from_value::<T>(v.clone()) {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e.to_string())),
        },
        Some(Err(e)) => (
            None,
            Some(crate::task::model::error_text(e).unwrap_or_else(|| "Interrupted".into())),
        ),
    }
}

/// Runs `method` on `host` as a change, then `done` with its answer or why it failed (None for an interruption).
pub(crate) fn mutate<V: 'static>(
    client: &Client,
    host: &str,
    method: &'static str,
    payload: Value,
    cx: &mut Context<V>,
    done: impl FnOnce(&mut V, Result<Value, Option<String>>, &mut Context<V>) + 'static,
) {
    let (client, host) = (client.clone(), host.to_owned());
    cx.spawn(async move |this, cx| {
        let r = client.mutate(&host, method, payload).await;
        let r = r.map_err(|e| crate::task::model::error_text(&e));
        this.update(cx, |v, cx| {
            done(v, r, cx);
            cx.notify();
        })
        .ok();
    })
    .detach();
}

/// `n.toLocaleString("en")`: with commas between the thousands.
pub(crate) fn thousands(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// What shows the task view's Thread tab (after the memory's import is sent).
pub type ShowThread = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// What's told why a change failed (None clears it).
pub type OnError = std::rc::Rc<dyn Fn(Option<String>, &mut App)>;

/// A tab of the assistant's (its memory, brief, routines and action log) in the task view, kept while it's shown;
/// None for a tab that isn't one of them.
#[allow(clippy::too_many_arguments)]
pub fn tab_view(
    tab: &str,
    client: &Client,
    router: Option<&Router>,
    store: Option<&Store>,
    task: &HostItem<Task>,
    on_show_thread: ShowThread,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let key = format!("{}:{}", task.host_id, task.id);
    let client = client.clone();
    Some(match tab {
        "memory" => window
            .use_keyed_state(
                SharedString::from(format!("assistant-memory:{key}")),
                cx,
                |_, cx| memory::MemoryView::new(client, task, on_show_thread, cx),
            )
            .into_any_element(),
        "brief" => {
            let store = store.cloned();
            window
                .use_keyed_state(
                    SharedString::from(format!("assistant-brief:{key}")),
                    cx,
                    |window, cx| brief::BriefView::new(client, store, task, window, cx),
                )
                .into_any_element()
        }
        "routines" => {
            let router = router.cloned();
            window
                .use_keyed_state(
                    SharedString::from(format!("assistant-routines:{key}")),
                    cx,
                    |_, cx| routines::RoutinesView::new(client, router, task, cx),
                )
                .into_any_element()
        }
        "actions" => {
            let router = router.cloned();
            window
                .use_keyed_state(
                    SharedString::from(format!("assistant-actions:{key}")),
                    cx,
                    |_, _| actions::ActionLogView::new(client, router, task),
                )
                .into_any_element()
        }
        _ => return None,
    })
}

/// `AssistantHostPicker`: where profile `profile`'s assistant runs, this board's host or a linked one; shown only
/// when there's a choice (a linked host is connected, or one is picked already) and the board's host has the profile.
pub fn host_picker(
    client: &Client,
    board: &Board,
    profile: &str,
    on_error: OnError,
) -> Option<AnyElement> {
    let local = board.hosts.iter().find(|h| h.local)?;
    let p = board
        .profiles
        .iter()
        .find(|p| *p.host_id == *local.id && p.name == profile)?;
    let picked = p.assistant_host.clone().unwrap_or_default();
    let others: Vec<_> = board
        .hosts
        .iter()
        .filter(|h| !h.local && h.connected)
        .collect();
    if others.is_empty() && picked.is_empty() {
        return None;
    }
    let mut options = vec![SelectOption::new("", format!("This host ({})", local.name))];
    options.extend(
        others
            .iter()
            .map(|h| SelectOption::new(h.id.clone(), h.name.clone())),
    );
    if !picked.is_empty() && !others.iter().any(|h| h.id == picked) {
        let gone = board.hosts.iter().find(|h| h.id == picked);
        options.push(SelectOption::new(
            picked.clone(),
            gone.map_or("A host that's gone".into(), |h| {
                format!("{} (offline)", h.name)
            }),
        ));
    }
    let (client, host, id) = (client.clone(), p.host_id.to_string(), p.id.clone());
    let label = format!("Where {profile}'s assistant runs");
    Some(
        div()
            .id("assistant-host")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .text_color(theme::muted())
            .tooltip(huntaway_widgets::tooltip::text(label.clone()))
            .child(icon(Icon::Server, 12., theme::faint()))
            .child(
                Select::new("assistant-host-select", picked, options)
                    .aria_label(label)
                    .h(px(28.))
                    .text_px(12.)
                    .on_change(move |v, _, cx| {
                        let to = if v.is_empty() {
                            Value::Null
                        } else {
                            json!(v.to_string())
                        };
                        let (client, host, on_error) =
                            (client.clone(), host.clone(), on_error.clone());
                        let payload = json!({"id": id, "patch": {"assistant_host": to}});
                        cx.spawn(async move |cx| {
                            let r = client.mutate(&host, "profiles.update", payload).await;
                            let err = r.err().and_then(|e| crate::task::model::error_text(&e));
                            cx.update(|cx| {
                                on_error(
                                    err.map(|e| format!("Couldn't move the assistant: {e}")),
                                    cx,
                                )
                            });
                        })
                        .detach();
                    }),
            )
            .into_any_element(),
    )
}

/// `/assistant/<profile>` (`AssistantPage`): the profile's assistant, full width, made by its host the first time
/// it's opened.
pub struct AssistantPage {
    client: Client,
    router: Option<Router>,
    store: Option<Store>,
    pub profile: String,
    /// `assistant.get` on the assistant's home, while the page shows that home.
    asked: Option<(String, Query, gpui::Task<()>)>,
    view: Option<(String, Entity<TaskView>)>,
    error: Option<String>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    _follow: gpui::Task<()>,
}

impl AssistantPage {
    pub fn new(
        client: Client,
        router: Option<Router>,
        store: Option<Store>,
        profile: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            let mut changes = board.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            client,
            router,
            store,
            profile,
            asked: None,
            view: None,
            error: None,
            on_drawn: None,
            _follow: follow,
        }
    }

    /// Calls `f` once the assistant's task view has drawn (the web build marks the page for scripts/ui-compare.mjs).
    pub fn on_drawn(&mut self, f: Option<Box<dyn FnOnce()>>) {
        if f.is_some() {
            self.on_drawn = f;
        }
    }

    pub fn set_profile(&mut self, profile: &str, cx: &mut Context<Self>) {
        if self.profile != profile {
            self.profile = profile.to_owned();
            self.error = None;
            cx.notify();
        }
    }

    /// Asks `home`'s host for its assistant (once for each home): what comes back arrives on the board as its event.
    fn ask(&mut self, home: Option<&Home>, cx: &mut Context<Self>) {
        let want = home.and_then(|h| {
            h.profile_id
                .as_ref()
                .map(|p| (h.host_id.clone(), p.clone()))
        });
        let key = want.as_ref().map(|(h, p)| format!("{h}:{p}"));
        if self.asked.as_ref().map(|(k, _, _)| k) == key.as_ref() {
            return;
        }
        self.error = None;
        self.asked = want.map(|(host, profile_id)| {
            let query = self.client.query(
                &host,
                "assistant.get",
                json!({"profile_id": profile_id, "here": true}),
                QueryOptions::default(),
            );
            let state = query.state.clone();
            let watch = cx.spawn(async move |this, cx| {
                let mut changes = state.changes();
                loop {
                    let s = state.get();
                    let err = match &s.value {
                        Some(Err(e)) => crate::task::model::error_text(e),
                        _ => None,
                    };
                    if this
                        .update(cx, |p, cx| {
                            p.error = err;
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    if changes.next().await.is_none() {
                        return;
                    }
                }
            });
            (format!("{host}:{profile_id}"), query, watch)
        });
    }
}

impl Render for AssistantPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let home = assistant_home(&board, &self.profile);
        self.ask(home.as_ref(), cx);
        let known = home.as_ref().and_then(|h| {
            h.profile_id
                .as_ref()
                .and_then(|p| find_assistant(&board, &h.host_id, p))
        });
        if let Some(task) = known {
            let id = task.id.clone();
            if self.view.as_ref().is_none_or(|(k, _)| *k != id) {
                let (client, router, store) =
                    (self.client.clone(), self.router.clone(), self.store.clone());
                let v = cx.new(|cx| {
                    TaskView::new(client, router, store, id.clone(), Mode::Page, window, cx)
                });
                self.view = Some((id, v));
            }
            if let Some(f) = self.on_drawn.take() {
                window.on_next_frame(move |_, _| f());
            }
            return div()
                .size_full()
                .children(self.view.as_ref().map(|(_, v)| v.clone()))
                .into_any_element();
        }
        self.view = None;
        let loaded = board.loaded;
        let host_name = home
            .as_ref()
            .and_then(|h| board.hosts.iter().find(|x| x.id == h.host_id))
            .map_or_else(|| "its host".to_string(), |h| h.name.clone());
        let words = if let Some(e) = &self.error {
            format!("Couldn't open {}'s assistant: {e}", self.profile)
        } else if let Some(why) = home.as_ref().and_then(|h| h.unavailable).filter(|_| loaded) {
            unavailable_note(&self.profile, &host_name, why)
        } else if home.is_none() && loaded {
            format!("{} has no assistant: its host is offline.", self.profile)
        } else {
            "Opening the assistant…".into()
        };
        if loaded
            && (self.error.is_some() || home.as_ref().is_none_or(|h| h.unavailable.is_some()))
            && let Some(f) = self.on_drawn.take()
        {
            window.on_next_frame(move |_, _| f());
        }
        let this = cx.entity().downgrade();
        let picker = host_picker(
            &self.client,
            &board,
            &self.profile,
            std::rc::Rc::new(move |e, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.error = e;
                    cx.notify();
                });
            }),
        );
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(48.))
                    .items_center()
                    .justify_end()
                    .border_b_1()
                    .border_color(theme::line())
                    .px(px(12.))
                    .children(picker)
                    .child(window_controls::bar())
                    .child(window_controls::space(window_controls::Side::Right, 12.).gap(12.)),
            )
            .child(
                div()
                    .p(px(32.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(words)),
            )
            .into_any_element()
    }
}

/// The shell's page for `/assistant/<profile>`, kept while the route stays on it (made with the page's `on_drawn`).
pub fn page(
    client: Client,
    router: Router,
    store: Store,
    profile: &str,
    on_drawn: Option<Box<dyn FnOnce()>>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<AssistantPage> {
    let name = profile.to_owned();
    let page = window.use_keyed_state("assistant-page", cx, move |_, cx| {
        AssistantPage::new(client, Some(router), Some(store), name, cx)
    });
    page.update(cx, |p, cx| {
        p.on_drawn(on_drawn);
        p.set_profile(profile, cx);
    });
    page
}

/// The route's profile, when it's an assistant's page.
pub fn route_profile(route: &Route) -> Option<&str> {
    match route {
        Route::Assistant { profile } => Some(profile),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_like_to_locale_string() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(338), "338");
        assert_eq!(thousands(8000), "8,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn unavailable_notes() {
        assert_eq!(
            unavailable_note("Work", "mini", "offline"),
            "Work's assistant runs on mini, which is offline. It's there again once the host reconnects."
        );
        assert!(
            unavailable_note("Work", "mini", "no_profile")
                .ends_with("which has no Work profile yet. Add one there in Settings → Profiles.")
        );
    }
}
