//! Releases.test.ts's cases that need no GitHub: off without the flag, what Update refuses before and without a check,
//! settling, and a server not running from `app/`. The download, staging, Update and Roll back are checked whole by
//! tests/e2e/releases.test.ts with `HUNTAWAY_IMPL=rust` (a fake GitHub, through the launcher).

use std::sync::Arc;

use huntaway_platform::config::ServerConfig;
use huntaway_platform::events::Events;
use huntaway_protocol::errors::RpcError;

use super::*;
use crate::restarts::Restarts;
use crate::supervisor::Supervisor;

struct Host {
    releases: Arc<Releases>,
    app: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// A server of `version`, its launcher `exe` (in `app/` or not), with release updates from `repo`.
fn host(repo: Option<&str>, version: &str, exe_in_app: Option<&str>) -> Host {
    let dir = tempfile::tempdir().unwrap();
    let mut config = ServerConfig::test(dir.path());
    config.release_repo = repo.map(str::to_owned);
    config.release_api = "http://127.0.0.1:9".into();
    config.version = version.into();
    let app = dir.path().join("app");
    config.exe = Some(match exe_in_app {
        Some(v) => app.join(v).join("huntaway"),
        None => dir.path().join("bin/huntaway"),
    });
    let events = Arc::new(Events::new());
    let restarts = Restarts::new(events.clone(), Supervisor::default(), vec![]);
    let releases = Releases::new(
        ReleaseConfig::of(&config),
        events,
        restarts,
        Arc::new(|| false),
    );
    Host {
        releases,
        app,
        _dir: dir,
    }
}

/// A release's files in `dir`.
fn server_files(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    for f in ["huntaway", "ia-shim", "ui/index.html"] {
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
