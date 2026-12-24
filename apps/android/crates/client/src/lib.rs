//! Huntaway's client for the Rune apps, the phone's and the desktop's: a board's hosts, tasks and threads over the same
//! RPC the web app speaks (docs/plan/05-protocol.md), with nothing of the UI in it.
//!
//! The UI never blocks and never sees a socket. It holds a [`Client`], whose threads keep [`Client::board`] and each
//! watched [`ThreadView`] current and call [`Wake`] when one changed; a call answers through a [`Pending`].

#![forbid(unsafe_code)]

pub mod logic;
pub mod model;

mod api;
mod board;
mod channel;
mod conn;
mod engine;
mod find;
mod socket;
mod thread;
mod wire;

pub use api::*;
pub use channel::{Channel, Door, Heard, Peer, Said};
