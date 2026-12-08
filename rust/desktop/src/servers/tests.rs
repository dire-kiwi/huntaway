//! Servers.test.ts's cases, for real: launchers that are shell scripts standing in for bin/huntaway (they print the
//! ready line, exit, or say the backup failed), on a free port of 127.0.0.1 with a temp data folder, and a plain HTTP
//! server standing in for a server already running. Each test waits on what the processes print, not on time.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use super::*;
use crate::health::tests::{free_port, health_server};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!(
            "desktop-servers-{name}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A stand-in launcher at `file`: it records its arguments, environment and pid beside itself, then says it is ready
/// (and waits to be stopped; "held", once something is written to the fifo `<file>.go`), exits, says it couldn't back up the database and exits, or reports its start.
fn launcher(file: &Path, behaviour: &str, token: &str) -> PathBuf {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let says = match behaviour {
        "ready" => format!("echo 'HUNTAWAY_READY {{\"port\":1,\"token\":\"{token}\"}}'\nexec sleep 600"),
        "held" => format!("read -r _ < \"$0.go\"\necho 'HUNTAWAY_READY {{\"port\":1,\"token\":\"{token}\"}}'\nexec sleep 600"),
        "exit" => "echo 'it went wrong' >&2\nexit 1".into(),
        "backup" => "echo 'HUNTAWAY_BACKUP_FAILED {\"reason\":\"space\",\"why\":\"No space left on device\",\"dir\":\"/backups\"}'\nexit 1".into(),
        "progress" => [
            r#"head -c 3000 /dev/zero > "$0.backup.db""#.to_owned(),
            r#"echo 'HUNTAWAY_PROGRESS {"step":"backup","done":0,"total":3000,"file":"'"$0.backup.db"'"}'"#.into(),
            "echo 'INFO server: backing up' >&2".into(),
            "sleep 1".into(),
            r#"echo 'HUNTAWAY_PROGRESS {"step":"migrate","done":0,"total":2}'"#.into(),
            r#"echo 'HUNTAWAY_PROGRESS {"step":"migrate","done":1,"total":2}'"#.into(),
            "echo 'a line of its own on stdout'".into(),
            r#"echo 'HUNTAWAY_PROGRESS {"step":"start"}'"#.into(),
            format!("echo 'HUNTAWAY_READY {{\"port\":1,\"token\":\"{token}\"}}'"),
            "exec sleep 600".into(),
        ]
        .join("\n"),
        other => panic!("{other}"),
    };
    huntaway_platform::proc::write_executable(
        file,
        format!("#!/bin/sh\necho \"$*\" > \"$0.args\"\nenv > \"$0.env\"\necho $$ > \"$0.pid\"\necho x >> \"$0.starts\"\n{says}\n"),
    )
    .unwrap();
    file.to_path_buf()
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn servers(desktop: Desktop) -> (Servers, Arc<Mutex<Vec<News>>>) {
    let heard = Arc::new(Mutex::new(vec![]));
    let h = heard.clone();
    let s = Servers::with_env(desktop, move |n| h.lock().unwrap().push(n), |_| None);
    (s, heard)
}

fn desktop(dir: &Path, port: u16, bin: Option<&Path>) -> Desktop {
    let mut d = Desktop::for_test(&dir.join("data"), port);
    d.server_bin = bin.map(Path::to_path_buf);
    d
}

#[test]
fn starts_the_launcher_reads_its_token_and_stops_it_with_the_app() {
    let t = Temp::new("start");
    let port = free_port();
    let bin = launcher(&t.0.join("bin/huntaway"), "ready", "the-token");
    let (s, _) = servers(desktop(&t.0, port, Some(&bin)));
    let target = s.resolve().unwrap();
    assert_eq!(
        target,
        Target {
            base: format!("http://127.0.0.1:{port}"),
            token: "the-token".into()
        }
    );
    assert_eq!(
        read(format!("{}.args", bin.display())).trim(),
        format!(
            "serve --port {port} --data-dir {}",
            t.0.join("data").display()
        )
    );
    let pid: u32 = read(format!("{}.pid", bin.display()))
        .trim()
        .parse()
        .unwrap();
    assert!(alive(pid));
    assert!(s.running());
    // Quitting stops the server started here (SIGTERM to the launcher), and waits for it.
    assert!(s.quit());
    assert!(!alive(pid) || is_zombie_free(pid));
    assert!(!s.running());
    // Nothing more to stop.
    assert!(!s.quit());
}

/// The launcher was the test's child: once reaped (the servers' thread waits for it) it's gone.
fn is_zombie_free(pid: u32) -> bool {
    !std::path::Path::new(&format!("/proc/{pid}")).exists()
}

#[test]
fn windows_that_load_together_share_one_start() {
    let t = Temp::new("share");
    let port = free_port();
    let bin = launcher(&t.0.join("bin/huntaway"), "held", "tok");
    let go = format!("{}.go", bin.display());
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&go)
            .status()
            .unwrap()
            .success()
    );
    let (s, _) = servers(desktop(&t.0, port, Some(&bin)));
    let (tx, rx) = mpsc::channel();
    for _ in 0..3 {
        let (s, tx) = (s.clone(), tx.clone());
        std::thread::spawn(move || tx.send(s.resolve().unwrap().token).unwrap());
    }
    // The server is ready only once all three wait for the one start (each holds it, as the servers' state does).
    while s.state().resolving.as_ref().map_or(0, Arc::strong_count) < 4 {
        std::thread::yield_now();
    }
    std::fs::write(&go, "go\n").unwrap();
    let tokens: Vec<String> = (0..3).map(|_| rx.recv().unwrap()).collect();
    assert!(tokens.iter().all(|t| t == "tok"));
    assert_eq!(read(format!("{}.starts", bin.display())), "x\n");
    s.quit();
}

#[test]
fn says_when_it_is_starting_a_server() {
    let t = Temp::new("starting");
    let port = free_port();
    let bin = launcher(&t.0.join("bin/huntaway"), "ready", "early-token");
    let (s, heard) = servers(desktop(&t.0, port, Some(&bin)));
    assert_eq!(s.resolve().unwrap().token, "early-token");
    let starting: Vec<bool> = heard
        .lock()
        .unwrap()
        .iter()
        .filter_map(|n| match n {
            News::Starting(b) => Some(*b),
            _ => None,
        })
        .collect();
    assert_eq!(starting, [true, false]);
    assert!(!s.starting());
    s.quit();
}

#[test]
fn uses_a_server_already_answering_on_the_port_and_starts_nothing() {
    let t = Temp::new("attach");
    let port = health_server(200);
    std::fs::create_dir_all(t.0.join("data")).unwrap();
    std::fs::write(t.0.join("data/auth_token"), "from-the-file\n").unwrap();
    let bin = launcher(&t.0.join("bin/huntaway"), "ready", "tok");
    let (s, _) = servers(desktop(&t.0, port, Some(&bin)));
    assert_eq!(
        s.resolve().unwrap(),
        Target {
            base: format!("http://127.0.0.1:{port}"),
            token: "from-the-file".into()
        }
    );
    assert!(!Path::new(&format!("{}.starts", bin.display())).exists());
    // One this app attached to is left alone on quit.
    assert!(!s.quit());
}

#[test]
fn remote_mode_uses_the_configured_server_and_starts_nothing() {
    let t = Temp::new("remote");
    let bin = launcher(&t.0.join("bin/huntaway"), "ready", "tok");
    let mut d = desktop(&t.0, 1, Some(&bin));
    d.file.server_url = Some("https://board.example.invalid/".into());
    d.file.token = Some("remote".into());
    let (s, _) = servers(d);
    assert_eq!(
        s.resolve().unwrap(),
        Target {
            base: "https://board.example.invalid".into(),
            token: "remote".into()
        }
    );
    assert!(!Path::new(&format!("{}.starts", bin.display())).exists());
}

#[test]
fn a_server_that_couldnt_back_up_the_database_says_why() {
    let t = Temp::new("backup");
    let port = free_port();
    let bin = launcher(&t.0.join("bin/huntaway"), "backup", "tok");
    let (s, _) = servers(desktop(&t.0, port, Some(&bin)));
    let e = s.resolve().unwrap_err();
    assert_eq!(e.backup.as_ref().map(|b| b.reason.as_str()), Some("space"));
    assert_eq!(
        e.message,
        "It couldn't back up the database: No space left on device"
    );
}

#[test]
fn a_server_that_exits_at_once_fails_the_start_and_its_last_output_is_kept() {
    let t = Temp::new("exit");
    let port = free_port();
    let bin = launcher(&t.0.join("bin/huntaway"), "exit", "tok");
    let (s, _) = servers(desktop(&t.0, port, Some(&bin)));
    let e = s.resolve().unwrap_err();
    assert_eq!(e.message, "Server exited with code 1");
    assert_eq!(s.log(), ["it went wrong"]);
}

#[test]
fn follows_the_servers_start_for_the_progress_page() {
    let t = Temp::new("progress");
    let port = free_port();
    let bin = launcher(&t.0.join("bin/huntaway"), "progress", "secret-token");
    let (s, heard) = servers(desktop(&t.0, port, Some(&bin)));
    assert_eq!(s.resolve().unwrap().token, "secret-token");
    let mut steps: Vec<String> = vec![];
    for n in heard.lock().unwrap().iter() {
        if let News::Startup(st) = n {
            let v = &st.view;
            let view = format!(
                "{}{}{}",
                v.step,
                v.detail
                    .as_ref()
                    .map_or(String::new(), |d| format!(" ({d})")),
                v.share
                    .map_or(String::new(), |s| format!(" {}%", (s * 100.).round()))
            );
            if steps.last() != Some(&view) {
                steps.push(view);
            }
        }
    }
    assert!(steps.contains(&"Backing up the database (3 KB of 3 KB, so that it can go back if the new version is no good) 100%".into()), "{steps:?}");
    assert!(steps.contains(&"Updating the database (1 of 2) 0%".into()));
    assert!(steps.contains(&"Updating the database (2 of 2) 50%".into()));
    assert!(steps.contains(&"Starting the board".into()));
    assert_eq!(steps.last().map(String::as_str), Some("Opening the board"));
    assert_eq!(
        s.log(),
        ["INFO server: backing up", "a line of its own on stdout"]
    );
    s.quit();
}

#[test]
fn finds_the_server_to_start() {
    let t = Temp::new("find");
    // A checkout: its launcher, run as the Rust server.
    std::fs::create_dir_all(t.0.join("apps/server/bin")).unwrap();
    std::fs::write(t.0.join("Cargo.toml"), "").unwrap();
    std::fs::write(t.0.join("apps/server/bin/huntaway"), "").unwrap();
    std::fs::create_dir_all(t.0.join("target/debug")).unwrap();
    std::fs::write(t.0.join("target/debug/huntaway-rs"), "").unwrap();
    let exe = t.0.join("target/debug/huntaway-desktop");
    let mut d = Desktop::for_test(&t.0.join("data"), 1);
    d.exe_dir = exe.parent().map(Path::to_path_buf);
    d.checkout_root = crate::config::checkout_of(&exe);
    let c = find_server(&d, |_| None).unwrap();
    assert_eq!(c.bin, t.0.join("apps/server/bin/huntaway"));
    assert!(c.env.contains(&("HUNTAWAY_IMPL".into(), "rust".into())));
    assert!(
        c.env.contains(&(
            "HUNTAWAY_RS_BIN".into(),
            t.0.join("target/debug/huntaway-rs")
                .to_string_lossy()
                .into_owned()
        ))
    );
    // A release with the app in it: the huntaway beside it, with release updates on.
    let release = t.0.join("release");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::write(release.join("huntaway"), "").unwrap();
    let mut r = Desktop::for_test(&t.0.join("data"), 1);
    r.exe_dir = Some(release.clone());
    let c = find_server(&r, |_| None).unwrap();
    assert_eq!(c.bin, release.join("huntaway"));
    assert!(c.env.contains(&(
        "HUNTAWAY_RELEASE_UPDATES".into(),
        "dire-kiwi/huntaway".into()
    )));
    // serverBin wins; none at all says how to set one.
    r.server_bin = Some(release.join("huntaway"));
    assert!(find_server(&r, |_| None).unwrap().env.is_empty());
    assert!(find_server(&Desktop::for_test(&t.0, 1), |_| None).is_err());
}

#[test]
fn a_servers_output_is_read_past_bytes_that_arent_text() {
    let got: Vec<String> = text_lines(&b"one\r\ncaf\xe9\nHUNTAWAY_READY {}"[..]).collect();
    assert_eq!(got, ["one", "caf\u{fffd}", "HUNTAWAY_READY {}"]);
}
