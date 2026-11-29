//! `huntaway-desktop`: Huntaway's desktop app (see the library). `huntaway-desktop` opens a window on the board of the
//! server it finds or starts (desktop.json and the environment say which: `HUNTAWAY_PORT`, `HUNTAWAY_DATA_DIR`,
//! `HUNTAWAY_SERVER_BIN`, `HUNTAWAY_DESKTOP_DIR`, as the Electron app reads them). Started again, it opens another
//! window in the app that runs.
//!
//! Built with `--features screenshot`, `huntaway-desktop --screenshot <out.png> [--page progress|error|board]
//! [--size 1440x900] [--scale 1] [--state <json>] [--server <url> --token <token>]` draws a window offscreen with
//! GPUI's headless renderer and saves it, without opening a window: the progress page in `--state`
//! (`{"heading","step","detail","share","log"}`), the error page, or the board of `--server` (else of the server it
//! finds or starts, as the app would, which it stops after).

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut shot = Shot::default();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| anyhow::anyhow!("{arg} needs a value"))
        };
        match arg.as_str() {
            "--screenshot" => shot.out = Some(value()?),
            "--page" => shot.page = value()?,
            "--size" => {
                let v = value()?;
                let (w, h) = v
                    .split_once('x')
                    .ok_or_else(|| anyhow::anyhow!("--size is <w>x<h>"))?;
                shot.size = (w.parse()?, h.parse()?);
            }
            "--scale" => shot.scale = value()?.parse()?,
            "--state" => shot.state = Some(value()?),
            "--server" => shot.server = Some(value()?),
            "--token" => shot.token = Some(value()?),
            "--version" => {
                println!("huntaway-desktop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other => anyhow::bail!("unknown argument {other}"),
        }
    }
    let exe = std::env::current_exe().ok();
    let mut desktop =
        huntaway_desktop::config::Desktop::read(|k| std::env::var(k).ok(), exe.as_deref());
    if let Some(url) = shot.server.clone() {
        desktop.file.server_url = Some(url);
        desktop.file.token = shot.token.clone();
    }
    if let Some(out) = shot.out.clone() {
        return screenshot(desktop, &out, &shot);
    }
    if huntaway_desktop::single::ask_running(&desktop.config_dir) {
        println!("huntaway-desktop is running already: it opens another window");
        return Ok(());
    }
    run(desktop);
    Ok(())
}

fn run(desktop: huntaway_desktop::config::Desktop) {
    use futures::StreamExt as _;
    gpui_platform::application()
        .with_assets(huntaway_desktop::Assets)
        .run(move |cx| {
            huntaway_desktop::init(cx);
            let (open_tx, mut open_rx) = futures::channel::mpsc::unbounded::<()>();
            huntaway_desktop::single::listen(&desktop.config_dir, move || {
                let _ = open_tx.unbounded_send(());
            });
            let shared = huntaway_desktop::app::start(desktop, None, cx);
            huntaway_desktop::app::open_window(&shared, "/".into(), cx);
            let s = shared.clone();
            cx.spawn(async move |cx| {
                while open_rx.next().await.is_some() {
                    cx.update(|cx| huntaway_desktop::app::open_window(&s, "/".into(), cx));
                }
            })
            .detach();
            // Stopped from outside (the app quits some other way): the server started here goes with it.
            let s = shared.clone();
            cx.on_app_quit(move |_| {
                let servers = s.servers.clone();
                async move {
                    servers.quit();
                }
            })
            .detach();
        });
}

struct Shot {
    out: Option<String>,
    page: String,
    size: (f32, f32),
    scale: f32,
    state: Option<String>,
    server: Option<String>,
    token: Option<String>,
}

impl Default for Shot {
    fn default() -> Self {
        Self {
            out: None,
            page: "board".into(),
            size: (1440., 900.),
            scale: 1.,
            state: None,
            server: None,
            token: None,
        }
    }
}

#[cfg(feature = "screenshot")]
fn screenshot(
    desktop: huntaway_desktop::config::Desktop,
    out: &str,
    shot: &Shot,
) -> anyhow::Result<()> {
    use gpui::{AppContext as _, PlatformHeadlessRenderer, px, size};
    use huntaway_desktop::pages::{ErrorPage, ProgressPage, ProgressState};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        huntaway_ui::theme::SANS,
    ));
    let mut cx = gpui::HeadlessAppContext::with_platform(
        text_system,
        Arc::new(huntaway_desktop::Assets),
        || {
            Ok(Some(Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?)
                as Box<dyn PlatformHeadlessRenderer>))
        },
    );
    cx.update(huntaway_desktop::init);
    let at = size(px(shot.size.0), px(shot.size.1));
    let state = |v: &serde_json::Value| ProgressState {
        heading: v["heading"]
            .as_str()
            .unwrap_or("Starting Huntaway")
            .to_owned(),
        step: v["step"]
            .as_str()
            .unwrap_or("Starting the server")
            .to_owned(),
        detail: v["detail"].as_str().map(str::to_owned),
        share: v["share"].as_f64(),
        log: v["log"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|l| l.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    };
    let given: serde_json::Value = shot
        .state
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    // Draws until the window is in (icons load on the background executor), real time passing.
    cx.allow_parking();
    let window: gpui::AnyWindowHandle;
    let mut shared = None;
    match shot.page.as_str() {
        "progress" => {
            let s = state(&given);
            window = cx
                .open_window(at, |_, cx| cx.new(|_| ProgressPage::new(s)))?
                .into();
        }
        "error" => {
            let backup = serde_json::from_value(given["backup"].clone()).ok();
            let page = ErrorPage::new(
                given["title"].as_str().map(str::to_owned),
                given["message"]
                    .as_str()
                    .unwrap_or("Server exited with code 1")
                    .to_owned(),
                backup,
                state(&given).log,
                desktop.config_path.display().to_string(),
            );
            window = cx.open_window(at, |_, cx| cx.new(|_| page))?.into();
        }
        _ => {
            // The app's own window and its path to the board: in remote mode with --server, else the server it
            // finds or starts. The page's storage is memory only: a screenshot keeps nothing.
            let s = cx.update(|cx| {
                huntaway_desktop::app::start(
                    desktop.clone(),
                    Some(huntaway_client::storage::Store::memory()),
                    cx,
                )
            });
            let s2 = s.clone();
            let handle = cx.open_window(at, move |window, cx| {
                cx.new(|cx| {
                    let mut w = huntaway_desktop::app::DesktopWindow::new(s2, "/".into());
                    w.load(window, cx);
                    w
                })
            })?;
            s.windows.borrow_mut().push(handle);
            window = handle.into();
            shared = Some(s);
        }
    }
    cx.simulate_window_scale_factor_change(window, shot.scale);
    // The board: until its data is in (or a minute), then a few frames for its icons.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last = Instant::now();
    loop {
        cx.run_until_parked();
        let done = match &shared {
            None => true,
            Some(s) => {
                let w = s.windows.borrow()[0];
                cx.update(|cx| {
                    w.read_with(cx, |d, cx| match &d.showing {
                        huntaway_desktop::app::Showing::Board(b) => {
                            let app = b.read(cx).shell.read(cx).app.clone();
                            let a = app.read(cx);
                            a.board.loaded
                        }
                        huntaway_desktop::app::Showing::Error(_) => true,
                        _ => false,
                    })
                    .unwrap_or(true)
                })
            }
        };
        if done || Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        let now = Instant::now();
        cx.advance_clock(now - last);
        last = now;
    }
    for _ in 0..5 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
        cx.update_window(window, |_, window, _| window.refresh())?;
    }
    let image = cx.capture_screenshot(window)?;
    image.save(out)?;
    println!("saved {out} ({}x{})", image.width(), image.height());
    if let Some(s) = shared
        && s.servers.quit()
    {
        println!("stopped the server it started");
    }
    Ok(())
}

#[cfg(not(feature = "screenshot"))]
fn screenshot(_: huntaway_desktop::config::Desktop, _: &str, _: &Shot) -> anyhow::Result<()> {
    anyhow::bail!(
        "--screenshot needs the screenshot feature: cargo run -p huntaway-desktop --features screenshot -- …"
    )
}
