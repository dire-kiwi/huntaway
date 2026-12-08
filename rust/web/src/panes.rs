//! The desktop app's own browser panes (HE-62): huntaway-ui's `webview::PaneHost` in the page. panes.js has the page's
//! side (each pane's `<webview>` in a layer over the canvas, its events, and the relay between the server's socket and
//! the preload's `paneDebugger`); this passes it what the view asks and sends its events to the pane's channel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures::FutureExt as _;
use futures::channel::mpsc::UnboundedSender;
use futures::future::LocalBoxFuture;
use gpui::{Bounds, Pixels};
use huntaway_ui::webview::{PaneEvent, PaneHost};
use serde_json::Value;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/panes.js")]
extern "C" {
    fn panes_install(emit: &Closure<dyn FnMut(u32, String, String)>);
    fn pane_bridge() -> bool;
    fn pane_open() -> u32;
    fn pane_proxy(proxy: &str);
    fn pane_load(id: u32, url: &str);
    #[allow(clippy::too_many_arguments)]
    fn pane_place(
        id: u32,
        shown: bool,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        cx: f32,
        cy: f32,
        cw: f32,
        ch: f32,
        invisible: bool,
    );
    fn pane_command(id: u32, command: &str);
    fn pane_relay(id: u32, url: &str);
    fn pane_close(id: u32);
    fn app_forwards() -> bool;
    #[wasm_bindgen(catch)]
    async fn app_forward(address: &str, port: f64, host: &str) -> Result<JsValue, JsValue>;
}

/// Forward port in the desktop app (HE-81, HE-154): its preload's `forwardPort`, which runs `tailcat forward`.
pub struct AppForwarder;

impl huntaway_ui::forward_port::PortForwarder for AppForwarder {
    fn forwards(&self) -> bool {
        app_forwards()
    }

    /// The app hands its browser pane out only where its board's server is this machine's.
    fn server_here(&self) -> bool {
        pane_bridge()
    }

    fn forward(
        &self,
        address: &str,
        port: i64,
        host: &str,
    ) -> LocalBoxFuture<'static, Result<String, String>> {
        let (address, host) = (address.to_owned(), host.to_owned());
        async move {
            let url = app_forward(&address, port as f64, &host)
                .await
                .map_err(crate::push::error_text)?;
            Ok(url.as_string().unwrap_or_default())
        }
        .boxed_local()
    }
}

type Senders = Rc<RefCell<HashMap<u32, UnboundedSender<PaneEvent>>>>;

pub struct WebPanes {
    senders: Senders,
}

/// A pane's event as panes.js gives it.
fn event(kind: &str, v: &Value) -> Option<PaneEvent> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let b = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    Some(match kind {
        "loading" => PaneEvent::Loading(b("on")),
        "navigated" => PaneEvent::Navigated(s("url")),
        "title" => PaneEvent::Title(s("title")),
        "nav" => PaneEvent::Nav {
            back: b("back"),
            forward: b("forward"),
        },
        "failed" => PaneEvent::Failed(s("message")),
        "attached" => PaneEvent::Attached,
        "relay" => PaneEvent::Relay {
            on: b("on"),
            problem: v.get("problem").and_then(Value::as_str).map(str::to_owned),
        },
        "relay-closed" => PaneEvent::RelayClosed,
        _ => return None,
    })
}

impl WebPanes {
    pub fn install() -> Rc<WebPanes> {
        let senders: Senders = Rc::default();
        let to = senders.clone();
        let emit = Closure::<dyn FnMut(u32, String, String)>::new(
            move |id: u32, kind: String, json: String| {
                let v: Value = huntaway_protocol::json_text::from_str(&json).unwrap_or(Value::Null);
                if let (Some(e), Some(tx)) = (event(&kind, &v), to.borrow().get(&id)) {
                    let _ = tx.unbounded_send(e);
                }
            },
        );
        panes_install(&emit);
        emit.forget();
        Rc::new(WebPanes { senders })
    }
}

impl PaneHost for WebPanes {
    fn bridge(&self) -> bool {
        pane_bridge()
    }

    fn open(&self, events: UnboundedSender<PaneEvent>) -> u64 {
        let id = pane_open();
        self.senders.borrow_mut().insert(id, events);
        id as u64
    }

    fn load(&self, id: u64, src: &str) {
        pane_load(id as u32, src);
    }

    fn place(&self, id: u64, at: Option<(Bounds<Pixels>, Bounds<Pixels>)>, invisible: bool) {
        let f = |p: Pixels| f32::from(p);
        match at {
            Some((b, c)) => pane_place(
                id as u32,
                true,
                f(b.origin.x),
                f(b.origin.y),
                f(b.size.width),
                f(b.size.height),
                f(c.origin.x),
                f(c.origin.y),
                f(c.size.width),
                f(c.size.height),
                invisible,
            ),
            None => pane_place(id as u32, false, 0., 0., 0., 0., 0., 0., 0., 0., invisible),
        }
    }

    fn command(&self, id: u64, command: &str) {
        pane_command(id as u32, command);
    }

    fn relay(&self, id: u64, url: &str) {
        pane_relay(id as u32, url);
    }

    fn proxy(&self, proxy: Option<&str>) {
        pane_proxy(proxy.unwrap_or(""));
    }

    fn close(&self, id: u64) {
        self.senders.borrow_mut().remove(&(id as u32));
        pane_close(id as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_as_panes_js_sends_them() {
        let v: Value = serde_json::json!({ "on": false, "problem": "not in this check" });
        assert_eq!(
            event("relay", &v),
            Some(PaneEvent::Relay {
                on: false,
                problem: Some("not in this check".into())
            })
        );
        assert_eq!(event("nope", &v), None);
    }
}
