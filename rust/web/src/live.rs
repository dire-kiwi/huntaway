//! The board of a running server, over its HTTP RPC: Effect RPC's NDJSON protocol on `POST <server>/api/rpc` with the
//! board's token (docs/plan/05-protocol.md). `board.watch` streams its `hello` and snapshot first, then events: the
//! snapshot is read and the stream cancelled (live updates are for later).

use gpui::{App, Entity};
use huntaway_ui::{BoardView, data::Fixture};
use serde_json::{Value, json};
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

/// Loads the board into `view`; if the server refuses the token, forgets it and shows the token screen instead.
pub fn load(
    view: Entity<BoardView>,
    url: String,
    token: String,
    now_ms: Option<i64>,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let result = board(&url, &token).await;
        if matches!(&result, Err(e) if e.ends_with("HTTP 401")) {
            crate::forget_token();
            cx.update(|cx| {
                if let Some(window) = cx.windows().first().copied() {
                    let _ = window.update(cx, |_, window, cx| {
                        window.replace_root(cx, crate::token_screen(url.clone(), now_ms));
                    });
                }
            });
            return;
        }
        cx.update(|cx| {
            view.update(cx, |view, cx| match result {
                Ok(fixture) => view.set_fixture(fixture, cx),
                Err(e) => {
                    web_sys::console::error_1(
                        &format!("couldn't load the board from {url}: {e}").into(),
                    );
                    view.set_error(format!("Couldn't load the board from {url}: {e}"), cx)
                }
            })
        })
    })
    .detach();
}

async fn board(url: &str, token: &str) -> Result<Fixture, String> {
    let snapshot = call(url, token, "board.watch", json!({}), |v| {
        v["type"] == "snapshot"
    })
    .await?;
    let plugins = call(url, token, "plugins.list", Value::Null, |_| false).await?;
    serde_json::from_value(json!({ "snapshot": snapshot, "plugins": plugins }))
        .map_err(|e| e.to_string())
}

fn js_err(e: JsValue) -> String {
    e.as_string()
        .or_else(|| js_sys::JSON::stringify(&e).ok().and_then(|s| s.as_string()))
        .unwrap_or_else(|| "unknown error".into())
}

/// Calls `method`, and answers its success, or for a stream the first value that `wanted` picks (cancelling the rest).
async fn call(
    url: &str,
    token: &str,
    method: &str,
    payload: Value,
    wanted: impl Fn(&Value) -> bool,
) -> Result<Value, String> {
    let body =
        json!({ "_tag": "Request", "id": "1", "tag": method, "payload": payload, "headers": [] })
            .to_string()
            + "\n";
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&JsValue::from_str(&body));
    let headers = web_sys::Headers::new().map_err(js_err)?;
    headers
        .set("content-type", "application/ndjson")
        .map_err(js_err)?;
    headers
        .set("authorization", &format!("Bearer {token}"))
        .map_err(js_err)?;
    init.set_headers(&headers);
    let request = web_sys::Request::new_with_str_and_init(
        &format!("{}/api/rpc", url.trim_end_matches('/')),
        &init,
    )
    .map_err(js_err)?;
    let window = web_sys::window().ok_or("no window")?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_err)?
        .dyn_into()
        .map_err(js_err)?;
    if !response.ok() {
        return Err(format!("{method}: HTTP {}", response.status()));
    }
    let reader: web_sys::ReadableStreamDefaultReader = response
        .body()
        .ok_or("no body")?
        .get_reader()
        .dyn_into()
        .map_err(|e| js_err(e.into()))?;
    let mut buffer = Vec::new();
    loop {
        let chunk = JsFuture::from(reader.read()).await.map_err(js_err)?;
        let done = js_sys::Reflect::get(&chunk, &"done".into())
            .map_err(js_err)?
            .is_truthy();
        if done {
            return Err(format!("{method}: the stream ended without an answer"));
        }
        let bytes: js_sys::Uint8Array = js_sys::Reflect::get(&chunk, &"value".into())
            .map_err(js_err)?
            .dyn_into()
            .map_err(js_err)?;
        buffer.extend(bytes.to_vec());
        while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=end).collect();
            let message: Value = serde_json::from_slice(&line).map_err(|e| e.to_string())?;
            match message["_tag"].as_str() {
                Some("Chunk") => {
                    if let Some(found) = message["values"]
                        .as_array()
                        .and_then(|vs| vs.iter().find(|v| wanted(v)))
                    {
                        let _ = JsFuture::from(reader.cancel()).await;
                        return Ok(found.clone());
                    }
                }
                Some("Exit") => {
                    let exit = &message["exit"];
                    return if exit["_tag"] == "Success" {
                        Ok(exit["value"].clone())
                    } else {
                        Err(format!("{method} failed: {}", exit["cause"]))
                    };
                }
                _ => {}
            }
        }
    }
}
