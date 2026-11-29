//! Huntaway's hosts area (apps/server/src/hosts; docs/plan/08-hosts.md, docs/plan/rust/01-crates.md `push · hosts`):
//! one board across several machines.
//!
//! - `seal`: the session a hub asserts for a socket it relays (`SessionSeal`).
//! - `peer`: an Effect RPC client over a websocket, for a linked host's RPCs (`PeerRpcs`), with the RPC client's ping.
//! - `pipe`: two websockets piped frame for frame (the relay, a dial-in host's sockets), `dial`.
//! - `connections`: one live connection per linked host, whichever way it came (`LinkConnections`).
//! - `relay`: tickets, and what a ticket opens (`Relay`).
//! - `hubs`: this host as a host of other hubs, `--hub` (`Hubs`).
//! - `links`: the directory of hosts and the links it keeps (`Links`).
//! - `discovery`: finding other hosts (mDNS, Tailscale, the hosts linked hosts link).
//! - `settings_sync`: settings kept the same across hosts, with version vectors (`SettingsSync`, its exchange).

pub mod seal;
pub mod settings_sync;
