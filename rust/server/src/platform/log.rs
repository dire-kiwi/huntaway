//! The server's log: a line on stderr for each thing worth knowing, with the module it is about. Telemetry follows it.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use tokio::sync::mpsc;

use crate::contract::types::TelemetryLogs;

#[derive(Clone, Debug)]
pub struct Line {
    pub at: String,
    /// `info`, `warn` or `error`.
    pub level: &'static str,
    pub module: String,
    pub text: String,
}

/// Which lines are followed: none, warnings and errors, or all.
static TAKEN: AtomicU8 = AtomicU8::new(0);
static FOLLOWER: Mutex<Option<mpsc::Sender<Line>>> = Mutex::new(None);
const WAITING: usize = 1000;

pub fn take(logs: TelemetryLogs) {
    let level = match logs {
        TelemetryLogs::Off => 0,
        TelemetryLogs::Warn => 1,
        TelemetryLogs::Info => 2,
    };
    TAKEN.store(level, Ordering::Relaxed);
}
/// The lines from now on. There is one that follows them.
pub fn follow() -> mpsc::Receiver<Line> {
    let (to, lines) = mpsc::channel(WAITING);
    *FOLLOWER.lock().unwrap_or_else(PoisonError::into_inner) = Some(to);
    lines
}

pub fn line(level: &'static str, module: &str, text: &str) {
    let at = super::time::now();
    eprintln!("{at}  {} {module}: {text}", level.to_uppercase());
    let taken = TAKEN.load(Ordering::Relaxed);
    if taken == 2 || (taken == 1 && level != "info") {
        let to = FOLLOWER.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(to) = to.as_ref() {
            // One too many isn't worth waiting for.
            let _ = to.try_send(Line { at, level, module: module.to_owned(), text: text.to_owned() });
        }
    }
}

/// Whether to say too what is only of use when something is looked into: with `HUNTAWAY_DEBUG` set.
pub static DEBUG: LazyLock<bool> = LazyLock::new(|| std::env::var_os("HUNTAWAY_DEBUG").is_some());

#[macro_export]
macro_rules! debug {
    ($module:expr, $($arg:tt)+) => { if *$crate::platform::log::DEBUG { $crate::platform::log::line("info", $module, &format!($($arg)+)) } };
}
#[macro_export]
macro_rules! info {
    ($module:expr, $($arg:tt)+) => { $crate::platform::log::line("info", $module, &format!($($arg)+)) };
}
#[macro_export]
macro_rules! warn {
    ($module:expr, $($arg:tt)+) => { $crate::platform::log::line("warn", $module, &format!($($arg)+)) };
}
#[macro_export]
macro_rules! error {
    ($module:expr, $($arg:tt)+) => { $crate::platform::log::line("error", $module, &format!($($arg)+)) };
}
