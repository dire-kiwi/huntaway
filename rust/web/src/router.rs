//! The page's history for huntaway-client's router (apps/web/src/state/route.ts): `history.pushState` and
//! `replaceState`, with a plugin page's `from` kept in its entry's state, and `popstate` (the back and forward buttons)
//! taken back into the router. gpui_web has no history or location of its own.

use std::rc::Rc;

use huntaway_client::route::{History, Location, Router};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

/// The browser's history.
pub struct BrowserHistory;

fn window() -> web_sys::Window {
    web_sys::window().expect("a window")
}

/// The `from` a history entry's state keeps (`stateFrom`).
fn state_from(state: &JsValue) -> Option<String> {
    if !state.is_object() {
        return None;
    }
    js_sys::Reflect::get(state, &"from".into())
        .ok()?
        .as_string()
}

impl History for BrowserHistory {
    fn location(&self) -> Location {
        let w = window();
        let l = w.location();
        let state = w
            .history()
            .ok()
            .and_then(|h| h.state().ok())
            .unwrap_or(JsValue::NULL);
        Location {
            pathname: l.pathname().unwrap_or_else(|_| "/".into()),
            search: l.search().unwrap_or_default(),
            from: state_from(&state),
            hash: l.hash().unwrap_or_default(),
        }
    }

    fn go(&self, url: &str, from: Option<&str>, replace: bool) {
        let Ok(history) = window().history() else {
            return;
        };
        let state = match from {
            Some(f) => {
                let o = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&o, &"from".into(), &f.into());
                o.into()
            }
            None => JsValue::NULL,
        };
        let r = if replace {
            history.replace_state_with_url(&state, "", Some(url))
        } else {
            history.push_state_with_url(&state, "", Some(url))
        };
        if let Err(e) = r {
            web_sys::console::warn_1(&e);
        }
    }

    /// The router takes the entry gone back to from its `popstate` ([`router`]).
    fn back(&self) {
        if let Ok(history) = window().history() {
            let _ = history.back();
        }
    }
}

/// The page's router, following the back and forward buttons.
pub fn router() -> Router {
    let router = Router::new(Rc::new(BrowserHistory));
    let r = router.clone();
    let on_pop = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| r.sync());
    let _ = window().add_event_listener_with_callback("popstate", on_pop.as_ref().unchecked_ref());
    // For the page's life.
    on_pop.forget();
    router
}

/// Takes `name` off the page's query (`?token=`, once kept), leaving the rest and the history entry's state.
pub fn take_param(name: &str) {
    let w = window();
    let Ok(href) = w.location().href() else {
        return;
    };
    let Ok(url) = web_sys::Url::new(&href) else {
        return;
    };
    let params = url.search_params();
    if params.get(name).is_none() {
        return;
    }
    params.delete(name);
    let search = params.to_string().as_string().unwrap_or_default();
    let next = format!(
        "{}{}{}",
        url.pathname(),
        if search.is_empty() {
            String::new()
        } else {
            format!("?{search}")
        },
        url.hash()
    );
    if let Ok(history) = w.history() {
        let state = history.state().unwrap_or(JsValue::NULL);
        let _ = history.replace_state_with_url(&state, "", Some(&next));
    }
}
