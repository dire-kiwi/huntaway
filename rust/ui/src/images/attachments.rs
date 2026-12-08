//! The files a text lists as attached to it (task/Attachments.tsx' `AttachmentList`), as a task's description, a
//! message in the thread and one on its way there show them, and the message being written: a picture's thumbnail, which opens it at full size, another file's chip, which downloads it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use base64::Engine as _;
use gpui::{
    App, Context, Entity, IntoElement, ObjectFit, ParentElement, RenderOnce, SharedString, Styled,
    Subscription, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::storage::AttachmentRef;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::{theme, tooltip};
use serde_json::json;

use super::kept::{Held, Kept, picture};
use super::lightbox;
use crate::composer::model::is_image;
use crate::composer::parts::chip;

/// The files attached to a text on `host`, in rows (`AttachmentList`).
pub fn list(client: &Client, host: &str, files: &[AttachmentRef]) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .children(files.iter().map(|f| thumb(client, host, f)))
}

/// One file of `host`'s attachments.
pub fn thumb(client: &Client, host: &str, file: &AttachmentRef) -> impl IntoElement + use<> {
    Thumb {
        client: client.clone(),
        host: host.to_owned().into(),
        file: file.clone(),
    }
}

/// How many files nothing shows any more are kept: a message scrolled away and back doesn't read its files again.
const LINGERING: usize = 8;

thread_local! {
    /// The last files shown, by host and attachment.
    static FILES: RefCell<VecDeque<(SharedString, Entity<Bytes>)>> = const { RefCell::new(VecDeque::new()) };
}

/// A file of [`list`] (`Thumb`).
#[derive(IntoElement)]
struct Thumb {
    client: Client,
    host: SharedString,
    file: AttachmentRef,
}

/// The picture a thumbnail holds while it's drawn.
struct Shown {
    held: Held,
    _changes: Subscription,
}

/// The file a chip holds while it's drawn.
struct ShownFile {
    bytes: Entity<Bytes>,
    _changes: Subscription,
}

/// A file that isn't a picture: none while it's read, why not if it couldn't be.
struct Bytes(Option<Result<Arc<Vec<u8>>, ()>>);

impl Bytes {
    /// The file this page has (under `key`), else read now. One that couldn't be read is asked for again.
    fn of(
        key: &SharedString,
        client: &Client,
        host: &str,
        file: &AttachmentRef,
        cx: &mut App,
    ) -> Entity<Self> {
        let had = FILES.with(|f| f.borrow().iter().find(|(k, _)| k == key).cloned());
        if let Some((_, b)) = had.filter(|(_, b)| !matches!(b.read(cx).0, Some(Err(())))) {
            return b;
        }
        let read = cx.new(|cx| Self::new(client, host, file, cx));
        FILES.with(|f| {
            let mut f = f.borrow_mut();
            f.retain(|(k, _)| k != key);
            f.push_back((key.clone(), read.clone()));
            if f.len() > LINGERING {
                f.pop_front();
            }
        });
        read
    }

    fn new(client: &Client, host: &str, file: &AttachmentRef, cx: &mut Context<Self>) -> Self {
        let payload = json!({ "id": file.id, "name": file.name });
        let call = client.call(host, "attachments.get", payload);
        cx.spawn(async move |this, cx| {
            let bytes = call.await.ok().and_then(|a| {
                let data = a["data"].as_str()?;
                base64::engine::general_purpose::STANDARD.decode(data).ok()
            });
            let _ = this.update(cx, |b, cx| {
                b.0 = Some(bytes.map(Arc::new).ok_or(()));
                cx.notify();
            });
        })
        .detach();
        Self(None)
    }
}

impl RenderOnce for Thumb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = SharedString::from(format!("attached:{}:{}", self.host, self.file.id));
        let name = SharedString::from(self.file.name.clone());
        let unavailable = || {
            let said = format!("{name} (unavailable)");
            chip(&said, false)
                .id(key.clone())
                .tooltip(tooltip::text(said.clone()))
                .a11y(Node::new(Role::Generic).title(said))
                .into_any_element()
        };
        if !is_image(&name) {
            let (client, host, file) = (&self.client, &self.host, &self.file);
            let shown = window.use_keyed_state(key.clone(), cx, |_, cx| {
                let bytes = Bytes::of(&key, client, host, file, cx);
                ShownFile {
                    _changes: cx.observe(&bytes, |_, _, cx| cx.notify()),
                    bytes,
                }
            });
            let read = shown.read(cx).bytes.clone();
            return match read.read(cx).0.clone() {
                Some(Err(())) => unavailable(),
                None => chip(&name, false)
                    .id(key)
                    .tooltip(tooltip::text(name.clone()))
                    .a11y(Node::new(Role::Generic).title(name))
                    .into_any_element(),
                Some(Ok(bytes)) => {
                    let title = format!("Download {name}");
                    chip(&name, false)
                        .id(key)
                        .hover(|s| s.border_color(theme::line_strong()).text_color(theme::fg()))
                        .cursor_pointer()
                        .tooltip(tooltip::text(title.clone()))
                        .on_click(move |_, _, cx| {
                            let mime = "application/octet-stream";
                            if !crate::frames::download_bytes(cx, &name, mime, &bytes) {
                                log::warn!("{name} wasn't saved: there's nowhere to");
                            }
                        })
                        .a11y(
                            Node::new(Role::Link)
                                .title(title)
                                .attr("download", self.file.name.clone()),
                        )
                        .into_any_element()
                }
            };
        }
        let shown = {
            let (client, host, file) = (&self.client, &self.host, &self.file);
            window.use_keyed_state(key.clone(), cx, |_, cx| {
                let kept = Kept::of(client, host, &file.id, &file.name, cx);
                Shown {
                    _changes: cx.observe(&kept, |_, _, cx| cx.notify()),
                    held: Held(kept),
                }
            })
        };
        let kept = shown.read(cx).held.0.clone();
        if kept.read(cx).gone() {
            return unavailable();
        }
        let read = kept.read(cx).size().is_some();
        let inner = if read {
            picture(&kept, ObjectFit::Cover, 5.)
                .size_full()
                .a11y(Node::new(Role::Img).attr("alt", name.clone()))
                .into_any_element()
        } else {
            spinner(13., theme::faint())
        };
        div()
            .id(key)
            .flex()
            .items_center()
            .justify_center()
            .size(px(64.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .hover(|s| s.border_color(theme::line_strong()))
            .cursor_pointer()
            .when(lightbox::shown().is_none(), |d| {
                d.tooltip(tooltip::text(name.clone()))
            })
            .when(read, |d| {
                let name = name.clone();
                d.on_click(move |_, window, cx| {
                    lightbox::open(kept.clone(), name.clone(), None, window, cx);
                })
            })
            .child(inner)
            .a11y(Node::new(Role::Button).name(name.clone()).title(name))
            .into_any_element()
    }
}
