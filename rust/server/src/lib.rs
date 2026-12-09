//! Huntaway's server in Rust (HE-141), for the same clients as the TS server (apps/server): the web UI, `huntaway
//! rpc`, the phone app and other hosts. It serves a data folder the TS server made, or makes one as the TS server
//! would, with the same flags, environment, ready line, token rules and HTTP edge (docs/plan/06-server.md, The CLI,
//! Startup), and reads the board. Its platform (config, identity, database, events, locks) is `huntaway-platform`; its
//! rows and files are `huntaway-store`.
//!
//! - `board`: the board's reads, rows to wire types. `seed`: the demo board and the test board.
//! - `settings`: the host's settings and folders; `profiles`: profiles and agent configs (their writes).
//! - `lifecycle`: the reactor over `Changes` and startup's recovery.
//! - `board`: the board's reads, rows to wire types. `git_area`: the git area's services and the board they write
//!   through. `seed`: the demo board and the test board.
//! - `rpc`: the RPC server, its registry and one module per RPC group. `about`: what the host says of itself.
//! - `http`: the HTTP edge, `serving` its connections, and `ui` the built web UI it serves.
//! - `lifecycle`: the reactor and the startup recovery. `runs_area`: the runs area (agents' runs) as the composition
//!   root builds it.

pub mod about;
pub mod assistant_area;
pub mod assistant_host;
pub mod board;
pub mod board_links;
pub mod cli;
pub mod copy_config;
pub mod devices;
pub mod flow_area;
pub mod git_area;
pub mod host_tools;
pub mod hosts_area;
pub mod hosts_routes;
pub mod http;
pub mod lifecycle;
pub mod plugins_area;
pub mod profiles;
pub mod rpc;
pub mod runs_area;
pub mod seed;
pub mod serving;
pub mod settings;
pub mod settings_sync;
pub mod spaces_relay;
pub mod task_deletion;
pub mod telemetry_cli;
pub mod ui;
