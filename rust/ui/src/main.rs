//! The board in a native window, for development:
//!
//!   cargo run -p huntaway-ui [-- <fixture.json>]
//!   cargo run -p huntaway-ui -- --server http://127.0.0.1:<port> --token <token>
//!
//! It shows the committed fixture (fixtures/demo-board.json) unless given another file in the same shape, or, with
//! `--server`, that server's board, live (over its websocket, huntaway-client's native connector). Built with
//! `--features screenshot`, `-- [<fixture.json>] --screenshot <out.png> [--size 1600x900] [--scale 1] [--now <ms>]`
//! draws it offscreen and saves it instead of opening a window.

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut fixture = None;
    let mut shot = Shot::default();
    let mut server = None;
    let mut token = None;
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| anyhow::anyhow!("{arg} needs a value"))
        };
        match arg.as_str() {
            "--screenshot" => shot.out = Some(value()?),
            "--size" => {
                let v = value()?;
                let (w, h) = v
                    .split_once('x')
                    .ok_or_else(|| anyhow::anyhow!("--size is <w>x<h>"))?;
                shot.size = (w.parse()?, h.parse()?);
            }
            "--scale" => shot.scale = value()?.parse()?,
            "--now" => shot.now = Some(value()?.parse()?),
            "--server" => server = Some(value()?),
            "--token" => token = Some(value()?),
            path => fixture = Some(std::fs::read_to_string(path)?),
        }
    }
    let board =
        huntaway_ui::data::Fixture::parse(fixture.as_deref().unwrap_or(huntaway_ui::DEMO_FIXTURE))?;
    if let Some(out) = &shot.out {
        return screenshot(board, out, &shot);
    }
    gpui_platform::application()
        .with_assets(huntaway_ui::Assets)
        .run(move |cx| match server {
            Some(url) => {
                let state = huntaway_ui::AppState::new(
                    huntaway_client::route::Router::new(std::rc::Rc::new(
                        huntaway_client::route::MemoryHistory::new("/"),
                    )),
                    huntaway_client::storage::Store::memory(),
                    huntaway_client::storage::Store::memory(),
                    shot.now,
                );
                let shell = huntaway_ui::open_app_window(cx, state);
                let app = shell.read(cx).app.clone();
                let url = huntaway_client::runtime::rpc_ws_url(&url);
                let client = huntaway_ui::live::connect(cx, url, token);
                huntaway_ui::live::follow(client, app, |_| {}, cx);
            }
            None => {
                huntaway_ui::open_app_window(cx, huntaway_ui::fixture_state(board, shot.now));
            }
        });
    Ok(())
}

struct Shot {
    out: Option<String>,
    size: (f32, f32),
    scale: f32,
    now: Option<i64>,
}

impl Default for Shot {
    fn default() -> Self {
        Self {
            out: None,
            size: (1600., 900.),
            scale: 1.,
            now: None,
        }
    }
}

#[cfg(feature = "screenshot")]
fn screenshot(board: huntaway_ui::data::Fixture, out: &str, shot: &Shot) -> anyhow::Result<()> {
    use gpui::{AppContext as _, PlatformHeadlessRenderer, px, size};
    use std::sync::Arc;

    // The bundled fonts only, as on the web.
    let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        huntaway_ui::theme::SANS,
    ));
    let mut cx =
        gpui::HeadlessAppContext::with_platform(text_system, Arc::new(huntaway_ui::Assets), || {
            Ok(Some(Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?)
                as Box<dyn PlatformHeadlessRenderer>))
        });
    cx.update(|cx| huntaway_ui::load_fonts(cx))?;
    let now = shot.now;
    let window = cx.open_window(size(px(shot.size.0), px(shot.size.1)), |window, cx| {
        let app = cx.new(|_| huntaway_ui::fixture_state(board, now));
        cx.new(|cx| huntaway_ui::Shell::new(app, window, cx))
    })?;
    cx.simulate_window_scale_factor_change(window.into(), shot.scale);
    // Icons and the logo load from the asset source on the background executor: draw until they're in.
    cx.allow_parking();
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, _| window.refresh())?;
    }
    let image = cx.capture_screenshot(window.into())?;
    image.save(out)?;
    println!("saved {out} ({}x{})", image.width(), image.height());
    Ok(())
}

#[cfg(not(feature = "screenshot"))]
fn screenshot(_: huntaway_ui::data::Fixture, _: &str, _: &Shot) -> anyhow::Result<()> {
    anyhow::bail!(
        "--screenshot needs the screenshot feature: cargo run -p huntaway-ui --features screenshot -- …"
    )
}
