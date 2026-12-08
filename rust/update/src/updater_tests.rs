//! Updater.test.ts's cases for a checkout host: following a deployment (whose `/api/health` is a little server of the
//! test's own), what a hub bundles, a hub's push and its refusals, a rebuild that can't run, and what a rebuild
//! builds (with stand-ins for pnpm and cargo). Git runs for real in temp folders. (`buildsShim` isn't ported: the Rust server's rebuild builds the server and the shim with cargo.)

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use huntaway_platform::events::Events;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::releases::{ReleaseConfig, Releases};
use crate::restarts::Restarts;
use crate::service::{CtlResult, Service, ServiceConfig, Systemd};
use crate::supervisor::Supervisor;

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "init.defaultBranch=master",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(dir: &Path, message: &str) -> String {
    git_in(dir, &["commit", "-q", "--allow-empty", "-m", message]);
    git_in(dir, &["rev-parse", "HEAD"])
}

/// An origin with one commit, cloned as the source checkout.
struct Checkout {
    _root: tempfile::TempDir,
    origin: PathBuf,
    src: PathBuf,
    first: String,
}

fn checkout() -> Checkout {
    let root = tempfile::tempdir().unwrap();
    let origin = root.path().join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    git_in(&origin, &["init", "-q", "-b", "master"]);
    let first = commit(&origin, "first");
    git_in(
        root.path(),
        &["clone", "-q", origin.to_str().unwrap(), "src"],
    );
    Checkout {
        origin,
        src: root.path().join("src"),
        first,
        _root: root,
    }
}

/// A deployment's `/api/health`, reporting what `commit` holds.
async fn deployment(commit: Arc<Mutex<Option<String>>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let body =
                serde_json::json!({ "ok": true, "commit": *commit.lock().unwrap() }).to_string();
            let _ = s
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await;
        }
    });
    url
}

struct NoSystemd;

impl Systemd for NoSystemd {
    fn booted(&self) -> bool {
        false
    }
    fn systemctl(&self, _: &[&str]) -> CtlResult {
        CtlResult {
            success: false,
            out: String::new(),
        }
    }
    fn loginctl(&self, _: &[&str]) -> CtlResult {
        self.systemctl(&[])
    }
    fn cgroup(&self) -> Option<String> {
        None
    }
    fn lingering(&self, _: &str) -> bool {
        false
    }
    fn hand_over(&self, _: &str, _: bool, _: u32) {}
}

struct Host {
    updater: Arc<Updater>,
    events: Arc<Events>,
    restarts: Arc<Restarts>,
    _data: tempfile::TempDir,
}

/// The updater of a host running `src`'s HEAD (or `running`), following `deployed`, with `release_repo`.
fn host(
    src: Option<&Path>,
    deployed: Option<String>,
    running: Option<String>,
    release_repo: Option<&str>,
) -> Host {
    host_with(
        src,
        deployed,
        running,
        release_repo,
        Supervisor::default(),
        |_| {},
    )
}

/// `host`, with `supervisor` and its updater's config as `config` leaves it.
fn host_with(
    src: Option<&Path>,
    deployed: Option<String>,
    running: Option<String>,
    release_repo: Option<&str>,
    supervisor: Supervisor,
    config: impl FnOnce(&mut UpdaterConfig),
) -> Host {
    let data = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::new());
    let restarts = Restarts::new(events.clone(), supervisor, vec!["serve".into()]);
    let mut server = huntaway_platform::config::ServerConfig::test(data.path());
    server.release_repo = release_repo.map(str::to_owned);
    server.release_api = "http://127.0.0.1:9".into();
    let releases = Releases::new(
        ReleaseConfig::of(&server),
        events.clone(),
        restarts.clone(),
        Arc::new(|| false),
    );
    let service = Arc::new(Service {
        config: ServiceConfig::of(&server),
        systemd: Arc::new(NoSystemd),
        port: 0,
        server: server.clone(),
        restarts: restarts.clone(),
    });
    let running = running.or_else(|| src.map(|s| git_in(s, &["rev-parse", "HEAD"])));
    let mut c = UpdaterConfig {
        source_dir: src.map(Path::to_path_buf),
        update_from: deployed,
        release_repo: release_repo.map(str::to_owned),
        version: "0.1.0".into(),
        exe: None,
        home: data.path().to_path_buf(),
        path: String::new(),
        data_dir: data.path().to_path_buf(),
        rs_bin: None,
        cargo_target_dir: None,
    };
    config(&mut c);
    let updater = Updater::new(UpdaterParts {
        config: c,
        boot_id: "boot".into(),
        started_at: "now".into(),
        running,
        restarts: restarts.clone(),
        releases,
        service,
        running_agents: Arc::new(|| 0),
    });
    Host {
        updater,
        events,
        restarts,
        _data: data,
    }
}

fn subjects(commits: &[String]) -> Vec<String> {
    commits
        .iter()
        .map(|c| c.split_once(' ').map_or(c.clone(), |(_, s)| s.to_owned()))
        .collect()
}

#[tokio::test]
async fn offers_the_commits_a_deployment_runs_ahead_of_this_host() {
    let c = checkout();
    commit(&c.origin, "second");
    let ahead = commit(&c.origin, "third");
    let url = deployment(Arc::new(Mutex::new(Some(ahead.clone())))).await;
    let h = host(Some(&c.src), Some(url.clone()), None, None);
    h.updater.check_deployed().await;
    let s = h.updater.status().await;
    let d = s.deployed.clone().flatten().unwrap();
    assert_eq!(
        (d.commit, d.error, s.update_from.clone()),
        (Some(ahead), None, Some(url))
    );
    assert_eq!(serde_json::to_value(s.updates_from).unwrap(), "checkout");
    assert_eq!(subjects(&s.deployed_commits.unwrap()), ["third", "second"]);
}

#[tokio::test]
async fn offers_nothing_for_a_deployment_behind_or_beside_this_host() {
    let c = checkout();
    commit(&c.src, "local");
    let behind = host(
        Some(&c.src),
        Some(deployment(Arc::new(Mutex::new(Some(c.first.clone())))).await),
        None,
        None,
    );
    behind.updater.check_deployed().await;
    let s = behind.updater.status().await;
    assert_eq!(s.deployed.flatten().unwrap().commit, Some(c.first.clone()));
    assert_eq!(s.deployed_commits, Some(vec![]));
    let beside = commit(&c.origin, "elsewhere");
    let h = host(
        Some(&c.src),
        Some(deployment(Arc::new(Mutex::new(Some(beside.clone())))).await),
        None,
        None,
    );
    h.updater.check_deployed().await;
    let s = h.updater.status().await;
    let d = s.deployed.flatten().unwrap();
    assert_eq!(
        (d.commit, d.error, s.deployed_commits),
        (Some(beside), None, Some(vec![]))
    );
}

#[tokio::test]
async fn keeps_the_last_commit_when_a_check_fails() {
    let c = checkout();
    let ahead = commit(&c.origin, "second");
    let reports = Arc::new(Mutex::new(Some(ahead.clone())));
    let h = host(
        Some(&c.src),
        Some(deployment(reports.clone()).await),
        None,
        None,
    );
    h.updater.check_deployed().await;
    for (now, why) in [
        (None, "doesn't say which commit"),
        (Some("0".repeat(40)), "isn't on this checkout's origin"),
    ] {
        *reports.lock().unwrap() = now;
        h.updater.check_deployed().await;
        let d = h.updater.status().await.deployed.flatten().unwrap();
        assert_eq!(d.commit, Some(ahead.clone()));
        assert!(d.error.unwrap_or_default().contains(why));
    }
    assert_eq!(h.updater.status().await.deployed_commits.unwrap().len(), 1);
}

fn size(b: &UpdateRequest) -> usize {
    base64::engine::general_purpose::STANDARD
        .decode(b.bundle.as_deref().unwrap_or(""))
        .map_or(0, |v| v.len())
}

/// Commits `file` of `bytes` bytes that no compression shrinks (xorshift64).
fn commit_noise(dir: &Path, file: &str, bytes: usize) -> String {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15 ^ bytes as u64;
    let noise: Vec<u8> = (0..bytes)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        })
        .collect();
    std::fs::write(dir.join(file), noise).unwrap();
    git_in(dir, &["add", file]);
    commit(dir, file)
}

#[tokio::test]
async fn a_hub_bundles_only_the_commits_a_host_lacks() {
    let c = checkout();
    let host_runs = commit_noise(&c.src, "big.bin", 3 << 20);
    let other = tempfile::tempdir().unwrap();
    let host_dir = other.path().join("host");
    git_in(
        other.path(),
        &[
            "clone",
            "-q",
            c.src.to_str().unwrap(),
            host_dir.to_str().unwrap(),
        ],
    );
    commit(&c.src, "second");
    let head = commit(&c.src, "third");
    let h = host(Some(&c.src), None, None, None);
    let thin = h.updater.body_for(Some(&host_runs)).await.unwrap();
    assert_eq!(
        (
            thin.branch.as_deref(),
            thin.commit.as_deref(),
            thin.version.as_deref()
        ),
        (Some("master"), Some(head.as_str()), Some("0.1.0"))
    );
    assert!(size(&thin) < 64 << 10);
    // The host has what it needs to fetch it, and fast-forwards to the hub's commit.
    let file = other.path().join("in.bundle");
    std::fs::write(
        &file,
        base64::engine::general_purpose::STANDARD
            .decode(thin.bundle.unwrap())
            .unwrap(),
    )
    .unwrap();
    git_in(
        &host_dir,
        &[
            "fetch",
            "-q",
            file.to_str().unwrap(),
            "refs/heads/master:refs/remotes/hub/master",
        ],
    );
    git_in(&host_dir, &["merge", "-q", "--ff-only", &head]);
    assert_eq!(git_in(&host_dir, &["rev-parse", "HEAD"]), head);
    let beside = git_in(
        &c.src,
        &[
            "commit-tree",
            "-m",
            "beside",
            &format!("{host_runs}^{{tree}}"),
        ],
    );
    for since in [
        None,
        Some(head.as_str()),
        Some("0123456789abcdef0123456789abcdef01234567"),
        Some(beside.as_str()),
        Some("not a commit"),
    ] {
        assert!(
            size(&h.updater.body_for(since).await.unwrap()) > 3 << 20,
            "since {since:?}"
        );
    }
}

#[tokio::test]
async fn a_bundle_too_large_for_one_message_stays_behind_and_the_host_fetches_its_commit() {
    let c = checkout();
    let hub = host(Some(&c.src), None, None, None);
    // Just under what a message holds: sent, and the request fits with room for what RPC puts around it.
    commit_noise(&c.src, "fits.bin", (12 << 20) - (128 << 10));
    let fits = hub.updater.body_for(Some(&c.first)).await.unwrap();
    assert!(size(&fits) > 11 << 20);
    let message = serde_json::to_string(&fits).unwrap().len();
    assert!(message < huntaway_protocol::ndjson::MAX_LINE - (32 << 10));
    // Over it: the commit and the version, as a hub without a checkout sends them.
    let head = commit_noise(&c.src, "more.bin", 1 << 20);
    let body = hub.updater.body_for(Some(&c.first)).await.unwrap();
    assert_eq!(
        serde_json::to_value(&body).unwrap(),
        serde_json::json!({ "commit": head, "version": "0.1.0" })
    );
    assert!(!hub._data.path().join("outgoing.bundle").exists());

    // The host says what to do when its origin lacks the commit, and takes it from there once it's pushed.
    let other = tempfile::tempdir().unwrap();
    let host_dir = other.path().join("host");
    let (origin, dir) = (c.origin.to_str().unwrap(), host_dir.to_str().unwrap());
    git_in(other.path(), &["clone", "-q", origin, dir]);
    let h = host(Some(&host_dir), None, None, None);
    match h.updater.update(body.clone()).await {
        Err(RpcError::Unavailable { reason, .. }) => assert_eq!(
            reason,
            format!(
                "{} isn't on origin/master; push it, or update this host by hand",
                &head[..7]
            )
        ),
        other => panic!("{other:?}"),
    }
    let src = c.src.to_str().unwrap();
    git_in(&c.origin, &["pull", "-q", "--ff-only", src, "master"]);
    let r = h.updater.update(body).await.unwrap();
    assert_eq!(r.commit.as_deref(), Some(head.as_str()));
    assert_eq!(git_in(&host_dir, &["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn a_hub_without_a_checkout_sends_its_commit_and_a_release_hub_its_version() {
    let deployed_hub = host(None, None, Some("abc".into()), None);
    let b = deployed_hub.updater.body_for(None).await.unwrap();
    assert_eq!(
        (b.commit.as_deref(), b.version.as_deref(), b.bundle),
        (Some("abc"), Some("0.1.0"), None)
    );
    let release_hub = host(None, None, None, Some("o/r"));
    let b = release_hub.updater.body_for(None).await.unwrap();
    assert_eq!((b.commit, b.version.as_deref()), (None, Some("0.1.0")));
    let neither = host(None, None, None, None);
    assert!(matches!(
        neither.updater.body_for(None).await,
        Err(RpcError::Unavailable { .. })
    ));
}

#[tokio::test]
async fn a_checkout_host_needs_the_hubs_commit() {
    let request = |commit: Option<&str>, version: Option<&str>| UpdateRequest {
        commit: commit.map(str::to_owned),
        bundle: None,
        branch: None,
        version: version.map(str::to_owned),
    };
    let bare = host(None, None, None, None);
    let RpcError::Unavailable { reason, .. } = bare
        .updater
        .update(request(Some("abc"), Some("0.2.0")))
        .await
        .unwrap_err()
    else {
        panic!()
    };
    assert!(reason.contains("isn't running from a source checkout"));
    let c = checkout();
    let h = host(Some(&c.src), None, None, None);
    let RpcError::Invalid { reason, .. } = h
        .updater
        .update(request(None, Some("0.2.0")))
        .await
        .unwrap_err()
    else {
        panic!()
    };
    assert!(reason.contains("runs a release rather than a checkout"));
    let release = host(None, None, None, Some("o/r"));
    let r = release
        .updater
        .update(request(Some("abc"), Some("0.1.0")))
        .await
        .unwrap();
    assert_eq!((r.up_to_date, r.commit), (Some(true), None));
    assert!(matches!(
        release.updater.update(request(Some("abc"), None)).await,
        Err(RpcError::Invalid { .. })
    ));
}

#[tokio::test]
async fn a_hosts_checkout_refuses_what_it_cant_fast_forward_to() {
    let c = checkout();
    let h = host(Some(&c.src), None, None, None);
    let request = |commit: &str, branch: Option<&str>, bundle: Option<&str>| UpdateRequest {
        commit: Some(commit.to_owned()),
        bundle: bundle.map(str::to_owned),
        branch: branch.map(str::to_owned),
        version: None,
    };
    assert_eq!(
        h.updater
            .update(request(&c.first, None, None))
            .await
            .unwrap()
            .up_to_date,
        Some(true)
    );
    let elsewhere = git_in(
        &c.origin,
        &[
            "commit-tree",
            "-m",
            "elsewhere",
            &format!("{}^{{tree}}", c.first),
        ],
    );
    let reason = |e: RpcError| match e {
        RpcError::Unavailable { reason, .. } => reason,
        other => format!("{other:?}"),
    };
    let e1 = h
        .updater
        .update(request(&elsewhere, None, None))
        .await
        .unwrap_err();
    assert!(reason(e1).contains("isn't on origin/master"));
    let e2 = h
        .updater
        .update(request(&elsewhere, Some("main"), Some("")))
        .await
        .unwrap_err();
    assert!(reason(e2).contains("on master, the hub's on main"));
    std::fs::write(c.src.join("tracked"), "one").unwrap();
    git_in(&c.src, &["add", "tracked"]);
    commit(&c.src, "tracked");
    std::fs::write(c.src.join("tracked"), "two").unwrap();
    let ahead = commit(&c.origin, "ahead");
    let e3 = h
        .updater
        .update(request(&ahead, None, None))
        .await
        .unwrap_err();
    assert!(reason(e3).contains("uncommitted changes"));
}

#[tokio::test]
async fn a_host_fast_forwards_to_a_hubs_commit_and_a_failed_build_keeps_the_old_server() {
    let c = checkout();
    let ahead = commit(&c.origin, "ahead");
    let h = host(Some(&c.src), None, None, None);
    let mut watch = h.events.watch(None);
    let r = h
        .updater
        .update(UpdateRequest {
            commit: Some(ahead.clone()),
            bundle: None,
            branch: None,
            version: None,
        })
        .await
        .unwrap();
    assert_eq!(r.commit, Some(ahead.clone()));
    assert_eq!(git_in(&c.src, &["rev-parse", "HEAD"]), ahead);
    // The rebuild's first step can't run (no pnpm nor npx on this test's empty PATH): the job fails, nothing is exec'd.
    let mut phases = vec![];
    loop {
        let e = watch.live.recv().await.unwrap();
        if e.kind() != "restart" {
            continue;
        }
        let phase = e.0["phase"].as_str().unwrap().to_owned();
        phases.push(phase.clone());
        if phase == "failed" {
            assert!(e.0["error"].as_str().unwrap().contains("failed to run npx"));
            break;
        }
    }
    assert_eq!(phases, ["building_ui", "failed"]);
    assert_eq!(h.restarts.current().unwrap().phase, RestartPhase::Failed);
}

#[test]
fn a_rebuild_runs_pnpm_from_path_else_the_pinned_one_through_npx() {
    let src = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    std::fs::write(
        src.path().join("package.json"),
        r#"{"packageManager":"pnpm@10.34.9+sha512.abc"}"#,
    )
    .unwrap();
    let e = empty.path().display().to_string();
    assert_eq!(
        pnpm_command(&e, src.path()),
        ("npx".into(), vec!["--yes".into(), "pnpm@10.34.9".into()])
    );
    std::fs::write(bin.path().join("pnpm"), "").unwrap();
    assert_eq!(
        pnpm_command(&format!("{e}:{}", bin.path().display()), src.path()),
        ("pnpm".into(), vec![])
    );
    assert_eq!(
        pnpm_command(&e, empty.path()),
        ("npx".into(), vec!["--yes".into(), "pnpm".into()])
    );
}

#[test]
fn a_rebuild_builds_the_profile_the_launcher_runs() {
    let src = tempfile::tempdir().unwrap();
    let target = src.path().join("target");
    let t = target.display();
    assert_eq!(rebuild_profile(None, &target), Ok("debug"));
    assert_eq!(rebuild_profile(Some(""), &target), Ok("debug"));
    let debug = format!("{t}/debug/huntaway-rs");
    let release = format!("{t}/release/huntaway-rs");
    assert_eq!(rebuild_profile(Some(&debug), &target), Ok("debug"));
    assert_eq!(rebuild_profile(Some(&release), &target), Ok("release"));
    // The same file by another path (the desktop app's `HUNTAWAY_RS_BIN`, through a link to the checkout).
    std::fs::create_dir_all(target.join("release")).unwrap();
    std::fs::write(target.join("release/huntaway-rs"), "").unwrap();
    let link = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(src.path(), link.path().join("checkout")).unwrap();
    let linked = link.path().join("checkout/target/release/huntaway-rs");
    assert_eq!(
        rebuild_profile(Some(&linked.display().to_string()), &target),
        Ok("release")
    );
    // Any other: the restart would run it unchanged.
    let e = rebuild_profile(Some("/opt/huntaway-rs"), &target).unwrap_err();
    assert!(e.contains("HUNTAWAY_RS_BIN is /opt/huntaway-rs"), "{e}");
    let e = rebuild_profile(Some(&format!("{t}/other/huntaway-rs")), &target).unwrap_err();
    assert!(e.contains("rebuild it by hand"), "{e}");
}

/// A program for a rebuild's step that does nothing and succeeds.
fn succeeds(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A rebuild of `src` with stand-ins for pnpm and cargo, and `rs_bin`: the commands it ran (its log's `$ ` lines),
/// and the launcher it restarted into.
async fn rebuild(src: &Path, rs_bin: Option<String>) -> (Vec<String>, Vec<String>) {
    let bin = tempfile::tempdir().unwrap();
    succeeds(&bin.path().join("pnpm"));
    // cargo also says where it runs: each workspace is built in its own folder.
    succeeds(&bin.path().join("cargo"));
    std::fs::write(bin.path().join("cargo"), "#!/bin/sh\necho \"$ in $PWD\"\n").unwrap();
    let (supervisor, calls) = Supervisor::recording();
    let path = bin.path().display().to_string();
    let running = Some("0".repeat(40));
    let h = host_with(Some(src), None, running, None, supervisor, |c| {
        c.path = path;
        c.rs_bin = rs_bin;
    });
    let mut watch = h.events.watch(None);
    h.updater.restart(true).unwrap();
    let mut commands = vec![];
    loop {
        let e = watch.live.recv().await.unwrap();
        if e.kind() == "restart_log"
            && let Some(c) = e.0["line"].as_str().unwrap().strip_prefix("$ ")
        {
            commands.push(c.to_owned());
        }
        if e.kind() == "restart" && e.0["phase"] == "failed" {
            break;
        }
    }
    let exes = calls
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.exe.clone())
        .collect();
    (commands, exes)
}

#[tokio::test]
async fn a_rebuild_builds_the_gpui_web_build_it_serves_and_the_server_the_launcher_runs() {
    let src = tempfile::tempdir().unwrap();
    let s = src.path().display().to_string();
    // A checkout that serves its GPUI web build, run by HUNTAWAY_RS_BIN's release build (the desktop app's way).
    std::fs::create_dir_all(src.path().join("rust/web/dist")).unwrap();
    succeeds(&src.path().join("rust/web/build.sh"));
    let (commands, exes) =
        rebuild(src.path(), Some(format!("{s}/target/release/huntaway-rs"))).await;
    let install =
        "pnpm install --frozen-lockfile --filter huntaway-server... --filter huntaway-web...";
    assert_eq!(
        commands,
        [
            install.to_owned(),
            "pnpm --filter huntaway-web run build".to_owned(),
            format!("{s}/rust/web/build.sh"),
            "cargo build --release -p huntaway-server".to_owned(),
            format!("in {s}/rust"),
            "cargo build --release -p ia-shim".to_owned(),
            format!("in {s}"),
        ]
    );
    assert_eq!(exes, [format!("{s}/apps/server/bin/huntaway")]);
    // One without rust/web/dist serves the React app at /, and the launcher's default is the debug build.
    std::fs::remove_dir_all(src.path().join("rust/web/dist")).unwrap();
    let (commands, _) = rebuild(src.path(), None).await;
    assert_eq!(
        commands,
        [
            install.to_owned(),
            "pnpm --filter huntaway-web run build".to_owned(),
            "cargo build -p huntaway-server".to_owned(),
            format!("in {s}/rust"),
            "cargo build -p ia-shim".to_owned(),
            format!("in {s}"),
        ]
    );
}

#[tokio::test]
async fn a_rebuild_that_wouldnt_run_what_it_builds_is_refused_before_the_checkout_changes() {
    let c = checkout();
    let ahead = commit(&c.origin, "ahead");
    let h = host_with(Some(&c.src), None, None, None, Supervisor::default(), |u| {
        u.rs_bin = Some("/opt/huntaway-rs".into())
    });
    let reason = |e: RpcError| match e {
        RpcError::Unavailable { reason, .. } => reason,
        other => format!("{other:?}"),
    };
    let e = h.updater.restart(true).unwrap_err();
    assert!(reason(e).contains("HUNTAWAY_RS_BIN is /opt/huntaway-rs"));
    let e = h
        .updater
        .update(UpdateRequest {
            commit: Some(ahead),
            bundle: None,
            branch: None,
            version: None,
        })
        .await
        .unwrap_err();
    assert!(reason(e).contains("HUNTAWAY_RS_BIN is /opt/huntaway-rs"));
    assert_eq!(git_in(&c.src, &["rev-parse", "HEAD"]), c.first);
    assert!(h.restarts.current().is_none());
}
