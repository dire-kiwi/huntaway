//! Huntaway's push and hosts areas (apps/server/src/{push,hosts}; docs/plan/08-hosts.md, docs/plan/rust/01-crates.md
//! `push · hosts`): Web Push to the board's devices, and one board across several machines.
//!
//! - `push`: Web Push to the board's devices (R7.11).
//! - `seal`: the session a hub asserts for a socket it relays (`SessionSeal`).
//! - `peer`: an Effect RPC client over a websocket, for a linked host's RPCs (`PeerRpcs`), with the RPC client's ping.
//! - `pipe`: two websockets piped frame for frame (the relay, a dial-in host's sockets), `dial`.
//! - `connections`: one live connection per linked host, whichever way it came (`LinkConnections`).
//! - `relay`: tickets, and what a ticket opens (`Relay`).
//! - `hubs`: this host as a host of other hubs, `--hub` (`Hubs`).
//! - `links`: the directory of hosts and the links it keeps (`Links`).
//! - `discovery`: finding other hosts (mDNS, Tailscale, the hosts linked hosts link).
//! - `settings_sync`: settings kept the same across hosts, with version vectors (`SettingsSync`, its exchange).
//! - `devices`: paired devices, their PINs and tokens (`Devices`); `mesh`: the hosts the neighbours reach (`Mesh`);
//!   `ssh`: hosts linked over SSH (`Ssh`); `uplink`: board tool calls up a link (`Uplink`).

pub mod connections;
pub mod devices;
pub mod discovery;
pub mod hubs;
pub mod links;
pub mod mesh;
pub mod peer;
pub mod pipe;
pub mod push;
pub mod relay;
pub mod seal;
pub mod settings_sync;
pub mod ssh;
pub mod sync_links;
pub mod uplink;
