//! The board in the browser (HE-141): huntaway-ui on GPUI's web platform, drawing into the page's canvas.
//!
//! The page's query string picks what it shows:
//! - `server=<url>&token=<token>`: the board of a running server, over its HTTP RPC (`POST /api/rpc`), as `board.watch`
//!   and `plugins.list` give it; without `server`, the demo board (huntaway-ui's fixture).
//! - `now=<ms since the epoch>`: the time relative times count from, for screenshots that don't change with the clock.
//! - `backend=webgpu|webgl`: GPUI's renderer; by default WebGPU where the browser has it, else WebGL2.
//! - `page=markdown&doc=prose|code|more`: not the board but a Markdown fixture drawn by huntaway-markdown, the page
//!   `scripts/ui-compare.mjs` compares with apps/web/dev/markdown.html (G1.3).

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
    if param("page").as_deref() == Some("markdown") {
        markdown_page(backend, param("doc").unwrap_or_default());
        return;
    }
    let fixture = huntaway_ui::data::Fixture::parse(huntaway_ui::DEMO_FIXTURE)
        .expect("the demo fixture parses");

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

/// The app's assets and huntaway-markdown's (its italic fonts, its icons under `markdown/`).
struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match huntaway_markdown::asset(path) {
            Some(bytes) => Ok(Some(bytes)),
            None => huntaway_ui::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<gpui::SharedString>> {
        huntaway_ui::Assets.list(path)
    }
}

/// `?page=markdown`: a fixture of rust/markdown on the page the React component draws it on.
fn markdown_page(backend: gpui_platform::WebBackendPreference, doc: String) {
    use gpui::{AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
    gpui_platform::application_with_web_backend(backend)
        .with_assets(Assets)
        .run(move |cx| {
            if let Err(e) =
                huntaway_ui::load_fonts(cx).and_then(|()| huntaway_markdown::load_fonts(cx))
            {
                log::error!("failed to load the fonts: {e:#}");
            }
            huntaway_markdown::init(cx);
            let bounds = Bounds::centered(None, size(px(1600.), px(900.)), cx);
            let window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| huntaway_markdown::demo::DemoPage::new(&doc, cx)),
            );
            if let Ok(window) = window {
                let _ = window.update(cx, |page, _, cx| {
                    page.markdown.update(cx, |md, _| md.on_drawn(mark_drawn));
                });
            }
            cx.activate(true);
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
