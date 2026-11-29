//! rust/web's `?page=settings&tab=<tab>` (and `host=<id>`, `project=<id>`): the settings page beside the board's
//! sidebar, to compare with the React page (tests/parity/ui-cases.json) until the shell opens it from its routes.
//!
//! The board's sidebar (board.rs) doesn't know the route yet, so it draws the profile's row as the open one; this page
//! draws, over it, the row as it is on a settings page and the Settings row as the open one. // G5.1 hook: goes with the
//! shell's sidebar.

use gpui::{
    App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled,
    Window, div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, Status, icon};

use super::{SettingsPage, View};
use crate::BoardView;

pub struct SettingsDevPage {
    pub board: Entity<BoardView>,
    pub page: Entity<SettingsPage>,
}

impl SettingsDevPage {
    pub fn new(
        client: Client,
        router: Router,
        store: Option<Store>,
        view: View,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = cx.new(|_| BoardView::new(None, None));
        crate::live::follow(client.clone(), board.clone(), |_| {}, cx);
        let page = cx.new(|cx| SettingsPage::new(client, Some(router), store, view, cx));
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        Self { board, page }
    }
}

/// A row of the sidebar (sidebar/NavItem.tsx), as `board.rs` draws it.
fn nav_row(active: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .h(px(32.))
        .w_full()
        .gap(px(10.))
        .px(px(10.))
        .rounded(px(6.))
        .text_size(px(13.))
        .line_height(px(19.5))
        .bg(if active {
            theme::raised()
        } else {
            theme::panel()
        })
        .text_color(if active { theme::fg() } else { theme::muted() })
}

impl Render for SettingsDevPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let page = self.page.read(cx);
        let board = page.client.board().get();
        let viewport = window.viewport_size();
        // The Settings row is the open one on the settings' own page, not on a host's or a project's.
        let on_settings = matches!(page.view, View::Settings { .. });
        // The sidebar's profile row, not the open one here, and its Settings row, which is.
        let profile = board.profiles.first().cloned();
        // The project row drawn as the open one: the project's whose settings these are, when it's the sidebar's first.
        let open_project = match &page.view {
            View::Project { project_id, .. } => board
                .projects
                .iter()
                .filter(|p| profile.as_ref().is_some_and(|pr| pr.id == p.profile_id))
                .take(1)
                .find(|p| &p.id == project_id)
                .cloned(),
            _ => None,
        };
        let patch = (!narrow && board.loaded).then(|| {
            let counts = |s: Status| {
                board
                    .tasks
                    .values()
                    .filter(|t| {
                        profile.as_ref().is_some_and(|p| t.profile_id == p.id)
                            && t.status.as_str() == s.id()
                    })
                    .count()
            };
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(px(240.))
                .h_full()
                .children(profile.as_ref().map(|p| {
                    div()
                        .absolute()
                        .left(px(8.))
                        .top(px(91.))
                        .w(px(224.))
                        .child(
                            nav_row(false)
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(px(18.))
                                        .rounded(px(4.))
                                        .bg(theme::alpha(theme::accent(), 0.2))
                                        .text_color(theme::accent())
                                        .text_size(px(10.))
                                        .line_height(px(15.))
                                        .font_weight(FontWeight::BOLD)
                                        .child(
                                            p.name
                                                .chars()
                                                .next()
                                                .unwrap_or('?')
                                                .to_uppercase()
                                                .to_string(),
                                        ),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(p.name.clone()))
                                .children(huntaway_widgets::status::status_bar(counts)),
                        )
                }))
                // A project's settings: its row is the open one (the board draws the profile's first project's).
                .children(open_project.as_ref().filter(|_| !on_settings).map(|p| {
                    let mine: Vec<serde_json::Value> = board
                        .tasks
                        .values()
                        .filter(|t| t.project_id.as_deref() == Some(p.id.as_str()))
                        .filter_map(|t| serde_json::to_value(&*t.item).ok())
                        .collect();
                    let ready = mine
                        .iter()
                        .filter(|t| {
                            t["status"] == "in_review"
                                && t["running"] != true
                                && (t["review"].is_null() || t["review"]["state"] == "passed")
                        })
                        .count();
                    let attention = mine
                        .iter()
                        .filter(|t| t["status"] == "needs_attention")
                        .count();
                    let badge = |n: usize, s: Status, color: gpui::Rgba| {
                        div()
                            .min_w(px(18.))
                            .h(px(18.))
                            .px(px(6.))
                            .rounded_full()
                            .bg(theme::alpha(theme::status(s), 0.2))
                            .text_color(color)
                            .text_size(px(10.5))
                            .line_height(px(18.))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .justify_center()
                            .child(n.to_string())
                    };
                    div()
                        .absolute()
                        .left(px(8.))
                        .top(px(317.))
                        .w(px(224.))
                        .child(
                            nav_row(true)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(18.))
                                        .w(px(28.))
                                        .rounded(px(4.))
                                        .bg(theme::white(0.06))
                                        .font_family(theme::MONO)
                                        .text_size(px(9.5))
                                        .line_height(px(14.25))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme::muted())
                                        .child(p.key.chars().take(3).collect::<String>()),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(p.name.clone()))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .when(ready > 0, |d| {
                                            d.child(badge(
                                                ready,
                                                Status::InReview,
                                                theme::tw::violet_300(),
                                            ))
                                        })
                                        .when(attention > 0, |d| {
                                            d.child(badge(
                                                attention,
                                                Status::NeedsAttention,
                                                theme::tw::amber_300(),
                                            ))
                                        }),
                                ),
                        )
                }))
                .child(
                    div()
                        .absolute()
                        .left(px(8.))
                        .top(viewport.height - px(40.))
                        .w(px(224.))
                        .child(
                            nav_row(on_settings)
                                .child(icon(
                                    Icon::Settings,
                                    15.,
                                    if on_settings {
                                        theme::fg()
                                    } else {
                                        theme::muted()
                                    },
                                ))
                                .child(div().flex_1().child("Settings")),
                        ),
                )
        });
        let left = if narrow { 0. } else { 240. };
        huntaway_widgets::text::page(div())
            .relative()
            .size_full()
            .bg(theme::bg())
            .child(div().absolute().inset_0().child(self.board.clone()))
            .children(patch)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .left(px(left))
                    .child(self.page.clone()),
            )
            .text_px(14.)
    }
}

/// Opens the settings page's window over `client` and `router` at `view`; `server_url` the address the page reaches
/// the server at; `on_drawn` once the board and the page have drawn.
#[allow(clippy::too_many_arguments)]
pub fn open(
    cx: &mut App,
    client: Client,
    router: Router,
    store: Option<Store>,
    view: View,
    server_url: Option<String>,
    open_dialog: Option<String>,
    on_drawn: impl FnOnce() + 'static,
) -> Entity<SettingsDevPage> {
    huntaway_editor::bind_keys(cx);
    let page = crate::open_window(cx, |_, cx| {
        SettingsDevPage::new(client, router, store, view, cx)
    });
    let left = std::rc::Rc::new(std::cell::Cell::new(2u8));
    let done = std::rc::Rc::new(std::cell::RefCell::new(Some(
        Box::new(on_drawn) as Box<dyn FnOnce()>
    )));
    let one = move || {
        left.set(left.get() - 1);
        if left.get() == 0
            && let Some(f) = done.borrow_mut().take()
        {
            f();
        }
    };
    let other = one.clone();
    page.update(cx, |p, cx| {
        p.page.update(cx, |s, _| {
            s.server_url = server_url;
            s.open_on_load = open_dialog;
            s.on_drawn(one);
        });
        p.board.update(cx, |b, _| b.on_drawn(other));
    });
    page
}
