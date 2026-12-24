//! Other hosts and devices.

pub mod devices;

use crate::app::App;
use crate::contract::types::{RemoteToolCall, ToolOutcome};

/// Another host, linked to this one or its hub.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub id: String,
    pub name: String,
}

/// The hosts linked to this one.
pub fn links(_app: &App) -> Vec<Other> {
    vec![]
}
/// Those this one is linked to.
pub fn hubs(_app: &App) -> Vec<Other> {
    vec![]
}
#[allow(clippy::unused_async, reason = "the hosts are called, once they are ported")]
pub async fn call_tool(_app: &App, other: &Other, _call: RemoteToolCall) -> ToolOutcome {
    ToolOutcome::Err { message: format!("{} can't be reached from here yet", other.name), not_found: true }
}
