//! The server here is a script that says what a server says and then waits, on a port that nothing listens on.

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::local::place::tests::Folder;

const SOON: Duration = Duration::from_secs(20);
const QUICK: Pace = Pace {
    look: Duration::from_millis(5),
    watch: Duration::from_millis(10),
    quiet: Duration::from_millis(400),
    again: Duration::from_millis(1),
    stop: Duration::from_secs(10),
};
/// It never gives up on a quiet one.
const PATIENT: Pace = Pace { quiet: SOON, ..QUICK };

fn script(dir: &Folder, file: &str, says: &str) -> PathBuf {
    let at = dir.put(file, &format!("#!/bin/sh\necho \"$$ $*\" >> \"{}\"\n{says}\n", dir.0.join("runs").display()));
    assert!(std::fs::set_permissions(&at, PermissionsExt::from_mode(0o755)).is_ok());
    at
}

const READY: &str = "echo 'HUNTAWAY_READY {\"port\":1,\"token\":\"abc\"}'; exec sleep 600";

fn place(dir: &Folder, port: u16) -> Place {
    Place {
        config: dir.0.join("config"),
        data: dir.0.join("data"),
        port,
        server: Some(dir.0.join("server")),
        path: "/usr/bin:/bin".into(),
        shell: "/bin/sh".into(),
        ..Place::default()
    }
}

/// A port that nothing listens on, and that the system gives to nobody who asks for any: those start at 32768.
fn free() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = std::process::id().wrapping_mul(16);
    let mut tried = std::iter::repeat_with(|| start.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed)) % 12_000 + 20_000);
    let free = tried.by_ref().take(12_000).filter_map(|port| u16::try_from(port).ok()).find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok());
    free.unwrap_or_else(|| panic!("every port is taken"))
}

/// The processes that were started, in turn.
fn runs(dir: &Folder) -> Vec<u32> {
    let had = std::fs::read_to_string(dir.0.join("runs")).unwrap_or_default();
    had.lines().filter_map(|l| l.split(' ').next()?.parse().ok()).collect()
}

struct Window {
    server: Server,
    woken: Receiver<()>,
}

impl Window {
    fn open(place: Place, pace: Pace) -> Self {
        let (wake, woken) = channel();
        let wake = Mutex::new(wake);
        let wake: Wake = Arc::new(move || {
            let _gone = wake.lock().unwrap_or_else(PoisonError::into_inner).send(());
        });
        Self { server: Server::paced(place, wake, pace), woken }
    }

    fn until(&self, is: impl Fn(&Shown) -> bool) -> Shown {
        let end = Instant::now() + SOON;
        loop {
            let shown = self.server.shown();
            if is(&shown) {
                return shown;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(self.woken.recv_timeout(left).is_ok(), "it stays {shown:?}");
        }
    }

    fn up(&self) -> BoardLink {
        match self.until(|s| matches!(s.now, Now::Up(_))).now {
            Now::Up(link) => link,
            other => panic!("{other:?}"),
        }
    }

    fn fault(&self) -> Fault {
        match self.until(|s| matches!(s.now, Now::Failed(_))).now {
            Now::Failed(fault) => fault,
            other => panic!("{other:?}"),
        }
    }

    fn close(self) {
        let (tell, told) = channel();
        self.server.stop(move || {
            let _gone = tell.send(());
        });
        assert!(told.recv_timeout(SOON).is_ok());
    }
}

#[test]
fn it_is_started_once_and_the_last_window_stops_it() {
    let dir = Folder::new("server-once");
    script(&dir, "server", READY);
    let place = place(&dir, free());
    let one = Window::open(place.clone(), PATIENT);
    assert_eq!(one.up(), BoardLink { url: place.url(), token: "abc".into() });
    let pid = runs(&dir)[0];
    let log = std::fs::metadata(place.config.join(LOG)).map(|m| m.permissions().mode() & 0o777);
    assert_eq!(log.ok(), Some(0o600), "it has the token in it");

    // Nothing listens on the port here, so the second window waits for the one that is alive.
    let two = Window::open(place.clone(), PATIENT);
    two.until(|s| s.now == Now::Starting(Step::new("Waiting for the server")));
    one.close();
    assert!(born(pid).is_some(), "the other window uses it");
    two.close();
    assert_eq!((born(pid), runs(&dir).len()), (None, 1));
    assert!(!place.config.join(RECORD).exists());
}

#[test]
fn one_that_is_lost_is_started_again_until_it_is_lost_too_often() {
    let dir = Folder::new("server-lost");
    script(&dir, "server", READY);
    let window = Window::open(place(&dir, free()), PATIENT);
    window.up();
    for nth in 1..=5 {
        signal(runs(&dir)[nth - 1], true);
        window.until(|_| runs(&dir).len() > nth);
        window.up();
    }
    signal(runs(&dir)[5], true);
    let fault = window.fault();
    assert_eq!((fault.title.as_deref(), fault.why.as_str()), (Some("Huntaway's server stopped"), "It stopped 6 times in five minutes."));
    window.server.retry(false);
    window.until(|_| runs(&dir).len() == 7);
    window.up();
    window.close();
}

#[test]
fn what_it_says_while_it_starts_is_shown_and_a_failed_backup_can_be_done_without() {
    let dir = Folder::new("server-backup");
    script(
        &dir,
        "server",
        "[ -n \"$HUNTAWAY_SKIP_DB_BACKUP_ONCE\" ] && { echo 'HUNTAWAY_READY {\"port\":1,\"token\":null}'; exec sleep 600; }\n\
         echo hello\necho 'HUNTAWAY_BACKUP_FAILED {\"reason\":\"space\",\"why\":\"no room\",\"dir\":\"/d\"}'\nexit 3",
    );
    dir.put("data/auth_token", "kept\n");
    let window = Window::open(place(&dir, free()), PATIENT);
    let fault = window.fault();
    assert_eq!(fault.why, "It couldn't back up the database: no room");
    assert_eq!(fault.backup.map(|b| b.reason).as_deref(), Some("space"));
    assert_eq!(window.server.shown().log, ["hello"], "what is for the app isn't for the person");
    window.server.retry(true);
    assert_eq!(window.up().token, "kept", "one that was given its token doesn't say it");
    window.close();
}

#[test]
fn one_that_says_nothing_is_given_up_and_taken_when_it_comes_after_all() {
    let dir = Folder::new("server-quiet");
    let port = free();
    script(&dir, "server", "exec sleep 600");
    dir.put("data/auth_token", "late");
    let window = Window::open(place(&dir, port), QUICK);
    assert!(window.fault().why.starts_with("The server didn't start: it said nothing for"));
    let _answers = healthy(port);
    assert_eq!(window.up().token, "late");
    window.close();
    assert_eq!(born(runs(&dir)[0]), None);
}

/// A server of someone else's on `port`.
fn healthy(port: u16) -> std::thread::JoinHandle<()> {
    answering(port, usize::MAX)
}

/// The same, which is gone once it was asked this often.
fn answering(port: u16, times: usize) -> std::thread::JoinHandle<()> {
    // A program that another test starts may have a copy of what found the port free, for a moment.
    let end = Instant::now() + SOON;
    let listener = std::iter::repeat_with(|| TcpListener::bind(("127.0.0.1", port))).find(|l| l.is_ok() || Instant::now() > end);
    let listener = listener.and_then(Result::ok).unwrap_or_else(|| panic!("{port} is taken"));
    std::thread::spawn(move || {
        for line in listener.incoming().flatten().take(times) {
            let mut line = line;
            let _asked = line.read(&mut [0; 512]);
            let _said = line.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        }
    })
}

#[test]
fn one_that_someone_else_started_is_used_and_left_alone() {
    let dir = Folder::new("server-theirs");
    dir.put("data/auth_token", "theirs");
    let port = free();
    let _answers = healthy(port);
    let window = Window::open(place(&dir, port), PATIENT);
    assert_eq!(window.up().token, "theirs");
    window.close();
    assert_eq!(probe(port), Probe::Up);
    assert!(runs(&dir).is_empty());
}

#[test]
fn one_that_someone_else_started_is_waited_for_until_another_is_asked_for() {
    let dir = Folder::new("server-away");
    script(&dir, "server", READY);
    dir.put("data/auth_token", "theirs");
    let port = free();
    let window = {
        let first = answering(port, 3);
        let window = Window::open(place(&dir, port), QUICK);
        assert_eq!(window.up().token, "theirs");
        window.until(|s| s.away);
        assert!(first.join().is_ok());
        window
    };
    assert!(matches!(window.server.shown().now, Now::Up(_)), "the board stays");
    // It comes back by itself, with another token.
    dir.put("data/auth_token", "newer");
    let again = answering(port, 3);
    window.until(|s| matches!(&s.now, Now::Up(link) if link.token == "newer"));
    window.until(|s| s.away);
    assert!(again.join().is_ok() && runs(&dir).is_empty(), "none was started beside it");
    window.server.retry(false);
    window.until(|s| matches!(&s.now, Now::Up(link) if link.token == "abc") && !s.away);
    assert_eq!(runs(&dir).len(), 1);
    window.close();
}

#[test]
fn one_that_took_the_port_before_the_apps_own_is_someone_elses() {
    let dir = Folder::new("server-raced");
    let taken = dir.0.join("taken");
    script(&dir, "server", &format!("until [ -e '{}' ]; do sleep 0.01; done; exit 1", taken.display()));
    dir.put("data/auth_token", "theirs");
    let port = free();
    let window = Window::open(place(&dir, port), PATIENT);
    window.until(|s| s.now == Now::Starting(Step::new("Starting the server")));
    let theirs = answering(port, 10);
    dir.put("taken", "");
    assert_eq!(window.up().token, "theirs");
    assert!(!dir.0.join("config").join(RECORD).exists(), "what the app started is over");
    window.until(|s| s.away);
    assert!(theirs.join().is_ok());
    assert_eq!(runs(&dir).len(), 1, "no second one was started beside it");
    window.close();
}

#[test]
fn one_that_takes_over_from_the_apps_own_is_someone_elses() {
    let dir = Folder::new("server-taken-over");
    script(&dir, "server", READY);
    dir.put("data/auth_token", "theirs");
    let port = free();
    let window = Window::open(place(&dir, port), PATIENT);
    assert_eq!(window.up().token, "abc");
    // It is only asked once the app's own is gone.
    let theirs = answering(port, 3);
    signal(runs(&dir)[0], true);
    window.until(|s| s.away);
    assert!(theirs.join().is_ok());
    assert_eq!(runs(&dir).len(), 1);
    window.close();
}

#[test]
fn an_update_that_does_not_start_is_noted_and_the_one_before_it_runs() {
    let dir = Folder::new("server-update");
    for version in ["9.0.0", "9.1.0"] {
        dir.put(&format!("data/app/{version}/ia-shim"), "");
        dir.put(&format!("data/app/{version}/ui/index.html"), "");
    }
    script(&dir, "data/app/9.0.0/huntaway", READY);
    script(&dir, "data/app/9.1.0/huntaway", "exit 1");
    script(&dir, "resources/huntaway", "exit 1");
    dir.put("data/app/state.json", r#"{"current":"9.1.0","previous":"9.0.0"}"#);
    let place = Place { server: None, bundle: Some(dir.0.join("resources")), ..place(&dir, free()) };
    let window = Window::open(place.clone(), PATIENT);
    window.up();
    let state = std::fs::read(place.data.join("app/state.json")).ok().and_then(|s| serde_json::from_slice::<Value>(&s).ok());
    assert_eq!(state.map(|s| s["bad"].clone()), Some(json!(["9.1.0"])));
    assert!(window.server.shown().log.iter().any(|l| l == "huntaway 9.1.0 didn't start (The server exited with code 1.)"));
    window.close();
}

#[test]
fn one_that_starts_itself_again_says_how_far_it_is() {
    let dir = Folder::new("server-again");
    // A pipe for each step: one that is opened again could be read before its first writer is done.
    let pipes = ["migrate", "ready"].map(|name| dir.0.join(name));
    assert!(Command::new("mkfifo").args(&pipes).status().is_ok_and(|status| status.success()));
    let [migrate, ready] = &pipes;
    let steps = "echo 'HUNTAWAY_PROGRESS {\"step\":\"migrate\",\"done\":1,\"total\":4}'";
    let waits = |at: &Path| format!("read -r _ < {}", at.display());
    let says = format!("echo 'HUNTAWAY_READY {{\"port\":1,\"token\":\"abc\"}}'\n{}\n{steps}\n{}\n{READY}", waits(migrate), waits(ready));
    script(&dir, "server", &says);
    let window = Window::open(place(&dir, free()), PATIENT);
    window.up();
    assert!(std::fs::write(migrate, "go\n").is_ok());
    let shown = window.until(|s| s.again.is_some());
    assert_eq!(shown.again.and_then(|s| s.more).as_deref(), Some("2 of 4"));
    assert!(matches!(shown.now, Now::Up(_)), "the board stays");
    assert!(std::fs::write(ready, "go\n").is_ok());
    window.until(|s| s.again.is_none());
    window.close();
}

#[test]
fn there_is_none_to_start() {
    let dir = Folder::new("server-none");
    let window = Window::open(place(&dir, free()), PATIENT);
    assert!(window.fault().why.starts_with("Couldn't find Huntaway's server"));
    window.close();
}
