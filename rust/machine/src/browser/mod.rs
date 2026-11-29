//! Each task's web browser (HE-141 R7.7; apps/server/src/browser, docs/plan/06-server.md, Browser): one page per
//! task, which its agent drives (the `browser` MCP server) and the board shows beside the thread, streamed from a
//! headless Chrome on this host, or the desktop app's own pane handed to the server to drive. Everything over the
//! DevTools protocol (CDP) alone.
//!
//! - [`cdp`]: a CDP connection over any carrier of whole JSON messages (`cdp.ts`).
//! - [`chrome`]: one Chrome over `--remote-debugging-pipe`, its fds 3 and 4 (`chrome.ts`).
//! - [`install`]: the program: `HUNTAWAY_CHROME`, else Chrome for Testing's pinned build (`ChromeInstall.ts`).
//! - [`keys`], [`snapshot`], [`page`]: the agent's actions on a page (`keys.ts`, `snapshot.ts`, `page.ts`).
//! - [`service`]: [`Browsers`], the tasks' tabs, tickets and sockets (`Browsers.ts`); [`viewer`] one viewer's stream
//!   (`viewer.ts`).
//! - [`tools`]: the `browser` server's tools (`tools.ts`, `BrowserTools.ts`); [`html`] the board's `html_render` and
//!   `html_preview` (`renderTools.ts`, `HtmlRender.ts`).

pub mod cdp;
pub mod chrome;
pub mod html;
pub mod install;
pub mod keys;
pub mod page;
pub mod service;
pub mod snapshot;
pub mod tools;
pub mod viewer;

use std::sync::Arc;

use tokio::sync::watch;

pub use service::{
    BrowserBackend, BrowserState, Browsers, DEFAULT_SIZE, Serve, Size, ViewQuery, ViewStart,
};

/// Why something of the browser's didn't happen, with the TypeScript's tag: a command Chrome refused or didn't answer
/// (`CdpError`), an action that can't be done as asked (`PageRefused`), no Chrome here (`ChromeUnavailable`), a task
/// that isn't there (`TaskNotFound`), a socket's ticket that's no good (`BrowserTicketInvalid`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserError {
    Cdp(String),
    Refused(String),
    Unavailable(String),
    TaskNotFound(String),
    TicketInvalid,
}

impl BrowserError {
    /// What the agent or the viewer is told.
    pub fn reason(&self) -> String {
        match self {
            BrowserError::Cdp(r) | BrowserError::Refused(r) | BrowserError::Unavailable(r) => {
                r.clone()
            }
            BrowserError::TaskNotFound(id) => format!("The task {id} is gone."),
            BrowserError::TicketInvalid => "no such browser ticket, or it expired".into(),
        }
    }
}

/// Done once, for every waiter (Effect's `Deferred<void>`).
#[derive(Clone)]
pub struct Signal(Arc<watch::Sender<bool>>);

impl Default for Signal {
    fn default() -> Self {
        Signal(Arc::new(watch::channel(false).0))
    }
}

impl Signal {
    pub fn fire(&self) {
        self.0.send_replace(true);
    }

    pub fn fired(&self) -> bool {
        *self.0.borrow()
    }

    pub async fn wait(&self) {
        let mut rx = self.0.subscribe();
        let _ = rx.wait_for(|f| *f).await;
    }
}

/// This machine's Chromium for tests (`systemChrome` in packages/testing): `$CHROMIUM`, else the usual places, if
/// it's there.
pub fn system_chrome() -> Option<std::path::PathBuf> {
    [
        std::env::var_os("CHROMIUM").map(std::path::PathBuf::from),
        Some("/usr/bin/chromium".into()),
        Some("/usr/bin/chromium-browser".into()),
        Some("/usr/bin/google-chrome".into()),
    ]
    .into_iter()
    .flatten()
    .find(|p| !p.as_os_str().is_empty() && p.exists())
}
