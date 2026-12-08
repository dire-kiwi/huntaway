//! Frames (HE-141, G3.3; docs/plan/rust/02-ui.md, Frames): pages of HTML the board doesn't draw itself (an agent's HTML
//! page in a thread; later plugin pages, documents and the browser pane) shown in real `<iframe>`s over GPUI's canvas.
//!
//! A view lays a [`frame`] element out where the page goes; each frame it draws tells the platform's [`FrameHost`]
//! where the element is and what of it shows (its bounds, cut by the content masks around it, in window pixels), and
//! the host moves and clips the iframe to match. The frames are grouped in a [`FrameScope`], the view's: the scope's
//! element ([`FrameScope::wrap`]) goes round everything the frames may be in, so after each frame of the window it lays
//! out, the host hides the scope's frames that weren't drawn (a row scrolled out of a list), and when the view goes,
//! its frames go with it. A frame is made once (its document loads once) and kept, hidden, while it isn't drawn.
//!
//! The web build's host is rust/web's `frames` ([`set_host`] at start). Natively there is none: [`available`] is false,
//! and a view shows what it shows instead (an HTML page offers to open in the browser).
//!
//! What the frames say back (their height, a link to open, Escape) comes as [`FrameEvent`]s on the scope's channel.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, SharedString, Style, Styled, Window,
};

/// A frame's document and how it's sandboxed: what the React app sets on its `<iframe>`.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameDoc {
    /// `srcdoc`.
    pub srcdoc: SharedString,
    /// G5.5: `src`, a page loaded from an address rather than `srcdoc` (a Space's viewer); empty for `srcdoc`.
    pub src: SharedString,
    /// G5.5: `allow`, the features the page may use (`clipboard-read; fullscreen`…); empty for none.
    pub allow: SharedString,
    /// `title`.
    pub title: SharedString,
    /// `sandbox` (e.g. `allow-scripts allow-forms`).
    pub sandbox: SharedString,
    /// `referrerpolicy`.
    pub referrer_policy: SharedString,
    /// The `color-scheme` the frame is given (`dark`).
    pub color_scheme: SharedString,
    /// G5.5: the board's own links in it (same origin) go to its view ([`FrameEvent::Board`]) rather than a new tab,
    /// and what its bridge posts (`iaPlugin`) comes as [`FrameEvent::Plugin`]: a plugin's page.
    pub board_links: bool,
}

impl FrameDoc {
    /// A page of HTML in a sandbox of its own: scripts and forms, nothing else (an agent's HTML page).
    pub fn sandboxed(srcdoc: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            srcdoc: srcdoc.into(),
            src: "".into(),
            allow: "".into(),
            title: title.into(),
            sandbox: "allow-scripts allow-forms".into(),
            referrer_policy: "no-referrer".into(),
            color_scheme: "dark".into(),
            board_links: false,
        }
    }

    /// A plugin's page (PluginFrame.tsx): `sandbox="allow-scripts"` and nothing else, its board links the board's.
    pub fn plugin(srcdoc: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            srcdoc: srcdoc.into(),
            src: "".into(),
            allow: "".into(),
            title: title.into(),
            sandbox: "allow-scripts".into(),
            referrer_policy: "".into(),
            color_scheme: "dark".into(),
            board_links: true,
        }
    }

    /// G5.5: the page at `src`, in `sandbox`, allowed `allow` (a Space's viewer: HostSpaces.tsx's `SpaceViewer`).
    pub fn url(
        src: impl Into<SharedString>,
        title: impl Into<SharedString>,
        sandbox: impl Into<SharedString>,
        allow: impl Into<SharedString>,
    ) -> Self {
        Self {
            srcdoc: "".into(),
            src: src.into(),
            allow: allow.into(),
            title: title.into(),
            sandbox: sandbox.into(),
            referrer_policy: "".into(),
            color_scheme: "dark".into(),
            board_links: false,
        }
    }
}

/// What a frame said, by the messages the board's scripts in it post to the page (`fitFrame`, `linksInNewTabs`,
/// `escapeToBoard`).
#[derive(Clone, Debug, PartialEq)]
pub enum FrameEvent {
    /// `iaHtmlHeight`: how tall its document is.
    Height(f32),
    /// `iaOpen`: a link it asks the board to open, and whether the user's own click in the frame asked (else the board
    /// asks before it opens it).
    Open { url: String, by_user: bool },
    /// `iaKey: "Escape"`: Escape pressed in it, which the page didn't take.
    Escape,
    /// The pointer went over the frame (true) or off it: the canvas under it doesn't see it there.
    Hover(bool),
    /// G5.5: a link to the board's own page (`path`, with its query) in a frame whose board links are the board's, and
    /// whether the user's own click in the frame asked.
    Board { path: String, by_user: bool },
    /// G5.5: what a plugin page's bridge posted (`iaPlugin`: `call`, `navigate`, `openTask`, `height`), and whether
    /// the page has the user's activation.
    Plugin {
        message: serde_json::Value,
        by_user: bool,
    },
    /// Its document has loaded (the iframe's `load`).
    Loaded,
    /// `iaScroll`: where a document's page is scrolled to (htmlFrame.ts' `keepPlace`), to put it back after a reload.
    Scroll(f32),
    /// `iaDiagram`: a plan's `<ia-diagram>` asks the board to draw its Mermaid `source` (planTheme.ts' `iaDiagrams`);
    /// the answer goes back to the frame under `id`.
    Diagram { id: String, source: String },
}

/// Where a frame is drawn: window pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct FramePlace {
    /// Where its element is.
    pub bounds: Bounds<Pixels>,
    /// The part of it that shows (the content masks round it).
    pub clip: Bounds<Pixels>,
    /// Its page drawn this many times its size (CSS `zoom`): the frame is `bounds` over the canvas either way.
    pub zoom: f32,
    /// Parts of it GPUI draws over (a toolbar on it): cut out of the frame, so the canvas shows and takes the pointer
    /// there.
    pub cutouts: Vec<Bounds<Pixels>>,
}

/// The platform's side of the frames: rust/web's DOM layer.
pub trait FrameHost {
    /// A new scope, whose frames' events go to `events` (with the frame's id).
    fn open_scope(&self, events: UnboundedSender<(SharedString, FrameEvent)>) -> u64;
    /// The scope's frames are about to be laid out again.
    fn begin(&self, scope: u64);
    /// Frame `id` of `scope`, placed `at`: made from `doc` the first time (and again if `doc` changes), shown, moved
    /// and clipped.
    fn place(&self, scope: u64, id: &SharedString, doc: &FrameDoc, at: &FramePlace);
    /// Hides the scope's frames that weren't placed since [`FrameHost::begin`].
    fn end(&self, scope: u64);
    /// Takes the scope's frames out of the page.
    fn close(&self, scope: u64);
    /// Takes frame `id` of `scope` out of the page (a page the view has left, as React unmounts its frame).
    fn remove(&self, _scope: u64, _id: &SharedString) {}
    /// Saves `text` as a file named `name` of type `mime` (the browser's download).
    fn download(&self, name: &str, mime: &str, text: &str) {
        self.download_bytes(name, mime, text.as_bytes());
    }
    /// Saves `bytes` so (a picture).
    fn download_bytes(&self, name: &str, mime: &str, bytes: &[u8]);
    /// Posts `message` (JSON) to frame `id` of `scope`'s window (a plugin call's answer, the plugin's events).
    fn post(&self, _scope: u64, _id: &SharedString, _message: &str) {}
}

/// Saves `text` as a download, where there's a host to (the web build). Whether it could.
pub fn download(cx: &App, name: &str, mime: &str, text: &str) -> bool {
    match host(cx) {
        Some(h) => {
            h.download(name, mime, text);
            true
        }
        None => false,
    }
}

/// [`download`] of `bytes`.
pub fn download_bytes(cx: &App, name: &str, mime: &str, bytes: &[u8]) -> bool {
    match host(cx) {
        Some(h) => {
            h.download_bytes(name, mime, bytes);
            true
        }
        None => false,
    }
}

struct Host(Rc<dyn FrameHost>);

impl gpui::Global for Host {}

/// Sets the platform's frame host (the web build's, at start).
pub fn set_host(cx: &mut App, host: Rc<dyn FrameHost>) {
    cx.set_global(Host(host));
}

/// Whether frames can be shown here (the web build); natively they can't.
pub fn available(cx: &App) -> bool {
    cx.has_global::<Host>()
}

fn host(cx: &App) -> Option<Rc<dyn FrameHost>> {
    cx.try_global::<Host>().map(|h| h.0.clone())
}

thread_local! {
    /// The scopes being laid out, innermost last.
    static SCOPES: RefCell<Vec<(u64, Rc<dyn FrameHost>)>> = const { RefCell::new(Vec::new()) };
}

/// A view's frames: see the module.
pub struct FrameScope {
    id: Cell<Option<u64>>,
    host: Option<Rc<dyn FrameHost>>,
}

impl FrameScope {
    /// A scope on the platform's host (none natively), and the channel its frames' events come on.
    pub fn new(cx: &App) -> (Rc<Self>, UnboundedReceiver<(SharedString, FrameEvent)>) {
        let (tx, rx) = unbounded();
        (Self::sending(cx, tx), rx)
    }

    /// A scope whose frames' events go to `events` (with another scope's, say).
    pub fn sending(cx: &App, events: UnboundedSender<(SharedString, FrameEvent)>) -> Rc<Self> {
        let host = host(cx);
        let id = host.as_ref().map(|h| h.open_scope(events));
        Rc::new(Self {
            id: Cell::new(id),
            host,
        })
    }

    /// Posts `message` to frame `id`'s window, where there's a host.
    pub fn post(&self, id: &SharedString, message: &serde_json::Value) {
        if let (Some(host), Some(scope)) = (&self.host, self.id.get()) {
            host.post(scope, id, &message.to_string());
        }
    }

    /// Takes frame `id` out of the page: it isn't kept, hidden, as a frame not drawn is (its document goes).
    pub fn remove(&self, id: &SharedString) {
        if let (Some(host), Some(scope)) = (&self.host, self.id.get()) {
            host.remove(scope, id);
        }
    }

    /// The scope's element round `child`, everything its frames may be drawn in.
    pub fn wrap(self: &Rc<Self>, child: impl IntoElement) -> ScopeElement {
        ScopeElement {
            scope: self.clone(),
            child: Some(child.into_any_element()),
        }
    }
}

impl Drop for FrameScope {
    fn drop(&mut self) {
        if let (Some(host), Some(id)) = (&self.host, self.id.take()) {
            host.close(id);
        }
    }
}

/// [`FrameScope::wrap`]'s element.
pub struct ScopeElement {
    scope: Rc<FrameScope>,
    child: Option<AnyElement>,
}

impl Element for ScopeElement {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self.child.take().expect("laid out once");
        let id = child.request_layout(window, cx);
        (id, child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        let open = match (&self.scope.host, self.scope.id.get()) {
            (Some(host), Some(id)) => Some((id, host.clone())),
            _ => None,
        };
        if let Some((id, host)) = &open {
            host.begin(*id);
            SCOPES.with(|s| s.borrow_mut().push((*id, host.clone())));
        }
        child.prepaint(window, cx);
        if let Some((id, host)) = open {
            SCOPES.with(|s| s.borrow_mut().pop());
            host.end(id);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

/// A frame: `id` (unique in its scope) showing `doc`, laid out by its style (`w_full().h(…)`) and drawn by the host
/// over the canvas where it is. It draws nothing itself.
pub fn frame(id: impl Into<SharedString>, doc: FrameDoc) -> FrameElement {
    FrameElement {
        id: id.into(),
        doc,
        zoom: 1.,
        cutouts: Vec::new(),
        window_cutouts: Vec::new(),
        style: gpui::StyleRefinement::default(),
    }
}

/// [`frame`]'s element.
pub struct FrameElement {
    id: SharedString,
    doc: FrameDoc,
    zoom: f32,
    /// What's cut out of it: (top, right, width, height) from its top right corner.
    cutouts: Vec<(f32, f32, f32, f32)>,
    /// What's cut out of it, in window pixels.
    window_cutouts: Vec<Bounds<Pixels>>,
    style: gpui::StyleRefinement,
}

impl FrameElement {
    /// Its page drawn `zoom` times its size.
    pub fn zoom(mut self, zoom: f32) -> Self {
        self.zoom = zoom;
        self
    }

    /// Cuts a box `width` by `height`, `top` below its top and `right` in from its right, out of the frame (for what
    /// GPUI draws over it).
    pub fn cutout_top_right(mut self, top: f32, right: f32, width: f32, height: f32) -> Self {
        self.cutouts.push((top, right, width, height));
        self
    }

    /// Cuts `bounds` (window pixels: what GPUI draws over the frame, as last laid out) out of the frame, where it
    /// overlaps it.
    pub fn cutout(mut self, bounds: Bounds<Pixels>) -> Self {
        self.window_cutouts.push(bounds);
        self
    }
}

impl Styled for FrameElement {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        &mut self.style
    }
}

impl Element for FrameElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.refine(&self.style);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        let clip = bounds.intersect(&window.content_mask().bounds);
        if clip.size.width <= Pixels::ZERO || clip.size.height <= Pixels::ZERO {
            return;
        }
        let cutouts = self
            .cutouts
            .iter()
            .map(|&(top, right, w, h)| {
                Bounds::new(
                    gpui::point(
                        bounds.origin.x + bounds.size.width - gpui::px(right + w),
                        bounds.origin.y + gpui::px(top),
                    ),
                    gpui::size(gpui::px(w), gpui::px(h)),
                )
            })
            .chain(
                self.window_cutouts
                    .iter()
                    .map(|c| c.intersect(&bounds))
                    .filter(|c| c.size.width > Pixels::ZERO && c.size.height > Pixels::ZERO),
            )
            .collect();
        let at = FramePlace {
            bounds,
            clip,
            zoom: self.zoom,
            cutouts,
        };
        SCOPES.with(|s| {
            if let Some((scope, host)) = s.borrow().last() {
                host.place(*scope, &self.id, &self.doc, &at);
            }
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

use gpui::Refineable as _;
