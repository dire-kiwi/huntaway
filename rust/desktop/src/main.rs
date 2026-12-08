//! `huntaway-desktop`: Huntaway's desktop app (see the library). `huntaway-desktop` opens a window on the board of the
//! server it finds or starts (desktop.json and the environment say which: `HUNTAWAY_PORT`, `HUNTAWAY_DATA_DIR`,
//! `HUNTAWAY_SERVER_BIN`, `HUNTAWAY_DESKTOP_DIR`, as the Electron app reads them). Started again, it opens another
//! window in the app that runs.
//!
//! Built with `--features screenshot`, `huntaway-desktop --screenshot <out.png> [--page progress|error|board]
//! [--size 1440x900] [--scale 1] [--state <json>] [--server <url> --token <token>] [--path <page>] [--window
//! linux|linux-maximized|tiling|macos]` draws a window offscreen with GPUI's headless renderer and saves it, without
//! opening a window: the progress page in `--state` (`{"heading","step","detail","share","log"}`), the error page, or
//! the board of `--server` (else of the server it finds or starts, as the app would, which it stops after). With
//! `--window`, the window is as it is there: its buttons drawn, or room for macOS's.
//!
//! `huntaway-desktop --update [--server <url> --token <token>]` installs the latest release's app package in place of
//! this one, as Settings → Server's Update app button does (the board's server says which release: the one on the
//! port, else `--server`'s), and starts it, putting this one back if it doesn't start. Not while the app is running.

fn main() -> anyhow::Result<()> {
    huntaway_desktop::update::relaunch::take_ready_env();
    let given: Vec<String> = std::env::args().skip(1).collect();
    let mut args = given.clone().into_iter();
    let mut shot = Shot::default();
    let mut update = false;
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
            "--path" => shot.path = value()?,
            "--window" => shot.window = Some(value()?),
            "--version" => {
                let exe = std::env::current_exe().ok();
                let dir = exe.as_deref().and_then(std::path::Path::parent);
                println!(
                    "huntaway-desktop {}",
                    huntaway_desktop::update::app_version(dir)
                );
                return Ok(());
            }
            "--update" => update = true,
            other => anyhow::bail!("unknown argument {other}"),
        }
    }
    let exe = std::env::current_exe().ok();
    let mut desktop =
        huntaway_desktop::config::Desktop::read(|k| std::env::var(k).ok(), exe.as_deref());
    if update {
        return update_from_cli(&desktop, exe, &shot);
    }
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
    run(desktop, exe, given);
    Ok(())
}

fn run(
    desktop: huntaway_desktop::config::Desktop,
    exe: Option<std::path::PathBuf>,
    args: Vec<String>,
) {
    use futures::StreamExt as _;
    use huntaway_desktop::forwards::{Forwarder, Forwards, Setup};
    gpui_platform::application()
        .with_assets(huntaway_desktop::Assets)
        .run(move |cx| {
            huntaway_desktop::init(cx);
            let (open_tx, mut open_rx) = futures::channel::mpsc::unbounded::<()>();
            let config_dir = desktop.config_dir.clone();
            let listen = std::rc::Rc::new(move || {
                let tx = open_tx.clone();
                huntaway_desktop::single::listen(&config_dir, move || {
                    let _ = tx.unbounded_send(());
                });
            });
            listen();
            let shared = huntaway_desktop::app::start(desktop, None, cx);
            let updater = huntaway_desktop::update::shell::DesktopUpdater::new(
                shared.clone(),
                exe,
                args,
                listen,
                cx.to_async(),
            );
            huntaway_ui::settings::set_shell_updater(cx, updater);
            let forwards =
                std::sync::Arc::new(Forwards::new(Setup::read(shared.servers.desktop(), |k| {
                    std::env::var(k).ok()
                })));
            let forwarder = Forwarder::new(shared.servers.desktop(), forwards.clone());
            huntaway_ui::forward_port::set_forwarder(cx, std::rc::Rc::new(forwarder));
            huntaway_desktop::app::open_window(&shared, "/".into(), cx);
            // Started by an update: its window is open, so the app that started it can quit.
            if !shared.windows.borrow().is_empty() {
                huntaway_desktop::update::relaunch::confirm_started();
            }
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
                let (servers, forwards) = (s.servers.clone(), forwards.clone());
                async move {
                    forwards.stop();
                    servers.quit();
                }
            })
            .detach();
        });
}

/// `--update`: the app's own update from the command line, then the new app started (see the module).
fn update_from_cli(
    desktop: &huntaway_desktop::config::Desktop,
    exe: Option<std::path::PathBuf>,
    shot: &Shot,
) -> anyhow::Result<()> {
    use huntaway_desktop::update::{self, Install, Options, Progress, relaunch};
    let var = |k: &str| std::env::var(k).ok();
    if update::updates_off(desktop, var) {
        anyhow::bail!(
            "This app doesn't update itself: it's a build in a checkout, a remote board's app, or HUNTAWAY_RELEASE_UPDATES is blank."
        );
    }
    let Some(install) = exe.as_deref().and_then(Install::of) else {
        anyhow::bail!("This app isn't from a release package, so it can't update itself.");
    };
    install.writable().map_err(anyhow::Error::msg)?;
    if huntaway_desktop::single::is_running(&desktop.config_dir) {
        anyhow::bail!("Huntaway is running: update it from Settings → Server, or quit it first.");
    }
    let (base, token) = match &shot.server {
        Some(url) => (url.clone(), shot.token.clone().unwrap_or_default()),
        None if huntaway_desktop::health::probe(desktop.port)
            == huntaway_desktop::health::Probe::Up =>
        {
            (
                format!("http://127.0.0.1:{}", desktop.port),
                huntaway_desktop::servers::token_of(&desktop.data_dir).unwrap_or_default(),
            )
        }
        None => anyhow::bail!(
            "No server answers on port {}, and the update asks the board's server which release is the latest: start it, or give --server and --token.",
            desktop.port
        ),
    };
    let current = update::app_version(exe.as_deref().and_then(std::path::Path::parent));
    let options = Options::from_env(var, base, token, current.clone());
    let mut said = None;
    let installed = update::install(&install, &options, &mut |p| {
        let line = match &p {
            Progress::Checking => "Looking up the latest release…".to_owned(),
            Progress::Downloading { version, total, .. } => {
                format!("Downloading v{version} ({} bytes)…", total)
            }
            Progress::Restarting { .. } => return,
        };
        if said.as_ref() != Some(&line) {
            eprintln!("{line}");
            said = Some(line);
        }
    })
    .map_err(anyhow::Error::msg)?;
    let v = &installed.version;
    eprintln!("Installed v{v} in {}; starting it…", install.root.display());
    let r = relaunch::Relaunch::new(install.exe_path(), vec![], &desktop.config_dir);
    match relaunch::relaunch(&r) {
        Ok(pid) => {
            let _ = std::fs::remove_dir_all(&installed.backup);
            println!("updated huntaway-desktop to v{v}, which runs (pid {pid})");
            Ok(())
        }
        Err(why) => {
            let back = update::roll_back(&install, &installed.backup);
            match back {
                Ok(()) => {
                    anyhow::bail!("v{v} didn't start ({why}), so the app went back to v{current}.")
                }
                Err(e) => anyhow::bail!("v{v} didn't start ({why}). {e}"),
            }
        }
    }
}

struct Shot {
    out: Option<String>,
    page: String,
    size: (f32, f32),
    scale: f32,
    state: Option<String>,
    server: Option<String>,
    token: Option<String>,
    /// The board's page to draw (`--path`, "/" by default).
    path: String,
    /// The window's title bar drawn as on this platform (`--window`).
    window: Option<String>,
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
            path: "/".into(),
            window: None,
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
    use huntaway_desktop::title_bar;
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
    let named = shot.window.as_deref().map(|name| {
        title_bar::State::named(name).ok_or_else(|| anyhow::anyhow!("--window {name} isn't one"))
    });
    let title_bar = match named.transpose()? {
        Some((bar, state)) => bar.shown_as(state),
        None => title_bar::TitleBar::new(std::env::consts::OS, desktop.desktop_env.as_deref()),
    };
    let window: gpui::AnyWindowHandle;
    let mut shared = None;
    match shot.page.as_str() {
        "progress" => {
            let s = state(&given);
            cx.update(|cx| title_bar::install(title_bar, cx));
            window = cx
                .open_window(at, |_, cx| {
                    let page = cx.new(|_| ProgressPage::new(s));
                    cx.new(|_| title_bar::Framed(page.into()))
                })?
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
            cx.update(|cx| title_bar::install(title_bar, cx));
            window = cx
                .open_window(at, |_, cx| {
                    let page = cx.new(|_| page);
                    cx.new(|_| title_bar::Framed(page.into()))
                })?
                .into();
        }
        _ => {
            // The app's own window and its path to the board: in remote mode with --server, else the server it
            // finds or starts. The page's storage is memory only: a screenshot keeps nothing.
            // The app's own update too, for Settings → Server's notice.
            let s = cx.update(|cx| {
                let s = huntaway_desktop::app::start(
                    desktop.clone(),
                    Some(huntaway_client::storage::Store::memory()),
                    cx,
                );
                title_bar::install(title_bar, cx);
                let updater = huntaway_desktop::update::shell::DesktopUpdater::new(
                    s.clone(),
                    std::env::current_exe().ok(),
                    vec![],
                    std::rc::Rc::new(|| {}),
                    cx.to_async(),
                );
                huntaway_ui::settings::set_shell_updater(cx, updater);
                s
            });
            let (s2, path) = (s.clone(), shot.path.clone());
            let handle = cx.open_window(at, move |window, cx| {
                cx.new(|cx| {
                    let mut w = huntaway_desktop::app::DesktopWindow::new(s2, path);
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
