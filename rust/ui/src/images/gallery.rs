//! A project's generated images (`/p/<project>/images`, GalleryPage.tsx): what its tasks' agents made, the newest first.
//! Each says its task, can be attached to it or taken off, and removed.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, Subscription, Window, canvas, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::route::Route;
use huntaway_protocol::contracts::ProjectImage;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::help::Help;
use huntaway_widgets::loading::Loaded;
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::{ImagesQuery, thumbnail};
use crate::app::{AppState, error_text};
use crate::learning::{crumb, dashed, header};

/// How many are shown at first, and more at a time: each is a file read from the host.
const PAGE: usize = 24;

/// Attaching an image or taking it off: on its way, or why it failed.
#[derive(Default)]
struct Attaching {
    busy: bool,
    error: Option<String>,
}

pub struct GalleryPage {
    app: Entity<AppState>,
    client: Client,
    project_id: String,
    /// The project's images, with the host they're on, once the board has the project.
    query: Option<(String, Entity<ImagesQuery>)>,
    shown: usize,
    attaching: HashMap<String, Attaching>,
    removing: Option<Entity<ConfirmModal>>,
    /// The grid's width as it was last laid out.
    width: Option<Pixels>,
    on_drawn: Option<Box<dyn FnOnce()>>,
    _subscriptions: Vec<Subscription>,
}

/// How many columns of the grid fit in `width`, and how wide each is, `gap` apart: two in the narrow layout, else as many
/// as are 210px or more (`repeat(auto-fill, minmax(210px, 1fr))`).
fn columns(width: f32, gap: f32, narrow: bool) -> (usize, f32) {
    let n = if narrow {
        2
    } else {
        (((width + gap) / (210. + gap)).floor() as usize).max(1)
    };
    (n, (width - gap * (n as f32 - 1.)) / n as f32)
}

impl GalleryPage {
    pub fn new(
        app: Entity<AppState>,
        client: Client,
        project_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let follow = cx.observe(&app, |this, _, cx| {
            this.read(cx);
            cx.notify();
        });
        let mut page = Self {
            app,
            client,
            project_id,
            query: None,
            shown: PAGE,
            attaching: HashMap::new(),
            removing: None,
            width: None,
            on_drawn: None,
            _subscriptions: vec![follow],
        };
        page.read(cx);
        page
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// Reads the project's images from its host, once it's known.
    fn read(&mut self, cx: &mut Context<Self>) {
        let host = self
            .app
            .read(cx)
            .board
            .projects
            .iter()
            .find(|p| p.id == self.project_id)
            .map(|p| p.host_id.to_string());
        if host.as_ref() == self.query.as_ref().map(|(h, _)| h) {
            return;
        }
        self.query = host.map(|host| {
            let query = cx.new(|cx| {
                let payload = json!({ "project_id": self.project_id });
                ImagesQuery::new(&self.client, &host, "images.list", payload, cx)
            });
            self._subscriptions
                .push(cx.observe(&query, |_, _, cx| cx.notify()));
            (host, query)
        });
    }

    fn attach(&mut self, host: &str, id: &str, attached: bool, cx: &mut Context<Self>) {
        let at = self.attaching.entry(id.to_owned()).or_default();
        if at.busy {
            return;
        }
        *at = Attaching {
            busy: true,
            error: None,
        };
        let payload = json!({ "id": id, "attached": attached });
        let (call, id) = (
            self.client.mutate(host, "images.attach", payload),
            id.to_owned(),
        );
        cx.spawn(async move |this, cx| {
            let error = call.await.err().map(|e| error_text(&e));
            let _ = this.update(cx, |p, cx| {
                p.attaching.insert(id, Attaching { busy: false, error });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ask_remove(&mut self, host: &str, image: &ProjectImage, cx: &mut Context<Self>) {
        let (client, host, id) = (self.client.clone(), host.to_owned(), image.id.clone());
        let this = cx.entity().downgrade();
        self.removing = Some(cx.new(|_| {
            ConfirmModal::new(
                format!("Remove “{}”?", image.title),
                vec![
                    "It goes from the gallery and from its task. The thread that generated it still shows it."
                        .into(),
                ],
                "Remove",
                move |_, cx| {
                    let call = client.mutate(&host, "images.remove", json!({ "id": id }));
                    cx.spawn(async move |_| call.await.map(|_| ()).map_err(|e| error_text(&e)))
                },
                move |_, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.removing = None;
                        cx.notify();
                    });
                },
            )
            .danger()
        }));
        cx.notify();
    }

    fn card(&self, host: &str, image: &ProjectImage, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let task = image.task_id.as_ref().and_then(|t| app.board.tasks.get(t));
        let whose = task.map_or("its task", |t| t.key.as_str());
        let says = if image.attached {
            format!("Take it off {whose}")
        } else {
            format!("Attach it to {whose}")
        };
        let by: AnyElement = match task {
            Some(t) => {
                let (app, id) = (self.app.clone(), t.id.clone());
                div()
                    .id(SharedString::from(format!("image-task-{}", image.id)))
                    .mono()
                    .hover(|s| s.text_color(theme::fg()).underline())
                    .cursor_pointer()
                    .tooltip(huntaway_widgets::tooltip::text(t.title.clone()))
                    .on_click(move |_, _, cx| {
                        app.read(cx).router.open_task_modal(&id);
                        app.update(cx, |_, cx| cx.notify());
                    })
                    .child(t.key.clone())
                    .a11y(huntaway_a11y::button(t.key.clone()).title(t.title.clone()))
                    .into_any_element()
            }
            None => huntaway_a11y::text(if image.task_id.is_none() {
                "Deleted task"
            } else {
                "Task"
            })
            .into_any_element(),
        };
        let ago = crate::model::time_ago(&image.created_at, app.now());
        let at = crate::automations::text::locale_string(&image.created_at);
        let attaching = self.attaching.get(&image.id);
        let (attach, remove) = ((host.to_owned(), image.clone()), image.clone());
        let on = host.to_owned();
        div()
            .min_w_0()
            .child(thumbnail(&self.client, host, image))
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .id(SharedString::from(format!("image-title-{}", image.id)))
                                    .truncate()
                                    .text_px(13.)
                                    .line_height(px(19.5))
                                    // GPUI's whole pixels: 37 with the line under it, as Chromium's 36.75 comes to.
                                    .h(px(20.))
                                    .tooltip(huntaway_widgets::tooltip::text(image.prompt.clone()))
                                    .child(image.title.clone())
                                    .a11y(
                                        Node::new(Role::Generic)
                                            .text(image.title.clone())
                                            .title(image.prompt.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_px(11.5)
                                    .line_height(px(17.25))
                                    .text_color(theme::faint())
                                    .child(by)
                                    .child(huntaway_a11y::text("·"))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "image-at-{}",
                                                image.id
                                            )))
                                            .tooltip(huntaway_widgets::tooltip::text(at.clone()))
                                            .child(ago.clone())
                                            .a11y(huntaway_a11y::text_node(ago).title(at)),
                                    ),
                            ),
                    )
                    .when(image.task_id.is_some(), |d| {
                        d.child(
                            IconButton::new(
                                SharedString::from(format!("image-attach-{}", image.id)),
                                Icon::Paperclip,
                                13.,
                            )
                            .title(says)
                            .pressed(image.attached)
                            .tint(image.attached.then(theme::accent))
                            .disabled(attaching.is_some_and(|a| a.busy))
                            .on_click(cx.listener(
                                move |p, _, _, cx| {
                                    let (host, image) = &attach;
                                    p.attach(host, &image.id, !image.attached, cx);
                                },
                            )),
                        )
                    })
                    .child(
                        IconButton::new(
                            SharedString::from(format!("image-remove-{}", image.id)),
                            Icon::Trash2,
                            13.,
                        )
                        .title("Remove")
                        .label(format!("Remove {}", image.title))
                        .on_click(cx.listener(move |p, _, _, cx| p.ask_remove(&on, &remove, cx))),
                    ),
            )
            .children(attaching.and_then(|a| a.error.clone()).map(|e| {
                div()
                    .text_px(11.5)
                    .line_height(px(17.25))
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e))
            }))
            .a11y(Node::new(Role::ListItem).key(SharedString::from(image.id.clone())))
            .into_any_element()
    }

    /// The cards in their columns, and a button for more.
    fn images(
        &mut self,
        host: &str,
        images: Vec<ProjectImage>,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if images.is_empty() {
            return dashed([huntaway_a11y::text(
                "No images yet. Ask a task's agent to generate one, and it shows up here.",
            )
            .into_any_element()])
            .into_any_element();
        }
        // Before it's first laid out: the window's less the sidebar and the padding.
        let width = self.width.map_or_else(
            || {
                let vw = f32::from(window.viewport_size().width);
                (if narrow { vw - 24. } else { vw - 240. - 48. }).clamp(1., 1104.)
            },
            f32::from,
        );
        let gap = if narrow { 12. } else { 16. };
        let (n, w) = columns(width, gap, narrow);
        let shown = self.shown.min(images.len());
        let mut grid = div().relative().w_full().flex().flex_col().gap(px(gap));
        for row in images[..shown].chunks(n) {
            let cards: Vec<AnyElement> = row.iter().map(|i| self.card(host, i, cx)).collect();
            grid = grid.child(
                div().flex().gap(px(gap)).children(
                    cards
                        .into_iter()
                        .map(|c| div().flex_none().w(px(w)).child(c)),
                ),
            );
        }
        let this = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, _, cx| {
                let _ = this.update(cx, |p, cx| {
                    if p.width != Some(bounds.size.width) {
                        p.width = Some(bounds.size.width);
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .child(
                grid.child(measure)
                    .a11y(Node::new(Role::List).name("Images")),
            )
            .when(images.len() > shown, |d| {
                d.child(
                    div().mt(px(20.)).flex().justify_center().child(
                        Button::new("more-images")
                            .small()
                            .label(format!("Show more ({})", images.len() - shown))
                            .on_click(cx.listener(|p, _, _, cx| {
                                p.shown += PAGE;
                                cx.notify();
                            })),
                    ),
                )
            })
            .into_any_element()
    }
}

/// The page's "Images" with its help.
fn title() -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_px(14.)
                .line_height(px(21.))
                .semibold()
                .child(icon(Icon::Images, 15., theme::accent()))
                .child("Images")
                .a11y(Node::new(Role::Heading(1)).text("Images")),
        )
        .child(Help::new("images-help", "Images").child(huntaway_a11y::text("Images this project's tasks generated. Any task's agent (Claude Code, Codex or an ACP agent) can make them, with the Antigravity account on the project's host: ask for one in the task. An image is attached to the task that made it, which shows it too; the paperclip takes it off or puts it back.")))
        .into_any_element()
}

impl Render for GalleryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let project = self
            .app
            .read(cx)
            .board
            .projects
            .iter()
            .find(|p| p.id == self.project_id)
            .cloned();
        let name = project
            .as_ref()
            .map_or_else(|| "Project".to_owned(), |p| p.name.clone());
        let to = Route::Board {
            project_id: self.project_id.clone(),
        };
        let crumb = crumb("gallery-crumb", name, &self.app, to);
        let read = self
            .query
            .as_ref()
            .map(|(host, q)| (host.clone(), q.read(cx).images()));
        let drawn = !matches!(read, Some((_, None)));
        let body = match read {
            None => div()
                .text_color(theme::muted())
                .child(huntaway_a11y::text("Project not found."))
                .into_any_element(),
            Some((host, images)) => match images {
                None => Loaded::Waiting,
                Some(Err(e)) => Loaded::Failed(e),
                Some(Ok(images)) => Loaded::Done(images),
            }
            .render(|images| self.images(&host, images, narrow, window, cx)),
        };
        if drawn && let Some(f) = self.on_drawn.take() {
            window.on_next_frame(move |_, _: &mut App| f());
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(header(&self.app, narrow, crumb, title(), None))
            .child(
                crate::task::section::scroll_column(
                    "gallery-page",
                    window,
                    cx,
                    div()
                        .w_full()
                        .max_w(px(1152.))
                        .mx_auto()
                        .p(px(if narrow { 12. } else { 24. }))
                        .child(body),
                )
                .flex_1()
                .min_h_0(),
            )
            .children(self.removing.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn as_many_columns_as_are_210px_or_more() {
        assert_eq!(columns(1104., 16., false), (4, 264.));
        assert_eq!(columns(1114., 16., false), (5, 210.));
        assert_eq!(columns(200., 16., false), (1, 200.));
        assert_eq!(columns(366., 12., true), (2, 177.));
    }
}
