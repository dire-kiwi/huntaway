//! One app per folder (Electron's single-instance lock, HA-298): the first listens on `<config dir>/desktop.sock`;
//! another started with the same folder asks it to open a window and exits.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

/// The socket of the app running for `config_dir`.
pub fn socket(config_dir: &Path) -> PathBuf {
    config_dir.join("desktop.sock")
}

/// Asks the app already running for `config_dir` to open a window. Whether one was there to ask.
pub fn ask_running(config_dir: &Path) -> bool {
    let Ok(mut s) = UnixStream::connect(socket(config_dir)) else {
        return false;
    };
    s.write_all(b"open\n").is_ok()
}

/// Whether an app is running for `config_dir` (something answers on its socket), without asking it for a window.
pub fn is_running(config_dir: &Path) -> bool {
    UnixStream::connect(socket(config_dir)).is_ok()
}

/// Listens for later starts: `on_open` for each that asks for a window. None when the socket can't be made (the app
/// then runs without the lock).
pub fn listen(config_dir: &Path, on_open: impl Fn() + Send + 'static) -> Option<()> {
    let path = socket(config_dir);
    let _ = std::fs::create_dir_all(config_dir);
    // One left by an app that didn't stop cleanly (nothing answered on it: ask_running was false).
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)
        .map_err(|e| eprintln!("couldn't listen on {}: {e}", path.display()))
        .ok()?;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let mut line = String::new();
            if BufReader::new(stream).read_line(&mut line).is_ok() && line.trim() == "open" {
                on_open();
            }
        }
    });
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_second_start_asks_the_first_for_a_window() {
        let dir = std::env::temp_dir().join(format!("desktop-single-{}", std::process::id()));
        assert!(!ask_running(&dir));
        let (tx, rx) = mpsc::channel();
        listen(&dir, move || tx.send(()).unwrap()).unwrap();
        assert!(ask_running(&dir));
        rx.recv().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
