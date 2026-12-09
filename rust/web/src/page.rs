//! What the page shows of the board outside its canvas, as the React app does (layout/notifier.ts, state/visibility.ts):
//! the window's title, the count of tasks that need attention on the tab's icon, whether the page is shown, and the
//! window getting the focus back.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use huntaway_client::Observable;
use huntaway_client::page::badge_label;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

/// The tab's icon: its `<link>`, the address and type the page gave it, and its image once loaded.
struct Icon {
    link: web_sys::HtmlLinkElement,
    href: String,
    kind: String,
    image: Option<web_sys::HtmlImageElement>,
}

/// The tab's title and icon.
#[derive(Default)]
pub struct Tab {
    icon: RefCell<Option<Icon>>,
    drawn: Cell<Option<usize>>,
}

impl Tab {
    pub fn set_title(&self, title: &str) {
        if let Some(d) = document()
            && d.title() != title
        {
            d.set_title(title);
        }
    }

    /// The tab's icon with a badge of `n` on it (or as it was, for 0).
    pub fn set_count(self: &Rc<Self>, n: usize) {
        if self.drawn.get() == Some(n) {
            return;
        }
        self.drawn.set(Some(n));
        crate::push::set_badge_count(n); // the desktop app's
        if self.icon.borrow().is_none() {
            let Some(link) = document()
                .and_then(|d| d.query_selector("link[rel=\"icon\"]").ok().flatten())
                .and_then(|e| e.dyn_into::<web_sys::HtmlLinkElement>().ok())
            else {
                return;
            };
            let (href, kind) = (link.href(), link.type_());
            *self.icon.borrow_mut() = Some(Icon {
                link,
                href: href.clone(),
                kind,
                image: None,
            });
            if let Ok(image) = web_sys::HtmlImageElement::new() {
                let me = Rc::downgrade(self);
                let img = image.clone();
                let loaded = Closure::once_into_js(move || {
                    if let Some(tab) = me.upgrade() {
                        if let Some(icon) = tab.icon.borrow_mut().as_mut() {
                            icon.image = Some(img);
                        }
                        let n = tab.drawn.get().unwrap_or(0);
                        tab.draw(n);
                    }
                });
                image.set_onload(Some(loaded.unchecked_ref()));
                image.set_src(&href);
            }
        }
        self.draw(n);
    }

    fn draw(&self, n: usize) {
        let icon = self.icon.borrow();
        let Some(Icon {
            link,
            href,
            kind,
            image,
        }) = icon.as_ref()
        else {
            return;
        };
        if n == 0 {
            link.set_type(kind);
            link.set_href(href);
            return;
        }
        let Some(image) = image else { return };
        let Some(canvas) = document()
            .and_then(|d| d.create_element("canvas").ok())
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        else {
            return;
        };
        canvas.set_width(64);
        canvas.set_height(64);
        let Some(ctx) = canvas
            .get_context("2d")
            .ok()
            .flatten()
            .and_then(|c| c.dyn_into::<web_sys::CanvasRenderingContext2d>().ok())
        else {
            return;
        };
        let _ = ctx.draw_image_with_html_image_element_and_dw_and_dh(image, 0., 0., 64., 64.);
        let label = badge_label(n);
        ctx.begin_path();
        let _ = ctx.arc(42., 42., 22., 0., std::f64::consts::TAU);
        ctx.set_fill_style_str("#f59e0b");
        ctx.fill();
        ctx.set_line_width(4.);
        ctx.set_stroke_style_str("#0b0b0e");
        ctx.stroke();
        ctx.set_fill_style_str("#0b0b0e");
        let size = match label.len() {
            3.. => 18,
            2 => 24,
            _ => 30,
        };
        ctx.set_font(&format!("bold {size}px system-ui, sans-serif"));
        ctx.set_text_align("center");
        ctx.set_text_baseline("middle");
        let _ = ctx.fill_text(&label, 42., 44.);
        if let Ok(url) = canvas.to_data_url_with_type("image/png") {
            link.set_type("image/png");
            link.set_href(&url);
        }
    }
}

/// Whether the page is shown now (`document.visibilityState`), following `visibilitychange`: what polls only while
/// someone can see it asks this.
pub fn visible() -> Observable<bool> {
    let now =
        || document().is_none_or(|d| d.visibility_state() == web_sys::VisibilityState::Visible);
    let shown = Observable::new(now());
    if let Some(d) = document() {
        let s = shown.clone();
        let changed = Closure::<dyn FnMut()>::new(move || s.set_if_changed(now()));
        let _ = d
            .add_event_listener_with_callback("visibilitychange", changed.as_ref().unchecked_ref());
        changed.forget();
    }
    shown
}

/// Calls `f` each time the window gets the focus back (what reads queries again on focus).
pub fn on_focus(f: impl Fn() + 'static) {
    let Some(w) = web_sys::window() else { return };
    let focused = Closure::<dyn FnMut()>::new(f);
    let _ = w.add_event_listener_with_callback("focus", focused.as_ref().unchecked_ref());
    focused.forget();
}
