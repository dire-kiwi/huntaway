//! A Space's desktop (HostSpaces.tsx' `SpaceViewer`): spacesd's viewer through the host's relay, in a frame when the
//! host is the page's own server (and the platform has frames: the web build), else a note to open it in its own
//! window; New window (the relay's address) and Direct (straight from the container, for a Space made with a direct
//! link) as links in the title.

use std::rc::Rc;

use gpui::{
    App, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_client::Client;
use huntaway_protocol::contracts::{Space, SpaceView};
use huntaway_protocol::host::Host;
use huntaway_widgets::modal::Modal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};

use super::Close;
use crate::frames::{self, FrameDoc, FrameScope};

/// What the viewer's frame may do: not same-origin, so the viewer (Cua's code, served through this host) can't reach
/// the board's storage or token.
const SANDBOX: &str = "allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock";
const ALLOW: &str = "clipboard-read; clipboard-write; fullscreen; keyboard-map; microphone";

/// The origin of the page's own server, from the client's RPC address (`ws://host:port/api/rpc`).
pub fn origin_of(server_url: &str) -> String {
    let (scheme, rest) = match server_url.split_once("://") {
        Some(("wss", r)) => ("https", r),
        Some(("ws", r)) => ("http", r),
        Some((s, r)) => (s, r),
        None => ("http", server_url),
    };
    format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest))
}

/// Where the board reaches the host (`hostAddress`): this page's own server, a linked host's URL, else its machine's
/// name. `(origin, hostname)`.
pub fn host_address(host: &Host, page_origin: &str) -> (Option<String>, String) {
    let parse = |url: &str| -> Option<(String, String)> {
        let (scheme, rest) = url.split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next()?;
        if authority.is_empty() {
            return None;
        }
        // The URL parser's: no user info, the host in lower case.
        let authority = authority.rsplit('@').next()?.to_lowercase();
        let hostname = if let Some(v6) = authority.strip_prefix('[') {
            format!("[{}]", v6.split(']').next()?)
        } else {
            authority.split(':').next()?.to_string()
        };
        Some((format!("{}://{authority}", scheme.to_lowercase()), hostname))
    };
    if host.local {
        let hostname = parse(page_origin).map(|p| p.1).unwrap_or_default();
        return (Some(page_origin.to_string()), hostname);
    }
    match host.url.as_deref().and_then(parse) {
        Some((origin, hostname)) => (Some(origin), hostname),
        None => (None, host.name.clone()),
    }
}

/// The relay's address and the direct one (`relay`, `direct`).
pub fn viewer_urls(
    origin: Option<&str>,
    hostname: &str,
    view: &SpaceView,
) -> (Option<String>, Option<String>) {
    let relay = origin.map(|o| format!("{o}{}{}", view.relay_path, view.fragment));
    let direct = view
        .direct_port
        .map(|p| format!("http://{hostname}:{p}/viewer/{}", view.fragment));
    (relay, direct)
}

pub struct SpaceViewer {
    host: Host,
    space: Space,
    relay: Option<String>,
    direct: Option<String>,
    scope: Rc<FrameScope>,
    close: Close,
    _events: gpui::Task<()>,
}

impl SpaceViewer {
    pub fn new(
        client: &Client,
        host: Host,
        space: Space,
        view: SpaceView,
        close: Close,
        cx: &mut Context<Self>,
    ) -> Self {
        let (origin, hostname) = host_address(&host, &origin_of(&client.server_url()));
        let (relay, direct) = viewer_urls(origin.as_deref(), &hostname, &view);
        let (scope, mut events) = FrameScope::new(cx);
        // The frame's Escape closes the viewer, as the dialog's does.
        let on_escape = close.clone();
        let watch = cx.spawn(async move |_, cx| {
            use futures::StreamExt;
            while let Some((_, e)) = events.next().await {
                if e == frames::FrameEvent::Escape {
                    cx.update(|cx| on_escape(cx));
                }
            }
        });
        Self {
            host,
            space,
            relay,
            direct,
            scope,
            close,
            _events: watch,
        }
    }
}

/// A link in the title (`text-[12px] font-normal text-accent hover:underline`, an ExternalLink icon before it).
fn title_link(id: &str, label: &str, url: String, title: Option<&str>) -> impl IntoElement {
    div()
        .id(SharedString::from(id.to_string()))
        .flex()
        .items_center()
        .gap(px(4.))
        .text_px(12.)
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(theme::accent())
        .cursor_pointer()
        .hover(|s| s.underline())
        .when_some(title.map(str::to_string), |d, t| {
            d.tooltip(huntaway_widgets::tooltip::text(t))
        })
        .child(icon(Icon::ExternalLink, 12., theme::accent()))
        .child(huntaway_a11y::text(label.to_string()))
        .on_click(move |_, _, cx| huntaway_widgets::links::open_url(cx, &url))
}

impl Render for SpaceViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close = self.close.clone();
        let title = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(huntaway_a11y::text(self.space.name.clone()))
            .children(
                self.relay
                    .clone()
                    .map(|u| title_link("space-new-window", "New window", u, None)),
            )
            .children(self.direct.clone().map(|u| {
                title_link(
                    "space-direct",
                    "Direct",
                    u,
                    Some("Straight from the Space's container, not through the board's server"),
                )
            }));
        let viewport = window.viewport_size();
        // `max-w-[min(96vw,1600px)]`.
        let width = (f32::from(viewport.width) * 0.96).min(1600.);
        let framed = self.host.local && frames::available(cx);
        let body = match (&self.relay, framed) {
            (Some(relay), true) => div()
                .w_full()
                .h(viewport.height * 0.78)
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(gpui::black())
                .overflow_hidden()
                .child(
                    self.scope.wrap(
                        frames::frame(
                            "space-viewer",
                            FrameDoc::url(
                                relay.clone(),
                                format!("{}'s desktop", self.space.name),
                                SANDBOX,
                                ALLOW,
                            ),
                        )
                        .size_full(),
                    ),
                )
                .into_any_element(),
            _ => div()
                .text_px(12.5)
                .line_height(px(18.75))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "This host's desktop opens in its own window: use New window{} above.",
                    if self.direct.is_some() {
                        " or Direct"
                    } else {
                        ""
                    }
                )))
                .into_any_element(),
        };
        Modal::new("space-viewer-modal", title, move |_, cx: &mut App| {
            close(cx)
        })
        .max_width(width)
        .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(local: bool, url: Option<&str>) -> Host {
        serde_json::from_value(serde_json::json!({
            "id": "h", "name": "box", "local": local, "connected": true, "mode": "outbound", "agents": null,
            "url": url, "version": null, "protocol": null, "capabilities": [], "commit": null, "updates_from": null,
            "last_seen": null, "last_message_at": null, "uplink": false
        }))
        .unwrap()
    }

    #[test]
    fn the_viewer_is_reached_where_the_board_reaches_the_host() {
        assert_eq!(
            origin_of("ws://127.0.0.1:4000/api/rpc"),
            "http://127.0.0.1:4000"
        );
        assert_eq!(
            origin_of("wss://board.example/api/rpc"),
            "https://board.example"
        );
        let view = SpaceView {
            relay_path: "/api/spaces/v/abc/viewer/".into(),
            direct_port: Some(6080),
            fragment: "#ticket=t".into(),
            expires_at: "".into(),
        };
        let (o, h) = host_address(&host(true, None), "http://127.0.0.1:4000");
        assert_eq!(
            viewer_urls(o.as_deref(), &h, &view),
            (
                Some("http://127.0.0.1:4000/api/spaces/v/abc/viewer/#ticket=t".into()),
                Some("http://127.0.0.1:6080/viewer/#ticket=t".into())
            )
        );
        let (o, h) = host_address(&host(false, Some("https://user@Other.example:8443/x")), "");
        assert_eq!(o.as_deref(), Some("https://other.example:8443"));
        assert_eq!(h, "other.example");
        let (o, h) = host_address(&host(false, None), "");
        assert_eq!((o, h.as_str()), (None, "box"));
        assert_eq!(viewer_urls(None, "box", &view).0, None);
    }
}
