//! The app's own update, end to end with the real binary (`huntaway-desktop --update`, the same code as Settings →
//! Server's Update app button): installed as release 1.0.0 in a folder, it finds 1.1.0 through a fake board and a fake
//! GitHub on 127.0.0.1, downloads and checks it, swaps it in and starts it, headless (`ZED_HEADLESS`: GPUI's headless
//! platform, no window on any display), and the new app says its window is open. A 1.2.0 whose app doesn't start is
//! put back. Nothing real is reached: the environment is cleared, the server the new app would start is a stand-in.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use huntaway_desktop::update::fake::{self, Fake};
use huntaway_desktop::update::{EXE, asset_name, asset_platform};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_huntaway-desktop");

struct Ran {
    ok: bool,
    stdout: String,
    stderr: String,
}

struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> World {
        let w = World {
            dir: tempfile::Builder::new()
                .prefix("huntaway-desktop-self-update-")
                .tempdir()
                .unwrap(),
        };
        for d in ["home", "config", "data", "apps", "work"] {
            std::fs::create_dir_all(w.path(d)).unwrap();
        }
        // The server the new app starts: one that exits at once (its window shows the error page).
        let server = w.path("no-server");
        std::fs::write(&server, "#!/bin/sh\necho no server here >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
        w
    }

    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }

    /// The app as release 1.0.0 is installed: the real binary in a folder with its build.json.
    fn install(&self) -> PathBuf {
        let root = self.path("apps/huntaway-desktop");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::copy(BIN, root.join(EXE)).unwrap();
        std::fs::write(root.join("huntaway"), "#!/bin/sh\n").unwrap();
        std::fs::write(
            root.join("build.json"),
            "{ \"version\": \"1.0.0\", \"commit\": \"test\", \"server\": \"rust\" }\n",
        )
        .unwrap();
        root
    }

    /// `exe` with `args`, in a cleared environment that points everything into this world, headless. Its output goes
    /// to files, not pipes: the app it starts keeps them open.
    fn run(&self, exe: &Path, args: &[&str], api: &str) -> Ran {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port().to_string();
        drop(free);
        let path = |p: &str| self.path(p).display().to_string();
        let status = Command::new(exe)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", path("home"))
            .env("XDG_CONFIG_HOME", path("home/.config"))
            .env("XDG_DATA_HOME", path("home/.local/share"))
            .env("XDG_CACHE_HOME", path("home/.cache"))
            .env("ZED_HEADLESS", "1")
            .env("HUNTAWAY_DESKTOP_DIR", path("config"))
            .env("HUNTAWAY_DATA_DIR", path("data"))
            .env("HUNTAWAY_PORT", port)
            .env("HUNTAWAY_SERVER_BIN", path("no-server"))
            .env("HUNTAWAY_RELEASE_API", api)
            .env("HUNTAWAY_RELEASE_UPDATES", "o/r")
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(self.path("work/stdout")).unwrap())
            .stderr(std::fs::File::create(self.path("work/stderr")).unwrap())
            .status()
            .unwrap();
        let read = |f: &str| std::fs::read_to_string(self.path(f)).unwrap_or_default();
        Ran {
            ok: status.success(),
            stdout: read("work/stdout"),
            stderr: read("work/stderr"),
        }
    }

    fn version(&self, root: &Path) -> String {
        self.run(&root.join(EXE), &["--version"], "http://127.0.0.1:9")
            .stdout
            .trim()
            .to_owned()
    }

    fn names(&self, dir: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.path(dir))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

/// The fake board and GitHub offering release `version`, whose package is `exe` in `huntaway-desktop-<v>-<platform>/`.
fn release(w: &World, version: &str, exe: &Path) -> fake::FakeServer {
    let platform = asset_platform();
    let bytes = fake::package(
        &w.path("work"),
        &format!("{EXE}-{version}-{platform}"),
        Path::new(EXE),
        exe,
        version,
    );
    fake::start(Fake {
        status: json!({"release": {"latest": {"version": version}}}),
        tag: format!("v{version}"),
        assets: vec![(asset_name(version, &platform), bytes)],
        ..Fake::default()
    })
}

/// Stops the app the update started (its process group, which has the server it started), and waits until it's gone.
fn stop(pid: i32) {
    // SAFETY: kill(2) on the process group of the app this test's update started.
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Path::new(&format!("/proc/{pid}")).exists()
        && !std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .unwrap_or_default()
            .rsplit_once(") ")
            .is_some_and(|(_, r)| r.starts_with('Z'))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_app_updates_itself_to_a_newer_release_and_starts_it() {
    let w = World::new();
    let root = w.install();
    assert_eq!(w.version(&root), "huntaway-desktop 1.0.0");
    let gh = release(&w, "1.1.0", Path::new(BIN));
    let out = w.run(
        &root.join(EXE),
        &["--update", "--server", &gh.base, "--token", "t"],
        &gh.base,
    );
    let (stdout, stderr) = (out.stdout, out.stderr);
    assert!(out.ok, "{stdout}\n{stderr}");
    let pid: i32 = stdout
        .trim()
        .strip_prefix("updated huntaway-desktop to v1.1.0, which runs (pid ")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or_else(|| panic!("{stdout}\n{stderr}"))
        .parse()
        .unwrap();
    stop(pid);
    assert_eq!(w.version(&root), "huntaway-desktop 1.1.0");
    // The old app's folder is gone once the new one ran, and nothing else is left beside it.
    assert_eq!(w.names("apps"), ["huntaway-desktop"]);
    assert_eq!(
        gh.requests(),
        [
            "POST /api/rpc".to_owned(),
            "GET /repos/o/r/releases/tags/v1.1.0".to_owned(),
            format!("GET /download/{}", asset_name("1.1.0", &asset_platform())),
        ]
    );
    // Updated already: nothing more to install.
    let again = w.run(
        &root.join(EXE),
        &["--update", "--server", &gh.base, "--token", "t"],
        &gh.base,
    );
    assert!(!again.ok);
    assert!(
        again
            .stderr
            .contains("This app (v1.1.0) isn't older than v1.1.0"),
        "{}",
        again.stderr
    );
}

#[test]
fn a_release_whose_app_doesnt_start_is_rolled_back() {
    let w = World::new();
    let root = w.install();
    // Its app answers --version, so it is installed, but exits when started.
    let broken = w.path("work/broken");
    std::fs::write(
        &broken,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"{EXE} 1.2.0\"; exit 0; fi\necho it broke >&2\nexit 1\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
    let gh = release(&w, "1.2.0", &broken);
    let out = w.run(
        &root.join(EXE),
        &["--update", "--server", &gh.base, "--token", "t"],
        &gh.base,
    );
    let stderr = out.stderr;
    assert!(!out.ok, "{stderr}");
    assert!(
        stderr.contains("v1.2.0 didn't start (it exited (exit status: 1) before its window opened), so the app went back to v1.0.0."),
        "{stderr}"
    );
    assert_eq!(w.version(&root), "huntaway-desktop 1.0.0");
    assert_eq!(w.names("apps"), ["huntaway-desktop"]);
}

#[test]
fn the_command_line_doesnt_update_a_running_app() {
    let w = World::new();
    let root = w.install();
    let gh = release(&w, "1.1.0", Path::new(BIN));
    let _running = std::os::unix::net::UnixListener::bind(w.path("config/desktop.sock")).unwrap();
    let out = w.run(
        &root.join(EXE),
        &["--update", "--server", &gh.base, "--token", "t"],
        &gh.base,
    );
    assert!(!out.ok);
    assert!(out.stderr.contains("Huntaway is running"), "{}", out.stderr);
    assert!(gh.requests().is_empty());
    assert_eq!(w.version(&root), "huntaway-desktop 1.0.0");
}
