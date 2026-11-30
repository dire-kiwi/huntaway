//! The board's side of the update (Windows.ts's `updateOwnPackage` and the preload's `shellUpdateKind`): huntaway-ui's
//! `ShellUpdater`, which Settings → Server's notice ("The desktop app has an update") reads and its Update app button
//! calls. Installing runs on a thread; then the windows show the progress page while the server started here stops,
//! the new app starts, and this one quits once its window is open. If it doesn't start, the old app is put back, its
//! server started again and the boards loaded again, and the notice says what happened.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use gpui::AsyncApp;
use serde_json::{Value, json};

use super::relaunch::{Relaunch, relaunch};
use super::{Install, Options, Progress, asset_name, compare_versions};
use crate::app::Shared;

const CANT: &str = "This app can't install its own package.";

/// The app's own update, for the board's notice.
pub struct DesktopUpdater {
    me: Weak<DesktopUpdater>,
    shared: Rc<Shared>,
    cx: AsyncApp,
    /// The package this app runs from, when it is one and updates are on.
    install: Option<Install>,
    current: String,
    var: fn(&str) -> Option<String>,
    /// The arguments the app was started with, for the new one.
    args: Vec<String>,
    /// Listens for later starts again (the old app's socket goes while the new one starts).
    relisten: Rc<dyn Fn()>,
    updating: Cell<bool>,
    /// Why the last update didn't happen, for the notice (whose page may have been reloaded since).
    last_error: RefCell<Option<String>>,
}

impl DesktopUpdater {
    /// For the app in `shared`, running from `exe`, started with `args`.
    pub fn new(
        shared: Rc<Shared>,
        exe: Option<PathBuf>,
        args: Vec<String>,
        relisten: Rc<dyn Fn()>,
        cx: AsyncApp,
    ) -> Rc<DesktopUpdater> {
        let var = |k: &str| std::env::var(k).ok();
        let desktop = shared.servers.desktop();
        let install = (!super::updates_off(desktop, var))
            .then(|| exe.as_deref().and_then(Install::of))
            .flatten();
        let current = super::app_version(desktop.exe_dir.as_deref());
        Rc::new_cyclic(|me| DesktopUpdater {
            me: me.clone(),
            shared,
            cx,
            install,
            current,
            var,
            args,
            relisten,
            updating: Cell::new(false),
            last_error: RefCell::new(None),
        })
    }

    fn options(&self, base: String, token: String) -> Options {
        Options::from_env(self.var, base, token, self.current.clone())
    }

    async fn run(self: Rc<Self>, on_progress: Rc<dyn Fn(Value)>) -> Result<(), String> {
        let (Some(install), Some(target)) = (self.install.clone(), self.shared.servers.target())
        else {
            return Err(CANT.into());
        };
        if self.updating.replace(true) {
            return Err("The app is already being updated.".into());
        }
        self.last_error.borrow_mut().take();
        let options = self.options(target.base, target.token);
        let result = self
            .clone()
            .install_and_restart(install, options, on_progress)
            .await;
        if let Err(e) = &result {
            eprintln!("updating the desktop app failed: {e}");
            *self.last_error.borrow_mut() = Some(e.clone());
            self.updating.set(false);
        }
        result
    }

    async fn install_and_restart(
        self: Rc<Self>,
        install: Install,
        options: Options,
        on_progress: Rc<dyn Fn(Value)>,
    ) -> Result<(), String> {
        let (progress_tx, mut progress_rx) = mpsc::unbounded::<Progress>();
        let (done_tx, done_rx) = oneshot::channel();
        let inst = install.clone();
        std::thread::spawn(move || {
            // Downloads report every chunk: a few a second is enough for the page.
            let mut sent: Option<Instant> = None;
            let result = super::install(&inst, &options, &mut |p| {
                if let Progress::Downloading { bytes, total, .. } = &p
                    && *bytes != 0
                    && bytes != total
                    && sent.is_some_and(|s| s.elapsed() < Duration::from_millis(200))
                {
                    return;
                }
                sent = Some(Instant::now());
                let _ = progress_tx.unbounded_send(p);
            });
            let _ = done_tx.send(result);
        });
        let mut done = done_rx.fuse();
        let installed = loop {
            futures::select! {
                p = progress_rx.next() => if let Some(p) = p { on_progress(p.to_json()) },
                r = done => break r.unwrap_or_else(|_| Err("The update stopped.".into())),
            }
        }?;
        let version = installed.version.clone();
        eprintln!("installed the desktop app v{version}; restarting");
        on_progress(
            Progress::Restarting {
                version: version.clone(),
            }
            .to_json(),
        );
        let shared = self.shared.clone();
        self.cx.update(|cx| {
            crate::app::show_updating(&shared, &format!("Installing Huntaway {version}"), cx)
        });
        // The server started here stops (the new app starts its own), and the new app gets the socket.
        let servers = shared.servers.clone();
        let config_dir = servers.desktop().config_dir.clone();
        let (v, exe, args) = (version.clone(), install.exe_path(), self.args.clone());
        let started = on_thread(move || {
            servers.quit();
            servers.set_step(crate::progress::app_step(
                &format!("Starting Huntaway {v}"),
                Some("This window closes once the new version's is open."),
            ));
            let _ = std::fs::remove_file(crate::single::socket(&config_dir));
            relaunch(&Relaunch::new(exe, args, &config_dir))
        });
        match started.await {
            Ok(pid) => {
                eprintln!("the desktop app v{version} started (pid {pid}); quitting this one");
                let _ = std::fs::remove_dir_all(&installed.backup);
                self.cx.update(|cx| cx.quit());
                Ok(())
            }
            Err(why) => {
                let back = super::roll_back(&install, &installed.backup);
                (self.relisten)();
                self.shared.servers.resume();
                self.cx
                    .update(|cx| crate::app::show_restored(&self.shared, cx));
                Err(match back {
                    Ok(()) => format!(
                        "v{version} didn't start ({why}), so the app went back to v{}.",
                        self.current
                    ),
                    Err(e) => format!("v{version} didn't start ({why}). {e}"),
                })
            }
        }
    }
}

/// `f` on a thread of its own, its result awaited.
async fn on_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.await.expect("the thread sends its result")
}

impl huntaway_ui::settings::ShellUpdater for DesktopUpdater {
    fn kind(&self) -> Option<String> {
        let i = self.install.as_ref()?;
        i.writable().is_ok().then(|| i.kind_name().to_owned())
    }

    fn update(
        &self,
        on_progress: Rc<dyn Fn(Value)>,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        match self.me.upgrade() {
            Some(me) => me.run(on_progress).boxed_local(),
            None => futures::future::ready(Err(CANT.to_owned())).boxed_local(),
        }
    }

    /// The notice's `shell` for this app: whether the latest release the server found is newer, and whether this app
    /// can install it (else it says to download it).
    fn shell(&self, release: &Value) -> Option<Value> {
        let install = self.install.as_ref()?;
        let latest = release["latest"]["version"].as_str();
        let outdated = latest.is_some_and(|v| {
            compare_versions(v, &self.current) == Some(std::cmp::Ordering::Greater)
        });
        let repo = Options::from_env(self.var, String::new(), String::new(), String::new()).repo;
        let platform = super::asset_platform();
        Some(json!({
            "version": self.current,
            "install": self.kind().unwrap_or_else(|| "other".into()),
            "path": install.root.display().to_string(),
            "outdated": outdated,
            "package": latest.map(|v| {
                let name = asset_name(v, &platform);
                json!({"name": name, "url": format!("https://github.com/{repo}/releases/download/v{v}/{name}")})
            }),
            "error": *self.last_error.borrow(),
        }))
    }
}
