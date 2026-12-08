//! forwards.test.ts, with fake tailcats: nothing here reaches another machine, or listens.

use std::path::{Path, PathBuf};

use huntaway_platform::proc::write_executable;

use super::*;

const BOARD: &str = "http://127.0.0.1:7999";
const OLD: &str = "tcAAAAAAAAAAoldshare";
const NEW: &str = "tcBBBBBBBBBBnewshare";
const SLOW: &str = "tcSSSSSSSSSSslowshare";

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let file = dir.join(name);
    write_executable(&file, format!("#!/bin/sh\n{body}\n")).expect("a script");
    file
}

/// Whether process `pid` is still running.
fn alive(pid: i32) -> bool {
    // SAFETY: kill(2) with no signal only asks.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// A fake tailcat in a new folder that forwards on a port of its address's (40001 for `OLD`, 40002 for `NEW`, 40003
/// else) and writes its pid to `<address>.pid` there. `SLOW`'s says it has started through the fifo `started`, and where
/// it forwards only once something is written to the fifo `go`. Each start adds its address to `starts` there.
struct Fake {
    dir: tempfile::TempDir,
    bin: PathBuf,
}

impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let d = dir.path().display();
        let made = Command::new("mkfifo")
            .args([dir.path().join("started"), dir.path().join("go")])
            .status();
        assert!(made.expect("mkfifo").success());
        let bin = script(
            dir.path(),
            "tailcat",
            &format!(
                r##"echo "$2" >> "{d}/starts"
echo $$ > "{d}/$2.pid"
case "$2" in {OLD}) p=40001;; {NEW}) p=40002;; {SLOW}) p=40009; echo up > "{d}/started"; read -r _ < "{d}/go";; *) p=40003;; esac
echo "# forwarding 127.0.0.1:$p -> remote localhost:$3" >&2
exec sleep 60"##
            ),
        );
        Self { dir, bin }
    }

    fn pid(&self, address: &str) -> i32 {
        let text = self.read(&format!("{address}.pid"));
        let pid = text.trim().parse().expect("a pid");
        assert!(pid > 0, "never a process group");
        pid
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).expect(name)
    }

    fn forwards(&self) -> Forwards {
        forwards(&self.bin.display().to_string())
    }
}

/// The forwards of an app in a checkout, with `HUNTAWAY_TAILCAT` as `tailcat`.
fn forwards(tailcat: &str) -> Forwards {
    Forwards::new(Setup {
        tailcat: tailcat.to_owned(),
        packaged: false,
        login_shell: "/bin/sh".into(),
        path: std::env::var("PATH").unwrap_or_default(),
    })
}

fn url(port: u16) -> Result<String, String> {
    Ok(format!("http://127.0.0.1:{port}/"))
}

#[test]
fn reads_where_tailcat_forward_listens() {
    for (line, at) in [
        (
            "# forwarding 127.0.0.1:43265 -> remote localhost:38701",
            Some("127.0.0.1:43265"),
        ),
        (
            "# forwarding [::1]:4000 -> remote localhost:5173\n",
            Some("[::1]:4000"),
        ),
        // Another machine's, or another line.
        ("# forwarding 0.0.0.0:43265 -> remote localhost:38701", None),
        ("# Selected bootstrap relay region 302, San Francisco", None),
    ] {
        assert_eq!(forwarded_at(line), at, "{line}");
    }
}

#[test]
fn takes_only_a_tailcat_address() {
    assert!(is_tailcat_address(
        "tcpGFwWCAniKgNj2aLQJuWpphvNUSmQTqXbMLTVzlyKCcZcvVLe2FrWCB7I0Fi3U-Xl0CPqztpAmC_8"
    ));
    for bad in ["--help", "tc", "tc abc defghijk", "example.com", "42", ""] {
        assert!(!is_tailcat_address(bad), "{bad}");
    }
}

#[test]
fn tells_a_local_port_tailcat_cant_have_from_its_other_errors() {
    assert!(cant_listen(
        "listen on 127.0.0.1:4592: listen tcp 127.0.0.1:4592: bind: address already in use"
    ));
    assert!(cant_listen(
        "listen on 127.0.0.1:80: listen tcp 127.0.0.1:80: bind: permission denied"
    ));
    assert!(!cant_listen("invalid tailcat address"));
}

#[test]
fn says_tailcat_isnt_installed_when_theres_none() {
    assert_eq!(
        forwards("no-such-tailcat-here").forward(BOARD, "tcpGFwWCAniKgNj2aLQJuWpph", 5173, None),
        Err("tailcat isn't installed on this computer (looked for no-such-tailcat-here): see https://tailscale.com/tailcat".into())
    );
}

#[test]
fn a_packaged_app_finds_tailcat_on_its_login_shells_path_as_a_terminal_would() {
    let dir = tempfile::tempdir().expect("a folder");
    // tailcat is only in a folder the login shell's PATH has (~/go/bin, Homebrew's), not in the app's own.
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    script(
        &bin,
        "tailcat",
        "echo \"# forwarding 127.0.0.1:43265 -> remote localhost:$3\" >&2\nexec sleep 60",
    );
    let shell = script(
        dir.path(),
        "login-shell",
        &format!(
            "echo hello from the profile; PATH={}:/usr/bin:/bin; export PATH; exec /bin/sh -c \"$2\"",
            bin.display()
        ),
    );
    let app = Forwards::new(Setup {
        tailcat: "tailcat".into(),
        packaged: true,
        login_shell: shell.display().to_string(),
        path: "/usr/bin:/bin".into(),
    });
    assert_eq!(
        app.forward(BOARD, "tcpGFwWCAniKgNj2aLQJuWpph", 5173, None),
        url(43265)
    );
}

// HE-154: an agent's links name the server's port, so it's that here too when it can be.
#[test]
fn forwards_to_the_same_port_here_or_to_a_free_one_when_thats_taken() {
    let dir = tempfile::tempdir().expect("a folder");
    let asked = dir.path().join("asked");
    // As tailcat v0.8.0: 4592 is taken here, and 0 gives 43265.
    let bin = script(
        dir.path(),
        "tailcat",
        &format!(
            r##"echo "$3" >> "{}"
local=${{3%%:*}}
if [ "$local" = 4592 ]; then
  echo "listen on 127.0.0.1:4592: listen tcp 127.0.0.1:4592: bind: address already in use" >&2
  exit 1
fi
[ "$local" = 0 ] && local=43265
echo "# forwarding 127.0.0.1:$local -> remote localhost:${{3#*:}}" >&2
exec sleep 60"##,
            asked.display()
        ),
    );
    let f = forwards(&bin.display().to_string());
    assert_eq!(f.forward(BOARD, OLD, 4391, Some("host-1")), url(4391));
    assert_eq!(f.forward(BOARD, NEW, 4592, Some("host-1")), url(43265));
    assert_eq!(
        std::fs::read_to_string(asked).expect("asked"),
        "4391:4391\n4592:4592\n0:4592\n"
    );
}

#[test]
fn says_why_tailcat_stopped() {
    let dir = tempfile::tempdir().expect("a folder");
    let bin = |name: &str, body: &str| script(dir.path(), name, body).display().to_string();
    let wrong = bin("wrong", "echo '# invalid tailcat address' >&2; exit 1");
    assert_eq!(
        forwards(&wrong).forward(BOARD, OLD, 5173, Some("host-1")),
        Err("tailcat: invalid tailcat address".into())
    );
    let silent = bin("silent", "exit 1");
    assert_eq!(
        forwards(&silent).forward(BOARD, OLD, 5173, Some("host-1")),
        Err("tailcat stopped before it forwarded the port".into())
    );
    // No port at all here: said, not tried again.
    let none = bin("none", "echo 'listen on 127.0.0.1:0: no' >&2; exit 1");
    assert_eq!(
        forwards(&none).forward(BOARD, OLD, 5173, Some("host-1")),
        Err("tailcat: listen on 127.0.0.1:0: no".into())
    );
}

#[test]
fn a_new_share_of_a_hosts_port_stops_the_forward_of_its_last_one() {
    let fake = Fake::new();
    let f = fake.forwards();
    assert_eq!(f.forward(BOARD, OLD, 5173, Some("host-1")), url(40001));
    let old = fake.pid(OLD);
    // Asked again, the same.
    assert_eq!(f.forward(BOARD, OLD, 5173, Some("host-1")), url(40001));
    assert_eq!(fake.pid(OLD), old);
    // The server stopped and started again, and was shared again: its new address.
    assert_eq!(f.forward(BOARD, NEW, 5173, Some("host-1")), url(40002));
    assert!(!alive(old), "the old forward is stopped");
    assert!(alive(fake.pid(NEW)));
}

#[test]
fn another_hosts_port_or_another_boards_is_another_forward() {
    const THIRD: &str = "tcCCCCCCCCCCthird";
    let fake = Fake::new();
    let f = fake.forwards();
    assert_eq!(f.forward(BOARD, OLD, 5173, Some("host-1")), url(40001));
    assert_eq!(f.forward(BOARD, NEW, 5173, Some("host-2")), url(40002));
    let other = "http://127.0.0.1:8000";
    assert_eq!(f.forward(other, THIRD, 5173, Some("host-1")), url(40003));
    for address in [OLD, NEW, THIRD] {
        assert!(alive(fake.pid(address)), "{address}");
    }
    // A board from before HE-82 gives no host: each address its own forward.
    assert_eq!(
        f.forward(BOARD, "tcDDDDDDDDDDnohost", 5173, None),
        url(40003)
    );
    assert!(alive(fake.pid(OLD)));
    let bad = |address, port, host| f.forward(BOARD, address, port, Some(host)).unwrap_err();
    assert_eq!(bad("5173", 5173, "host-1"), "That isn't a tailcat address.");
    assert_eq!(bad(NEW, 5173, ""), "That isn't a host.");
    assert_eq!(bad(NEW, 0, "host-1"), "That isn't a port.");
    assert_eq!(bad(NEW, 65536, "host-1"), "That isn't a port.");
}

#[test]
fn the_forwards_stop_with_the_app() {
    let fake = Fake::new();
    let f = fake.forwards();
    assert_eq!(f.forward(BOARD, OLD, 5173, Some("host-1")), url(40001));
    f.stop();
    assert!(!alive(fake.pid(OLD)));
    // Dropped too.
    assert_eq!(f.forward(BOARD, NEW, 5173, Some("host-1")), url(40002));
    drop(f);
    assert!(!alive(fake.pid(NEW)));
}

#[test]
fn a_tailcat_that_stopped_is_started_again() {
    let fake = Fake::new();
    let f = fake.forwards();
    assert_eq!(f.forward(BOARD, OLD, 5173, Some("host-1")), url(40001));
    let first = fake.pid(OLD);
    let slot = lock(&f.forwards).values().next().cloned().expect("it");
    let ended = lock(&slot).as_ref().expect("it").tailcat.ended.clone();
    // SAFETY: kill(2) on the fake this test started, which its parent hasn't reaped.
    unsafe {
        libc::kill(first, libc::SIGKILL);
    }
    let mut flag = lock(&ended.0);
    while !*flag {
        flag = ended.1.wait(flag).expect("its end");
    }
    drop(flag);
    assert_eq!(f.forward(BOARD, OLD, 5173, Some("host-1")), url(40001));
    assert_ne!(fake.pid(OLD), first);
}

#[test]
fn a_slow_forward_doesnt_hold_up_anothers_and_two_asks_of_one_start_one_tailcat() {
    let fake = Fake::new();
    let f = fake.forwards();
    std::thread::scope(|s| {
        // Two clicks on the slow one, and its tailcat started.
        let slow = || f.forward(BOARD, SLOW, 5173, Some("host-1"));
        let (first, second) = (s.spawn(slow), s.spawn(slow));
        assert_eq!(fake.read("started"), "up\n");
        // Meanwhile, another port's and another host's: no wait for it.
        assert_eq!(f.forward(BOARD, OLD, 5174, Some("host-1")), url(40001));
        assert_eq!(f.forward(BOARD, NEW, 5173, Some("host-2")), url(40002));
        // It says where it forwards: both clicks get it, from the one tailcat.
        std::fs::write(fake.dir.path().join("go"), "go\n").expect("go");
        assert_eq!(first.join().expect("the first"), url(40009));
        assert_eq!(second.join().expect("the second"), url(40009));
    });
    let starts = fake.read("starts");
    assert_eq!(starts.lines().filter(|a| *a == SLOW).count(), 1);
}

#[test]
fn the_watchdog_kills_its_command_once_the_apps_end_of_its_stdin_closes_as_when_the_app_crashes() {
    use std::os::unix::process::ExitStatusExt as _;
    let mut child = Command::new("bash")
        .args(["-c", WATCHDOG, "huntaway-tailcat", "sleep", "60"])
        .stdin(Stdio::piped())
        .process_group(0)
        .spawn()
        .expect("bash");
    // The app gone.
    drop(child.stdin.take());
    let status = child.wait().expect("its end");
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert_eq!(WATCHDOG, huntaway_platform::proc::WATCHDOG);
}
