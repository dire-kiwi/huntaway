//! Plugins' pages (HE-141, G5.5; components/plugins/: `PluginPage`, `PluginFrame`, frameSource.ts;
//! docs/plan/15-plugins.md, Pages): a plugin's HTML in a sandboxed frame of the frames layer ([`crate::frames`]), with
//! the board's theme as CSS variables on its `:root` and the bridge (`window.huntaway`: `call`, `navigate`,
//! `openTask`, `onEvent`, `context`) answered here. [`PluginFrames`] is the frames of one view (a plugin's page, the
//! settings' plugin sections) and what they ask; [`PluginPage`] is `/<plugin id>/<path>`.
//!
//! Natively there are no frames (`frames::available` is false): a plugin's page says it opens in the browser.

mod page;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};
use huntaway_client::board::Board;
use huntaway_client::client::Client;
use huntaway_client::route::Router;
use serde_json::{Value, json};

use crate::frames::{self, FrameDoc, FrameEvent, FrameScope, ScopeElement, frame};

pub use page::PluginPage;

/// The board's theme as the frame's `:root` declarations (frameSource.ts' `boardVars`): its colour scheme and every
/// `--color-*` and `--font-*` variable of the React app's stylesheet, as Chromium lists them on its dark board's root
/// (recorded from the React build: `getComputedStyle(document.documentElement)`, so a page's frame is styled the
/// same in either app).
pub const BOARD_VARS: &str = include_str!("board_vars.txt");

/// The bridge, as source in the frame (frameSource.ts' `bridge`): `window.huntaway`, its messages to the board
/// `{iaPlugin: {kind, …}}`, the board's answers `{iaPluginReply}` and the plugin's events `{iaPluginEvent}`.
const BRIDGE: &str = r##"function bridge(context, report) {
  const waiting = new Map()
  const listeners = []
  let next = 0
  const board = parent
  const post = (message) => board.postMessage({ iaPlugin: message }, "*")
  const huntaway = {
    context,
    call(method, payload) {
      next += 1
      const id = next
      const { promise, resolve, reject } = Promise.withResolvers()
      waiting.set(id, { resolve, reject })
      post({ kind: "call", id, method, payload: payload ?? null })
      return promise
    },
    navigate(path) {
      post({ kind: "navigate", path })
    },
    openTask(id) {
      post({ kind: "openTask", id })
    },
    onEvent(listener) {
      listeners.push(listener)
    },
  }
  Object.assign(window, { huntaway })
  addEventListener("message", (e) => {
    if (e.source !== board || !e.data || typeof e.data !== "object") return
    const reply = e.data.iaPluginReply
    if (reply && typeof reply.id === "number") {
      const w = waiting.get(reply.id)
      waiting.delete(reply.id)
      if (w) {
        if (reply.ok) w.resolve(reply.value)
        else w.reject(new Error(String(reply.error)))
      }
    }
    if (e.data.iaPluginEvent) for (const listener of listeners) listener(e.data.iaPluginEvent)
  })
  if (report) {
    const tell = () => post({ kind: "height", height: Math.ceil(document.documentElement.getBoundingClientRect().height) })
    addEventListener("load", tell)
    new ResizeObserver(tell).observe(document.documentElement)
  }
}"##;

/// htmlFrame.ts' `noWebRtc`, `keepPlace` and `linksInNewTabs`, as source (`frameDoc`).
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

const KEEP_PLACE: &str = r##"function keepPlace(y, inset) {
  const root = document.documentElement
  const pad = (b) => (root.style.paddingBottom = b ? `${b}px` : "")
  pad(inset)
  addEventListener("message", (e) => {
    if (e.source === parent && typeof e.data?.iaInset === "number") pad(e.data.iaInset)
  })
  let hold = false
  const stop = () => (hold = false)
  for (const type of ["wheel", "touchstart", "keydown", "pointerdown"]) addEventListener(type, stop, { capture: true, passive: true })
  addEventListener("load", () => {
    if (!y) return
    scrollTo(0, y)
    hold = true
    const until = performance.now() + 3000
    new ResizeObserver(() => hold && performance.now() < until && scrollTo(0, y)).observe(document.documentElement)
  })
  addEventListener("scroll", () => parent.postMessage({ iaScroll: scrollY }, "*"), { passive: true })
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

/// The wheel turned over a frame the board sizes to its page, sent on to the canvas under it (the GPUI page's own:
/// the canvas doesn't see a wheel turned over a frame, so the settings under a plugin's section wouldn't scroll).
const WHEEL_TO_BOARD: &str = r##"function wheelToBoard() {
  addEventListener("wheel", (e) => {
    if (!e.defaultPrevented) parent.postMessage({ iaWheel: [e.deltaX, e.deltaY, e.deltaMode, e.clientX, e.clientY] }, "*")
  })
}"##;

/// What a frame's page is told of where it is (`FrameContext`).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameContext {
    pub host: String,
    pub plugin: String,
    /// `page`, `settings` or `task`.
    pub slot: &'static str,
    pub path: String,
    pub task_id: Option<String>,
}

impl FrameContext {
    fn json(&self) -> Value {
        json!({
            "host": self.host,
            "plugin": self.plugin,
            "slot": self.slot,
            "path": self.path,
            "task_id": self.task_id,
        })
    }
}

/// A value as a script's argument: inside a `<script>`, so nothing in it closes it (`arg`).
fn arg(v: &Value) -> String {
    v.to_string().replace('<', "\\u003c")
}

/// The frame's document for a plugin's `html` (`pluginFrame` in `frameDoc`): the policy and `noWebRtc` first, the
/// board's theme and the bridge, the page, then the board's scripts. `report`: the board sizes the frame to its page.
pub fn frame_document(html: &str, context: &FrameContext, report: bool) -> String {
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><style>:root{{{BOARD_VARS}}}html,body{{margin:0}}{}</style>\n<script>({BRIDGE})({}, {report})</script>\n{html}",
        if report { "html{overflow:hidden}" } else { "" },
        arg(&context.json()),
    );
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{}\"><script>({NO_WEB_RTC})()</script>\n{page}\n<script>({KEEP_PLACE})(0,0);({LINKS_IN_NEW_TABS})(){}</script>",
        huntaway_shared::frame_csp::FRAME_CSP,
        if report {
            format!(";({WHEEL_TO_BOARD})()")
        } else {
            String::new()
        },
    )
}

/// The host that answers the plugin page at `path` (`pluginHost`): the host of the profile its first segment names
/// (the page's own host first, where two have one id), else the page's own. None while it can't be told yet.
pub fn plugin_host(board: &Board, path: &str) -> Option<String> {
    let first = path.split('/').next().unwrap_or("");
    if !first.is_empty() {
        let of: Vec<_> = board
            .profiles
            .iter()
            .filter(|p| p.item.id == first)
            .collect();
        let at = of
            .iter()
            .find(|p| Some(&*p.host_id) == board.local_host_id.as_deref())
            .or_else(|| of.first());
        if let Some(p) = at {
            return Some(p.host_id.to_string());
        }
        if !board.loaded {
            return None;
        }
    }
    board.local_host_id.clone()
}

/// A board path a frame asks to go to: the board's own, never another site's.
fn board_path(path: &Value) -> Option<String> {
    let p = path.as_str()?;
    (p.starts_with('/') && !p.starts_with("//")).then(|| p.to_owned())
}

struct FrameState {
    context: FrameContext,
    /// The plugin's latest event it was sent.
    sent: Option<Arc<Value>>,
    height: f32,
}

/// The plugin frames of one view, and what they ask of the board: see the module.
pub struct PluginFrames {
    scope: Rc<FrameScope>,
    frames: HashMap<SharedString, FrameState>,
    client: Client,
    router: Option<Router>,
    /// The hosts whose boards (their plugins' events) the view follows.
    following: HashMap<String, gpui::Task<()>>,
}

impl PluginFrames {
    /// The frames of view `V`, which keeps them at `get`: their events are handled on it.
    pub fn new<V: 'static>(
        client: Client,
        router: Option<Router>,
        get: fn(&mut V) -> &mut PluginFrames,
        cx: &mut Context<V>,
    ) -> PluginFrames {
        let (scope, mut events) = FrameScope::new(cx);
        cx.spawn(async move |this, cx| {
            while let Some((id, event)) = events.next().await {
                if this
                    .update(cx, |v, cx| PluginFrames::handle(v, get, id, event, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        PluginFrames {
            scope,
            frames: HashMap::new(),
            client,
            router,
            following: HashMap::new(),
        }
    }

    /// Takes out every frame but `keep` (a plugin's page left for another: React's frame is keyed by its address, so
    /// the one left goes, rather than staying hidden in the page as a frame not drawn does).
    pub fn keep_only(&mut self, keep: Option<&str>) {
        let gone: Vec<SharedString> = self
            .frames
            .keys()
            .filter(|id| Some(id.as_ref()) != keep)
            .cloned()
            .collect();
        for id in gone {
            self.frames.remove(&id);
            self.scope.remove(&id);
        }
    }

    /// The scope's element round everything its frames may be drawn in.
    pub fn wrap(&self, child: impl IntoElement) -> ScopeElement {
        self.scope.wrap(child)
    }

    /// The frame `id` for `context` showing `html` (with `title`): filling its container (`fill`, a plugin's page) or
    /// as tall as its page says. Sends it the plugin's latest event when it's new.
    pub fn frame<V: 'static>(
        &mut self,
        id: impl Into<SharedString>,
        context: FrameContext,
        html: &str,
        title: &str,
        fill: bool,
        cx: &mut Context<V>,
    ) -> AnyElement {
        let id: SharedString = id.into();
        if !self.following.contains_key(&context.host) {
            let changes = self.client.host_board(&context.host).changes();
            let task = cx.spawn(async move |this, cx| {
                let mut changes = changes;
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            self.following.insert(context.host.clone(), task);
        }
        let latest = self
            .client
            .host_board(&context.host)
            .get()
            .and_then(|b| b.plugins.get(&context.plugin).and_then(|e| e.last.clone()));
        let state = self.frames.entry(id.clone()).or_insert_with(|| FrameState {
            context: context.clone(),
            sent: None,
            height: 0.,
        });
        state.context = context.clone();
        if let Some(event) = latest
            && state.sent.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &event))
        {
            state.sent = Some(event.clone());
            self.scope.post(&id, &json!({ "iaPluginEvent": *event }));
        }
        let height = state.height;
        let doc = FrameDoc::plugin(frame_document(html, &context, !fill), title.to_owned());
        let el = frame(id, doc);
        if fill {
            el.size_full().into_any_element()
        } else {
            // At least a pixel until its page says how tall it is: a frame with nothing of it showing isn't made.
            el.w_full().h(px(height.max(1.))).into_any_element()
        }
    }

    /// Handles what frame `id` of view `v`'s frames said.
    fn handle<V: 'static>(
        v: &mut V,
        get: fn(&mut V) -> &mut PluginFrames,
        id: SharedString,
        event: FrameEvent,
        cx: &mut Context<V>,
    ) {
        let me = get(v);
        let Some(state) = me.frames.get_mut(&id) else {
            return;
        };
        match event {
            FrameEvent::Plugin { message, by_user } => {
                let kind = message["kind"].as_str().unwrap_or("");
                match kind {
                    "call" => {
                        let (Some(n), Some(method)) =
                            (message["id"].as_f64(), message["method"].as_str())
                        else {
                            return;
                        };
                        let (host, plugin) =
                            (state.context.host.clone(), state.context.plugin.clone());
                        let call = me.client.call(
                            &host,
                            "plugins.call",
                            json!({ "plugin": plugin, "method": method, "payload": message["payload"] }),
                        );
                        cx.spawn(async move |this, cx| {
                            let reply = match call.await {
                                Ok(value) => json!({ "id": n, "ok": true, "value": value }),
                                Err(e) => json!({ "id": n, "ok": false, "error": crate::task::model::error_text(&e).unwrap_or_else(|| "interrupted".into()) }),
                            };
                            let _ = this.update(cx, |v, _| {
                                get(v).scope.post(&id, &json!({ "iaPluginReply": reply }));
                            });
                        })
                        .detach();
                    }
                    // Moving the board needs the user's own click or key press in the frame.
                    "navigate" if by_user => {
                        if let (Some(to), Some(r)) = (board_path(&message["path"]), &me.router) {
                            r.navigate(&to, false);
                        }
                    }
                    "openTask" if by_user => {
                        if let (Some(task), Some(r)) = (message["id"].as_str(), &me.router) {
                            r.open_task(task, None, false);
                        }
                    }
                    "height" => {
                        if let Some(h) = message["height"].as_f64() {
                            let h = (h as f32).clamp(0., 4000.);
                            if state.height != h {
                                state.height = h;
                                cx.notify();
                            }
                        }
                    }
                    _ => {}
                }
            }
            // A link of the page's to the board's own page opens here, after the user's own click.
            FrameEvent::Board { path, by_user } if by_user => {
                if let Some(r) = &me.router {
                    r.navigate(&path, false);
                }
            }
            _ => {}
        }
    }
}

/// Whether plugin pages can be shown here (the web build's frames).
pub fn available(cx: &gpui::App) -> bool {
    frames::available(cx)
}

/// What a plugin's frame shows where there are no frames (the native app).
pub fn no_frames(text_size: f32) -> AnyElement {
    div()
        .p(px(20.))
        .text_px(text_size)
        .text_color(huntaway_widgets::theme::muted())
        .child(huntaway_a11y::text(
            "A plugin's pages open in the board in a browser.",
        ))
        .into_any_element()
}

use huntaway_widgets::text::TextStyles as _;

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> FrameContext {
        FrameContext {
            host: "h1".into(),
            plugin: "notes".into(),
            slot: "settings",
            path: "</script>".into(),
            task_id: None,
        }
    }

    #[test]
    fn a_frames_document_has_the_policy_first_then_the_theme_the_bridge_and_the_page() {
        let doc = frame_document("<p>Hi</p>", &context(), true);
        assert!(
            doc.starts_with(
                "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\""
            )
        );
        let theme = doc.find(":root{color-scheme:dark;--color-").unwrap();
        let bridge = doc
            .find("<script>(function bridge(context, report)")
            .unwrap();
        let page = doc.find("<p>Hi</p>").unwrap();
        let after = doc.find("(0,0);(function linksInNewTabs()").unwrap();
        assert!(theme < bridge && bridge < page && page < after);
        // Sized to its page: no scroll of its own, and the wheel goes on to the board.
        assert!(doc.contains("html,body{margin:0}html{overflow:hidden}</style>"));
        assert!(doc.contains("(function wheelToBoard()"));
        // Nothing in the context closes the bridge's script.
        assert!(doc.contains(r#""path":"\u003c/script>""#));
        assert!(doc.contains(r#"}, true)</script>"#));
        let filled = frame_document("<p>Hi</p>", &context(), false);
        assert!(filled.contains("html,body{margin:0}</style>"));
        assert!(!filled.contains("wheelToBoard"));
    }

    #[test]
    fn the_boards_theme_is_the_react_apps() {
        for name in [
            "--color-bg:#0b0b0e",
            "--color-fg:#e6e6ec",
            "--color-line-strong:",
            "--font-sans:",
        ] {
            assert!(BOARD_VARS.contains(name), "{name}");
        }
        assert!(!BOARD_VARS.ends_with(';') && !BOARD_VARS.contains('\n'));
    }

    #[test]
    fn a_page_is_the_hosts_whose_profile_its_path_names_else_the_pages_own() {
        let mut board = Board {
            local_host_id: Some("local".into()),
            ..Board::default()
        };
        // Not loaded: a profile no host has shown yet may still come.
        assert_eq!(plugin_host(&board, "p1/d/x/"), None);
        assert_eq!(plugin_host(&board, ""), Some("local".into()));
        board.loaded = true;
        assert_eq!(plugin_host(&board, "p1/d/x/"), Some("local".into()));
    }

    #[test]
    fn a_frame_moves_the_board_only_to_its_own_paths() {
        assert_eq!(board_path(&json!("/docs/p1")), Some("/docs/p1".into()));
        assert_eq!(board_path(&json!("//evil.example")), None);
        assert_eq!(board_path(&json!("https://evil.example/")), None);
        assert_eq!(board_path(&json!(3)), None);
    }
}
