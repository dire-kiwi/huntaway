//! Releases.test.ts's cases that need no GitHub: off without the flag, what Update refuses before and without a check,
//! settling, and a server not running from `app-rs/`; and, against a fake GitHub, that a Rust host checks for and
//! stages a release's Rust package (HE-141), never its TypeScript one. Update and Roll back are checked whole by
//! tests/e2e/releases.test.ts with `HUNTAWAY_IMPL=rust` (a fake GitHub, through the launcher).

use std::path::Path;
use std::sync::Arc;

use huntaway_platform::config::ServerConfig;
use huntaway_platform::events::Events;
use huntaway_protocol::errors::RpcError;

use super::*;
use crate::restarts::Restarts;
use crate::supervisor::Supervisor;

struct Host {
    releases: Arc<Releases>,
    config: ServerConfig,
    events: Arc<Events>,
    /// What its restarts would have exec'd.
    execs: Arc<std::sync::Mutex<Vec<crate::supervisor::ExecCall>>>,
    app: std::path::PathBuf,
    dir: tempfile::TempDir,
}

/// A server of `version`, its launcher `exe` (in `app-rs/` or not), with release updates from `repo`.
fn host(repo: Option<&str>, version: &str, exe_in_app: Option<&str>) -> Host {
    host_on(repo, version, exe_in_app, "http://127.0.0.1:9")
}

fn host_on(repo: Option<&str>, version: &str, exe_in_app: Option<&str>, api: &str) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let mut config = ServerConfig::test(dir.path());
    config.release_repo = repo.map(str::to_owned);
    config.release_api = api.into();
    config.version = version.into();
    let app = dir.path().join("app-rs");
    config.exe = Some(match exe_in_app {
        Some(v) => app.join(v).join("huntaway"),
        None => dir.path().join("bin/huntaway"),
    });
    let events = Arc::new(Events::new());
    let (supervisor, execs) = Supervisor::recording();
    let restarts = Restarts::new(events.clone(), supervisor, vec![]);
    let releases = Releases::new(
        ReleaseConfig::of(&config),
        events.clone(),
        restarts,
        Arc::new(|| false),
    );
    Host {
        releases,
        config,
        events,
        execs,
        app,
        dir,
    }
}

/// A Rust release's files in `dir`.
fn server_files(dir: &Path) {
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    for f in ["huntaway", "huntaway-rs", "ia-shim", "ui/index.html"] {
        std::fs::write(dir.join(f), "").unwrap();
    }
}

/// A TypeScript release's files in `dir`: its server in `server/`, no `huntaway-rs`.
fn ts_server_files(dir: &Path) {
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::create_dir_all(dir.join("server/src")).unwrap();
    for f in [
        "huntaway",
        "ia-shim",
        "ui/index.html",
        "server/src/entry.js",
    ] {
        std::fs::write(dir.join(f), "").unwrap();
    }
}

fn entries(app: &std::path::Path) -> Vec<String> {
    let mut e: Vec<String> = std::fs::read_dir(app)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    e.sort();
    e
}

#[tokio::test]
async fn off_without_the_flag() {
    let h = host(None, "0.1.0", None);
    assert!(h.releases.status().is_none());
    assert!(matches!(
        h.releases.check().await,
        Err(RpcError::Unavailable { .. })
    ));
    assert!(matches!(
        h.releases.update("0.2.0"),
        Err(RpcError::Unavailable { .. })
    ));
    assert!(matches!(
        h.releases.rollback(),
        Err(RpcError::Unavailable { .. })
    ));
}

#[tokio::test]
async fn update_refuses_what_it_cant_update_to() {
    let h = host(Some("o/r"), "0.1.0", None);
    for (v, why) in [
        ("0.2.0", "isn't the latest"),
        ("0.1.0", "isn't older"),
        ("0.0.1", "isn't older"),
        ("nope", "isn't a version"),
    ] {
        let Err(RpcError::Invalid { reason, .. }) = h.releases.update(v) else {
            panic!("{v}")
        };
        assert!(reason.contains(why), "{v}: {reason}");
    }
    // A server not running from app/ has nothing to roll back.
    assert!(matches!(
        h.releases.rollback(),
        Err(RpcError::Unavailable { .. })
    ));
}

#[test]
fn settling_makes_it_current_and_prunes_app() {
    let h = host(Some("o/r"), "0.2.0", Some("0.2.0"));
    for v in ["0.1.0", "0.1.5", "0.2.0", "0.3.0"] {
        server_files(&h.app.join(v));
    }
    std::fs::create_dir_all(h.app.join("0.4.0.partial")).unwrap();
    std::fs::write(h.app.join("state.json.123.tmp"), "{").unwrap();
    std::fs::write(h.app.join("notes.txt"), "the desktop app's").unwrap();
    std::fs::write(
        h.app.join("state.json"),
        r#"{"current":"0.1.0","previous":"0.1.5","staged":"0.2.0","trying":"0.2.0","bad":["0.0.9"],"shell":{"x":1}}"#,
    )
    .unwrap();
    assert_eq!(h.releases.settle().as_deref(), Some("0.2.0"));
    let s = read_installed(&h.app);
    assert_eq!(
        (
            s.current.as_deref(),
            s.previous.as_deref(),
            s.staged,
            s.trying,
            s.bad
        ),
        (
            Some("0.2.0"),
            Some("0.1.0"),
            None,
            None,
            vec!["0.0.9".to_owned()]
        )
    );
    assert_eq!(
        serde_json::Value::Object(s.other).to_string(),
        r#"{"shell":{"x":1}}"#
    );
    assert_eq!(
        entries(&h.app),
        ["0.1.0", "0.2.0", "notes.txt", "state.json"]
    );
    // It runs from there, and could roll back to 0.1.0.
    assert_eq!(
        h.releases.status().unwrap().rollback_to.as_deref(),
        Some("0.1.0")
    );
}

#[test]
fn a_server_not_running_from_app_leaves_it_alone_but_forgets_older_versions() {
    let h = host(Some("o/r"), "0.1.0", None);
    server_files(&h.app.join("0.0.5"));
    std::fs::create_dir_all(h.app.join("0.3.0.partial")).unwrap();
    write_installed(
        &h.app,
        &rules::Installed {
            current: Some("0.0.5".into()),
            previous: Some("0.0.1".into()),
            bad: vec!["0.0.3".into()],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(h.releases.settle(), None);
    let s = read_installed(&h.app);
    assert_eq!(
        (s.current, s.previous, s.bad),
        (None, None, vec!["0.0.3".to_owned()])
    );
    assert_eq!(entries(&h.app), ["0.0.5", "0.3.0.partial", "state.json"]);
}

#[test]
fn a_typescript_release_isnt_one_a_rust_host_runs() {
    let dir = tempfile::tempdir().unwrap();
    ts_server_files(&dir.path().join("ts"));
    server_files(&dir.path().join("rs"));
    assert!(!complete(&dir.path().join("ts")));
    assert!(complete(&dir.path().join("rs")));
    assert_eq!(APP_DIR, "app-rs");
}

#[test]
fn startup_starts_the_rust_release_it_updated_to_and_never_a_typescript_one() {
    let h = host(Some("o/r"), "0.1.0", None);
    // The TypeScript host updated this folder to 0.9.0 before it switched: in app/, which the Rust host leaves be.
    let ts_app = h.dir.path().join("app");
    ts_server_files(&ts_app.join("0.9.0"));
    let ts_state = r#"{"current":"0.9.0","previous":null,"staged":null,"trying":null,"bad":[]}"#;
    std::fs::write(ts_app.join("state.json"), ts_state).unwrap();
    assert_eq!(chosen_at_startup(&h.config), None);
    assert!(!h.app.exists());
    // Nor a TypeScript release put in app-rs/ by hand: it isn't complete for a Rust host.
    ts_server_files(&h.app.join("0.8.0"));
    write_installed(
        &h.app,
        &rules::Installed {
            current: Some("0.8.0".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(chosen_at_startup(&h.config), None);
    // The Rust release it updated to, newer than itself, is started, as `trying`, with itself to roll back to.
    server_files(&h.app.join("0.3.0"));
    write_installed(
        &h.app,
        &rules::Installed {
            current: Some("0.3.0".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let exe = h.config.exe.clone().unwrap().display().to_string();
    assert_eq!(
        chosen_at_startup(&h.config),
        Some((
            "0.3.0".into(),
            h.app.join("0.3.0/huntaway"),
            vec![("HUNTAWAY_BUNDLED_SERVER".into(), exe)]
        ))
    );
    assert_eq!(read_installed(&h.app).trying.as_deref(), Some("0.3.0"));
    assert_eq!(
        std::fs::read_to_string(ts_app.join("state.json")).unwrap(),
        ts_state
    );
}

// ---------- against a fake GitHub ----------

type Files = Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>;

/// A fake GitHub on a free port: `/repos/o/r/releases` answers `releases`, `/download/<name>` the file of that name.
async fn fake_github(releases: Arc<std::sync::Mutex<String>>, files: Files) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (releases, files) = (releases.clone(), files.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let target = text.split(' ').nth(1).unwrap_or("/");
                let path = target.split('?').next().unwrap_or("");
                let body = if path == "/repos/o/r/releases" {
                    Some(releases.lock().unwrap().clone().into_bytes())
                } else {
                    path.strip_prefix("/download/").and_then(|name| {
                        files
                            .lock()
                            .unwrap()
                            .iter()
                            .find(|(n, _)| n == name)
                            .map(|(_, b)| b.clone())
                    })
                };
                let (status, body) = match body {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", vec![]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    url
}

/// A tarball `<top>/…` whose `huntaway --version` prints `huntaway <version>`: a Rust package's has `huntaway-rs`, a
/// TypeScript package's `server/` instead.
fn tarball(top: &str, version: &str, rust: bool) -> Vec<u8> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(top);
    if rust {
        server_files(&root);
    } else {
        ts_server_files(&root);
    }
    let launcher = root.join("huntaway");
    std::fs::write(
        &launcher,
        format!("#!/bin/sh\necho \"huntaway {version}\"\n"),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = dir.path().join("out.tar.gz");
    let made = std::process::Command::new("tar")
        .arg("-C")
        .arg(dir.path())
        .arg("-czf")
        .arg(&out)
        .arg(top)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read(out).unwrap()
}

/// A release as GitHub lists it, with its assets (name, bytes).
fn release_json(url: &str, version: &str, assets: &[(String, Vec<u8>)]) -> Value {
    let sha256 = |b: &[u8]| -> String {
        sha2::Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    };
    serde_json::json!({
        "tag_name": format!("v{version}"),
        "draft": false,
        "prerelease": false,
        "body": format!("notes for {version}"),
        "html_url": format!("https://github.com/o/r/releases/tag/v{version}"),
        "assets": assets.iter().map(|(name, bytes)| serde_json::json!({
            "name": name,
            "browser_download_url": format!("{url}/download/{name}"),
            "size": bytes.len(),
            "digest": format!("sha256:{}", sha256(bytes)),
        })).collect::<Vec<_>>(),
    })
}

/// Until the download of `v` has finished: its error, or None once staged.
async fn downloaded(r: &Releases, v: &str) -> Option<String> {
    let mut rx = r.download.subscribe();
    loop {
        let (d, _) = rx.borrow_and_update().clone();
        if let Some(d) = d.filter(|d| d.version == v)
            && !downloading(&Some(d.clone()))
        {
            return d.error;
        }
        rx.changed().await.unwrap();
    }
}

#[tokio::test]
async fn a_rust_host_stages_a_releases_rust_package_not_its_typescript_one() {
    let releases = Arc::new(std::sync::Mutex::new("[]".to_owned()));
    let files: Files = Arc::default();
    let url = fake_github(releases.clone(), files.clone()).await;
    // A release with its TypeScript package, and its Rust one when `rust` says (with a TypeScript server in it when
    // `Some(false)`: a package attached under the wrong name).
    let publish = |version: &str, rust: Option<bool>| {
        let mut assets = vec![(
            format!("huntaway-server-{version}-linux-x64.tar.gz"),
            tarball(
                &format!("huntaway-server-{version}-linux-x64"),
                version,
                false,
            ),
        )];
        if let Some(layout) = rust {
            let top = format!("huntaway-rs-server-{version}-linux-x64");
            assets.push((format!("{top}.tar.gz"), tarball(&top, version, layout)));
        }
        files.lock().unwrap().extend(assets.iter().cloned());
        let mut list: Vec<Value> = serde_json::from_str(&releases.lock().unwrap()).unwrap();
        list.insert(0, release_json(&url, version, &assets));
        *releases.lock().unwrap() = Value::Array(list).to_string();
    };
    let h = host_on(Some("o/r"), "0.1.0", None, &url);

    // 0.2.0 has both packages: the check offers the Rust one, which is staged in app-rs/.
    publish("0.2.0", Some(true));
    h.releases.check().await.unwrap();
    let latest = h.releases.status().unwrap().latest.unwrap();
    assert_eq!(
        (latest.version.as_str(), latest.asset.name.as_str()),
        ("0.2.0", "huntaway-rs-server-0.2.0-linux-x64.tar.gz")
    );
    assert_eq!(downloaded(&h.releases, "0.2.0").await, None);
    assert!(h.app.join("0.2.0/huntaway-rs").is_file());
    assert!(!h.app.join("0.2.0/server").exists());
    assert_eq!(read_installed(&h.app).staged.as_deref(), Some("0.2.0"));
    assert!(!h.dir.path().join("app").exists());

    // 0.3.0 has only the TypeScript package: not offered, and an Update to it (a TypeScript hub's push) says why.
    publish("0.3.0", None);
    h.releases.check().await.unwrap();
    assert_eq!(
        h.releases.status().unwrap().latest.map(|l| l.version),
        Some("0.2.0".to_owned())
    );
    let Err(RpcError::Invalid { reason, .. }) = h.releases.update("0.3.0") else {
        panic!("updated to a release without a Rust package")
    };
    assert!(
        reason.contains("has no huntaway-rs-server-0.3.0-linux-x64.tar.gz"),
        "{reason}"
    );

    // 0.4.0's Rust package holds a TypeScript server: refused at staging, and 0.2.0 stays staged.
    publish("0.4.0", Some(false));
    h.releases.check().await.unwrap();
    let error = downloaded(&h.releases, "0.4.0").await.unwrap_or_default();
    assert!(
        error.contains("doesn't have huntaway, huntaway-rs"),
        "{error}"
    );
    assert!(!h.app.join("0.4.0").exists());
    assert_eq!(read_installed(&h.app).staged.as_deref(), Some("0.2.0"));
}

/// Until the restart job has ended (unsupervised, a test's restart job ends failed once it tried to exec).
async fn restart_ended(watch: &mut huntaway_platform::events::Watch) {
    while let Some(e) = watch.live.recv().await {
        if e.kind() == "restart" && e.0.get("phase").and_then(Value::as_str) == Some("failed") {
            return;
        }
    }
}

#[tokio::test]
async fn a_hubs_push_updates_a_rust_host_onto_the_rust_package_of_the_hubs_version() {
    let releases = Arc::new(std::sync::Mutex::new("[]".to_owned()));
    let files: Files = Arc::default();
    let url = fake_github(releases.clone(), files.clone()).await;
    let mut list = vec![];
    for (version, rust) in [("0.2.0", true), ("0.3.0", false)] {
        let mut assets = vec![(
            format!("huntaway-server-{version}-linux-x64.tar.gz"),
            tarball(
                &format!("huntaway-server-{version}-linux-x64"),
                version,
                false,
            ),
        )];
        if rust {
            let top = format!("huntaway-rs-server-{version}-linux-x64");
            assets.push((format!("{top}.tar.gz"), tarball(&top, version, true)));
        }
        files.lock().unwrap().extend(assets.iter().cloned());
        list.insert(0, release_json(&url, version, &assets));
    }
    *releases.lock().unwrap() = Value::Array(list).to_string();
    let h = host_on(Some("o/r"), "0.1.0", None, &url);

    // A hub on 0.3.0, which has no Rust package: the host checks, and says so rather than taking the TypeScript one.
    let Err(RpcError::Invalid { reason, .. }) = h.releases.update_from_hub("0.3.0").await else {
        panic!("a hub's push took a Rust host onto a release without a Rust package")
    };
    assert!(
        reason.contains("has no huntaway-rs-server-0.3.0-linux-x64.tar.gz"),
        "{reason}"
    );
    // A hub on 0.2.0: the host downloads and stages 0.2.0's Rust package, and execs it.
    let mut watch = h.events.watch(None);
    let r = h.releases.update_from_hub("v0.2.0").await.unwrap();
    assert_eq!(r.version.as_deref(), Some("0.2.0"));
    restart_ended(&mut watch).await;
    let execs = h.execs.lock().unwrap().clone();
    assert_eq!(
        execs.iter().map(|e| e.exe.clone()).collect::<Vec<_>>(),
        [h.app.join("0.2.0/huntaway").display().to_string()]
    );
    assert!(h.app.join("0.2.0/huntaway-rs").is_file());
    assert!(!h.dir.path().join("app").exists());
}
