//! The board in the browser (HE-141): huntaway-ui on GPUI's web platform, drawing into the page's canvas.
//!
//! The page's query string picks what it shows:
//! - `server=<url>&token=<token>`: the board of a running server, over its HTTP RPC (`POST /api/rpc`), as `board.watch`
//!   and `plugins.list` give it; without `server`, the demo board (huntaway-ui's fixture).
//! - `now=<ms since the epoch>`: the time relative times count from, for screenshots that don't change with the clock.
//! - `backend=webgpu|webgl`: GPUI's renderer; by default WebGPU where the browser has it, else WebGL2.
//! - `page=inputs&state=<state>`: instead of the board, huntaway-editor's page of the React app's inputs (its
//!   `gallery`), to compare with rust/editor/parity/inputs.html.

#![cfg(target_family = "wasm")]

mod live;

use wasm_bindgen::prelude::*;

fn params() -> Vec<(String, String)> {
    let search = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    search
        .trim_start_matches('?')
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let decode = |s: &str| {
                js_sys::decode_uri_component(&s.replace('+', " "))
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_else(|| s.to_string())
            };
            (decode(k), decode(v))
        })
        .collect()
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    let params = params();
    let param = |name: &str| {
        params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let backend = match param("backend").as_deref() {
        Some("webgpu") => gpui_platform::WebBackendPreference::WebGpu,
        Some("webgl") => gpui_platform::WebBackendPreference::WebGl,
        _ => gpui_platform::WebBackendPreference::Auto,
    };
    let now_ms = param("now").and_then(|n| n.parse().ok());
    let server = param("server").map(|url| (url, param("token").unwrap_or_default()));
    let fixture = huntaway_ui::data::Fixture::parse(huntaway_ui::DEMO_FIXTURE)
        .expect("the demo fixture parses");

    if param("page").as_deref() == Some("inputs") {
        let state = huntaway_editor::gallery::PageState::parse(&param("state").unwrap_or_default());
        gpui_platform::application_with_web_backend(backend)
            .with_assets(huntaway_ui::Assets)
            .run(move |cx| {
                if let Err(e) = huntaway_ui::load_fonts(cx) {
                    web_sys::console::error_1(&format!("failed to load the fonts: {e:#}").into());
                }
                let size = web_sys::window()
                    .map(|w| {
                        let get = |v: Result<wasm_bindgen::JsValue, _>| {
                            v.ok().and_then(|v| v.as_f64()).unwrap_or(900.) as f32
                        };
                        (get(w.inner_width()), get(w.inner_height()))
                    })
                    .unwrap_or((900., 700.));
                let page = huntaway_editor::gallery::open_inputs_window(
                    cx,
                    state,
                    gpui::px(size.0),
                    gpui::px(size.1),
                );
                page.update(cx, |page, _| page.on_drawn(mark_drawn));
            });
        return;
    }

    gpui_platform::application_with_web_backend(backend)
        .with_assets(huntaway_ui::Assets)
        .run(move |cx| {
            let view = huntaway_ui::open_board_window(cx, None, now_ms);
            view.update(cx, |view, cx| {
                view.on_drawn(mark_drawn);
                if server.is_none() {
                    view.set_fixture(fixture, cx);
                }
            });
            if let Some((url, token)) = server {
                live::load(view, url, token, cx);
            }
        });
}

/// `<body data-drawn="1">` once the board has drawn its data, for scripts/ui-compare.mjs to wait on.
fn mark_drawn() {
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let _ = body.set_attribute("data-drawn", "1");
    }
}
