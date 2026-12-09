//! The client's platform in the browser: the page's `WebSocket`, `fetch` for the HTTP fallback, and `setTimeout`
//! (gpui_web has HTTP only, no websockets: docs/plan/rust/02-ui.md, The gaps).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::runtime::{Connector, HttpPost, Runtime, Socket, SocketEvent};

fn js_err(e: JsValue) -> String {
    e.as_string()
        .or_else(|| js_sys::JSON::stringify(&e).ok().and_then(|s| s.as_string()))
        .unwrap_or_else(|| "unknown error".into())
}

/// `n` random bytes from the page's `crypto.getRandomValues` (a webhook's signing secret); none if it has none.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let array = js_sys::Uint8Array::new_with_length(n as u32);
    let filled = js_sys::Reflect::get(&js_sys::global(), &"crypto".into())
        .ok()
        .and_then(|crypto| {
            js_sys::Reflect::get(&crypto, &"getRandomValues".into())
                .ok()?
                .dyn_into::<js_sys::Function>()
                .ok()?
                .call1(&crypto, &array)
                .ok()
        })
        .is_some();
    if filled { array.to_vec() } else { Vec::new() }
}

/// Resolves after `duration`, on the page's `setTimeout`.
pub fn sleep(duration: Duration) -> LocalBoxFuture<'static, ()> {
    let (tx, rx) = oneshot::channel::<()>();
    let tx = RefCell::new(Some(tx));
    let callback = Closure::once_into_js(move || {
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send(());
        }
    });
    if let Some(w) = web_sys::window() {
        let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
            callback.unchecked_ref(),
            duration.as_millis().min(i32::MAX as u128) as i32,
        );
    }
    Box::pin(async move {
        let _ = rx.await;
    })
}

/// A runtime on the page's own event loop (`spawn_local`, `setTimeout`, `Date.now`), for a page without GPUI.
pub struct WebRuntime;

impl Runtime for WebRuntime {
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        wasm_bindgen_futures::spawn_local(task);
    }

    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        sleep(duration)
    }

    fn now_ms(&self) -> i64 {
        js_sys::Date::now() as i64
    }
}

/// Opens the page's `WebSocket`s.
pub struct WebConnector;

/// A page's socket with its callbacks. Dropping it (the session let the connection go, or gave up opening it) takes the
/// callbacks off first, since the browser may still call them, and closes it.
struct Held {
    ws: web_sys::WebSocket,
    _open: Closure<dyn FnMut(web_sys::Event)>,
    _message: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _close: Closure<dyn FnMut(web_sys::CloseEvent)>,
    _error: Closure<dyn FnMut(web_sys::Event)>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close_with_code(1000);
    }
}

impl Connector for WebConnector {
    fn connect(&self, url: &str) -> LocalBoxFuture<'static, Result<Socket, String>> {
        let url = url.to_owned();
        Box::pin(async move {
            let ws = web_sys::WebSocket::new(&url).map_err(js_err)?;
            ws.set_binary_type(web_sys::BinaryType::Arraybuffer);
            let (incoming, events) = mpsc::unbounded::<SocketEvent>();
            let (opened_tx, opened) = oneshot::channel::<Result<(), String>>();
            let opened_tx = Rc::new(RefCell::new(Some(opened_tx)));
            let open = {
                let tx = opened_tx.clone();
                Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                    if let Some(tx) = tx.borrow_mut().take() {
                        let _ = tx.send(Ok(()));
                    }
                })
            };
            let message = {
                let incoming = incoming.clone();
                Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
                    let data = e.data();
                    let event = if let Some(text) = data.as_string() {
                        SocketEvent::Text(text)
                    } else if let Ok(buffer) = data.dyn_into::<js_sys::ArrayBuffer>() {
                        SocketEvent::Binary(js_sys::Uint8Array::new(&buffer).to_vec())
                    } else {
                        return;
                    };
                    let _ = incoming.unbounded_send(event);
                })
            };
            let close = {
                let (incoming, tx) = (incoming.clone(), opened_tx.clone());
                Closure::<dyn FnMut(web_sys::CloseEvent)>::new(move |e: web_sys::CloseEvent| {
                    let why = format!("closed ({}) {}", e.code(), e.reason());
                    if let Some(tx) = tx.borrow_mut().take() {
                        let _ = tx.send(Err(why.clone()));
                    }
                    let _ = incoming.unbounded_send(SocketEvent::Closed(why));
                    incoming.close_channel();
                })
            };
            // An error is followed by a close, which says why.
            let error = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {});
            ws.set_onopen(Some(open.as_ref().unchecked_ref()));
            ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
            ws.set_onclose(Some(close.as_ref().unchecked_ref()));
            ws.set_onerror(Some(error.as_ref().unchecked_ref()));
            let held = Held {
                ws,
                _open: open,
                _message: message,
                _close: close,
                _error: error,
            };
            match opened.await {
                Ok(Ok(())) => {}
                Ok(Err(why)) => return Err(format!("{url}: {why}")),
                Err(_) => return Err(format!("{url}: the socket went")),
            }
            let (send, text) = mpsc::unbounded::<String>();
            let (binary, bytes) = mpsc::unbounded::<Vec<u8>>();
            wasm_bindgen_futures::spawn_local(async move {
                let ws = &held.ws;
                // Each kind in order; both senders gone ends it.
                let mut outgoing =
                    futures::stream::select(text.map(Ok::<_, Vec<u8>>), bytes.map(Err));
                while let Some(frame) = outgoing.next().await {
                    // A socket closing (the host went away) takes nothing more: the browser would log each frame sent
                    // to it as an error. Its close event still comes to the session, which drops it.
                    if ws.ready_state() != web_sys::WebSocket::OPEN {
                        continue;
                    }
                    let sent = match frame {
                        Ok(line) => ws.send_with_str(&line),
                        Err(data) => ws.send_with_u8_array(&data),
                    };
                    if sent.is_err() {
                        break;
                    }
                }
                // The session dropped the connection: `held` goes, and closes it.
            });
            Ok(Socket {
                send,
                binary,
                events,
            })
        })
    }
}

/// POSTs with the page's `fetch`.
pub struct WebHttp;

impl HttpPost for WebHttp {
    fn post(&self, url: &str, body: String) -> LocalBoxFuture<'static, Result<String, String>> {
        let url = url.to_owned();
        Box::pin(async move {
            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_body(&JsValue::from_str(&body));
            let headers = web_sys::Headers::new().map_err(js_err)?;
            headers
                .set("content-type", "application/ndjson")
                .map_err(js_err)?;
            init.set_headers(&headers);
            let request = web_sys::Request::new_with_str_and_init(&url, &init).map_err(js_err)?;
            let window = web_sys::window().ok_or("no window")?;
            let response: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
                .await
                .map_err(js_err)?
                .dyn_into()
                .map_err(js_err)?;
            let text = JsFuture::from(response.text().map_err(js_err)?)
                .await
                .map_err(js_err)?;
            let text = text.as_string().unwrap_or_default();
            if !response.ok() {
                return Err(format!("HTTP {}: {text}", response.status()));
            }
            Ok(text)
        })
    }
}
