//! Tailscale's view of the network, for discovery (apps/server/src/hosts/discovery/Tailscale.ts): Tailscale carries no
//! multicast, so its peers are asked directly.

use std::time::Duration;

use super::dns::{Peer, parse_tailscale_status};
use super::udp::Boxed;

/// How long `tailscale status --json` may take.
const TIMEOUT: Duration = Duration::from_secs(3);

pub trait Tailscale: Send + Sync {
    /// This machine's online Tailscale peers, or none without Tailscale (no CLI, or it isn't up).
    fn peers(&self) -> Boxed<'_, Option<Vec<Peer>>>;
}

/// From `tailscale status --json` (the program `bin`, `tailscale` on the PATH by default).
pub struct SystemTailscale {
    pub bin: String,
}

impl Default for SystemTailscale {
    fn default() -> SystemTailscale {
        SystemTailscale {
            bin: "tailscale".into(),
        }
    }
}

impl Tailscale for SystemTailscale {
    fn peers(&self) -> Boxed<'_, Option<Vec<Peer>>> {
        Box::pin(async move {
            let run = tokio::process::Command::new(&self.bin)
                .args(["status", "--json"])
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            let out = tokio::time::timeout(TIMEOUT, run).await.ok()?.ok()?;
            if !out.status.success() {
                return None;
            }
            parse_tailscale_status(&String::from_utf8_lossy(&out.stdout))
        })
    }
}

/// These peers (tests), or none: no Tailscale (`Tailscale.layerTest`).
pub struct FixedTailscale(pub Option<Vec<Peer>>);

impl Tailscale for FixedTailscale {
    fn peers(&self) -> Boxed<'_, Option<Vec<Peer>>> {
        let peers = self.0.clone();
        Box::pin(async move { peers })
    }
}
