//! Huntaway's server in Rust (HE-141), for the same clients as the TS server (apps/server): the web UI, `huntaway
//! rpc`, the phone app and other hosts. It serves a data folder the TS server made, with the same flags, environment,
//! ready line, token rules and HTTP edge (docs/plan/06-server.md, The CLI, Startup), and reads the board; it changes
//! nothing yet.
//!
//! - `config`: `serve`'s flags and environment. `identity`: the data folder's ids and tokens.
//! - `db`: the board's database, read (until the store crate replaces it). `bus`: the board's events.
//! - `rpc`: the RPC server and its methods. `about`: what the host says of itself.
//! - `http`: the HTTP edge, and `ui` the built web UI it serves.

pub mod about;
pub mod bus;
pub mod config;
pub mod db;
pub mod http;
pub mod identity;
pub mod rpc;
pub mod ui;
