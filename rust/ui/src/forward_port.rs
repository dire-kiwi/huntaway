//! Forwarding a task's dev server to this computer, once its host shares it with tailcat (`tasks.forwardServer`): HE-81,
//! apps/web's thread/forwardPort.ts. The desktop app runs `tailcat forward` itself, behind the platform's
//! [`PortForwarder`]: the Electron app's bridge (`huntawayDesktop.forwardPort`, rust/web) or huntaway-desktop's own
//! `forwards`. In a browser the user runs the command.

use std::rc::Rc;

use futures::future::LocalBoxFuture;
use gpui::App;

/// The desktop app's side.
pub trait PortForwarder {
    /// Whether it forwards ports itself (`desktopForwards`).
    fn forwards(&self) -> bool;
    /// Whether the app's board is this machine's own server (`appServerHere`: no `serverUrl` in desktop.json).
    fn server_here(&self) -> bool;
    /// The local URL of the share at `address` (port `port` on host `host`), or why there's none. The app stops its
    /// forward of the host's last share of the port (HE-82), which a new one replaces.
    fn forward(
        &self,
        address: &str,
        port: i64,
        host: &str,
    ) -> LocalBoxFuture<'static, Result<String, String>>;
}

struct Forwarder(Rc<dyn PortForwarder>);
impl gpui::Global for Forwarder {}

/// Sets the desktop app's forwarder (at start).
pub fn set_forwarder(cx: &mut App, f: Rc<dyn PortForwarder>) {
    cx.set_global(Forwarder(f));
}

/// The desktop app's forwarder; none in a browser.
pub(crate) fn forwarder(cx: &App) -> Option<Rc<dyn PortForwarder>> {
    cx.try_global::<Forwarder>().map(|f| f.0.clone())
}

/// The command that forwards the share at `address` to the same port here.
pub(crate) fn forward_command(address: &str, port: i64) -> String {
    format!("tailcat forward {address} {port}")
}

/// HE-92: whether the page runs on the task's host, so its servers are already localhost here and Forward port has
/// nothing to do: the page is the desktop app's with its board's server on this machine (`app_server_here`), and the
/// task is that server's (`local_host`), not a linked host's. A browser can't tell: `localhost` may be the host itself
/// or a tunnel to it from another computer (`ssh -L`), where the button is the way to reach the server, so it keeps it.
pub(crate) fn on_task_host(
    task_host: &str,
    local_host: Option<&str>,
    app_server_here: bool,
) -> bool {
    app_server_here && Some(task_host) == local_host
}

#[cfg(test)]
mod tests {
    use super::*;

    // forwardPort.test.ts (HE-92)
    #[test]
    fn forward_port_is_left_out_in_the_app_on_the_tasks_own_host() {
        assert!(on_task_host("h1", Some("h1"), true));
        // Not a linked host's task, even in the app on its own server's machine.
        assert!(!on_task_host("h2", Some("h1"), true));
        // Nor the app with a serverUrl (a remote server, or a tunnel at localhost), nor a browser.
        assert!(!on_task_host("h1", Some("h1"), false));
        // Nor before the board says its host.
        assert!(!on_task_host("h1", None, true));
    }

    #[test]
    fn the_command_forwards_to_the_same_port() {
        assert_eq!(forward_command("tcAbc", 5173), "tailcat forward tcAbc 5173");
    }
}
