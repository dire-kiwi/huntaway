//! The page's `localStorage` as huntaway-client's key-value store, under the React app's keys, so switching UIs keeps
//! the token, preferences and drafts; and the `storage` event (another tab changed a key).

use huntaway_client::storage::KeyValue;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

/// `window.localStorage`. Storage may throw (a browser that blocks it): then nothing is kept, as in the React app.
pub struct LocalStorage;

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

impl KeyValue for LocalStorage {
    fn get(&self, key: &str) -> Option<String> {
        storage()?.get_item(key).ok().flatten()
    }

    fn set(&self, key: &str, value: Option<&str>) {
        self.try_set(key, value);
    }

    fn try_set(&self, key: &str, value: Option<&str>) -> bool {
        let Some(s) = storage() else { return false };
        match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        }
        .is_ok()
    }
}

/// `window.sessionStorage`: what lasts for the tab (a board's filters).
pub struct SessionStorage;

fn session() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok().flatten()
}

impl KeyValue for SessionStorage {
    fn get(&self, key: &str) -> Option<String> {
        session()?.get_item(key).ok().flatten()
    }

    fn set(&self, key: &str, value: Option<&str>) {
        let Some(s) = session() else { return };
        let _ = match value {
            Some(v) => s.set_item(key, v),
            None => s.remove_item(key),
        };
    }
}

/// Calls `f` with the key another tab changed (`None`: it cleared them all), for the page's life.
pub fn on_change_elsewhere(f: impl Fn(Option<String>) + 'static) {
    let Some(w) = web_sys::window() else { return };
    let listener = Closure::<dyn FnMut(web_sys::StorageEvent)>::new(
        move |e: web_sys::StorageEvent| f(e.key()),
    );
    let _ = w.add_event_listener_with_callback("storage", listener.as_ref().unchecked_ref());
    listener.forget();
}
