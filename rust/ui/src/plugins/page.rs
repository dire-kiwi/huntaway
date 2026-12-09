//! A plugin's own page, `/<plugin id>/<path>` (PluginPage.tsx): its frame fills the board's main area under a header
//! with the plugin's name (or the page's title), and, opened from another of the board's pages, a link back to it
//! (HE-86). A first segment that names no plugin of the host's goes home once the list is read; a page that redirects
//! goes to the plugin's other path in place. HE-60: a path that starts with a profile's id is that profile's host's
//! page. HE-63: the page is given the address's query, less the board's own parameters.

use std::collections::HashMap;

use futures::StreamExt;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use huntaway_client::board::Board;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_client::route::{self, Route};
use huntaway_widgets::text::TextStyles as _;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use super::{FrameContext, PluginFrames, plugin_host};
use crate::app::AppState;

/// A read held while the page asks for it.
struct Held {
    query: Query,
    frame: u64,
    _follow: Task<()>,
}

pub struct PluginPage {
    app: Entity<AppState>,
    frames: PluginFrames,
    queries: HashMap<String, Held>,
    frame: u64,
    on_drawn: Option<Box<dyn FnOnce()>>,
}

impl PluginPage {
    /// Over the app's client (the shell makes one only once there is one).
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let (client, router) = {
            let a = app.read(cx);
            (a.client.clone().expect("a client"), a.router.clone())
        };
        let frames =
            PluginFrames::new(client, Some(router), |p: &mut PluginPage| &mut p.frames, cx);
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            frames,
            queries: HashMap::new(),
            frame: 0,
            on_drawn: None,
        }
    }

    /// Calls `f` once the page has drawn what the plugin rendered (for screenshots).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    fn query(
        &mut self,
        host: &str,
        method: &str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> QueryState {
        let key = format!("{host}\u{0}{method}\u{0}{payload}");
        let frame = self.frame;
        let client = self.app.read(cx).client.clone().expect("a client");
        let held = self.queries.entry(key).or_insert_with(|| {
            let query = client.query(host, method, payload, QueryOptions::default());
            let mut changes = query.state.changes();
            let follow = cx.spawn(async move |this, cx| {
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            Held {
                query,
                frame,
                _follow: follow,
            }
        });
        held.frame = frame;
        held.query.state.get()
    }
}

/// What the board's page at `to` is, for the back link (`backLabel`): its task, project, profile…
fn back_label(b: &Board, to: &str) -> Option<String> {
    let (path, search) = to.split_once('?').unwrap_or((to, ""));
    let q = format!("?{search}");
    if let Some(task) = route::parse_modal(&q).or_else(|| route::parse_panel(&q).map(|p| p.task_id))
    {
        return b.tasks.get(&task).map(|t| t.key.clone());
    }
    match route::parse(path) {
        Route::Task { task_id } => b.tasks.get(&task_id).map(|t| t.key.clone()),
        Route::Board { project_id }
        | Route::ProjectSettings { project_id, .. }
        | Route::Images { project_id }
        | Route::Learn { project_id, .. } => b
            .projects
            .iter()
            .find(|p| p.id == project_id)
            .map(|p| p.name.clone()),
        Route::Group { group, .. } => Some(group),
        Route::Profile { profile }
        | Route::Assistant { profile }
        | Route::ProfileLearn { profile, .. } => Some(profile),
        Route::Settings { .. } => Some("Settings".into()),
        Route::Analytics { .. } => Some("Analytics".into()),
        Route::Guide { .. } => Some("Guide".into()),
        Route::Host { host_id } => b
            .hosts
            .iter()
            .find(|h| h.id == host_id)
            .map(|h| h.name.clone()),
        Route::Home => Some("Home".into()),
        _ => None,
    }
}

impl Render for PluginPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frame += 1;
        let app = self.app.read(cx);
        let board = app.board.clone();
        let router = app.router.clone();
        let (plugin, path) = match router.route() {
            Route::Plugin { plugin, path } => (plugin, path),
            _ => (String::new(), String::new()),
        };
        let search = router.plugin_query();
        let from = router.location.with(|l| l.from.clone());
        let host = plugin_host(&board, &path);
        // Only this address's frame stays in the page: React keys its page by the plugin and its frame by the address,
        // so the page left (a document left for its editor) goes rather than staying, hidden, as the first frame in it.
        let frame_id = host
            .as_ref()
            .map(|h| format!("{h}/{plugin}/{path}?{search}"));
        self.frames.keep_only(frame_id.as_deref());
        let list = host
            .as_deref()
            .map(|h| self.query(h, "plugins.list", Value::Null, cx));
        // The host's plugins, or None until they've been read (a host that couldn't say has none).
        let plugins: Option<Vec<Value>> = list.and_then(|s| match s.value {
            Some(Ok(Value::Array(a))) => Some(a),
            Some(_) => Some(vec![]),
            None => None,
        });
        let info = plugins.as_ref().and_then(|all| {
            all.iter()
                .find(|p| p["id"].as_str() == Some(plugin.as_str()))
                .cloned()
        });
        if plugins.is_some() && info.is_none() {
            router.navigate("/", true);
        }
        let mut body: Option<AnyElement> = None;
        let mut title: Option<String> = None;
        let mut drawn = false;
        if let (Some(info), Some(host)) = (&info, &host) {
            let name = info["name"].as_str().unwrap_or(&plugin).to_owned();
            if let Some(error) = info["error"].as_str() {
                drawn = true;
                body = Some(
                    div()
                        .p(px(20.))
                        .text_px(13.)
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(format!(
                            "{name} isn't running: {error}"
                        )))
                        .into_any_element(),
                );
            } else if !super::available(cx) {
                drawn = true;
                body = Some(super::no_frames(13.));
            } else {
                let query: serde_json::Map<String, Value> = route::search_params(&search)
                    .into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect();
                let payload = json!({
                    "plugin": plugin,
                    "slot": "page",
                    "path": path,
                    "query": query,
                    "task_id": Value::Null,
                });
                let page = self.query(host, "plugins.page", payload, cx);
                body = Some(match page.value {
                    None => huntaway_widgets::loading::spinner(13., theme::fg()),
                    Some(Err(e)) => {
                        drawn = true;
                        huntaway_widgets::modal::error_box(
                            crate::task::model::error_text(&e).unwrap_or_default(),
                        )
                        .into_any_element()
                    }
                    Some(Ok(p)) if p["type"] == "redirect" => {
                        let to = p["path"].as_str().unwrap_or("").trim_start_matches('/');
                        router.navigate(&format!("/{plugin}/{to}"), true);
                        div().into_any_element()
                    }
                    Some(Ok(p)) if p["empty"] == true => {
                        drawn = true;
                        div().into_any_element()
                    }
                    Some(Ok(p)) => {
                        drawn = true;
                        title = p["title"].as_str().map(str::to_owned);
                        let context = FrameContext {
                            host: host.clone(),
                            plugin: plugin.clone(),
                            slot: "page",
                            path: path.clone(),
                            task_id: None,
                        };
                        let html = p["html"].as_str().unwrap_or("");
                        let frame_title = title.clone().unwrap_or_else(|| plugin.clone());
                        // A new frame for each page address, as React keys its frame by it.
                        let id = frame_id.clone().unwrap_or_default();
                        self.frames.frame(id, context, html, &frame_title, true, cx)
                    }
                });
            }
            title = title.or(Some(name));
        }
        // The reads no part asked for in this frame are let go (a plugin's page isn't kept: it's read again).
        let frame = self.frame;
        self.queries.retain(|_, h| h.frame == frame);
        if drawn && let Some(f) = self.on_drawn.take() {
            window.on_next_frame(move |_, _| f());
        }
        let Some(title) = title else {
            return div().size_full().into_any_element();
        };
        let back = from.map(|to| {
            let label = back_label(&board, &to);
            let text = label
                .as_ref()
                .map_or_else(|| "Back".to_owned(), |l| format!("Back to {l}"));
            let r = router.clone();
            div()
                .id("plugin-back")
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .text_px(13.)
                .text_color(theme::muted())
                .cursor_pointer()
                .hover(|s| s.text_color(theme::fg()))
                .child(icon(Icon::ChevronLeft, 14., theme::muted()))
                .child(
                    div()
                        .max_w(px(192.))
                        .truncate()
                        .child(huntaway_a11y::text(text)),
                )
                .on_click(move |_, _, _| r.navigate(&to, false))
                .child(window_controls::no_drag())
        });
        let header = crate::settings::header(
            window,
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .min_w_0()
                .children(back)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_px(14.)
                        .semibold()
                        .child(huntaway_a11y::text(SharedString::from(title))),
                ),
        )
        .children(window_controls::bar_end(20.));
        let page = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(theme::bg())
            .child(header)
            .child(div().min_h_0().flex_1().when_some(body, |d, b| d.child(b)));
        self.frames.wrap(page).into_any_element()
    }
}
