//! What the page does for the app beyond its canvas (HE-141): the board's colours on its root.

use gpui::App;
use wasm_bindgen::JsCast as _;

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
}
