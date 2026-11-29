//! An agent's HTML page in the thread (htmlPage.tsx, HE-78): the page its `html_render` call kept (an attachment,
//! `attachments.get`), shown in place of the call in a sandboxed frame (crate::frames) as wide as the reply column and
//! as tall as the page says it is (`fitFrame`), in the board's theme. Its links ask the board (`linksInNewTabs`: opened
//! at once after the user's own click in it, else the bar asks); it downloads as the page it is, and opens full screen
//! with zoom (Escape closes it, in the page too). Natively there are no frames: the page opens in the browser instead.

use std::collections::HashMap;
use std::rc::Rc;

use base64::Engine as _;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use huntaway_a11y::A11yExt as _;
use huntaway_shared::frame_csp::FRAME_CSP;
use huntaway_shared::html_render::{
    HTML_RENDER_MAX_HEIGHT, HTML_RENDER_MIN_HEIGHT, HTML_RENDER_THEME, html_render_attachment,
    html_render_page,
};
use huntaway_widgets::controls::{IconButton, open_link_bar};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::theme::{self, alpha, black};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::super::ThreadView;
use super::super::model::{Call, field, number_of, str_of};
use super::{id, t};
use crate::frames::{self, FrameDoc, FrameEvent, frame};

/// The board's scripts in a page's frame, as source (htmlFrame.ts' `noWebRtc` and `linksInNewTabs`, planTheme.ts'
/// `fitFrame`, htmlPage.tsx' `escapeToBoard`), and the wheel sent on to the canvas under the frame (`wheelToBoard`,
/// the GPUI page's own: the canvas doesn't see a wheel turned over a frame).
const NO_WEB_RTC: &str = r##"function noWebRtc() {
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) Reflect.deleteProperty(window, name)
  window.trustedTypes?.createPolicy("default", { createHTML: (s) => s, createScript: (s) => s, createScriptURL: (s) => s })
  const blobs = new Map()
  const createObjectURL = URL.createObjectURL.bind(URL)
  const revokeObjectURL = URL.revokeObjectURL.bind(URL)
  URL.createObjectURL = (obj) => {
    const url = createObjectURL(obj)
    if (obj instanceof Blob) blobs.set(url, obj)
    return url
  }
  URL.revokeObjectURL = (url) => {
    blobs.delete(url)
    revokeObjectURL(url)
  }
  const policy = 'self.trustedTypes?.createPolicy("default", { createHTML: (s) => s, createScript: (s) => s, createScriptURL: (s) => s });'
  const PageWorker = Worker
  window.Worker = class extends PageWorker {
    constructor(url, options) {
      const href = String(url)
      const blob = options?.type === "module" ? undefined : blobs.get(href)
      const own = blob ? createObjectURL(blob) : options?.type !== "module" && /^data:/i.test(href) ? href : null
      const script = `${policy}\nimportScripts(decodeURIComponent("${own === null ? "" : encodeURIComponent(own)}"));`
      super(own ? createObjectURL(new Blob([script], { type: "text/javascript" })) : url, options)
    }
  }
}"##;

const FIT_FRAME: &str = r##"function fitFrame() {
  let last = -1
  const post = () => {
    const body = document.body
    if (!body) return
    const height = Math.max(body.scrollHeight, Math.ceil(body.getBoundingClientRect().height))
    if (height === last) return
    last = height
    parent.postMessage({ iaHtmlHeight: height }, "*")
  }
  const sizes = new ResizeObserver(post)
  const observe = (el) => [el, ...el.querySelectorAll("*")].forEach((e) => sizes.observe(e))
  addEventListener("DOMContentLoaded", () => {
    observe(document.body)
    new MutationObserver((changes) => {
      for (const c of changes) for (const n of c.addedNodes) if (n instanceof Element) observe(n)
      post()
    }).observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true })
    post()
  })
  for (const type of ["load", "transitionend", "animationend"]) addEventListener(type, post)
}"##;

const LINKS_IN_NEW_TABS: &str = r##"function linksInNewTabs() {
  const board = top
  const ask = (url) => {
    try {
      board?.postMessage({ iaOpen: new URL(url, document.baseURI).href }, "*")
    } catch {
      /* not a URL */
    }
  }
  addEventListener("click", (e) => {
    if (e.defaultPrevented) return
    const a = e.target instanceof Element ? e.target.closest("a[href], area[href]") : null
    const href = a?.getAttribute("href")?.trim() ?? ""
    if (!a || !href || href.startsWith("#") || /^javascript:/i.test(href)) return
    e.preventDefault()
    ask(href)
  })
  window.open = (url) => {
    if (url) ask(String(url))
    return null
  }
}"##;

const ESCAPE_TO_BOARD: &str = r##"function escapeToBoard() {
  addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !e.defaultPrevented) parent.postMessage({ iaKey: "Escape" }, "*")
  })
}"##;

const WHEEL_TO_BOARD: &str = r##"function wheelToBoard() {
  addEventListener("wheel", (e) => {
    if (!e.defaultPrevented) parent.postMessage({ iaWheel: [e.deltaX, e.deltaY, e.deltaMode, e.clientX, e.clientY] }, "*")
  })
}"##;

/// The board's colours the page's theme takes (theme.ts' names, `--color-<name>` in index.css).
const BOARD_COLOURS: [&str; 10] = [
    "bg",
    "panel",
    "panel-2",
    "raised",
    "line",
    "line-strong",
    "fg",
    "muted",
    "faint",
    "accent",
];

fn hex(c: gpui::Rgba) -> String {
    let b = |v: f32| (v * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

/// The page's theme (`liveTheme`): the stock one, with the board's colours as they are now (the tint's).
fn live_theme() -> Vec<(String, String)> {
    let own: Vec<(String, String)> = BOARD_COLOURS
        .iter()
        .map(|name| {
            let c = match *name {
                "bg" => theme::bg(),
                "panel" => theme::panel(),
                "panel-2" => theme::panel_2(),
                "raised" => theme::raised(),
                "line" => theme::line(),
                "line-strong" => theme::line_strong(),
                "fg" => theme::fg(),
                "muted" => theme::muted(),
                "faint" => theme::faint(),
                _ => theme::accent(),
            };
            (format!("--{name}"), hex(c))
        })
        .collect();
    let accent = hex(theme::accent());
    HTML_RENDER_THEME
        .iter()
        .map(|(k, v)| {
            let v = own
                .iter()
                .find(|(o, _)| o == k)
                .map(|(_, v)| v.clone())
                .or_else(|| (*k == "--chart-1").then(|| accent.clone()))
                .unwrap_or_else(|| (*v).to_owned());
            ((*k).to_owned(), v)
        })
        .collect()
}

/// The frame's document (`pageDocument`): the policy and `noWebRtc` before anything of the page's, then the theme, the
/// page, and the board's scripts.
pub fn page_document(html: &str) -> String {
    let theme = live_theme();
    let pairs: Vec<(&str, &str)> = theme
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{FRAME_CSP}\"><script>({NO_WEB_RTC})()</script>\n{}\n<script>({FIT_FRAME})();({LINKS_IN_NEW_TABS})();({ESCAPE_TO_BOARD})();({WHEEL_TO_BOARD})()</script>",
        html_render_page(html, Some(&pairs))
    )
}

/// A height the page asks for, within what the board allows.
fn clamp_height(h: f32) -> f32 {
    h.ceil()
        .clamp(HTML_RENDER_MIN_HEIGHT as f32, HTML_RENDER_MAX_HEIGHT as f32)
}

/// The zooms the full-screen view steps through.
const ZOOMS: [f32; 6] = [0.5, 0.75, 1., 1.25, 1.5, 2.];

/// A page's text: on its way, read, or gone.
#[derive(Clone, Debug)]
enum Text {
    Loading,
    Read(Rc<FrameDoc>, Rc<str>),
    Gone,
}

/// One page (by its attachment's id).
#[derive(Clone, Debug)]
struct Page {
    text: Text,
    height: f32,
    full_height: Option<f32>,
    /// A link it asked to open, to ask the user.
    asked: Option<String>,
    hovered: bool,
    toolbar_hovered: bool,
}

/// The thread's pages, and the one shown full screen.
#[derive(Default)]
pub(in crate::thread) struct Pages {
    pages: HashMap<String, Page>,
    /// The page full screen: its id, title and zoom.
    full: Option<(String, String, f32)>,
}

/// The full-screen frame's id for page `id`.
fn full_id(id: &str) -> String {
    format!("{id}:full")
}

impl ThreadView {
    /// The `html_render` call's row: the page once it's kept; `None` while it runs or if it failed (its tool row).
    pub(super) fn render_html(
        &mut self,
        _key: &str,
        call: &Call,
        _running: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let result = call.result.as_ref().filter(|r| !r.is_error)?;
        let kept = html_render_attachment(&result.content)?;
        let title = str_of(&call.input, "title").unwrap_or("Page").to_owned();
        let asked_height = number_of(field(&call.input, "height")).map(|h| h as f32);
        if !self.cards.pages.pages.contains_key(&kept.id) {
            self.load_page(
                &kept.id,
                &kept.name,
                &title,
                asked_height.map_or(120., clamp_height),
                cx,
            );
        }
        let page = self.cards.pages.pages.get(&kept.id)?.clone();
        Some(match &page.text {
            Text::Gone => t(12.5, 18.75)
                .rounded(px(8.))
                .border_1()
                .border_dashed()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(8.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "The page \u{201c}{title}\u{201d} isn't there any more."
                )))
                .into_any_element(),
            Text::Loading => t(12.5, 18.75)
                .h(px(asked_height.map_or(40., clamp_height)))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .text_color(theme::faint())
                .child(spinner(12., theme::faint()))
                .child(huntaway_a11y::text(title))
                .into_any_element(),
            Text::Read(doc, html) => {
                self.page_view(&kept.id, &kept.name, &title, &page, doc, html, cx)
            }
        })
    }

    fn load_page(
        &mut self,
        id_: &str,
        name: &str,
        title: &str,
        height: f32,
        cx: &mut Context<Self>,
    ) {
        self.cards.pages.pages.insert(
            id_.to_owned(),
            Page {
                text: Text::Loading,
                height,
                full_height: None,
                asked: None,
                hovered: false,
                toolbar_hovered: false,
            },
        );
        let (client, host) = (self.client.clone(), self.host.clone());
        let (id_, name, title) = (id_.to_owned(), name.to_owned(), title.to_owned());
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            let got = client
                .call(&host, "attachments.get", json!({ "id": id_, "name": name }))
                .await;
            let text = got.ok().and_then(|a| {
                let data = str_of(&a, "data")?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .ok()?;
                Some(String::from_utf8_lossy(&bytes).into_owned())
            });
            let _ = this.update(cx, |v, cx| {
                if let Some(p) = v.cards.pages.pages.get_mut(&id_) {
                    p.text = match text {
                        Some(html) => {
                            let doc = FrameDoc::sandboxed(page_document(&html), title);
                            Text::Read(Rc::new(doc), html.into())
                        }
                        None => Text::Gone,
                    };
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn page_view(
        &mut self,
        id_: &str,
        name: &str,
        title: &str,
        page: &Page,
        doc: &Rc<FrameDoc>,
        html: &Rc<str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let full = self
            .cards
            .pages
            .full
            .as_ref()
            .is_some_and(|(f, _, _)| f == id_);
        if !frames::available(cx) {
            return self.page_elsewhere(id_, title, html, cx);
        }
        let toolbar = page.hovered || page.toolbar_hovered;
        let bar = (page.asked.is_some() && !full)
            .then(|| self.link_bar(id_, page.asked.clone().unwrap_or_default(), cx));
        let (k1, k2, k3) = (id_.to_owned(), id_.to_owned(), id_.to_owned());
        let (name, title_c, html_c) = (name.to_owned(), title.to_owned(), html.clone());
        let tools = div()
            .id(id(format!("page-tools:{id_}")))
            .absolute()
            .top(px(4.))
            .right(px(4.))
            .flex()
            .gap(px(2.))
            .rounded(px(6.))
            .bg(alpha(theme::panel(), 0.9))
            .shadow(theme::shadow_xl(0.25))
            // Not hovered, it's transparent but there, as React's `opacity-0` toolbar is (a check's click finds it).
            .when(!toolbar, |d| d.opacity(0.))
            .on_hover(cx.listener(move |v, over: &bool, _, cx| {
                if let Some(p) = v.cards.pages.pages.get_mut(&k3) {
                    p.toolbar_hovered = *over;
                    cx.notify();
                }
            }))
            .child(
                IconButton::new(id(format!("page-download:{id_}")), Icon::Download, 13.)
                    .title("Download the page")
                    .on_click(move |_, _, cx| {
                        frames::download(cx, &name, "text/html", &html_c);
                    }),
            )
            .child(
                IconButton::new(id(format!("page-full:{id_}")), Icon::Maximize2, 13.)
                    .title("Full screen")
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.cards.pages.full = Some((k1.clone(), title_c.clone(), 1.));
                        cx.notify();
                    })),
            );
        let _ = k2;
        // The page's room; its frame, unless it's shown full screen (a frame is over everything GPUI draws).
        let body = if full {
            div().w_full().h(px(page.height)).into_any_element()
        } else {
            let mut f = frame(id_.to_owned(), (**doc).clone())
                .w_full()
                .h(px(page.height));
            if toolbar {
                f = f.cutout_top_right(4., 4., 62., 34.);
            }
            f.into_any_element()
        };
        div()
            .relative()
            .children(bar)
            .child(body)
            .child(tools.a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr("data-over-frames", ""),
            ))
            .into_any_element()
    }

    /// Natively: no frames, so the page opens in the browser.
    fn page_elsewhere(
        &mut self,
        id_: &str,
        title: &str,
        html: &Rc<str>,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let (html, name) = (html.clone(), format!("{id_}.html"));
        t(12.5, 18.75)
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(alpha(theme::panel(), 0.6))
            .px(px(12.))
            .py(px(8.))
            .text_color(theme::muted())
            .child(icon(Icon::Globe, 13., theme::faint()))
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .child(huntaway_a11y::text(title.to_owned())),
            )
            .child(
                huntaway_widgets::controls::Button::new(id(format!("page-open:{id_}")))
                    .small()
                    .icon(Icon::ExternalLink, 13.)
                    .label("Open in the browser")
                    .on_click(move |_, _, cx| open_elsewhere(&name, &html, cx)),
            )
            .into_any_element()
    }

    /// The bar that asks before opening a link a page asked for (`OpenLinkBar`).
    fn link_bar(&self, id_: &str, url: String, cx: &mut Context<Self>) -> AnyElement {
        let (k1, k2, u) = (id_.to_owned(), id_.to_owned(), url.clone());
        div()
            .mb(px(4.))
            .overflow_hidden()
            .rounded(px(6.))
            .child(open_link_bar(
                "page",
                url,
                cx.listener(move |v, _, _, cx| {
                    cx.open_url(&u);
                    if let Some(p) = v.cards.pages.pages.get_mut(&k1) {
                        p.asked = None;
                    }
                    cx.notify();
                }),
                cx.listener(move |v, _, _, cx| {
                    if let Some(p) = v.cards.pages.pages.get_mut(&k2) {
                        p.asked = None;
                    }
                    cx.notify();
                }),
            ))
            .into_any_element()
    }

    /// What a page's frame said.
    pub(super) fn page_event(&mut self, frame_id: &str, event: FrameEvent, cx: &mut Context<Self>) {
        let (page_id, full) = match frame_id.strip_suffix(":full") {
            Some(p) => (p.to_owned(), true),
            None => (frame_id.to_owned(), false),
        };
        let Some(p) = self.cards.pages.pages.get_mut(&page_id) else {
            return;
        };
        match event {
            FrameEvent::Height(h) if full => p.full_height = Some(clamp_height(h)),
            FrameEvent::Height(h) => {
                let h = clamp_height(h);
                if p.height == h {
                    return;
                }
                p.height = h;
            }
            FrameEvent::Open { url, .. } => p.asked = Some(url),
            FrameEvent::Escape if full => self.cards.pages.full = None,
            FrameEvent::Escape => return,
            FrameEvent::Hover(over) if !full => p.hovered = over,
            FrameEvent::Hover(_) => return,
            FrameEvent::Board { .. } | FrameEvent::Plugin { .. } => return,
        }
        cx.notify();
    }

    /// The page shown full screen, over everything: its title, zoom and close, then the page.
    pub(in crate::thread) fn render_full_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (page_id, title, zoom) = self.cards.pages.full.clone()?;
        let page = self.cards.pages.pages.get(&page_id)?.clone();
        huntaway_widgets::modal::note_overlay();
        let Text::Read(doc, _) = &page.text else {
            return None;
        };
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) * 0.94).min(1200.);
        let at = ZOOMS.iter().position(|z| *z == zoom).unwrap_or(2);
        let height = page.full_height.unwrap_or(page.height);
        let set_zoom = |z: f32| {
            move |v: &mut ThreadView,
                  _: &gpui::ClickEvent,
                  _: &mut Window,
                  cx: &mut Context<ThreadView>| {
                if let Some(f) = v.cards.pages.full.as_mut() {
                    f.2 = z;
                }
                cx.notify();
            }
        };
        let close = |v: &mut ThreadView, cx: &mut Context<ThreadView>| {
            v.cards.pages.full = None;
            cx.notify();
        };
        let scope = self.cards.full_frames.clone();
        let doc = (**doc).clone();
        let bar = t(12.5, 18.75)
            .w(px(width))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .text_color(theme::muted())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(title.clone())),
            )
            .child(
                IconButton::new("full-zoom-out", Icon::Minus, 13.)
                    .title("Zoom out")
                    .disabled(at == 0)
                    .on_click(cx.listener(set_zoom(ZOOMS[at.saturating_sub(1)]))),
            )
            .child(
                div()
                    .id("full-zoom")
                    .w(px(48.))
                    .rounded(px(4.))
                    .px(px(4.))
                    .flex()
                    .justify_center()
                    .hover(|s| s.text_color(theme::fg()))
                    .on_click(cx.listener(set_zoom(1.)))
                    .child(huntaway_a11y::text(format!("{}%", (zoom * 100.).round())))
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title("Actual size"),
                    ),
            )
            .child(
                IconButton::new("full-zoom-in", Icon::Plus, 13.)
                    .title("Zoom in")
                    .disabled(at + 1 >= ZOOMS.len())
                    .on_click(cx.listener(set_zoom(ZOOMS[(at + 1).min(ZOOMS.len() - 1)]))),
            )
            .child(
                IconButton::new("full-close", Icon::X, 14.)
                    .title("Close (Esc)")
                    .on_click(cx.listener(move |v, _, _, cx| close(v, cx))),
            );
        let asked = page.asked.clone().map(|u| {
            div()
                .w(px(width))
                .flex_none()
                .overflow_hidden()
                .rounded(px(6.))
                .bg(theme::panel())
                .child(self.link_bar(&page_id, u, cx))
        });
        let body = div()
            .id("full-page")
            .min_h_0()
            .w(px(width))
            .flex_1()
            .overflow_y_scroll()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::bg())
            .p(px(16.))
            .shadow(theme::shadow_2xl(0.5))
            .child(
                frame(full_id(&page_id), doc)
                    .zoom(zoom)
                    .w_full()
                    .h(px(height * zoom))
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                            .attr("data-frame-slot", full_id(&page_id)),
                    ),
            );
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(0.), px(0.)))
                    .child(
                        scope.wrap(
                            div()
                                .id("full-screen")
                                .occlude()
                                .w(viewport.width)
                                .h(viewport.height)
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.))
                                .bg(black(0.8))
                                .p(px(16.))
                                .on_key_down(cx.listener(
                                    move |v, e: &gpui::KeyDownEvent, _, cx| {
                                        if e.keystroke.key == "escape" {
                                            cx.stop_propagation();
                                            close(v, cx);
                                        }
                                    },
                                ))
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |v, _, _, cx| close(v, cx)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(8.))
                                        .min_h_0()
                                        .flex_1()
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(bar)
                                        .children(asked)
                                        .child(body),
                                )
                                // HtmlPageFull: a dialog named by the page, which keeps the task panel's clicks off it.
                                .a11y(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Dialog)
                                        .name(title.clone())
                                        .attr("data-modal", ""),
                                ),
                        ),
                    ),
            )
            .priority(20)
            .into_any_element(),
        )
    }
}

/// Natively, a page opens in the browser: written to a file of its own in the system's temporary folder.
#[cfg(not(target_family = "wasm"))]
fn open_elsewhere(name: &str, html: &str, cx: &mut gpui::App) {
    let path = std::env::temp_dir().join(name);
    if std::fs::write(&path, page_document(html)).is_ok() {
        cx.open_url(&format!("file://{}", path.display()));
    }
}

#[cfg(target_family = "wasm")]
fn open_elsewhere(_name: &str, _html: &str, _cx: &mut gpui::App) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pages_document_has_the_policy_first_and_the_boards_scripts_last() {
        let doc = page_document("<p>Hi</p>");
        assert!(doc.starts_with("<!doctype html><meta http-equiv=\"Content-Security-Policy\""));
        assert!(doc.contains("<p>Hi</p>"));
        assert!(doc.contains("--chart-1:#7c7cf8"));
        assert!(doc.trim_end().ends_with("(function wheelToBoard() {\n  addEventListener(\"wheel\", (e) => {\n    if (!e.defaultPrevented) parent.postMessage({ iaWheel: [e.deltaX, e.deltaY, e.deltaMode, e.clientX, e.clientY] }, \"*\")\n  })\n})()</script>"));
        assert_eq!(clamp_height(10.2), 40.);
        assert_eq!(clamp_height(220.2), 221.);
        assert_eq!(clamp_height(1e9), 20_000.);
    }
}
