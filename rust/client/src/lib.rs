//! Huntaway's client (HE-141, G0.2; docs/plan/09-frontend.md, `packages/client`): everything a UI knows about servers,
//! as `packages/client` and `apps/web/src/state` have it for the React app. It has no GPUI in it: a UI observes its
//! [`Observable`]s (huntaway-ui wraps them in entities) and gives it a [`Runtime`] (spawning, timers) and a
//! [`Connector`] (websockets): `web` in the browser, `native` elsewhere, a fake in tests.
//!
//! - [`wire`]: Effect RPC's client messages and how a call fails.
//! - [`session`]: one RPC connection to one host: requests, streams and their acks, pings, reconnects with backoff,
//!   the HTTP fallback, its state.
//! - [`board`]: one host's board folded from `board.watch` (`applyBoardEvent`), the subscription that resumes from its
//!   `{ boot, seq }`, every host's merged (`boardAtom`), optimistic moves and marks.
//! - [`thread`]: a task's thread window from `threads.watch`, its older pages.
//! - [`query`]: reads that aren't in the board, mutations, and what reads them again.
//! - [`plugins`]: the hosts a plugin's frame may call the plugin on (HE-139).
//! - [`client`]: the hub's session and the hosts it links (through its relay), and their boards: what a UI holds.
//! - [`route`], [`storage`], [`auth`], [`page`]: the page's routes, its stored preferences and drafts under the React app's
//!   keys, the board token, and its title.

pub mod auth;
pub mod board;
pub mod client;
pub mod observable;
pub mod page;
pub mod plugins;
pub mod query;
pub mod route;
pub mod runtime;
pub mod session;
pub mod storage;
pub mod thread;
pub mod wire;

#[cfg(not(target_family = "wasm"))]
pub mod native;
#[cfg(target_family = "wasm")]
pub mod web;

#[cfg(test)]
pub(crate) mod testing;

pub use board::{Board, HostBoard, apply_board_event};
pub use client::Client;
pub use observable::Observable;
pub use runtime::{Connector, HttpPost, Runtime};
pub use session::{Session, SessionState, SessionView};
pub use wire::CallError;

/// `n` random bytes from the platform's secure source (`crypto.getRandomValues` in the browser).
#[cfg(not(target_family = "wasm"))]
pub use native::random_bytes;
#[cfg(target_family = "wasm")]
pub use web::random_bytes;
