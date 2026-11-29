//! Terminals in the browser (HE-141 R7.1; apps/server/src/terminal, docs/plan/06-server.md, Terminal): a tmux session
//! per task and per terminal tool, on the data folder's own tmux server, attached to a websocket through a pty.
//!
//! - [`tmux`]: the socket, the sessions' names, the arguments and environment of every tmux command (`tmux.ts`).
//! - [`pty`]: a command in a pseudo-terminal of its own, on the system's `openpty` (`Pty.ts`, without its Python).
//! - [`relay`]: a socket relayed to a pty: frames, flow control by acknowledgements, pings (`attach.ts`).
//! - [`places`]: where a task's terminal starts and with what (`LaunchFacts.workEnv`, `TaskTmp.ensure`).
//! - [`service`]: [`Terminals`], the area's service: status, tickets, the socket, kill, keepalive, the reaper.

pub mod places;
pub mod pty;
pub mod relay;
pub mod service;
pub mod tmux;

pub use places::{Places, StorePlaces, WorkEnv};
pub use relay::{Incoming, Outgoing};
pub use service::{
    Attach, Clock, Commands, RealCommands, SystemClock, TerminalError, TerminalSize, Terminals,
};
