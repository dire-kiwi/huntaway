//! The desktop view beside a task (Desktop.tsx, HA-273): the host's desktop as the task's agent sees it, the window it
//! last read or acted on (or the whole desktop before it has), live while the driver runs (`desktop.frame` every
//! 700 ms), and what it did there (`desktop.ops` every 3 seconds), newest first. Its button shows on a host whose
//! agents may use its desktop (`desktop.status`: on, with a driver).

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use futures::StreamExt;
use gpui::{
    AnyElement, Context, Image, ImageFormat, IntoElement, ObjectFit, ParentElement, Render, Styled,
    Task, Window, div, img, prelude::*, px, relative,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_protocol::contracts::{DesktopFrame, DesktopFrameResult, DesktopOp, DesktopOpStatus};
use huntaway_widgets::controls::IconButton;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::task::model;

const FRAME_EVERY: Duration = Duration::from_millis(700);
const OPS_EVERY: Duration = Duration::from_secs(3);

/// Whether `desktop.status`'s answer lets the host's agents use its desktop: the task view's button shows only then.
pub fn desktop_on(status: &QueryState) -> bool {
    let Some(Ok(v)) = &status.value else {
        return false;
    };
    v.get("enabled").and_then(Value::as_bool) == Some(true)
        && v.get("installed").is_some_and(|i| !i.is_null())
}

/// `desktop.status` of `host`, kept while the task view is open.
pub fn status_query(client: &Client, host: &str) -> Query {
    client.query(host, "desktop.status", Value::Null, QueryOptions::default())
}

pub struct DesktopPane {
    frame_query: Query,
    ops_query: Query,
    /// The last frame read, and its image: it stays up, dimmed, while a read has none.
    frame: Option<(DesktopFrame, Arc<Image>)>,
    on_close: crate::browser::OnClose,
    _watch: Task<()>,
}

impl DesktopPane {
    pub fn new(
        client: &Client,
        host: &str,
        task_id: &str,
        on_close: crate::browser::OnClose,
        cx: &mut Context<Self>,
    ) -> Self {
        let frame_query = client.query(
            host,
            "desktop.frame",
            json!({ "task_id": task_id }),
            QueryOptions {
                refresh: Some(FRAME_EVERY),
                focus: false,
            },
        );
        let ops_query = client.query(
            host,
            "desktop.ops",
            json!({ "task_id": task_id }),
            QueryOptions {
                refresh: Some(OPS_EVERY),
                focus: false,
            },
        );
        let changes =
            futures::stream::select(frame_query.state.changes(), ops_query.state.changes());
        let watch = cx.spawn(async move |this, cx| {
            let mut changes = changes;
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Self {
            frame_query,
            ops_query,
            frame: None,
            on_close,
            _watch: watch,
        }
    }

    /// The frame read now, and why there is none (or the read failed).
    fn read(&mut self) -> (Option<DesktopFrame>, Option<String>) {
        match self.frame_query.state.get().value {
            Some(Ok(v)) => {
                let r: Option<DesktopFrameResult> = serde_json::from_value(v).ok();
                match r {
                    Some(r) => {
                        let reason = if r.frame.is_some() { None } else { r.reason };
                        (r.frame, reason)
                    }
                    None => (None, None),
                }
            }
            Some(Err(e)) => (None, model::error_text(&e)),
            None => (None, None),
        }
    }
}

fn image_of(f: &DesktopFrame) -> Option<Arc<Image>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&f.data)
        .ok()?;
    let format = match f.mime.as_str() {
        "image/png" => ImageFormat::Png,
        "image/webp" => ImageFormat::Webp,
        "image/gif" => ImageFormat::Gif,
        _ => ImageFormat::Jpeg,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn status_color(s: DesktopOpStatus) -> gpui::Rgba {
    match s {
        DesktopOpStatus::Running => tw::amber_400(),
        DesktopOpStatus::Ok => tw::emerald_400(),
        DesktopOpStatus::Failed => tw::red_400(),
        DesktopOpStatus::Interrupted => tw::zinc_400(),
    }
}

fn status_name(s: DesktopOpStatus) -> &'static str {
    match s {
        DesktopOpStatus::Running => "running",
        DesktopOpStatus::Ok => "ok",
        DesktopOpStatus::Failed => "failed",
        DesktopOpStatus::Interrupted => "interrupted",
    }
}

/// `flex-[n]`: grows by `n` from nothing.
fn flex_n<E: Styled>(mut el: E, n: f32) -> E {
    let s = el.style();
    s.flex_grow = Some(n);
    s.flex_shrink = Some(1.);
    s.flex_basis = Some(relative(0.).into());
    el
}

impl Render for DesktopPane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (now, reason) = self.read();
        if let Some(f) = now
            && self.frame.as_ref().is_none_or(|(old, _)| *old != f)
            && let Some(image) = image_of(&f)
        {
            self.frame = Some((f, image));
        }
        let shown = self.frame.clone();
        let ops: Vec<DesktopOp> = match self.ops_query.state.get().value {
            Some(Ok(v)) => v
                .get("ops")
                .cloned()
                .and_then(|o| serde_json::from_value(o).ok())
                .unwrap_or_default(),
            _ => vec![],
        };
        let what = shown.as_ref().map_or(String::new(), |(f, _)| match f.pid {
            None => "the whole desktop".into(),
            Some(pid) => format!(
                "window {} of pid {pid}",
                f.window_id.map_or("?".into(), |w| w.to_string())
            ),
        });
        let close = self.on_close.clone();
        let header = div()
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .px(px(12.))
            .text_px(12.5)
            .line_height(px(18.75))
            .child(icon(Icon::Monitor, 13., theme::muted()))
            .child(
                div()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(huntaway_a11y::text("Desktop")),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(what)),
            )
            .child(
                IconButton::new("desktop-close", Icon::X, 13.)
                    .title("Close the desktop view")
                    .on_click(move |_, w, cx| close(w, cx)),
            );
        let picture: AnyElement = match &shown {
            Some((_, image)) => div()
                .size_full()
                .when(reason.is_some(), |d| d.opacity(0.4))
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .a11y(Node::new(Role::Img).name("What the agent sees")),
                )
                .into_any_element(),
            None => div()
                .px(px(24.))
                .text_center()
                .text_px(12.5)
                .text_color(theme::muted())
                .child(
                    reason
                        .clone()
                        .unwrap_or_else(|| "Waiting for the desktop…".into()),
                )
                .into_any_element(),
        };
        let stage = flex_n(
            div()
                .relative()
                .flex()
                .min_h_0()
                .items_center()
                .justify_center()
                .bg(theme::black(0.4))
                .p(px(8.)),
            3.,
        )
        .child(picture)
        .when(shown.is_some() && reason.is_some(), |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(12.))
                    .rounded(px(4.))
                    .bg(theme::black(0.7))
                    .px(px(8.))
                    .py(px(4.))
                    .text_center()
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(reason.clone().unwrap_or_default()),
            )
        });
        let now_ms = huntaway_widgets::time::now_ms();
        let list = if ops.is_empty() {
            div()
                .px(px(12.))
                .pb(px(12.))
                .text_px(12.5)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(
                    "Nothing yet: its reads aren't listed, only what it does.",
                ))
                .into_any_element()
        } else {
            div()
                .pb(px(8.))
                .children(ops.iter().map(|o| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(4.))
                        .text_px(12.5)
                        .line_height(px(18.75))
                        .child(
                            div()
                                .mt(px(6.))
                                .size(px(6.))
                                .flex_none()
                                .rounded_full()
                                .bg(status_color(o.status)),
                        )
                        .child(
                            div().min_w_0().flex_1().child(
                                div()
                                    .text_color(theme::fg())
                                    .child(huntaway_a11y::text(o.summary.clone()))
                                    .when(o.status != DesktopOpStatus::Ok, |d| {
                                        d.child(div().text_color(theme::muted()).child(
                                            huntaway_a11y::text(format!(
                                                " · {}",
                                                status_name(o.status)
                                            )),
                                        ))
                                    }),
                            ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_px(11.5)
                                .text_color(theme::faint())
                                .child(crate::model::time_ago(&o.created_at, now_ms)),
                        )
                }))
                .into_any_element()
        };
        let log = flex_n(
            div()
                .id("desktop-ops")
                .min_h_0()
                .overflow_y_scroll()
                .border_t_1()
                .border_color(theme::line()),
            2.,
        )
        .child(
            div()
                .px(px(12.))
                .pt(px(8.))
                .pb(px(4.))
                .text_px(11.5)
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::faint())
                .child("WHAT IT DID".a11y(huntaway_a11y::text_node("What it did"))),
        )
        .child(list);
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.4))
            .child(header)
            .child(stage)
            .child(log)
    }
}
