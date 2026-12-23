// A release build on Windows opens no console beside its window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // Rune reads its headless flags only with its tooling: without it, a scene asked for would open a window.
    if !cfg!(feature = "tooling") && std::env::args().skip(1).any(|arg| arg.starts_with("--")) {
        eprintln!("Build with `--features tooling` to use --scene, --snap and Rune's other flags.");
        return ExitCode::from(2);
    }
    huntaway_desktop::start();
    ExitCode::SUCCESS
}
