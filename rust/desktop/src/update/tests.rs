//! shellUpdate.test.ts's and versions.test.ts's cases for this app's update, with stand-in apps (shell scripts) and
//! the fake board and GitHub (`fake`). tests/self_update.rs updates the real binary.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use super::fake::{self, Fake, sha256};
use super::relaunch::{READY_ENV, Relaunch, relaunch};
use super::*;

const PLATFORM: &str = "linux-x64";

fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// A stand-in app in `dir`: answers `--version` with `version`; started otherwise, does `then` (shell).
fn stand_in(dir: &Path, version: &str, then: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let exe = dir.join(EXE);
    std::fs::write(
        &exe,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"{EXE} {version}\"; exit 0; fi\n{then}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    exe
}

/// Writes the file the old app waits on, then exits.
const STARTS: &str = "echo up > \"$HUNTAWAY_DESKTOP_UPDATE_READY\"";

/// An installed app (a folder with build.json) at `<dir>/huntaway`.
fn installed(dir: &Path, version: &str) -> Install {
    let root = dir.join("huntaway");
    let exe = stand_in(&root, version, STARTS);
    std::fs::write(
        root.join("build.json"),
        format!("{{\"version\": \"{version}\"}}"),
    )
    .unwrap();
    Install::of(&exe).unwrap()
}

fn release_status(latest: &str) -> serde_json::Value {
    json!({"release": {"latest": {"version": latest}}})
}

/// The fake with release `version`'s package for this platform: a folder of a stand-in app doing `then`.
fn fake_release(version: &str, then: &str) -> (Fake, tempfile::TempDir) {
    let work = temp();
    let exe = stand_in(&work.path().join("src"), version, then);
    let bytes = fake::package(
        work.path(),
        &format!("{EXE}-{version}-{PLATFORM}"),
        Path::new(EXE),
        &exe,
        version,
    );
    let fake = Fake {
        status: release_status(version),
        tag: format!("v{version}"),
        assets: vec![(asset_name(version, PLATFORM), bytes)],
        ..Fake::default()
    };
    (fake, work)
}

fn options(base: &str, current: &str) -> Options {
    Options {
        base: base.into(),
        token: "t".into(),
        current: current.into(),
        api: base.into(),
        repo: "o/r".into(),
        platform: PLATFORM.into(),
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn versions_compare_as_semver() {
    let ordered = [
        "0.9.0",
        "0.10.0-alpha",
        "0.10.0-alpha.1",
        "0.10.0-alpha.beta",
        "0.10.0-beta",
        "0.10.0-beta.2",
        "0.10.0-beta.11",
        "0.10.0-rc.1",
        "0.10.0",
        "0.10.1",
        "1.0.0",
    ];
    for (i, a) in ordered.iter().enumerate() {
        for (j, b) in ordered.iter().enumerate() {
            assert_eq!(compare_versions(a, b), Some(i.cmp(&j)), "{a} vs {b}");
        }
    }
    assert_eq!(
        compare_versions("v1.2.3", "1.2.3+build.5"),
        Some(Ordering::Equal)
    );
    assert_eq!(compare_versions("1.2", "1.2.0"), None);
    assert_eq!(compare_versions("1.2.0-", "1.2.0"), None);
}

#[test]
fn the_package_is_named_for_the_version_and_platform() {
    assert_eq!(
        asset_name("1.2.0", "linux-x64"),
        "huntaway-desktop-1.2.0-linux-x64.tar.gz"
    );
    assert_eq!(
        asset_name("1.2.0-rc.1", "mac-arm64"),
        "huntaway-desktop-1.2.0-rc.1-mac-arm64.tar.gz"
    );
    let p = asset_platform();
    assert!(
        ["linux-x64", "linux-arm64", "mac-x64", "mac-arm64"].contains(&p.as_str()),
        "{p}"
    );
}

#[test]
fn an_install_is_the_package_the_binary_runs_from() {
    let dir = temp();
    // A build in a checkout (no build.json beside it) doesn't update itself.
    let exe = stand_in(&dir.path().join("target/debug"), "0.1.0", "");
    assert_eq!(Install::of(&exe), None);
    assert_eq!(app_version(exe.parent()), env!("CARGO_PKG_VERSION"));
    // A Linux package: its folder.
    let i = installed(dir.path(), "1.0.0");
    assert_eq!(i.kind, Kind::Folder);
    assert_eq!(i.root, dir.path().join("huntaway"));
    assert_eq!(i.exe_path(), dir.path().join("huntaway").join(EXE));
    assert_eq!(i.kind_name(), "folder");
    assert_eq!(app_version(Some(&i.root)), "1.0.0");
    assert!(i.writable().is_ok());
    // A macOS app: its .app.
    let macos = dir.path().join("Applications/Huntaway.app/Contents/MacOS");
    let exe = stand_in(&macos, "1.0.0", "");
    std::fs::write(macos.join("build.json"), "{\"version\": \"1.0.0\"}").unwrap();
    let i = Install::of(&exe).unwrap();
    assert_eq!(i.kind, Kind::MacApp);
    assert_eq!(i.root, dir.path().join("Applications/Huntaway.app"));
    assert_eq!(i.exe_path(), exe);
    assert_eq!(
        i.backup(),
        dir.path().join("Applications/.Huntaway.app.previous")
    );
}

#[test]
fn the_release_is_the_servers_latest_once_newer_than_the_app() {
    let status = release_status("0.3.0");
    assert_eq!(release_of(&status, "0.2.0").unwrap(), "0.3.0");
    // An older app is updated, a prerelease of the release included.
    assert_eq!(release_of(&status, "0.3.0-rc.2").unwrap(), "0.3.0");
    for nothing in [json!({"release": {"latest": null}}), json!({})] {
        assert!(
            release_of(&nothing, "0.2.0")
                .unwrap_err()
                .contains("hasn't found a release yet")
        );
    }
    // Installed from 0.4.0-rc.1 with prereleases off, the check picks 0.3.0: no downgrade.
    for current in ["0.4.0-rc.1", "0.3.0"] {
        assert!(
            release_of(&status, current)
                .unwrap_err()
                .contains("isn't older than v0.3.0")
        );
    }
}

#[test]
fn the_server_says_which_release() {
    let f = fake::start(Fake {
        status: release_status("1.1.0"),
        ..Fake::default()
    });
    assert_eq!(latest_release(&f.base, "t", "1.0.0").unwrap(), "1.1.0");
    assert_eq!(f.requests(), ["POST /api/rpc"]);
    assert!(
        latest_release(&f.base, "t", "1.1.0")
            .unwrap_err()
            .contains("isn't older")
    );
    let err = latest_release("http://127.0.0.1:9", "t", "1.0.0").unwrap_err();
    assert!(
        err.starts_with("Couldn't ask the server which release is the latest"),
        "{err}"
    );
}

#[test]
fn the_package_is_found_by_exact_name_with_its_digest() {
    let (mut f, _w) = fake_release("0.3.0", "");
    // A release tagged without a v is found too.
    f.tag = "0.3.0".into();
    let bytes = f.assets[0].1.clone();
    let s = fake::start(f);
    let pkg = find_package(&s.base, "o/r", "0.3.0", PLATFORM).unwrap();
    assert_eq!(
        pkg,
        Package {
            name: asset_name("0.3.0", PLATFORM),
            url: format!("{}/download/{}", s.base, asset_name("0.3.0", PLATFORM)),
            size: bytes.len() as u64,
            sha256: sha256(&bytes),
        }
    );
    assert_eq!(
        s.requests(),
        [
            "GET /repos/o/r/releases/tags/v0.3.0",
            "GET /repos/o/r/releases/tags/0.3.0"
        ]
    );
}

#[test]
fn nothing_is_installed_when_github_cant_vouch_for_the_package() {
    let failing = |f: Fake| {
        let s = fake::start(f);
        find_package(&s.base, "o/r", "0.3.0", PLATFORM).unwrap_err()
    };
    let (f, _w) = fake_release("0.3.0", "");
    let e = failing(Fake {
        assets: vec![],
        ..f.clone()
    });
    assert!(
        e.contains("Release v0.3.0 has no huntaway-desktop-0.3.0-linux-x64.tar.gz"),
        "{e}"
    );
    let e = failing(Fake {
        rate_limited: true,
        ..f.clone()
    });
    assert!(
        e.contains("rate limit for this address is used up until"),
        "{e}"
    );
    let e = failing(Fake {
        no_digest: true,
        ..f.clone()
    });
    assert!(e.contains("no sha256 digest"), "{e}");
    let e = failing(Fake {
        tag: "v9.9.9".into(),
        ..f
    });
    assert!(e.contains("GitHub has no release v0.3.0 in o/r"), "{e}");
}

#[test]
fn a_download_is_checked_against_its_digest_and_removed_when_it_fails() {
    let (f, _w) = fake_release("0.3.0", "");
    let bytes = f.assets[0].1.clone();
    let url = |s: &fake::FakeServer| format!("{}/download/{}", s.base, f.assets[0].0);
    let dir = temp();
    let file = dir.path().join("package");
    let s = fake::start(f.clone());
    let mut seen = vec![];
    download(&url(&s), &file, &sha256(&bytes), 0, &mut |b, t| {
        seen.push((b, t))
    })
    .unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert_eq!(seen.last(), Some(&(bytes.len() as u64, bytes.len() as u64)));
    std::fs::remove_file(&file).unwrap();
    for (fake, expected) in [
        (
            Fake {
                tampered: Some(b"tampered".to_vec()),
                ..f.clone()
            },
            "doesn't match its sha256 digest",
        ),
        (
            Fake {
                cut: true,
                ..f.clone()
            },
            "was cut off",
        ),
    ] {
        let s = fake::start(fake);
        let e = download(&url(&s), &file, &sha256(&bytes), 0, &mut |_, _| {}).unwrap_err();
        assert!(e.contains(expected), "{e}");
        assert!(names(dir.path()).is_empty(), "the download is removed");
    }
}

#[test]
fn a_download_never_writes_through_something_already_at_its_path() {
    let (f, _w) = fake_release("0.3.0", "");
    let s = fake::start(f.clone());
    let dir = temp();
    let doc = dir.path().join("document.txt");
    std::fs::write(&doc, "precious").unwrap();
    let file = dir.path().join("package");
    std::os::unix::fs::symlink(&doc, &file).unwrap();
    let url = format!("{}/download/{}", s.base, f.assets[0].0);
    let e = download(&url, &file, &sha256(&f.assets[0].1), 0, &mut |_, _| {}).unwrap_err();
    assert!(e.contains("Couldn't save the download in "), "{e}");
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), "precious");
    assert!(
        std::fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(s.requests().is_empty());
}

#[test]
fn a_package_has_one_top_folder_of_files_and_folders() {
    assert_eq!(check_entries("a/\na/x\na/b/c\n").unwrap(), "a");
    for (listing, why) in [
        ("a/x\nb/y\n", "more than one top folder"),
        ("/etc/passwd\n", "outside its folder"),
        ("a/../../x\n", "outside its folder"),
        ("", "empty"),
    ] {
        assert!(
            check_entries(listing).unwrap_err().contains(why),
            "{listing}"
        );
    }
    assert!(check_types("drwxr-xr-x a/\n-rw-r--r-- a/x\n").is_ok());
    assert!(check_types("lrwxrwxrwx a/l -> /etc\n").is_err());
    assert!(check_types("hrw-r--r-- a/h link to a/x\n").is_err());
}

#[test]
fn an_update_swaps_the_folder_and_rolling_back_puts_it_back() {
    let (f, _w) = fake_release("1.1.0", STARTS);
    let s = fake::start(f);
    let dir = temp();
    let install = installed(dir.path(), "1.0.0");
    let mut phases = vec![];
    let done = super::install(&install, &options(&s.base, "1.0.0"), &mut |p| {
        phases.push(p)
    })
    .unwrap();
    assert_eq!(done.version, "1.1.0");
    assert_eq!(done.backup, dir.path().join(".huntaway.previous"));
    assert_eq!(phases[0], Progress::Checking);
    assert!(matches!(
        phases.last(),
        Some(Progress::Downloading { bytes, total, .. }) if bytes == total
    ));
    assert_eq!(app_version(Some(&install.root)), "1.1.0");
    assert_eq!(app_version(Some(&done.backup)), "1.0.0");
    // Nothing else is left beside it: the download and the unpacked package were in a folder that's gone.
    assert_eq!(names(dir.path()), [".huntaway.previous", "huntaway"]);
    roll_back(&install, &done.backup).unwrap();
    assert_eq!(app_version(Some(&install.root)), "1.0.0");
    assert_eq!(names(dir.path()), ["huntaway"]);
}

#[test]
fn a_package_that_doesnt_run_or_says_another_version_isnt_installed() {
    for (then_version, expected) in [("1.0.9", "not 'huntaway-desktop 1.1.0'")] {
        let work = temp();
        let exe = stand_in(&work.path().join("src"), then_version, STARTS);
        let bytes = fake::package(work.path(), "top", Path::new(EXE), &exe, "1.1.0");
        let s = fake::start(Fake {
            status: release_status("1.1.0"),
            tag: "v1.1.0".into(),
            assets: vec![(asset_name("1.1.0", PLATFORM), bytes)],
            ..Fake::default()
        });
        let dir = temp();
        let install = installed(dir.path(), "1.0.0");
        let e = super::install(&install, &options(&s.base, "1.0.0"), &mut |_| {}).unwrap_err();
        assert!(e.contains(expected), "{e}");
        assert_eq!(app_version(Some(&install.root)), "1.0.0");
        assert_eq!(names(dir.path()), ["huntaway"]);
    }
    // One whose binary can't run at all.
    let work = temp();
    let junk = work.path().join("junk");
    std::fs::write(&junk, "\x7fELF not really").unwrap();
    std::fs::set_permissions(&junk, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bytes = fake::package(work.path(), "top", Path::new(EXE), &junk, "1.1.0");
    let s = fake::start(Fake {
        status: release_status("1.1.0"),
        tag: "v1.1.0".into(),
        assets: vec![(asset_name("1.1.0", PLATFORM), bytes)],
        ..Fake::default()
    });
    let dir = temp();
    let install = installed(dir.path(), "1.0.0");
    let e = super::install(&install, &options(&s.base, "1.0.0"), &mut |_| {}).unwrap_err();
    assert!(e.contains("v1.1.0's app doesn't run here"), "{e}");
    assert_eq!(names(dir.path()), ["huntaway"]);
}

#[test]
fn an_app_in_a_folder_the_user_cant_write_says_so_before_downloading() {
    // SAFETY: getuid(2) has no preconditions.
    if unsafe { libc::getuid() } == 0 {
        return;
    }
    let (f, _w) = fake_release("1.1.0", STARTS);
    let s = fake::start(f);
    let dir = temp();
    let parent = dir.path().join("apps");
    std::fs::create_dir(&parent).unwrap();
    let install = installed(&parent, "1.0.0");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o555)).unwrap();
    let e = super::install(&install, &options(&s.base, "1.0.0"), &mut |_| {}).unwrap_err();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        e.contains(&format!("{} isn't writable by you", parent.display())),
        "{e}"
    );
    assert!(!s.requests().iter().any(|r| r.contains("/download/")));
    assert_eq!(app_version(Some(&install.root)), "1.0.0");
}

fn relaunch_of(exe: PathBuf, dir: &Path, timeout: Duration) -> Relaunch {
    let mut r = Relaunch::new(exe, vec![], dir);
    r.timeout = timeout;
    r
}

#[test]
fn the_new_app_has_started_once_it_says_so() {
    let dir = temp();
    let exe = stand_in(&dir.path().join("app"), "1.1.0", STARTS);
    let r = relaunch_of(exe, dir.path(), Duration::from_secs(30));
    assert!(relaunch(&r).is_ok());
    assert!(!r.ready.exists(), "the file it wrote is removed");
}

#[test]
fn a_new_app_that_exits_or_hangs_before_its_window_opens_hasnt_started() {
    let dir = temp();
    let exe = stand_in(&dir.path().join("a"), "1.1.0", "echo broken >&2; exit 3");
    let e = relaunch(&relaunch_of(exe, dir.path(), Duration::from_secs(30))).unwrap_err();
    assert!(
        e.contains("exited (exit status: 3) before its window opened"),
        "{e}"
    );
    // One that hangs is stopped after the timeout, with what it started (its process group).
    let marker = dir.path().join("child-pid");
    let exe = stand_in(
        &dir.path().join("b"),
        "1.1.0",
        &format!("sleep 600 & echo $! > {}; wait", marker.display()),
    );
    let e = relaunch(&relaunch_of(exe, dir.path(), Duration::from_millis(500))).unwrap_err();
    assert!(e.contains("didn't open in 0.5 seconds"), "{e}");
    let pid = std::fs::read_to_string(&marker).unwrap().trim().to_owned();
    // Gone, or a zombie its new parent hasn't reaped yet.
    let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let running = state
        .rsplit_once(") ")
        .is_some_and(|(_, rest)| !rest.starts_with('Z'));
    assert!(!running, "the app's own child was stopped too: {state}");
    assert!(std::env::var_os(READY_ENV).is_none());
}

#[test]
fn updates_are_off_in_a_checkout_for_a_remote_board_or_when_blank() {
    let dir = temp();
    let mut d = crate::config::Desktop::for_test(dir.path(), 1);
    let none = |_: &str| None;
    assert!(!updates_off(&d, none));
    assert!(updates_off(&d, |k: &str| (k == "HUNTAWAY_RELEASE_UPDATES")
        .then(|| " ".into())));
    d.checkout_root = Some(dir.path().into());
    assert!(updates_off(&d, none));
    d.checkout_root = None;
    d.file.server_url = Some("https://board.example".into());
    assert!(updates_off(&d, none));
    let o = Options::from_env(
        |k: &str| match k {
            "HUNTAWAY_RELEASE_API" => Some("http://127.0.0.1:5/ ".into()),
            "HUNTAWAY_RELEASE_UPDATES" => Some("me/fork".into()),
            _ => None,
        },
        "b".into(),
        "t".into(),
        "1.0.0".into(),
    );
    assert_eq!(
        (o.api.as_str(), o.repo.as_str()),
        ("http://127.0.0.1:5", "me/fork")
    );
    let o = Options::from_env(none, "b".into(), "t".into(), "1.0.0".into());
    assert_eq!((o.api.as_str(), o.repo.as_str()), (API, REPO));
}
