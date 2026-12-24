//! The server's log: a line on stderr for each thing worth knowing, with the module it is about.

pub fn line(level: &str, module: &str, text: &str) {
    eprintln!("{}  {level} {module}: {text}", super::time::now());
}

#[macro_export]
macro_rules! info {
    ($module:expr, $($arg:tt)+) => { $crate::platform::log::line("INFO", $module, &format!($($arg)+)) };
}
#[macro_export]
macro_rules! warn {
    ($module:expr, $($arg:tt)+) => { $crate::platform::log::line("WARN", $module, &format!($($arg)+)) };
}
#[macro_export]
macro_rules! error {
    ($module:expr, $($arg:tt)+) => { $crate::platform::log::line("ERROR", $module, &format!($($arg)+)) };
}
