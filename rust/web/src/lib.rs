//! The board in the browser (HE-141): huntaway-ui on GPUI's web platform, drawing into the page's canvas, and the
//! browser's side of the React app (G0.3): routes over the History API (`router`), `localStorage` under the React
//! app's keys (`storage`), the title, the tab's icon, visibility and focus (`page`).
//!
//! The page's query string picks what it shows:
//! - `server=<url>`: the board of a running server, live, over its websocket (`ws(s)://<server>/api/rpc`, with
//!   `POST /api/rpc` as the fallback for calls), through huntaway-client; without it, the demo board (huntaway-ui's
//!   fixture).
//! - `token=<token>`: the board token, kept in `ia.token` as the React app keeps it and taken off the URL; without it,
//!   the kept one, or the one a board started with `--open-token` hands out.
//! - `now=<ms since the epoch>`: the time relative times count from, for screenshots that don't change with the clock.
//! - `backend=webgpu|webgl`: GPUI's renderer; by default WebGPU where the browser has it, else WebGL2.
//! - `page=inputs&state=<state>`: instead of the board, huntaway-editor's page of the React app's inputs (its
//!   `gallery`), to compare with rust/editor/parity/inputs.html.
//! - `page=gallery[&open=select|menu|modal]`: huntaway-widgets' gallery of every primitive (beside the React app's
//!   dev-only apps/web/gallery.html), with motion reduced so it stands still for a screenshot.
//! - `page=token`: the token screen.
//! - `page=task&task=<id or key>[&side]` (with `server`): the board with that task open over it (huntaway-ui's
//!   `task::page`, G3.1), until the board's shell opens tasks from its cards.
//! - `page=settings[&tab=<tab>]`, `page=settings&host=<id>`, `page=settings&project=<id>[&tab=<tab>]` (with
//!   `server`): the settings page, a host's page or a project's settings beside the board's sidebar (huntaway-ui's
//!   `settings::page`, G5.1/G5.2), until the shell opens them from its routes; `&open=profile|config` opens the
//!   first profile's or agent config's form over it.
//! - `page=markdown&doc=prose|code|more`: not the board but a Markdown fixture drawn by huntaway-markdown, the page
//!   `scripts/ui-compare.mjs` compares with apps/web/dev/markdown.html (G1.3).
//!
//! With `server`, the board shows once the host takes the token; while it refuses it (none kept, or a wrong one, and the
//! host hands none out), the token screen asks for one, keeps it and the board follows.
//!
//! `<body data-drawn="1">` once the board has drawn its data, and `data-updates="<n>"` counting the board's changes
//! since, for the scripts that screenshot it (scripts/ui-compare.mjs) and wait for a live change.

#![cfg(target_family = "wasm")]

mod extras; // G2.3/G2.4 hook
mod page;
mod router;
mod storage;

use std::rc::Rc;

use gpui::AppContext as _;
use huntaway_client::storage::Store;
use huntaway_client::{auth, page as board_page};
use wasm_bindgen::prelude::*;

fn params() -> Vec<(String, String)> {
    let search = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    huntaway_client::route::search_params(&search)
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
    let store = Store::new(Rc::new(storage::LocalStorage));
    // `?token=` once: kept, and taken off the URL (how the desktop shell and shared links sign in).
    let token = auth::initial_token(&store, param("token").as_deref());
    router::take_param("token");
    let server = param("server").map(|url| huntaway_client::runtime::rpc_ws_url(&url));
    let route = router::router();
    let tab = Rc::new(page::Tab::default());
    let fixture = huntaway_ui::data::Fixture::parse(huntaway_ui::DEMO_FIXTURE)
        .expect("the demo fixture parses");

    match param("page").as_deref() {
        Some("markdown") => {
            markdown_page(backend, param("doc").unwrap_or_default());
            return;
        }
        Some("gallery") => {
            let open = huntaway_widgets::gallery::Open::parse(&param("open").unwrap_or_default());
            gpui_platform::application_with_web_backend(backend)
                .with_assets(Assets)
                .run(move |cx| {
                    huntaway_widgets::set_reduced_motion(true);
                    huntaway_ui::open_window(cx, |window, cx| {
                        window.on_next_frame(|_, _| mark_drawn());
                        huntaway_widgets::gallery::Gallery::new(open, window, cx)
                    });
                });
            return;
        }
        // G3.1 hook (HE-141): `?page=task&task=<id>[&side]`, the route's task over the page, to compare with the React
        // task view until the board's shell opens tasks from its cards.
        Some("task") => {
            let Some(url) = server else { return };
            gpui_platform::application_with_web_backend(backend)
                .with_assets(Assets)
                .run(move |cx| {
                    if now_ms.is_some() {
                        huntaway_widgets::set_reduced_motion(true);
                    }
                    let client = huntaway_ui::live::connect(cx, url, token);
                    auth::start(&client, &store);
                    huntaway_ui::task::page::open(cx, client, route, Some(store), mark_drawn);
                });
            return;
        }
        // G5.1/G5.2 hook (HE-141): `?page=settings[&tab=<tab>|&host=<id>|&project=<id>[&tab=<tab>]]`, the settings
        // page beside the board's sidebar, to compare with the React one until the shell opens it from its routes.
        Some("settings") => {
            let Some(url) = server else { return };
            let http = param("server");
            let dialog = param("open");
            let view = match (param("host"), param("project")) {
                (Some(host_id), _) => huntaway_ui::settings::View::Host { host_id },
                (None, Some(project_id)) => huntaway_ui::settings::View::Project {
                    project_id,
                    tab: param("tab"),
                },
                _ => huntaway_ui::settings::View::Settings { tab: param("tab") },
            };
            gpui_platform::application_with_web_backend(backend)
                .with_assets(Assets)
                .run(move |cx| {
                    if now_ms.is_some() {
                        huntaway_widgets::set_reduced_motion(true);
                    }
                    let client = huntaway_ui::live::connect(cx, url, token);
                    auth::start(&client, &store);
                    huntaway_ui::settings::open(
                        cx,
                        client,
                        route,
                        Some(store),
                        view,
                        http,
                        dialog,
                        mark_drawn,
                    );
                });
            return;
        }
        Some("token") => {
            gpui_platform::application_with_web_backend(backend)
                .with_assets(Assets)
                .run(move |cx| {
                    huntaway_ui::open_window(cx, |window, cx| {
                        let mut screen = huntaway_ui::TokenScreen::new(window, cx);
                        screen.on_drawn(mark_drawn);
                        screen
                    });
                });
            return;
        }
        _ => {}
    }
    if param("page").as_deref() == Some("inputs") {
        let state = huntaway_editor::gallery::PageState::parse(&param("state").unwrap_or_default());
        gpui_platform::application_with_web_backend(backend)
            .with_assets(Assets)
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
        .with_assets(Assets)
        .run(move |cx| {
            let root = huntaway_ui::open_window(cx, |_, cx| {
                Root::new(cx.new(|_| huntaway_ui::BoardView::new(None, now_ms)))
            });
            let view = root.read(cx).board.clone();
            view.update(cx, |view, cx| {
                view.on_drawn(mark_drawn);
                if server.is_none() {
                    view.set_fixture(fixture, cx);
                }
            });
            let switches = extras::Switches::from(&params); // G2.3/G2.4 hook
            let Some(url) = server else {
                let demo: Option<serde_json::Value> =
                    serde_json::from_str(huntaway_ui::DEMO_FIXTURE).ok(); // G2.3/G2.4 hook
                extras::start(
                    &view,
                    None,
                    demo.map(|d| d["snapshot"].clone()),
                    now_ms,
                    switches,
                    mark_drawn,
                    cx,
                ); // G2.3/G2.4 hook
                return;
            };
            let client = huntaway_ui::live::connect(cx, url, token);
            extras::start(
                &view,
                Some(client.clone()),
                None,
                now_ms,
                switches,
                mark_drawn,
                cx,
            ); // G2.3/G2.4 hook
            auth::start(&client, &store);
            {
                let (c, s) = (client.clone(), store.clone());
                root.update(cx, |root, _| {
                    root.on_sign_in = Some(Box::new(move |token| auth::sign_in(&c, &s, token)));
                });
            }
            {
                let (c, s) = (client.clone(), store.clone());
                storage::on_change_elsewhere(move |key| {
                    // Another tab signed in or out.
                    if key.as_deref() == Some(huntaway_client::storage::TOKEN.0) {
                        auth::token_changed_elsewhere(&c, &s);
                    }
                    s.changed_elsewhere();
                });
            }
            {
                let c = client.clone();
                page::on_focus(move || c.window_focused());
            }
            // Followed for the page's life: what polls asks it (none on the board screen yet).
            std::mem::forget(page::visible());
            let mut updates = 0u64;
            let root_handle = root.downgrade();
            let async_cx = cx.to_async();
            huntaway_ui::live::follow(
                client,
                view,
                move |board| {
                    // The token screen while the host refuses the token, else the board.
                    let refused = board.authed == Some(false);
                    let root_handle = root_handle.clone();
                    async_cx.update(|cx| {
                        let _ = root_handle.update(cx, |root, cx| root.set_refused(refused, cx));
                    });
                    let active = board_page::active_for(board, &store, &route.route());
                    let count = if board_page::shows_count(&store) {
                        board_page::attention_count(board)
                    } else {
                        0
                    };
                    tab.set_title(&board_page::title(board, active.as_deref(), count));
                    tab.set_count(count);
                    if board.loaded {
                        updates += 1;
                        mark_updates(updates);
                    }
                },
                cx,
            );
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

fn body() -> Option<web_sys::HtmlElement> {
    web_sys::window()?.document()?.body()
}

/// `<body data-drawn="1">` once the board has drawn its data, for scripts/ui-compare.mjs to wait on.
fn mark_drawn() {
    if let Some(body) = body() {
        let _ = body.set_attribute("data-drawn", "1");
    }
}

/// `<body data-updates="n">`: how many times the live board has changed, for a script to wait on the next.
fn mark_updates(n: u64) {
    if let Some(body) = body() {
        let _ = body.set_attribute("data-updates", &n.to_string());
    }
}

/// What the token screen does with a token it's given.
type SignInFn = Box<dyn Fn(&str)>;

/// The page's root: the board, or the token screen over it while the host refuses the token.
struct Root {
    board: gpui::Entity<huntaway_ui::BoardView>,
    token: Option<gpui::Entity<huntaway_ui::TokenScreen>>,
    on_sign_in: Option<SignInFn>,
}

impl Root {
    fn new(board: gpui::Entity<huntaway_ui::BoardView>) -> Self {
        Self {
            board,
            token: None,
            on_sign_in: None,
        }
    }

    fn set_refused(&mut self, refused: bool, cx: &mut gpui::Context<Self>) {
        if refused == self.token.is_some() {
            return;
        }
        if !refused {
            self.token = None;
            cx.notify();
            return;
        }
        let Some(window) = cx.windows().first().copied() else {
            return;
        };
        let this = cx.entity().downgrade();
        let _ = window.update(cx, |_, window, cx| {
            let screen = cx.new(|cx| {
                let mut screen = huntaway_ui::TokenScreen::new(window, cx);
                screen.on_drawn(mark_drawn);
                screen
            });
            let signed = this.clone();
            cx.subscribe(&screen, move |_, huntaway_ui::token::SignIn(token), cx| {
                let _ = signed.update(cx, |root, _| {
                    if let Some(sign_in) = &root.on_sign_in {
                        sign_in(token);
                    }
                });
            })
            .detach();
            let _ = this.update(cx, |root, cx| {
                root.token = Some(screen);
                cx.notify();
            });
        });
    }
}

impl gpui::Render for Root {
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::prelude::*;
        match &self.token {
            Some(screen) => gpui::div().size_full().child(screen.clone()),
            None => gpui::div().size_full().child(self.board.clone()),
        }
    }
}
