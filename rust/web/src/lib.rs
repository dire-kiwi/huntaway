//! The board in the browser (HE-141): huntaway-ui on GPUI's web platform, drawing into the page's canvas, and the
//! browser's side of the React app (G0.3): routes over the History API (`router`), `localStorage` under the React
//! app's keys (`storage`), the title, the tab's icon, visibility and focus (`page`).
//!
//! The page's query string picks what it shows:
//! - `server=<url>`: the board of a running server, live, over its websocket (`ws(s)://<server>/api/rpc`, with
//!   `POST /api/rpc` as the fallback for calls), through huntaway-client; without it, the host the page was served by
//!   (its origin, over HTTP(S): a host serves this build at `/`, G6.3). A server of another origin than the page's
//!   only with its own `?token=` (huntaway-client's `auth::PageServer`): the token this browser keeps is never sent
//!   there, and nothing that server hands out is kept; without one, `server` is ignored. A host serves the page with
//!   `connect-src 'self'`, so only a page served elsewhere (scripts/ui-compare.mjs's) reaches another server at all.
//! - `fixture`: the demo board (huntaway-ui's fixture) rather than a server's.
//! - `token=<token>`: the board token, kept in `ia.token` as the React app keeps it (for the page's own host) and taken
//!   off the URL; without it, the kept one, or the one a board started with `--open-token` hands out.
//! - `now=<ms since the epoch>`: the time relative times count from, for screenshots that don't change with the clock.
//! - `backend=webgpu|webgl`: GPUI's renderer; by default WebGPU where the browser has it, else WebGL2.
//! - `page=inputs&state=<state>[&a11y=1]`: instead of the board, huntaway-editor's page of the React app's inputs (its
//!   `gallery`), to compare with rust/editor/parity/inputs.html; `a11y=1` puts the accessibility mirror over it.
//! - `page=gallery[&open=select|menu|modal]`: huntaway-widgets' gallery of every primitive (beside the React app's
//!   dev-only apps/web/gallery.html), with motion reduced so it stands still for a screenshot.
//! - `page=token`: the token screen.
//! - `page=task&task=<id or key>[&side][&tab=terminal][&browser][&desktop]` (with `server`): the board with that task open over it (huntaway-ui's
//!   `task::page`, G3.1), until the board's shell opens tasks from its cards. `&tab=changes|code` opens it on that
//!   tab; the Changes tab takes `&layout=split`, `&file=<path>` (the file picked), `&scroll=<px>` and
//!   `&comment=<path>:<line>:<note>` (a comment added on the line), the Code tab `&open=<path>` (G4.1, G4.2).
//! - `page=thread&task=<id or key>[&still=1]`: a task's thread on `server` (huntaway-ui's `ThreadView`), the page
//!   `scripts/ui-compare.mjs` compares with the React task page's thread (G3.2).
//! - `scrollbars=0`: threads without their scrollbar, on any page, as headless Chromium draws the React page.
//! - `page=markdown&doc=prose|code|more`: not the board but a Markdown fixture drawn by huntaway-markdown, the page
//!   `scripts/ui-compare.mjs` compares with apps/web/dev/markdown.html (G1.3).
//!
//! With `server`, the board shows once the host takes the token; while it refuses it (none kept, or a wrong one, and the
//! host hands none out), the token screen asks for one, keeps it and the board follows.
//!
//! `<body data-drawn="1">` once the board has drawn its data, and `data-updates="<n>"` counting the board's changes
//! since, for the scripts that screenshot it (scripts/ui-compare.mjs) and wait for a live change.

#![cfg(target_family = "wasm")]

mod a11y; // G0.3: the accessibility mirror
mod composer; // G3.4 hook
mod extras; // G2.3/G2.4 hook
mod frames; // G3.3: iframes over the canvas
mod hooks; // HE-141: what the page does for the app beyond its canvas
mod mermaid; // G4.3: Mermaid diagrams by the page's mermaid.js
mod page;
mod panes; // HE-62: the desktop app's own browser panes
mod push; // R7.11: notifications and Web Push
mod router;
mod storage;
mod window; // HE-140: the desktop app's window, which the top bars move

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

/// G6.3: back to the React app, which the host serves to a page whose `huntaway_ui` cookie says `react`
/// (Settings → Experiments' "Use the new UI", switched off).
fn use_old_ui() {
    let Some(window) = web_sys::window() else {
        return;
    };
    if let Some(document) = window.document() {
        let _ = js_sys::Reflect::set(
            &document,
            &"cookie".into(),
            &"huntaway_ui=react; path=/; max-age=31536000; samesite=lax".into(),
        );
    }
    let _ = window.location().reload();
}

/// The page's own origin, when it was served over HTTP(S): the host that serves the board at `/`.
fn own_origin() -> Option<String> {
    let location = web_sys::window()?.location();
    let protocol = location.protocol().ok()?;
    (protocol == "http:" || protocol == "https:")
        .then(|| location.origin().ok())
        .flatten()
}

/// A panic leaves the page drawn as it was and answering nothing: after the console's report (gpui's hook), the page's
/// `huntawayFailed` (rust/web/index.html) says the board stopped, with a way back to the classic board.
fn report_panics() {
    let console = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        console(info);
        let why = info.payload_as_str().unwrap_or("a panic").to_owned();
        if let Some(w) = web_sys::window()
            && let Ok(f) = js_sys::Reflect::get(&w, &"huntawayFailed".into())
            && let Ok(f) = f.dyn_into::<js_sys::Function>()
        {
            let _ = f.call1(&JsValue::NULL, &why.into());
        }
    }));
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    report_panics();
    huntaway_ui::settings::offer_old_ui(use_old_ui); // G6.3
    // The system's "reduce motion": the running dots, the spinners and the carets stand still. Each of their frames
    // is the whole window drawn again, which in software (a browser without a GPU: WebGPU on SwiftShader) is the
    // page's CPU all the while; the UI checks ask for it, as they make the React page's animations take no time.
    if web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
    {
        huntaway_widgets::set_reduced_motion(true);
        huntaway_editor::set_still_caret(true);
    }
    let params = params();
    if params.iter().any(|(k, v)| k == "scrollbars" && v == "0") {
        huntaway_ui::thread::set_scrollbars(false);
    }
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
    // Without `?server=`, the host the page came from (G6.3: a host serves this build at `/`); `?fixture` shows the
    // demo board instead. Another server than the page's own only with its own `?token=`, which isn't kept: the token
    // this browser keeps is its own host's (`auth::PageServer`).
    let page_server = auth::PageServer::pick(
        own_origin().as_deref(),
        param("server").as_deref(),
        param("token").as_deref(),
        param("fixture").is_some(),
    );
    let other_server = matches!(page_server, auth::PageServer::Other(_));
    let store = page_server.store(&Store::new(Rc::new(storage::LocalStorage)));
    // `?token=` once: kept (for the page's own host), and taken off the URL (how the desktop shell and shared links
    // sign in).
    let token = auth::initial_token(&store, param("token").as_deref());
    router::take_param("token");
    let server = page_server.url().map(huntaway_client::runtime::rpc_ws_url);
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
                    a11y::install(cx);
                });
            return;
        }
        // G3.1 hook (HE-141): `?page=task&task=<id>[&side]`, the route's task over the page, to compare with the React
        // task view until the board's shell opens tasks from its cards.
        Some("task") => {
            let Some(url) = server else { return };
            let attach = param("attach"); // G3.4 hook
            // G4.1/G4.2 hook (HE-141): `&tab=changes|code`, the tab the task opens on; the Changes tab's
            // `&layout`, `&file`, `&scroll` and `&comment`, the Code tab's `&open`.
            huntaway_ui::task::slots::ask_tab(param("tab"));
            let comment = param("comment").and_then(|c| {
                let mut parts = c.splitn(3, ':');
                let path = parts.next()?.to_string();
                let line = parts.next()?.parse().ok()?;
                Some((path, line, parts.next().unwrap_or("").to_string()))
            });
            huntaway_ui::changes::ask(huntaway_ui::changes::Asked {
                split: param("layout").map(|l| l == "split"),
                scroll: param("scroll").and_then(|s| s.parse().ok()),
                comment,
                file: param("file"),
            });
            if let Some(path) = param("open") {
                huntaway_ui::code::ask_open(path);
            }
            // G3.6 hook: `&tab=terminal`, `&browser`, `&desktop` open the task there.
            huntaway_ui::task::page::set_opening(huntaway_ui::task::page::Opening {
                tab: param("tab"),
                browser: param("browser").is_some(),
                desktop: param("desktop").is_some(),
            });
            gpui_platform::application_with_web_backend(backend)
                .with_assets(Assets)
                .run(move |cx| {
                    if now_ms.is_some() {
                        huntaway_widgets::set_reduced_motion(true);
                    }
                    install_frames(cx);
                    let client = huntaway_ui::live::connect(cx, url, token);
                    auth::start(&client, &store);
                    composer::start(&store, cx); // G3.4 hook
                    let drawn = composer::switches(attach, mark_drawn, cx); // G3.4 hook
                    huntaway_ui::task::page::open(cx, client, route, Some(store), drawn);
                    a11y::install(cx);
                });
            return;
        }
        Some("thread") => {
            let task = param("task").unwrap_or_default();
            let still = param("still").is_some();
            let with_composer = param("composer").is_some();
            gpui_platform::application_with_web_backend(backend)
                .with_assets(Assets)
                .run(move |cx| {
                    let page = ThreadPage {
                        task,
                        still,
                        with_composer,
                    };
                    thread_page(cx, server, token, store, page)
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
                    a11y::install(cx);
                });
            return;
        }
        _ => {}
    }
    if param("page").as_deref() == Some("inputs") {
        let mirror = param("a11y").as_deref() == Some("1");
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
                // `&a11y=1`: with the accessibility mirror over it, as the board has (rust/editor/parity/ime.mjs's
                // `--mirror`: an input method's composition through a field's mirror).
                if mirror {
                    a11y::install(cx);
                }
            });
        return;
    }

    let session = Store::new(Rc::new(storage::SessionStorage));
    gpui_platform::application_with_web_backend(backend)
        .with_assets(Assets)
        .run(move |cx| {
            install_frames(cx);
            hooks::install(cx);
            huntaway_ui::push::set_host(cx, push::host(&store)); // R7.11 hook
            huntaway_ui::restart::set_reload(cx, || {
                if let Some(w) = web_sys::window() {
                    let _ = w.location().reload();
                }
            }); // G5.1 hook: a restart's dialog reloads the page once the server is back
            huntaway_ui::settings::set_shell_updater(cx, Rc::new(push::DesktopShell)); // G5.1 hook
            huntaway_ui::clipboard::set_copier(cx, |text| {
                // The browser's clipboard, whose refusal (no permission) is no error of the page's (`copyText`).
                if let Some(w) = web_sys::window() {
                    let clipboard = js_sys::Reflect::get(&w.navigator(), &"clipboard".into()).ok();
                    if let Some(c) = clipboard.filter(|c| c.is_object())
                        && let Ok(write) = js_sys::Reflect::get(&c, &"writeText".into())
                        && let Ok(write) = write.dyn_into::<js_sys::Function>()
                        && let Ok(p) = write.call1(&c, &text.into())
                        && let Ok(p) = p.dyn_into::<js_sys::Promise>()
                    {
                        let ignore = wasm_bindgen::closure::Closure::<
                            dyn FnMut(wasm_bindgen::JsValue),
                        >::new(|_| {});
                        let _ = p.catch(&ignore);
                        ignore.forget();
                    }
                }
            }); // G5.1 hook
            let mut state =
                huntaway_ui::AppState::new(route.clone(), store.clone(), session, now_ms);
            if server.is_none() {
                state.board = fixture.board;
                state.plugins = fixture.plugins;
            }
            let root = huntaway_ui::open_window(cx, |window, cx| {
                let app = cx.new(|_| state);
                Root::new(cx.new(|cx| {
                    let mut shell = huntaway_ui::Shell::new(app, window, cx);
                    shell.on_drawn(mark_drawn);
                    shell
                }))
            });
            a11y::install(cx);
            let view = root.read(cx).board.clone();
            let app = view.read(cx).app.clone();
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
            huntaway_ui::notifier::start(&app, &client, cx); // R7.11 hook: the board's own notifications
            composer::start(&store, cx); // G3.4 hook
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
            push::start(&route); // R7.11 hook
            // This browser's push subscription is its own host's: not handed to another server.
            if !other_server {
                wasm_bindgen_futures::spawn_local({
                    let (c, s, h) = (client.clone(), store.clone(), push::host(&store));
                    async move {
                        // Whatever fails here is tried again on the next load.
                        let _ = huntaway_ui::push::resend(c, s, h).await;
                    }
                }); // R7.11 hook
            }
            {
                let (c, s) = (client.clone(), store.clone());
                root.update(cx, |root, _| {
                    root.on_sign_in = Some(Box::new(move |token| auth::sign_in(&c, &s, token)));
                });
            }
            {
                let (c, s) = (client.clone(), store.clone());
                storage::on_change_elsewhere(move |key| {
                    // Another tab signed in or out (of the page's own host: another server's token is this page's).
                    if key.as_deref() == Some(huntaway_client::storage::TOKEN.0) && !other_server {
                        auth::token_changed_elsewhere(&c, &s);
                    }
                    s.changed_elsewhere();
                });
            }
            {
                let c = client.clone();
                page::on_focus(move || c.window_focused());
            }
            hooks::follow_build(&app, cx);
            // Followed for the page's life: what polls asks it (none on the board screen yet).
            std::mem::forget(page::visible());
            let mut updates = 0u64;
            let root_handle = root.downgrade();
            let async_cx = cx.to_async();
            huntaway_ui::live::follow(
                client,
                app,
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

/// `?page=thread&task=<id or key>`: a task's thread (huntaway-ui's `ThreadView`) filling the page, on the server of
/// `?server=`, to compare with the thread pane of the React task page (`/t/<key>`, its `[data-autoscroll]`). `still`:
/// the spinner and the running dot stand still, as the React page's animations do in a screenshot.
/// `?page=thread`'s switches: the task (`task`), `still`, and `composer` (the composer under it, as
/// Thread.tsx's `[data-thread]` has it).
struct ThreadPage {
    task: String,
    still: bool,
    with_composer: bool,
}

fn thread_page(
    cx: &mut gpui::App,
    server: Option<String>,
    token: Option<String>,
    store: Store,
    page: ThreadPage,
) {
    if let Err(e) = huntaway_markdown::load_fonts(cx) {
        log::error!("failed to load the fonts: {e:#}");
    }
    huntaway_markdown::init(cx);
    huntaway_widgets::set_reduced_motion(page.still);
    install_frames(cx);
    let Some(url) = server else {
        web_sys::console::error_1(&"?page=thread needs ?server=".into());
        return;
    };
    let client = huntaway_ui::live::connect(cx, url, token);
    auth::start(&client, &store);
    let thread = move |client, cx: &mut gpui::Context<huntaway_ui::ThreadView>| {
        let mut view = huntaway_ui::ThreadView::new(client, &page.task, cx);
        view.on_drawn(mark_drawn);
        view
    };
    if page.with_composer {
        // The composer's fonts are the board's (the thread's are Markdown's).
        if let Err(e) = huntaway_ui::load_fonts(cx) {
            log::error!("failed to load the fonts: {e:#}");
        }
        composer::start(&store, cx); // G3.4 hook
        huntaway_ui::open_window(cx, move |_, cx| {
            let view = cx.new(|cx| thread(client.clone(), cx));
            huntaway_ui::task::ThreadWithComposer::new(client, view, cx)
        });
    } else {
        huntaway_ui::open_window(cx, move |_, cx| thread(client, cx));
    }
    a11y::install(cx);
}

/// A link of the UI: a new tab with no `window.opener` (it can't send the board's tab elsewhere) and no referrer, as the
/// React app's links (`rel="noopener noreferrer"`); GPUI's own `open_url` is a bare `window.open(url)`.
fn open_link(url: &str) {
    if let Some(w) = web_sys::window()
        && let Err(e) =
            w.open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer")
    {
        log::warn!("couldn't open {url}: {e:?}");
    }
}

/// The frames layer (G3.3): huntaway-ui's frames are iframes over the canvas; the desktop app's panes and its window's
/// bars; and how the UI's links open.
fn install_frames(cx: &mut gpui::App) {
    huntaway_widgets::links::set_url_opener(cx, open_link);
    huntaway_ui::frames::set_host(cx, frames::WebFrames::install());
    // G4.3: Mermaid by the page's mermaid.js, wherever frames are (a guide's and a document's diagrams).
    mermaid::install();
    huntaway_ui::webview::set_host(cx, panes::WebPanes::install());
    huntaway_ui::forward_port::set_forwarder(cx, std::rc::Rc::new(panes::AppForwarder));
    window::install(cx);
    // What the React page asks with `window.confirm` (the assistant's Defaults), the browser's own.
    huntaway_ui::assistant::rules::set_confirm(|q| {
        web_sys::window()
            .and_then(|w| w.confirm_with_message(q).ok())
            .unwrap_or(false)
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
    board: gpui::Entity<huntaway_ui::Shell>,
    token: Option<gpui::Entity<huntaway_ui::TokenScreen>>,
    on_sign_in: Option<SignInFn>,
}

impl Root {
    fn new(board: gpui::Entity<huntaway_ui::Shell>) -> Self {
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
        // Root is being updated here: the screen is made in the window and kept below, not through `this`.
        let screen = window.update(cx, |_, window, cx| {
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
            screen
        });
        if let Ok(screen) = screen {
            self.token = Some(screen);
            cx.notify();
        }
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
