//! Generated images (HE-148, HE-153: apps/web's `components/images/`, `view/details/ImagesSection.tsx` and
//! `thread/GeneratedImage.tsx`): what a project's tasks' agents made with the `images` MCP server. The project's gallery
//! ([`gallery::GalleryPage`]), the ones attached to a task in its details ([`section`]), and one in its thread in place
//! of the call that made it ([`thread_figure`]). Each is an attachment on the project's host ([`kept::Kept`]), shown at
//! full size with its prompt by a click ([`lightbox`]).

pub mod attachments;
pub mod gallery;
pub mod kept;
pub mod lightbox;

use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, ObjectFit, ParentElement, RenderOnce,
    SharedString, Styled, Subscription, Task as GTask, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::board::{Board, HostItem};
use huntaway_client::query::{Query, QueryOptions};
use huntaway_client::route::{Route, Router};
use huntaway_protocol::contracts::ProjectImage;
use huntaway_protocol::domain::{Task, TaskKind};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::app::AppState;
use kept::{Held, Kept, picture};

/// What a host with generated images says it has (contracts' `Capability.images`).
pub const CAPABILITY: &str = "images";

/// The images button of a project's board header, which opens its gallery.
pub fn gallery_button(app: &Entity<AppState>, project_id: &str) -> IconButton {
    let (app, project_id) = (app.clone(), project_id.to_owned());
    IconButton::new("project-images", Icon::Images, 15.)
        .title("Generated images")
        .on_click(move |_, _, cx| {
            let project_id = project_id.clone();
            app.update(cx, |a, cx| a.go(&Route::Images { project_id }, cx));
        })
}

/// How a [`GeneratedImage`] takes its place.
#[derive(Clone, Copy, PartialEq)]
pub enum Fit {
    /// A thumbnail: a square as wide as there's room, the picture filling it.
    Cover,
    /// As wide as the picture is at this height.
    Natural(f32),
}

/// A generated image (GeneratedImage.tsx), named `title`: a click shows it at full size with its prompt.
#[derive(IntoElement)]
pub struct GeneratedImage {
    client: Client,
    host: SharedString,
    id: SharedString,
    name: SharedString,
    title: SharedString,
    prompt: Option<SharedString>,
    fit: Fit,
}

impl GeneratedImage {
    /// The image whose file is attachment `id`, `name`, on `host`.
    pub fn new(
        client: &Client,
        host: impl Into<SharedString>,
        (id, name): (&str, &str),
        title: impl Into<SharedString>,
        fit: Fit,
    ) -> Self {
        Self {
            client: client.clone(),
            host: host.into(),
            id: SharedString::from(id.to_owned()),
            name: SharedString::from(name.to_owned()),
            title: title.into(),
            prompt: None,
            fit,
        }
    }

    pub fn prompt(mut self, prompt: Option<String>) -> Self {
        self.prompt = prompt.map(Into::into);
        self
    }
}

/// The picture an image's element holds while it's drawn.
struct Shown {
    held: Held,
    _changes: Subscription,
}

impl RenderOnce for GeneratedImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("generated:{}:{}", self.host, self.id));
        let shown = {
            let (client, host, id, name) = (&self.client, &self.host, &self.id, &self.name);
            window.use_keyed_state(key.clone(), cx, |_, cx| {
                let kept = Kept::of(client, host, id, name, cx);
                Shown {
                    _changes: cx.observe(&kept, |_, _, cx| cx.notify()),
                    held: Held(kept),
                }
            })
        };
        let kept = shown.read(cx).held.0.clone();
        let size = kept.read(cx).size();
        let frame = match self.fit {
            Fit::Cover => div().w_full().aspect_square(),
            // `h-80 min-w-40 max-w-full`: its height is the same before the image is read, so the thread doesn't move
            // under its reader.
            Fit::Natural(h) => div()
                .h(px(h))
                .w(px(size.map_or(160., |(w, ih)| {
                    ((h - 2.) * w / ih + 2.).max(160.)
                })))
                .max_w_full(),
        }
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line());
        if kept.read(cx).gone() {
            let said = format!("{} (unavailable)", self.title);
            return frame
                .id(key)
                .border_dashed()
                .tooltip(huntaway_widgets::tooltip::text(said.clone()))
                .child(
                    icon(Icon::ImageOff, 16., theme::faint())
                        .a11y(Node::new(Role::Image).name(said.clone())),
                )
                .a11y(Node::new(Role::Generic).title(said))
                .into_any_element();
        }
        let fit = match self.fit {
            Fit::Cover => ObjectFit::Cover,
            Fit::Natural(_) => ObjectFit::Contain,
        };
        let inner = if size.is_some() {
            picture(&kept, fit, 5.)
                .size_full()
                .a11y(Node::new(Role::Img).attr("alt", self.title.clone()))
                .into_any_element()
        } else {
            spinner(13., theme::faint())
        };
        let (name, note) = (self.name.clone(), self.prompt.clone());
        frame
            .id(key)
            .bg(theme::panel())
            .hover(|s| s.border_color(theme::line_strong()))
            .cursor_pointer()
            // Not under the open picture: GPUI shows the tooltip of what's covered (a browser hides a title's on a press).
            .when(lightbox::shown().is_none(), |d| {
                d.tooltip(huntaway_widgets::tooltip::text(self.title.clone()))
            })
            .when(size.is_some(), |d| {
                d.on_click(move |_, window, cx| {
                    lightbox::open(kept.clone(), name.clone(), note.clone(), window, cx);
                })
            })
            .child(inner)
            .a11y(
                Node::new(Role::Button)
                    .name(format!("Open {}", self.title))
                    .title(self.title),
            )
            .into_any_element()
    }
}

/// An image the agent generated or edited, in the thread in place of its call (thread/GeneratedImage.tsx): none while the
/// call runs or if it failed, when its tool row shows.
pub fn thread_figure(
    client: &Client,
    host: &str,
    call: &crate::thread::model::Call,
    narrow: bool,
) -> Option<AnyElement> {
    let result = call.result.as_ref().filter(|r| !r.is_error)?;
    let file = huntaway_shared::images::generated_image(&result.content)?;
    let said = |k: &str| crate::thread::model::str_of(&call.input, k).map(str::to_owned);
    let title = said("title").unwrap_or_else(|| "Generated image".into());
    let image = GeneratedImage::new(
        client,
        host.to_owned(),
        (&file.id, &file.name),
        title.clone(),
        Fit::Natural(if narrow { 208. } else { 320. }),
    )
    .prompt(said("prompt"));
    Some(
        div()
            .flex()
            .flex_col()
            .items_start()
            .max_w_full()
            .child(image)
            .child(
                div()
                    .mt(px(4.))
                    .text_px(12.)
                    .line_height(px(18.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(title)),
            )
            .a11y(Node::new(Role::Generic).attr("data-generated-image", ""))
            .into_any_element(),
    )
}

/// A list of images read from a host (`images.list`, `images.ofTask`), which tells its view when it changes.
pub struct ImagesQuery {
    query: Query,
    _watch: GTask<()>,
}

impl ImagesQuery {
    pub fn new(
        client: &Client,
        host: &str,
        method: &str,
        payload: Value,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = client.query(host, method, payload, QueryOptions::default());
        let state = query.state.clone();
        let watch = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            query,
            _watch: watch,
        }
    }

    /// The images, or why they couldn't be read; none until the first answer.
    pub fn images(&self) -> Option<Result<Vec<ProjectImage>, String>> {
        Some(match self.query.state.get().value? {
            Ok(v) => serde_json::from_value(v).map_err(|e| e.to_string()),
            Err(e) => Err(crate::app::error_text(&e)),
        })
    }
}

/// The generated images attached to a task, in its details and its key items (`ImagesSection`); nothing without any.
pub fn section(
    client: &Client,
    router: Option<&Router>,
    task: &HostItem<Task>,
    board: &Board,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let project_id = task.project_id.clone()?;
    if task.kind != TaskKind::Task || !board.host_has(&task.host_id, CAPABILITY) {
        return None;
    }
    let host = task.host_id.to_string();
    let query = window.use_keyed_state(
        SharedString::from(format!("images-of:{host}:{}", task.id)),
        cx,
        |_, cx| {
            ImagesQuery::new(
                client,
                &host,
                "images.ofTask",
                json!({ "task_id": task.id }),
                cx,
            )
        },
    );
    let images = query.read(cx).images()?.ok().filter(|i| !i.is_empty())?;
    let router = router.cloned();
    let to_gallery = crate::task::section::title_button("Gallery")
        .id("task-gallery")
        .on_click(move |_, _, _| {
            if let Some(r) = &router {
                r.go(&Route::Images {
                    project_id: project_id.clone(),
                });
            }
        })
        .into_any_element();
    let thumb = |i: &ProjectImage| thumbnail(client, &host, i);
    // `grid grid-cols-3 gap-2`.
    let rows = images.chunks(3).map(|row| {
        div()
            .flex()
            .gap(px(8.))
            .children((0..3).map(|n| div().flex_1().min_w_0().children(row.get(n).map(thumb))))
    });
    let grid: Div = div().flex().flex_col().gap(px(8.)).children(rows);
    Some(
        crate::task::section::section(
            "Images",
            Some(to_gallery),
            Some(
                grid.a11y(Node::new(Role::Generic).attr("data-task-images", ""))
                    .into_any_element(),
            ),
        )
        .into_any_element(),
    )
}

/// One of the project's images as a square thumbnail.
fn thumbnail(client: &Client, host: &str, image: &ProjectImage) -> GeneratedImage {
    GeneratedImage::new(
        client,
        host.to_owned(),
        (&image.id, &image.name),
        image.title.clone(),
        Fit::Cover,
    )
    .prompt(Some(image.prompt.clone()))
}
