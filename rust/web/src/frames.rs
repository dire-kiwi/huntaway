//! The frames layer (HE-141, G3.3; docs/plan/rust/02-ui.md, Frames): huntaway-ui's `frames::FrameHost` in the page.
//! Each frame is a real `<iframe>` in a layer over the canvas, inside a box at the part of it that shows (its clip), the
//! frame placed in it where GPUI laid its element out. A frame not drawn in a frame of its scope is hidden
//! (`visibility: hidden`, so its document stays loaded), and its scope's going takes it out of the page.
//!
//! The page's `message` events are read here: a frame's height (`iaHtmlHeight`), Escape in it (`iaKey`), a link it asks
//! the board to open (`iaOpen`: opened at once after the user's own click in the frame, as htmlFrame.ts'
//! `followsFrameInput` says, else passed to the view, which asks), and the wheel turned over it (`iaWheel`, which the
//! board's scripts in the frame post): sent on to the canvas at the same point, so a page in a thread doesn't stop the
//! thread scrolling under the pointer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui::{Bounds, Pixels, SharedString};
use huntaway_ui::frames::{FrameDoc, FrameEvent, FrameHost, FramePlace};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

/// How long a user activation lasts in Chromium (5s), and a little more (htmlFrame.ts' `ACTIVATION_MS`).
const ACTIVATION_MS: f64 = 5500.;

struct Frame {
    clip: web_sys::HtmlElement,
    iframe: web_sys::HtmlIFrameElement,
    doc: FrameDoc,
    /// Where it was last put, in CSS pixels of the page.
    at: Option<FramePlace>,
    shown: bool,
}

struct Scope {
    events: UnboundedSender<(SharedString, FrameEvent)>,
    frames: HashMap<SharedString, Frame>,
    placed: HashSet<SharedString>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    scopes: HashMap<u64, Scope>,
    layer: Option<web_sys::HtmlElement>,
}

/// The page's frames: see the module.
#[derive(Default)]
pub struct WebFrames {
    inner: RefCell<Inner>,
    /// When the user last used the board itself (a pointer or key in its document), `performance.now()`.
    board_input: Cell<f64>,
    /// Whether the page's user activation has been seen to lapse since the board's last input: until it has, an
    /// activation may still be the board's own, carried on by keys the user typed for the board into a frame that took
    /// the focus (which the board doesn't see), however long ago the board's input was.
    lapsed: Cell<bool>,
    /// Whether a check for the lapse is waiting.
    watching: Cell<bool>,
}

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0., |p| p.now())
}

/// The canvas GPUI draws in, and where it is in the page.
fn canvas() -> Option<(web_sys::HtmlElement, f32, f32)> {
    let el: web_sys::HtmlElement = document()?
        .query_selector("canvas")
        .ok()??
        .dyn_into()
        .ok()?;
    let r = el.get_bounding_client_rect();
    Some((el, r.left() as f32, r.top() as f32))
}

fn style(el: &web_sys::HtmlElement, css: &str) {
    let _ = el.set_attribute("style", css);
}

impl WebFrames {
    /// The page's frames, listening for what they say.
    pub fn install() -> Rc<WebFrames> {
        let frames = Rc::new(WebFrames {
            board_input: Cell::new(f64::NEG_INFINITY),
            lapsed: Cell::new(true),
            ..Default::default()
        });
        let Some(window) = web_sys::window() else {
            return frames;
        };
        {
            let weak = Rc::downgrade(&frames);
            let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e| {
                if let Some(f) = weak.upgrade() {
                    f.message(&e);
                }
            });
            let _ = window
                .add_event_listener_with_callback("message", on_message.as_ref().unchecked_ref());
            on_message.forget();
        }
        // The board's own input (trackBoardInput): the user's click in a frame activates the board too.
        for kind in ["pointerdown", "pointerup", "touchend", "keydown"] {
            let weak = Rc::downgrade(&frames);
            let note = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                if e.is_trusted()
                    && let Some(f) = weak.upgrade()
                {
                    f.board_input.set(now());
                    f.lapsed.set(false);
                    WebFrames::watch_lapse(&f, ACTIVATION_MS);
                }
            });
            let _ = window.add_event_listener_with_callback_and_bool(
                kind,
                note.as_ref().unchecked_ref(),
                true,
            );
            note.forget();
        }
        frames
    }

    fn layer(inner: &mut Inner) -> Option<web_sys::HtmlElement> {
        if let Some(l) = &inner.layer {
            return Some(l.clone());
        }
        let doc = document()?;
        let layer: web_sys::HtmlElement = doc.create_element("div").ok()?.dyn_into().ok()?;
        let _ = layer.set_attribute("data-frames", "");
        style(
            &layer,
            "position:fixed;left:0;top:0;width:0;height:0;overflow:visible;z-index:1;pointer-events:none",
        );
        doc.body()?.append_child(&layer).ok()?;
        inner.layer = Some(layer.clone());
        Some(layer)
    }

    fn make(layer: &web_sys::HtmlElement, id: &str, doc: &FrameDoc) -> Option<Frame> {
        let d = document()?;
        let clip: web_sys::HtmlElement = d.create_element("div").ok()?.dyn_into().ok()?;
        // Which frame it is, for the accessibility mirror: a frame its node asks for (`data-frame-slot`) is moved into
        // the node's element, so a check finds it inside the dialog it's in (a11y.js).
        let _ = clip.set_attribute("data-frame-id", id);
        style(
            &clip,
            "position:absolute;overflow:hidden;pointer-events:auto;visibility:hidden",
        );
        let iframe: web_sys::HtmlIFrameElement =
            d.create_element("iframe").ok()?.dyn_into().ok()?;
        Self::load(&iframe, doc);
        clip.append_child(&iframe).ok()?;
        layer.append_child(&clip).ok()?;
        Some(Frame {
            clip,
            iframe,
            doc: doc.clone(),
            at: None,
            shown: false,
        })
    }

    fn load(iframe: &web_sys::HtmlIFrameElement, doc: &FrameDoc) {
        let _ = iframe.set_attribute("title", &doc.title);
        let _ = iframe.set_attribute("sandbox", &doc.sandbox);
        let _ = iframe.set_attribute("referrerpolicy", &doc.referrer_policy);
        if !doc.allow.is_empty() {
            let _ = iframe.set_attribute("allow", &doc.allow);
        }
        if doc.src.is_empty() {
            iframe.set_srcdoc(&doc.srcdoc);
        } else {
            iframe.set_src(&doc.src);
        }
    }

    /// Tells the frame's scope when the pointer goes over the frame and off it.
    fn hover(
        iframe: &web_sys::HtmlIFrameElement,
        events: UnboundedSender<(SharedString, FrameEvent)>,
        id: SharedString,
    ) {
        for (kind, over) in [("pointerenter", true), ("pointerleave", false)] {
            let (events, id) = (events.clone(), id.clone());
            let f = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                let _ = events.unbounded_send((id.clone(), FrameEvent::Hover(over)));
            });
            let _ = iframe.add_event_listener_with_callback(kind, f.as_ref().unchecked_ref());
            f.forget();
        }
    }

    /// Tells the frame's scope each time its document has loaded (the iframe's `load`).
    fn loaded(
        iframe: &web_sys::HtmlIFrameElement,
        events: UnboundedSender<(SharedString, FrameEvent)>,
        id: SharedString,
    ) {
        let f = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            let _ = events.unbounded_send((id.clone(), FrameEvent::Loaded));
        });
        let _ = iframe.add_event_listener_with_callback("load", f.as_ref().unchecked_ref());
        f.forget();
    }

    /// The frame (its scope and id) whose window, or a window in it a few levels down, is `source`.
    fn frame_of(&self, source: &JsValue, nested: bool) -> Option<(u64, SharedString)> {
        let inner = self.inner.borrow();
        let mut w = source.clone();
        for _ in 0..if nested { 4 } else { 1 } {
            if w.is_null() || w.is_undefined() {
                return None;
            }
            for (scope, s) in &inner.scopes {
                for (id, f) in &s.frames {
                    if let Some(cw) = f.iframe.content_window()
                        && js_sys::Object::is(&cw, &w)
                    {
                        return Some((*scope, id.clone()));
                    }
                }
            }
            let parent = js_sys::Reflect::get(&w, &"parent".into()).unwrap_or(JsValue::NULL);
            if js_sys::Object::is(&parent, &w) {
                return None;
            }
            w = parent;
        }
        None
    }

    fn send(&self, scope: u64, id: SharedString, event: FrameEvent) {
        if let Some(s) = self.inner.borrow().scopes.get(&scope) {
            let _ = s.events.unbounded_send((id, event));
        }
    }

    fn message(&self, e: &web_sys::MessageEvent) {
        let data = e.data();
        if !data.is_object() {
            return;
        }
        let get = |k: &str| js_sys::Reflect::get(&data, &k.into()).unwrap_or(JsValue::UNDEFINED);
        let source = e.source().map_or(JsValue::NULL, JsValue::from);
        if let Some(url) = get("iaOpen").as_string() {
            let Some((scope, id)) = self.frame_of(&source, true) else {
                return;
            };
            // G5.5: a plugin page's link to the board's own page opens in the board (PluginFrame.tsx).
            if let Some(path) = self.board_path(scope, &id, &url) {
                self.send(
                    scope,
                    id,
                    FrameEvent::Board {
                        path,
                        by_user: user_active(),
                    },
                );
                return;
            }
            if !openable(&url) {
                return;
            }
            let active = user_active();
            if active && self.follows_frame_input(scope, &id) {
                if let Some(w) = web_sys::window() {
                    let _ = w.open_with_url_and_target_and_features(
                        &url,
                        "_blank",
                        "noopener,noreferrer",
                    );
                }
            } else if active {
                self.send(
                    scope,
                    id,
                    FrameEvent::Open {
                        url,
                        by_user: false,
                    },
                );
            }
            return;
        }
        let Some((scope, id)) = self.frame_of(&source, false) else {
            return;
        };
        let plugin = get("iaPlugin");
        if plugin.is_object() {
            let message = js_sys::JSON::stringify(&plugin)
                .ok()
                .and_then(|s| s.as_string())
                .and_then(|s| huntaway_protocol::json_text::from_str(&s).ok());
            if let Some(message) = message {
                let by_user = user_active();
                self.send(scope, id, FrameEvent::Plugin { message, by_user });
            }
            return;
        }
        if let Some(h) = get("iaHtmlHeight").as_f64() {
            self.send(scope, id, FrameEvent::Height(h as f32));
        } else if get("iaKey").as_string().as_deref() == Some("Escape") {
            self.send(scope, id, FrameEvent::Escape);
        } else if let Some(wheel) = get("iaWheel").dyn_ref::<js_sys::Array>() {
            self.wheel(scope, &id, wheel);
        } else if let Some(y) = get("iaScroll").as_f64() {
            self.send(scope, id, FrameEvent::Scroll(y as f32));
        } else if let (Some(diagram), Some(source)) =
            (get("iaDiagram").as_string(), get("source").as_string())
        {
            self.send(
                scope,
                id,
                FrameEvent::Diagram {
                    id: diagram,
                    source,
                },
            );
        }
    }

    /// A link `url` of frame `id` that is the board's own page, in a frame whose board links are the board's: its path
    /// with its query and hash.
    fn board_path(&self, scope: u64, id: &SharedString, url: &str) -> Option<String> {
        let inner = self.inner.borrow();
        let f = inner.scopes.get(&scope)?.frames.get(id)?;
        if !f.doc.board_links {
            return None;
        }
        let at = web_sys::Url::new(url).ok()?;
        let origin = web_sys::window()?.location().origin().ok()?;
        (at.origin() == origin).then(|| format!("{}{}{}", at.pathname(), at.search(), at.hash()))
    }

    /// Looks, `after` ms from now and each second after that, for the page's activation to have lapsed (once at a time).
    fn watch_lapse(frames: &Rc<WebFrames>, after: f64) {
        if frames.watching.replace(true) && after >= ACTIVATION_MS {
            return;
        }
        let weak = Rc::downgrade(frames);
        let check = Closure::once_into_js(move || {
            let Some(f) = weak.upgrade() else {
                return;
            };
            if user_active() {
                WebFrames::watch_lapse(&f, 1000.);
            } else {
                f.lapsed.set(true);
                f.watching.set(false);
            }
        });
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
                check.unchecked_ref(),
                after as i32,
            );
        }
    }

    /// Whether the board has the user's activation from their own click or key in the frame (`followsFrameInput`),
    /// and, unlike htmlFrame.ts, only once the activation has lapsed since the board's last input (`lapsed`).
    fn follows_frame_input(&self, scope: u64, id: &SharedString) -> bool {
        let inner = self.inner.borrow();
        let Some(f) = inner.scopes.get(&scope).and_then(|s| s.frames.get(id)) else {
            return false;
        };
        let focused = document()
            .and_then(|d| d.active_element())
            .is_some_and(|a| js_sys::Object::is(&a, &f.iframe));
        focused && self.lapsed.get() && now() - self.board_input.get() > ACTIVATION_MS
    }

    /// The wheel turned over a frame: the same wheel on the canvas, where the pointer is.
    fn wheel(&self, scope: u64, id: &SharedString, w: &js_sys::Array) {
        let n = |i: u32| w.get(i).as_f64().unwrap_or(0.);
        let inner = self.inner.borrow();
        let Some(f) = inner.scopes.get(&scope).and_then(|s| s.frames.get(id)) else {
            return;
        };
        let r = f.iframe.get_bounding_client_rect();
        let Some((canvas, _, _)) = canvas() else {
            return;
        };
        let init = web_sys::WheelEventInit::new();
        init.set_delta_x(n(0));
        init.set_delta_y(n(1));
        init.set_delta_mode(n(2) as u32);
        init.set_client_x((r.left() + n(3)) as i32);
        init.set_client_y((r.top() + n(4)) as i32);
        init.set_bubbles(true);
        init.set_cancelable(true);
        if let Ok(ev) = web_sys::WheelEvent::new_with_event_init_dict("wheel", &init) {
            let _ = canvas.dispatch_event(&ev);
        }
    }
}

/// Whether the page has the user's activation now (`navigator.userActivation.isActive`).
fn user_active() -> bool {
    let Some(w) = web_sys::window() else {
        return false;
    };
    let nav = w.navigator();
    js_sys::Reflect::get(&nav, &"userActivation".into())
        .ok()
        .filter(|a| a.is_object())
        .and_then(|a| js_sys::Reflect::get(&a, &"isActive".into()).ok())
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Whether a frame may ask for `url`: a web or mail link (htmlFrame.ts' `openable`).
fn openable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("mailto:")
}

impl FrameHost for WebFrames {
    fn open_scope(&self, events: UnboundedSender<(SharedString, FrameEvent)>) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next += 1;
        let id = inner.next;
        inner.scopes.insert(
            id,
            Scope {
                events,
                frames: HashMap::new(),
                placed: HashSet::new(),
            },
        );
        id
    }

    fn begin(&self, scope: u64) {
        if let Some(s) = self.inner.borrow_mut().scopes.get_mut(&scope) {
            s.placed.clear();
        }
    }

    fn place(&self, scope: u64, id: &SharedString, doc: &FrameDoc, place: &FramePlace) {
        let mut inner = self.inner.borrow_mut();
        let Some(layer) = Self::layer(&mut inner) else {
            return;
        };
        let Some(s) = inner.scopes.get_mut(&scope) else {
            return;
        };
        s.placed.insert(id.clone());
        if !s.frames.contains_key(id) {
            let Some(f) = Self::make(&layer, id, doc) else {
                return;
            };
            Self::hover(&f.iframe, s.events.clone(), id.clone());
            Self::loaded(&f.iframe, s.events.clone(), id.clone());
            s.frames.insert(id.clone(), f);
        }
        let Some(f) = s.frames.get_mut(id) else {
            return;
        };
        if f.doc != *doc {
            Self::load(&f.iframe, doc);
            f.doc = doc.clone();
        }
        let (ox, oy) = canvas().map_or((0., 0.), |(_, x, y)| (x, y));
        let moved = |b: &Bounds<Pixels>| {
            Bounds::new(
                gpui::point(b.origin.x + gpui::px(ox), b.origin.y + gpui::px(oy)),
                b.size,
            )
        };
        let at = FramePlace {
            bounds: moved(&place.bounds),
            clip: moved(&place.clip),
            zoom: place.zoom,
            cutouts: place.cutouts.iter().map(moved).collect(),
        };
        if f.at.as_ref() == Some(&at) && f.shown {
            return;
        }
        let p = |v: Pixels| f32::from(v);
        let (b, c) = (&at.bounds, &at.clip);
        style(
            &f.clip,
            &format!(
                "position:absolute;overflow:hidden;pointer-events:none;left:{}px;top:{}px;width:{}px;height:{}px",
                p(c.origin.x),
                p(c.origin.y),
                p(c.size.width),
                p(c.size.height)
            ),
        );
        // The frame where its element is, in the clip's box; zoomed, it's laid out smaller and scaled up to fill it.
        let z = if at.zoom > 0. { at.zoom } else { 1. };
        let (left, top) = (p(b.origin.x) - p(c.origin.x), p(b.origin.y) - p(c.origin.y));
        let mut css = format!(
            "position:absolute;display:block;border:0;background:transparent;pointer-events:auto;color-scheme:{};left:{left}px;top:{top}px;width:{}px;height:{}px;transform-origin:0 0;transform:scale({z})",
            f.doc.color_scheme,
            p(b.size.width) / z,
            p(b.size.height) / z,
        );
        if !at.cutouts.is_empty() {
            // The frame's box, then each cut out of it, the even-odd rule leaving them out (in the frame's own,
            // unscaled pixels).
            let (w, h) = (p(b.size.width) / z, p(b.size.height) / z);
            let mut poly = format!("0 0,{w}px 0,{w}px {h}px,0 {h}px,0 0");
            for cut in &at.cutouts {
                let x0 = (p(cut.origin.x) - p(b.origin.x)) / z;
                let y0 = (p(cut.origin.y) - p(b.origin.y)) / z;
                let (x1, y1) = (x0 + p(cut.size.width) / z, y0 + p(cut.size.height) / z);
                poly.push_str(&format!(
                    ",{x0}px {y0}px,{x1}px {y0}px,{x1}px {y1}px,{x0}px {y1}px,{x0}px {y0}px,0 0"
                ));
            }
            css.push_str(&format!(";clip-path:polygon(evenodd,{poly})"));
        }
        style(f.iframe.unchecked_ref(), &css);
        f.at = Some(at);
        f.shown = true;
    }

    fn end(&self, scope: u64) {
        let mut inner = self.inner.borrow_mut();
        let Some(s) = inner.scopes.get_mut(&scope) else {
            return;
        };
        for (id, f) in s.frames.iter_mut() {
            if f.shown && !s.placed.contains(id) {
                let _ = f.clip.style().set_property("visibility", "hidden");
                f.shown = false;
            }
        }
    }

    fn download_bytes(&self, name: &str, mime: &str, bytes: &[u8]) {
        let Some(doc) = document() else { return };
        let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
        let props = web_sys::BlobPropertyBag::new();
        props.set_type(mime);
        let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &props) else {
            return;
        };
        let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
            return;
        };
        if let Ok(a) = doc.create_element("a") {
            let _ = a.set_attribute("href", &url);
            let _ = a.set_attribute("download", name);
            if let Some(a) = a.dyn_ref::<web_sys::HtmlElement>() {
                a.click();
            }
        }
        let _ = web_sys::Url::revoke_object_url(&url);
    }

    fn post(&self, scope: u64, id: &SharedString, message: &str) {
        let inner = self.inner.borrow();
        let Some(f) = inner.scopes.get(&scope).and_then(|s| s.frames.get(id)) else {
            return;
        };
        if let (Some(w), Ok(m)) = (f.iframe.content_window(), js_sys::JSON::parse(message)) {
            let _ = w.post_message(&m, "*");
        }
    }

    fn remove(&self, scope: u64, id: &SharedString) {
        let mut inner = self.inner.borrow_mut();
        if let Some(f) = inner
            .scopes
            .get_mut(&scope)
            .and_then(|s| s.frames.remove(id))
        {
            f.clip.remove();
        }
    }

    fn close(&self, scope: u64) {
        if let Some(s) = self.inner.borrow_mut().scopes.remove(&scope) {
            for f in s.frames.values() {
                f.clip.remove();
            }
        }
    }
}
