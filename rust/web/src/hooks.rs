//! What the page does for the app beyond its canvas (HE-141): the board's colours on its root, the rejections nobody
//! caught, and which build it runs and its host serves.

use std::rc::Rc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{App, Entity};
use huntaway_ui::app::AppState;
use huntaway_ui::notices;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsError, JsValue};
use wasm_bindgen_futures::JsFuture;

pub fn install(cx: &mut App) {
    // The colours as the React page has them on its root, which a frame's page reads, and the browser's own bars
    // (`theme-color`, on a phone).
    huntaway_ui::tint::set_page_colors(cx, |colors| {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        if let Some(root) = doc
            .document_element()
            .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
        {
            for (name, value) in colors {
                let _ = root.style().set_property(&format!("--color-{name}"), value);
            }
        }
        if let Ok(Some(meta)) = doc.query_selector("meta[name=\"theme-color\"]") {
            let _ = meta.set_attribute("content", &colors[0].1);
        }
    });
    unhandled(cx);
}

/// A string field of a value, "" where it has none.
fn field(of: &JsValue, name: &str) -> String {
    js_sys::Reflect::get(of, &name.into())
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}

/// A call's tagged error that nobody caught (`unhandledrejection`) is said on the board's bar; other rejections stay in
/// the console (UnhandledErrors.tsx).
fn unhandled(cx: &mut App) {
    let (tx, mut failures) = mpsc::unbounded::<(String, String)>();
    let heard = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        let Ok(reason) = js_sys::Reflect::get(&e, &"reason".into()) else {
            return;
        };
        let tag = field(&reason, "_tag");
        if tag.is_empty() || tag == "Unauthorized" {
            return;
        }
        let _ = tx.unbounded_send((tag, field(&reason, "message")));
        e.prevent_default();
    });
    if let Some(w) = web_sys::window() {
        let _ = w
            .add_event_listener_with_callback("unhandledrejection", heard.as_ref().unchecked_ref());
    }
    heard.forget();
    cx.spawn(async move |cx| {
        while let Some((tag, message)) = failures.next().await {
            cx.update(|cx| notices::unhandled(&tag, &message, cx));
        }
    })
    .detach();
}

const BUILD: &str = "meta[name=\"huntaway-build\"]";

/// The build a page is, as rust/web/build.sh wrote into it; "" for another page (the React app's).
fn build_of(doc: &web_sys::Document) -> String {
    doc.query_selector(BUILD)
        .ok()
        .flatten()
        .and_then(|m| m.get_attribute("content"))
        .unwrap_or_default()
}

/// The build the host serves at `/` now, asked without the browser's cache.
async fn served_build() -> Result<String, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsError::new("no window"))?;
    let init = web_sys::RequestInit::new();
    init.set_cache(web_sys::RequestCache::NoStore);
    let answer: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init("/", &init))
        .await?
        .dyn_into()?;
    if !answer.ok() {
        return Ok(String::new());
    }
    let html = JsFuture::from(answer.text()?)
        .await?
        .as_string()
        .unwrap_or_default();
    let doc =
        web_sys::DomParser::new()?.parse_from_string(&html, web_sys::SupportedType::TextHtml)?;
    Ok(build_of(&doc))
}

/// Offers a reload once the host serves another build than this page runs: looked at as the window gets the focus back
/// or is shown again, beside what [`notices::follow_build`] does itself.
pub fn follow_build(app: &Entity<AppState>, cx: &mut App) {
    let loaded = web_sys::window()
        .and_then(|w| w.document())
        .map(|d| build_of(&d))
        .unwrap_or_default();
    let (tx, back) = mpsc::unbounded();
    crate::page::on_focus({
        let tx = tx.clone();
        move || {
            let _ = tx.unbounded_send(());
        }
    });
    let shown = app.read(cx).visible.clone();
    cx.spawn(async move |_| {
        let mut changes = shown.changes();
        while changes.next().await.is_some() {
            if shown.get() {
                let _ = tx.unbounded_send(());
            }
        }
    })
    .detach();
    let build = notices::UiBuild {
        loaded,
        served: Rc::new(|| Box::pin(async { served_build().await.unwrap_or_default() })),
    };
    notices::follow_build(build, back, app, cx);
}
