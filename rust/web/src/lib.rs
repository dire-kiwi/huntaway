//! The board in the browser (HE-141): huntaway-ui on GPUI's web platform, drawing into the page's canvas.
//!
//! The page's query string picks what it shows:
//! - `server=<url>&token=<token>`: the board of a running server, over its HTTP RPC (`POST /api/rpc`), as `board.watch`
//!   and `plugins.list` give it; without `server`, the demo board (huntaway-ui's fixture).
//! - `now=<ms since the epoch>`: the time relative times count from, for screenshots that don't change with the clock.
//! - `backend=webgpu|webgl`: GPUI's renderer; by default WebGPU where the browser has it, else WebGL2.
//! - `page=gallery[&open=select|menu|modal]`: huntaway-widgets' gallery of every primitive (beside the React app's
//!   dev-only apps/web/gallery.html), with motion reduced so it stands still for a screenshot.
//! - `page=token`: the token screen.
//!
//! With `server` and no `token`, the token kept in this browser (`localStorage["ia.token"]`, as the web UI keeps it) is
//! used; without one, or when the server refuses it, the token screen asks for one, keeps it and shows the board.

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
    let server = param("server");
    let token = param("token")
        .filter(|t| !t.is_empty())
        .or_else(stored_token);
    let page = param("page").unwrap_or_default();
    let open = param("open").unwrap_or_default();

    gpui_platform::application_with_web_backend(backend)
        .with_assets(huntaway_ui::Assets)
        .run(move |cx| match page.as_str() {
            "gallery" => {
                huntaway_widgets::set_reduced_motion(true);
                let open = huntaway_widgets::gallery::Open::parse(&open);
                huntaway_ui::open_window(cx, |window, cx| {
                    window.on_next_frame(|_, _| mark_drawn());
                    huntaway_widgets::gallery::Gallery::new(open, window, cx)
                });
            }
            "token" => {
                huntaway_ui::open_window(cx, |window, cx| {
                    let mut screen = huntaway_ui::TokenScreen::new(window, cx);
                    screen.on_drawn(mark_drawn);
                    screen
                });
            }
            _ => match (server, token) {
                (Some(url), Some(token)) => board(cx, url, token, now_ms),
                (Some(url), None) => ask_token(cx, url, now_ms),
                (None, _) => {
                    let fixture = huntaway_ui::data::Fixture::parse(huntaway_ui::DEMO_FIXTURE)
                        .expect("the demo fixture parses");
                    let view = huntaway_ui::open_board_window(cx, None, now_ms);
                    view.update(cx, |view, cx| {
                        view.on_drawn(mark_drawn);
                        view.set_fixture(fixture, cx);
                    });
                }
            },
        });
}

/// The board of the server at `url`, read with `token`; the token screen if the server refuses it.
fn board(cx: &mut gpui::App, url: String, token: String, now_ms: Option<i64>) {
    let view = huntaway_ui::open_board_window(cx, None, now_ms);
    view.update(cx, |view, _| view.on_drawn(mark_drawn));
    live::load(view, url, token, now_ms, cx);
}

/// The token screen, then the board of the server at `url` with the token it's given (kept in this browser).
fn ask_token(cx: &mut gpui::App, url: String, now_ms: Option<i64>) {
    huntaway_ui::open_window(cx, token_screen(url, now_ms));
}

/// Builds the token screen for the server at `url`: once it's given a token, it keeps it and shows the board in its
/// place.
pub(crate) fn token_screen(
    url: String,
    now_ms: Option<i64>,
) -> impl FnOnce(
    &mut gpui::Window,
    &mut gpui::Context<huntaway_ui::TokenScreen>,
) -> huntaway_ui::TokenScreen {
    move |window, cx| {
        let mut screen = huntaway_ui::TokenScreen::new(window, cx);
        screen.on_drawn(mark_drawn);
        cx.subscribe_in(
            &cx.entity(),
            window,
            move |_,
                  _,
                  huntaway_ui::token::SignIn(token): &huntaway_ui::token::SignIn,
                  window,
                  cx| {
                store_token(token);
                let view =
                    window.replace_root(cx, |_, _| huntaway_ui::BoardView::new(None, now_ms));
                view.update(cx, |view, _| view.on_drawn(mark_drawn));
                live::load(view, url.clone(), token.clone(), now_ms, cx);
            },
        )
        .detach();
        screen
    }
}

/// The web UI's key for the token (state/auth.ts's `TOKEN_KEY`).
const TOKEN_KEY: &str = "ia.token";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn stored_token() -> Option<String> {
    storage()?
        .get_item(TOKEN_KEY)
        .ok()
        .flatten()
        .filter(|t| !t.is_empty())
}

fn store_token(token: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(TOKEN_KEY, token);
    }
}

/// Forgets the kept token, which the server refused.
pub(crate) fn forget_token() {
    if let Some(s) = storage() {
        let _ = s.remove_item(TOKEN_KEY);
    }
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
