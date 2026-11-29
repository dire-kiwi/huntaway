//! Updater.test.ts's cases for a checkout host: following a deployment (whose `/api/health` is a little server of the
//! test's own), what a hub bundles, a hub's push and its refusals, and a rebuild that can't run. Git runs for real in
//! temp folders. (`buildsShim` isn't ported: the Rust server's rebuild builds the server and the shim with cargo.)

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
    let data = tempfile::tempdir().unwrap();
    let events = Arc::new(Events::new());
    let restarts = Restarts::new(events.clone(), Supervisor::default(), vec!["serve".into()]);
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
    let updater = Updater::new(UpdaterParts {
        config: UpdaterConfig {
            source_dir: src.map(Path::to_path_buf),
            update_from: deployed,
            release_repo: release_repo.map(str::to_owned),
            version: "0.1.0".into(),
            exe: None,
            home: data.path().to_path_buf(),
            path: String::new(),
            data_dir: data.path().to_path_buf(),
        },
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

#[tokio::test]
async fn a_hub_bundles_only_the_commits_a_host_lacks() {
    let c = checkout();
    // Bytes no compression shrinks (xorshift64).
    let mut big = vec![0u8; 3 << 20];
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for b in big.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = (x >> 32) as u8;
    }
    std::fs::write(c.src.join("big.bin"), big).unwrap();
    git_in(&c.src, &["add", "big.bin"]);
    let host_runs = commit(&c.src, "big");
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
