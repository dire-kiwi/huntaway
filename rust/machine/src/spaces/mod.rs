//! Spaces (apps/server/src/spaces; docs/plan/06-server.md, Spaces): Linux desktops in Docker after Cua Spaces, their
//! sign-ins (HE-48), teleport (HE-49), the `spaces.*`, `signIns.*` and `teleport.*` RPCs' services and the `spaces`
//! server's tools. R7.9.

pub mod agent_files;
pub mod containers;
pub mod docker;
pub mod fill;
pub mod driver_mcp;
pub mod service;
pub mod sign_ins;
pub mod spacesd;
pub mod tools;
pub mod teleport;

pub use service::{RelayTarget, Spaces, SpacesParts, TOOLS_SETTING};

use futures_util::future::BoxFuture;
use huntaway_protocol::contracts::Space;
use huntaway_protocol::errors::RpcError;

/// A running Space's spacesd, for a direct gRPC-Web call: its port published on loopback and its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}

/// A command's end in a Space (`ProcResult`): its exit code (124 when it timed out) and output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BashOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// What the areas beside `Spaces` (teleport) need of it, so they can be tested over a fake.
pub trait SpaceAccess: Send + Sync {
    /// A Space by its id, or by its name (`NotFound` when none has it, `Invalid` when several do).
    fn find<'a>(&'a self, space: &'a str) -> BoxFuture<'a, Result<Space, RpcError>>;
    /// A running Space's spacesd endpoint (`NotFound`, or `Unavailable` when it isn't running).
    fn endpoint<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Endpoint, RpcError>>;
    /// `command` with `bash -l` in a running Space, as its desktop user, for at most `seconds`.
    fn bash<'a>(
        &'a self,
        id: &'a str,
        command: &'a str,
        seconds: u64,
    ) -> BoxFuture<'a, Result<BashOutput, RpcError>>;
}
