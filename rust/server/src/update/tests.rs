use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State as Given};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use super::github::{Release, offered, package_name, pick, prints, rate_limit, shell_status, why_not};
use super::installed::Installed;
use super::semver::Version;
use super::service::{Spec, install, kept_env, service_of};
use super::*;
use crate::platform::config::Config;
use crate::platform::events::Event;
use crate::settings;
use crate::testing::{Board, board_with, script};

const SUM: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const BUNDLED: &str = "/opt/Huntaway/resources/huntaway";

fn v(text: &str) -> Version {
    Version::read(text).expect("a version")
}
fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn release_json(tag: &str) -> Value {
    let v = tag.trim_start_matches('v');
    let asset = |name: String| json!({"name": name, "browser_download_url": name, "size": 42, "digest": format!("sha256:{SUM}")});
    json!({
        "tag_name": tag, "draft": false, "prerelease": tag.contains('-'), "published_at": "2026-10-01T00:00:00Z", "body": format!("notes for {v}"),
        "html_url": format!("https://github.com/o/r/releases/tag/{tag}"),
        "assets": [
            asset(format!("huntaway-server-{v}-linux-x64.tar.gz")),
            asset(format!("huntaway-{v}-linux-x64.pacman")),
            asset(format!("huntaway-{v}-release.json")),
        ],
    })
}
fn releases(given: &[Value]) -> Vec<Release> {
    given.iter().map(|r| serde_json::from_value(r.clone()).expect("a release")).collect()
}

#[test]
fn orders_versions_as_semver_does() {
    let ordered = ["0.1.0", "0.2.0-alpha", "0.2.0-alpha.1", "0.2.0-alpha.beta", "0.2.0-beta.2", "0.2.0-beta.11", "0.2.0-rc.1", "0.2.0", "0.10.0", "1.0.0"];
    assert!(ordered.windows(2).all(|w| v(w[0]) < v(w[1])));
    for bad in ["1.2", "01.2.3", "v1.2.3", "1.2.3-", "release/v1", "1.2.3.4"] {
        assert_eq!(Version::read(bad), None, "{bad}");
    }
    assert_eq!(v("1.2.3-rc.1+b-5").to_string(), "1.2.3-rc.1+b-5");
    assert_eq!(Version::loose(" vv1.2.3\n"), Some(v("1.2.3")));
}

#[test]
fn picks_the_highest_release_with_a_server_for_this_computer() {
    let picked = |list: &[Value], pre: bool, bad: &[&str]| {
        let bad: Vec<String> = bad.iter().map(|b| (*b).to_owned()).collect();
        pick(&releases(list), "linux-x64", pre, &bad).map(|o| o.version.to_string())
    };
    assert_eq!(picked(&["v0.1.0", "0.10.0", "v0.2.0"].map(release_json), false, &[]), some("0.10.0"));
    let with = |tag: &str, key: &str, value: Value| {
        let mut r = release_json(tag);
        match key {
            "draft" => r["draft"] = value,
            _ => r["assets"][0][key] = value,
        }
        r
    };
    let odd = [
        with("v0.4.0", "draft", json!(true)),
        with("v0.3.0", "digest", json!(null)),
        with("v0.2.5", "digest", json!("md5:abc")),
        with("v0.2.2", "name", json!("huntaway-server-0.2.2-mac-arm64.tar.gz")),
        json!({"tag_name": "release/v1", "assets": []}),
        release_json("v0.2.0"),
    ];
    assert_eq!(picked(&odd, false, &[]), some("0.2.0"));
    let list = ["v0.3.0-beta.1", "v0.2.0", "v0.1.0"].map(release_json);
    assert_eq!((picked(&list, false, &[]), picked(&list, true, &[])), (some("0.2.0"), some("0.3.0-beta.1")));
    assert_eq!(picked(&list, false, &["0.2.0"]), some("0.1.0"));
    assert_eq!(offered(&releases(&list), "linux-x64", false, &["0.2.0".into()]).len(), 1);
}

#[test]
fn says_when_the_rate_limit_resets() {
    let headers = |left: &str, reset: Option<&str>| {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-ratelimit-remaining", left.parse().unwrap());
        if let Some(reset) = reset {
            h.insert("x-ratelimit-reset", reset.parse().unwrap());
        }
        h
    };
    assert_eq!(rate_limit(403, &headers("0", Some("1793491200"))), Some(some("2026-11-01T00:00:00Z")));
    assert_eq!(rate_limit(429, &headers("0", None)), Some(None));
    assert_eq!((rate_limit(403, &headers("12", None)), rate_limit(500, &headers("0", None))), (None, None));
}

#[test]
fn says_whether_the_desktop_app_is_out_of_date() {
    let app = |version: Option<&str>, shell: &str, install: &str| Config {
        platform: "linux-x64".into(),
        desktop_version: version.map(str::to_owned),
        desktop_shell: some(shell),
        desktop_install: some(install),
        ..Config::default()
    };
    let latest = |tag: &str| pick(&releases(&[release_json(tag)]), "linux-x64", true, &[]).expect("an offer");
    let (two, three) = (latest("v0.2.0"), latest("v0.3.0"));
    let own = app(some("0.1.0").as_deref(), "shell-0.2.0", "pacman");
    let newer = shell_status(&own, Some((&three, Some("shell-0.3.0")))).expect("a shell");
    assert_eq!((newer.outdated, newer.package.expect("a package").name.as_str()), (true, "huntaway-0.3.0-linux-x64.pacman"));
    assert!(!shell_status(&own, Some((&two, Some("shell-0.2.0")))).expect("a shell").outdated);
    assert!(!shell_status(&own, Some((&three, None))).expect("a shell").outdated);
    for (version, outdated) in [("0.3.0-rc.1", false), ("0.2.0", false), ("0.2.0-rc.1", true), ("not a version", false)] {
        let shell = shell_status(&app(Some(version), "shell-0.3.0-rc.1", "pacman"), Some((&two, Some("shell-0.2.0"))));
        assert_eq!(shell.expect("a shell").outdated, outdated, "{version}");
    }
    let image = shell_status(&app(None, "x", "appimage:/home/me/Huntaway.AppImage"), None).expect("a shell");
    assert_eq!((image.install.as_str(), image.path.as_deref()), ("appimage", Some("/home/me/Huntaway.AppImage")));
    assert_eq!(package_name("appimage", "0.2.0", "linux-x64"), some("huntaway-0.2.0-linux-x86_64.AppImage"));
    assert_eq!(package_name("mac", "0.2.0", "mac-arm64"), None);
    assert_eq!(shell_status(&Config::default(), Some((&two, None))), None);
}

#[test]
fn refuses_an_archive_that_would_go_elsewhere() {
    let ok = "drwxr-xr-x u/g 0 2026-01-01 00:00 top/\n-rwxr-xr-x u/g 5 2026-01-01 00:00 top/huntaway\n";
    assert_eq!(why_not("top/\ntop/huntaway\ntop/ui/index.html\n", ok), None);
    for (names, lines, why) in [
        ("", "", "it's empty"),
        ("top/huntaway\ntop/../evil\n", "", "outside its folder: top/../evil"),
        ("/etc/passwd\n", "", "outside its folder"),
        ("./x\n", "", "outside its folder"),
        ("a/x\nb/y\n", "", "more than one top folder (a and b)"),
        ("top/etc\n", "lrwxrwxrwx u/g 0 2026-01-01 00:00 top/etc -> /etc\n", "isn't a file or a folder"),
    ] {
        assert!(why_not(names, lines).expect("a reason").contains(why), "{names}");
    }
    assert!(prints("huntaway v0.2.0\n", "0.2.0") && !prints("huntaway 0.1.9\n", "0.2.0"));
}

#[test]
fn keeps_what_it_knows_of_the_releases_there() {
    let read = |v: Value| serde_json::from_value::<Installed>(v).expect("a state");
    let s = read(json!({"current": "0.2.0", "previous": null, "staged": "0.3.0", "trying": 7, "bad": ["0.2.5", 3], "launches": [1]}));
    assert_eq!((s.trying.clone(), &s.bad), (None, &vec!["0.2.5".to_owned()]));
    let text = r#"{"current":"0.2.0","previous":null,"staged":"0.3.0","trying":null,"bad":["0.2.5"],"launches":[1]}"#;
    assert_eq!(serde_json::to_string(&s).unwrap(), text);

    let s = read(json!({"current": "0.1.0", "previous": "0.1.5", "staged": "0.2.0", "trying": "0.2.0", "bad": ["0.0.9"]})).settled("0.2.0");
    assert_eq!(s, read(json!({"current": "0.2.0", "previous": "0.1.0", "bad": ["0.0.9"]})));
    let there = [("0.1.0", true), ("0.1.5", true), ("0.4.0.partial", true), ("state.json", false), ("state.json.1.tmp", false), ("notes.txt", false)];
    assert_eq!(s.to_prune(there.map(|(n, d)| (n.to_owned(), d)).to_vec()), ["0.1.5", "0.4.0.partial", "state.json.1.tmp"]);
    let staged = |v: &str, bad: &[&str]| read(json!({"current": "0.2.0", "staged": v, "bad": bad})).settled("0.2.0").staged;
    assert_eq!([staged("0.3.0", &[]), staged("0.1.5", &[]), staged("0.3.0", &["0.3.0"])], [some("0.3.0"), None, None]);

    let choose = |s: Installed, own: &str| s.chosen(&v(own), |x| ["0.2.0", "0.3.0"].contains(&x));
    let both = json!({"current": "0.3.0", "previous": "0.2.0"});
    assert_eq!(choose(Installed::default(), "0.1.0").1, None);
    assert_eq!(choose(read(both.clone()), "0.1.0").1, some("0.3.0"));
    assert_eq!((choose(read(both.clone()), "0.3.0").1, choose(read(both), "0.4.0").1), (None, None));
    let (next, pick, failed) = choose(read(json!({"current": "0.3.0", "previous": "0.2.0", "trying": "0.3.0"})), "0.1.0");
    assert_eq!((pick, failed), (some("0.2.0"), some("0.3.0")));
    assert_eq!(next, read(json!({"current": "0.2.0", "trying": "0.2.0", "bad": ["0.3.0"]})));
    let (next, pick, _) = choose(next, "0.1.0");
    assert_eq!((pick, next.trying, next.bad.len()), (None, None, 2));

    let old = read(json!({"current": "0.2.0", "previous": "0.0.1"})).superseded(&v("0.1.0"));
    assert_eq!((old.current, old.previous), (some("0.2.0"), None));

    let before = read(json!({"current": "0.2.0", "previous": "0.1.5", "staged": "0.2.5", "bad": ["0.0.9"]}));
    let rolled = before.clone().rolled_back("0.2.0", Some("0.1.5"));
    assert_eq!(rolled, read(json!({"current": "0.1.5", "staged": "0.2.5", "bad": ["0.0.9", "0.2.0"]})));
    let meanwhile = Installed { staged: some("0.3.0"), ..rolled };
    assert_eq!(meanwhile.not_rolled_back(&before, "0.2.0", Some("0.1.5")), Installed { staged: some("0.3.0"), ..before });
}

type Refusal = (u16, Vec<(&'static str, &'static str)>);
/// A GitHub with releases, whose downloads it can hold up, cut off or refuse.
#[derive(Default)]
struct Fake {
    releases: Mutex<Vec<Value>>,
    files: Mutex<Vec<(String, Vec<u8>)>>,
    fail: Mutex<Option<Refusal>>,
    asked: Mutex<Vec<String>>,
    cut: Mutex<bool>,
    hold: Mutex<Option<Arc<Notify>>>,
}
async fn github(Given(fake): Given<Arc<Fake>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let name = path.rsplit('/').next().unwrap_or_default().to_owned();
    held(&fake.asked).push(name.clone());
    if let Some((status, headers)) = held(&fake.fail).clone() {
        let mut answer = (StatusCode::from_u16(status).unwrap(), json!({"message": "nope"}).to_string()).into_response();
        for (key, value) in headers {
            answer.headers_mut().insert(key, value.parse().unwrap());
        }
        return answer;
    }
    if name == "releases" {
        let etag = crate::platform::text::hash(json!(*held(&fake.releases)).to_string());
        if request.headers().get("if-none-match").is_some_and(|v| v == etag.as_str()) {
            return StatusCode::NOT_MODIFIED.into_response();
        }
        let host = request.headers()["host"].to_str().unwrap().to_owned();
        let mut list = held(&fake.releases).clone();
        for asset in list.iter_mut().flat_map(|r| r["assets"].as_array_mut().unwrap()) {
            asset["browser_download_url"] = json!(format!("http://{host}/{}", asset["name"].as_str().unwrap()));
        }
        return ([("etag", etag)], json!(list).to_string()).into_response();
    }
    if let Some(v) = name.strip_prefix("huntaway-").and_then(|n| n.strip_suffix("-release.json")) {
        return json!({"shell": format!("shell-{v}")}).to_string().into_response();
    }
    let hold = held(&fake.hold).clone();
    if let Some(hold) = hold {
        hold.notified().await;
    }
    let bytes = held(&fake.files).iter().rev().find(|(n, _)| *n == name).map(|(_, b)| b.clone()).unwrap_or_default();
    let (len, cut) = (bytes.len(), *held(&fake.cut));
    let half = bytes[..len / 2].to_vec();
    let cut_off = futures_util::stream::unfold(Some(half), async |half| {
        // What came before is sent while this waits.
        tokio::task::yield_now().await;
        Some((half.clone().ok_or_else(|| std::io::Error::other("cut")), half.and(None)))
    });
    let body = if cut { Body::from_stream(cut_off) } else { Body::from(bytes) };
    ([("content-length", len.to_string())], body).into_response()
}

#[derive(Default)]
struct Packed {
    says: Option<&'static str>,
    link: bool,
    without_ui: bool,
}
fn server_in(dir: &Path, says: &str) {
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    script(&dir.join("huntaway").to_string_lossy(), &format!("#!/bin/sh\n{says}\n"));
    std::fs::write(dir.join("ia-shim"), "shim").unwrap();
    std::fs::write(dir.join("ui/index.html"), "<html>").unwrap();
}
impl Fake {
    /// A release whose server can be downloaded.
    fn serve(&self, home: &str, tag: &str, how: &Packed) -> Value {
        let (dir, v) = (format!("{home}/packed-{}", uuid()), tag.trim_start_matches('v'));
        let top = PathBuf::from(format!("{dir}/huntaway-server-{v}-linux-x64"));
        server_in(&top, &how.says.map_or_else(|| format!("echo huntaway {v}"), str::to_owned));
        if how.link {
            std::os::unix::fs::symlink("/etc", top.join("etc")).unwrap();
        }
        if how.without_ui {
            std::fs::remove_dir_all(top.join("ui")).unwrap();
        }
        let packed = std::process::Command::new("tar").args(["-czf", "out.tar.gz", top.file_name().unwrap().to_str().unwrap()]).current_dir(&dir).status();
        assert!(packed.unwrap().success());
        let bytes = std::fs::read(format!("{dir}/out.tar.gz")).unwrap();
        let mut r = release_json(tag);
        r["assets"][0]["digest"] = json!(format!("sha256:{}", crate::platform::text::hash(&bytes)));
        r["assets"][0]["size"] = json!(bytes.len());
        held(&self.files).push((r["assets"][0]["name"].as_str().unwrap().to_owned(), bytes));
        r
    }
    fn list(&self, releases: Vec<Value>) {
        *held(&self.releases) = releases;
    }
    fn downloads(&self) -> usize {
        held(&self.asked).iter().filter(|n| n.ends_with(".tar.gz")).count()
    }
}

async fn host(change: impl FnOnce(&mut Config)) -> (Arc<Fake>, Board) {
    let fake = Arc::new(Fake::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let router = axum::Router::new().fallback(github).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    let board = board_with(|c| {
        c.version = "0.1.0".into();
        c.exe = "/usr/lib/huntaway/huntaway".into();
        c.release_repo = some("o/r");
        c.release_api = format!("http://{at}");
        c.platform = "linux-x64".into();
        c.desktop_version = some("0.1.0");
        c.desktop_shell = some("shell-0.2.0");
        c.desktop_install = some("pacman");
        c.bundled_server = some(BUNDLED);
        c.system_root = format!("{}/system", c.home);
        change(c);
    })
    .await;
    (fake, board)
}
/// The host with one release that can be downloaded.
async fn served(how: Packed) -> (Arc<Fake>, Board) {
    let (fake, board) = host(|_| ()).await;
    fake.list(vec![fake.serve(&board.config.home, "v0.2.0", &how)]);
    (fake, board)
}

struct Heard(mpsc::Receiver<Event>);
impl Heard {
    fn of(app: &App) -> Self {
        Self(app.events.watch(None).live)
    }
    async fn next(&mut self, kind: &str) -> Event {
        loop {
            let event = self.0.recv().await.expect("an event");
            if event["type"] == kind {
                return event;
            }
        }
    }
    /// How a download ends: with why, when it failed.
    async fn downloaded(&mut self) -> Option<String> {
        loop {
            let event = self.next("release_download").await;
            match &event["download"] {
                Value::Null => return None,
                d if d["phase"] == "failed" => return Some(d["error"].as_str().unwrap().to_owned()),
                _ => {}
            }
        }
    }
    /// The phases of a restart, which fails in a test, and why.
    async fn restarted(&mut self) -> (Vec<String>, String) {
        let mut phases: Vec<String> = vec![];
        loop {
            let event = self.next("restart").await;
            let phase = event["phase"].as_str().unwrap().to_owned();
            if phases.last() != Some(&phase) {
                phases.push(phase);
            }
            if event["phase"] == "failed" {
                return (phases, event["error"].as_str().unwrap().to_owned());
            }
        }
    }
}
async fn look(app: &App) -> crate::contract::types::ReleaseStatus {
    releases::check(app).await.expect("a check");
    releases::status(app).expect("releases")
}
async fn staged(app: &App) -> Option<String> {
    let mut heard = Heard::of(app);
    releases::check(app).await.expect("a check");
    heard.downloaded().await
}
fn state(app: &App) -> Installed {
    Installed::read(&app.dir.file("app"))
}
fn there(app: &App) -> Vec<String> {
    let mut names: Vec<_> =
        std::fs::read_dir(app.dir.file("app")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}
fn became(app: &App) -> Vec<restarts::Next> {
    held(&app.update.became).clone()
}
const NOT_HERE: &str = "a test doesn't become another program";
fn why<T: std::fmt::Debug>(answer: Res<T>) -> String {
    answer.expect_err("a refusal").text()
}

#[tokio::test]
async fn a_check_keeps_what_the_last_one_found() {
    let (fake, board) = host(|_| ()).await;
    fake.list(vec![release_json("v0.3.0-rc.1"), release_json("v0.2.0")]);
    let found = |s: &crate::contract::types::ReleaseStatus| (s.latest.as_ref().map(|l| l.version.clone()), s.error.clone(), s.rate_limit_reset.clone());
    let s = look(&board).await;
    assert_eq!(found(&s), (some("0.2.0"), None, None));
    let latest = s.latest.clone().unwrap();
    assert_eq!((latest.newer, latest.asset.sha256.as_deref(), latest.notes.as_deref()), (true, Some(SUM), Some("notes for 0.2.0")));
    assert_eq!((s.running.as_str(), s.shell.unwrap().package.unwrap().name.as_str()), ("0.1.0", "huntaway-0.2.0-linux-x64.pacman"));

    *held(&fake.fail) = Some((500, vec![]));
    assert_eq!(found(&look(&board).await), (some("0.2.0"), some("GitHub answered 500 Internal Server Error: nope"), None));
    *held(&fake.fail) = Some((403, vec![("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1793491200")]));
    let s = look(&board).await;
    assert_eq!((s.rate_limit_reset.as_deref(), s.error.unwrap().contains("rate limit")), (Some("2026-11-01T00:00:00Z"), true));
    *held(&fake.fail) = None;

    // The same list, with prereleases: it asks again by itself.
    let on = async {
        settings::host::update(&board, &serde_json::from_value(json!({"release_prereleases": true})).unwrap()).unwrap();
        Heard::of(&board).next("release_checked").await;
    };
    tokio::select! {
        biased;
        _ = releases::watching(App::clone(&board)) => panic!("it stopped looking"),
        () = on => {}
    }
    assert_eq!(found(&releases::status(&board).unwrap()).0, some("0.3.0-rc.1"));

    let (_, off) = host(|c| c.release_repo = None).await;
    assert!(releases::status(&off).is_none() && why(releases::check(&off).await).contains("--release-updates"));
}

#[tokio::test]
async fn a_newer_release_is_fetched_and_tried() {
    let (fake, board) = served(Packed::default()).await;
    assert_eq!(staged(&board).await, None);
    let s = releases::status(&board).unwrap();
    assert_eq!((s.staged, s.download, there(&board)), (some("0.2.0"), None, vec!["0.2.0".into(), "state.json".into()]));
    look(&board).await;
    assert_eq!(fake.downloads(), 1);

    // One that can't be asked for isn't taken down; one that has been is.
    *held(&fake.fail) = Some((500, vec![]));
    assert_eq!(look(&board).await.staged, some("0.2.0"));
    *held(&fake.fail) = None;
    fake.list(vec![fake.serve(&board.config.home, "v0.3.0", &Packed::default())]);
    assert_eq!(staged(&board).await, None);
    assert_eq!((releases::status(&board).unwrap().staged, there(&board).len()), (some("0.3.0"), 2));
    fake.list(vec![]);
    assert_eq!((look(&board).await.staged, there(&board)), (None, vec!["state.json".into()]));
}

#[tokio::test]
async fn a_release_that_isnt_right_leaves_nothing_behind() {
    let cases = [
        (Packed { link: true, ..Packed::default() }, "isn't a file or a folder"),
        (Packed { says: Some("echo broken >&2; exit 3"), ..Packed::default() }, "--version failed with exit status: 3: broken"),
        (Packed { says: Some("echo huntaway 0.1.9"), ..Packed::default() }, "printed \"huntaway 0.1.9\", not 0.2.0"),
        (Packed { without_ui: true, ..Packed::default() }, "doesn't have huntaway, ia-shim and ui/index.html"),
    ];
    for (how, reason) in cases {
        let (_, board) = served(how).await;
        let said = staged(&board).await.expect("a failure");
        assert!(said.contains(reason), "{said}");
        assert_eq!(there(&board), Vec::<String>::new());
        assert_eq!(releases::status(&board).unwrap().download.unwrap().error, Some(said));
    }
    let (fake, board) = served(Packed::default()).await;
    held(&fake.releases)[0]["assets"][0]["digest"] = json!(format!("sha256:{SUM}"));
    assert!(staged(&board).await.unwrap().contains("has sha256"));
    *held(&fake.cut) = true;
    assert!(staged(&board).await.unwrap().contains("cut off"));
}

#[tokio::test]
async fn an_update_waits_for_the_download_and_starts_it() {
    let (fake, board) = served(Packed::default()).await;
    assert!(why(releases::update(&board, "0.2.0")).contains("isn't the latest"));
    let hold = Arc::new(Notify::new());
    *held(&fake.hold) = Some(hold.clone());
    look(&board).await;
    let mut heard = Heard::of(&board);
    releases::update(&board, "v0.2.0").expect("an update");
    assert!(why(releases::update(&board, "0.2.0")).contains("already in progress"));
    heard.next("restart_log").await;
    hold.notify_one();
    let (phases, said) = heard.restarted().await;
    assert_eq!(phases, ["verifying", "installing", "restarting", "failed"]);
    let next = became(&board).remove(0);
    let exe = board.dir.file("app/0.2.0/huntaway").to_string_lossy().into_owned();
    assert_eq!((said.as_str(), next.exe, next.env, fake.downloads()), (NOT_HERE, exe, vec![], 1));
    let log = restarts::current(&board).unwrap().log;
    assert!(log.contains("Downloading 0.2.0") && log.contains("Checking its sha256"), "{log}");
    assert_eq!((state(&board).trying, state(&board).staged), (None, some("0.2.0")));

    for (version, reason) in [("0.1.0", "isn't older"), ("0.0.1", "isn't older"), ("0.9.0", "isn't the latest"), ("nope", "isn't a version")] {
        assert!(why(releases::update(&board, version)).contains(reason), "{version}");
    }
    // Without room for a backup it doesn't go ahead.
    std::fs::remove_dir_all(board.dir.backups()).ok();
    std::fs::write(board.dir.backups(), "").unwrap();
    releases::update(&board, "0.2.0").unwrap();
    let (phases, said) = heard.restarted().await;
    assert_eq!(phases, ["failed"]);
    assert!(said.starts_with("couldn't back up the database before switching to 0.2.0, so it didn't go ahead: "), "{said}");
}

#[tokio::test]
async fn an_update_fetches_again_what_failed_before() {
    let (fake, board) = served(Packed::default()).await;
    *held(&fake.cut) = true;
    assert!(staged(&board).await.is_some());
    let mut heard = Heard::of(&board);
    releases::update(&board, "0.2.0").unwrap();
    let (phases, said) = heard.restarted().await;
    assert_eq!((phases, said.contains("cut off")), (vec!["downloading".into(), "failed".into()], true));
    *held(&fake.cut) = false;
    releases::update(&board, "0.2.0").unwrap();
    assert_eq!(heard.restarted().await.1, NOT_HERE);
    assert_eq!((fake.downloads(), state(&board).staged), (3, some("0.2.0")));
}

#[tokio::test]
async fn goes_to_its_boards_version() {
    let (_, board) = served(Packed::default()).await;
    let mut heard = Heard::of(&board);
    let answer = update(&board, &UpdateRequest { version: some("0.2.0"), ..UpdateRequest::default() }).await.unwrap();
    assert_eq!(answer.version, some("0.2.0"));
    assert_eq!(heard.restarted().await.1, NOT_HERE);

    let (fake, board) = host(|_| ()).await;
    fake.list(vec![fake.serve(&board.config.home, "v0.3.0", &Packed::default()), release_json("v0.2.0")]);
    assert_eq!(releases::update_to(&board, "0.1.0").await.unwrap().up_to_date, Some(true));
    for (version, reason) in [("0.0.9", "newer than the board's 0.0.9"), ("nope", "isn't a version"), ("0.2.0", "the latest release is 0.3.0")] {
        assert!(why(releases::update_to(&board, version).await).contains(reason), "{version}");
    }
    assert_eq!(restarts::current(&board), None);
    assert!(why(update(&board, &UpdateRequest::default()).await).contains("didn't say which version"));
}

/// A host that runs from `app/`, with other releases beside it.
async fn from_app(own: &str, others: &[&str], state: Value, change: impl FnOnce(&mut Config)) -> Board {
    let (_, board) = host(|c| {
        c.version = own.to_owned();
        c.exe = format!("{}/app/{own}/huntaway", c.data_dir);
        for v in others.iter().chain([&own]) {
            server_in(Path::new(&format!("{}/app/{v}", c.data_dir)), &format!("echo huntaway {v}"));
        }
        std::fs::write(format!("{}/app/state.json", c.data_dir), state.to_string()).unwrap();
        change(c);
    })
    .await;
    board
}

#[tokio::test]
async fn rolls_back_to_the_release_before() {
    let before = json!({"current": "0.2.0", "previous": "0.1.5"});
    let board = from_app("0.2.0", &["0.1.5"], before.clone(), |_| ()).await;
    assert_eq!(releases::status(&board).unwrap().rollback_to, some("0.1.5"));
    let mut heard = Heard::of(&board);
    releases::rollback(&board).unwrap();
    assert_eq!(heard.restarted().await, (vec!["restarting".into(), "failed".into()], NOT_HERE.into()));
    assert!(became(&board)[0].exe.ends_with("app/0.1.5/huntaway"));
    // It didn't start, so all is as it was.
    assert_eq!(serde_json::to_value(state(&board)).unwrap(), json!({"current": "0.2.0", "previous": "0.1.5", "staged": null, "trying": null, "bad": []}));

    let own = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    let bundled = from_app("0.2.0", &[], before.clone(), |c| c.bundled_server = Some(own.clone())).await;
    assert_eq!(releases::status(&bundled).unwrap().rollback_to, some("bundled"));
    let newer_app = from_app("0.5.0", &["0.2.0"], json!({"current": "0.5.0", "previous": "0.2.0"}), |c| {
        (c.desktop_version, c.bundled_server) = (some("0.4.0"), Some(own));
    })
    .await;
    assert_eq!(releases::status(&newer_app).unwrap().rollback_to, some("bundled"));
    let none = from_app("0.2.0", &[], before, |c| c.bundled_server = None).await;
    assert!(why(releases::rollback(&none)).contains("no earlier version"));
    assert!(why(releases::rollback(&host(|_| ()).await.1)).contains("isn't an installed release"));
}

#[tokio::test]
async fn settles_on_the_release_it_runs() {
    let state_ = json!({"current": "0.1.0", "previous": "0.1.5", "staged": "0.2.0", "trying": "0.2.0", "bad": ["0.0.9"], "shell": {"x": 1}});
    let board = from_app("0.2.0", &["0.1.0", "0.1.5", "0.3.0"], state_, |_| ()).await;
    std::fs::write(board.dir.file("app/notes.txt"), "the desktop app's").unwrap();
    releases::settle(&board).unwrap();
    let after = json!({"current": "0.2.0", "previous": "0.1.0", "staged": null, "trying": null, "bad": ["0.0.9"], "shell": {"x": 1}});
    assert_eq!(serde_json::to_value(state(&board)).unwrap(), after);
    assert_eq!(there(&board), ["0.1.0", "0.2.0", "notes.txt", "state.json"]);

    // One that isn't from there forgets the older ones, and leaves the rest alone.
    let (_, board) = host(|_| ()).await;
    server_in(&board.dir.file("app/0.0.5"), "true");
    Installed { current: some("0.0.5"), ..Installed::default() }.write(&board.dir.file("app")).unwrap();
    releases::settle(&board).unwrap();
    assert_eq!((state(&board).current, there(&board)), (None, vec!["0.0.5".into(), "state.json".into()]));
}

/// A checkout with an origin: both, and its first commit.
async fn checkout(board_home: &str) -> (String, String, String) {
    let (origin, src) = (format!("{board_home}/origin"), format!("{board_home}/src"));
    std::fs::create_dir_all(&origin).unwrap();
    run_git(&origin, &["init", "-q", "-b", "master"]).await;
    let first = commit(&origin, "first").await;
    run_git(board_home, &["clone", "-q", &origin, &src]).await;
    (origin, src, first)
}
async fn run_git(dir: &str, args: &[&str]) -> String {
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
    let out = proc("git").args(who).args(args.iter().copied()).cwd(dir).run().await.unwrap();
    assert!(out.ok(), "git {args:?}: {}", out.stderr);
    out.stdout.trim().to_owned()
}
async fn commit(dir: &str, message: &str) -> String {
    run_git(dir, &["commit", "-q", "--allow-empty", "-m", message]).await;
    run_git(dir, &["rev-parse", "HEAD"]).await
}
fn on_checkout(c: &mut Config, src: &str) {
    (c.release_repo, c.desktop_version) = (None, None);
    c.source_dir = Some(src.to_owned());
    // Nothing of a build is run.
    c.path = format!("{}/bin", c.home);
}

#[tokio::test]
async fn offers_what_a_deployment_runs_ahead_of_it() {
    async fn health(Given(says): Given<Arc<Mutex<Value>>>) -> String {
        json!({"commit": *held(&says)}).to_string()
    }
    let tmp = crate::testing::board().await;
    let (origin, src, first) = checkout(&tmp.config.home).await;
    let says = Arc::new(Mutex::new(json!(first)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = axum::Router::new().fallback(health).with_state(says.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    let (_, board) = host(|c| {
        on_checkout(c, &src);
        c.update_from = Some(url.clone());
    })
    .await;
    let asked = async |commit: Value| {
        *held(&says) = commit;
        check_deployed(&board).await;
        let s = status(&board).await.unwrap();
        (s.deployed.unwrap(), s.deployed_commits.unwrap())
    };
    assert_eq!(asked(json!(first)).await.1, Vec::<String>::new());
    commit(&origin, "second").await;
    let ahead = commit(&origin, "third").await;
    let (deployed, commits) = asked(json!(ahead)).await;
    assert_eq!((deployed.commit.as_ref(), deployed.error), (Some(&ahead), None));
    assert_eq!(commits.iter().map(|c| c.split_once(' ').unwrap().1).collect::<Vec<_>>(), ["third", "second"]);
    for (commit, reason) in [(json!(null), "doesn't say which commit"), (json!("0".repeat(40)), "isn't on this checkout's origin")] {
        let (deployed, commits) = asked(commit).await;
        assert!(deployed.error.unwrap().contains(reason));
        assert_eq!((deployed.commit.as_ref(), commits.len()), (Some(&ahead), 2));
    }
}

#[tokio::test]
async fn a_host_goes_to_its_boards_commit() {
    let tmp = crate::testing::board().await;
    let (origin, src, first) = checkout(&tmp.config.home).await;
    let (_, board) = host(|c| on_checkout(c, &src)).await;
    let to = |commit: &str| UpdateRequest { commit: Some(commit.to_owned()), ..UpdateRequest::default() };
    assert_eq!(update(&board, &to(&first)).await.unwrap().up_to_date, Some(true));
    let elsewhere = run_git(&origin, &["commit-tree", "-m", "elsewhere", &format!("{first}^{{tree}}")]).await;
    assert!(why(update(&board, &to(&elsewhere)).await).contains("isn't on origin/master"));
    let on_main = UpdateRequest { branch: some("main"), bundle: some(""), ..to(&elsewhere) };
    assert!(why(update(&board, &on_main).await).contains("on master, the hub's on main"));
    assert!(why(update(&board, &UpdateRequest::default()).await).contains("runs a release rather than a checkout"));

    let ahead = commit(&origin, "ahead").await;
    let mut heard = Heard::of(&board);
    assert_eq!(update(&board, &to(&ahead)).await.unwrap().commit.as_ref(), Some(&ahead));
    assert_eq!(run_git(&src, &["rev-parse", "HEAD"]).await, ahead);
    let (phases, said) = heard.restarted().await;
    assert_eq!(phases, ["building_ui", "failed"]);
    assert!(said.contains("failed to run npx"), "{said}");

    // With its tools it builds, and starts what it built.
    std::fs::create_dir_all(&board.config.path).unwrap();
    for tool in ["pnpm", "cargo"] {
        script(&format!("{}/{tool}", board.config.path), &format!("#!/bin/sh\necho \"{tool} did $1\"\necho oh >&2\n"));
    }
    restart(&board, true).unwrap();
    assert_eq!(heard.restarted().await.0, ["building_ui", "building_server", "restarting", "failed"]);
    assert_eq!(became(&board)[0].exe, format!("{src}/target/release/huntaway"));
    let log = restarts::current(&board).unwrap().log;
    assert!(log.contains("$ cargo build --release") && log.contains("cargo did build\n") && log.contains("oh\n"), "{log}");
}

#[tokio::test]
async fn a_board_sends_a_host_only_what_it_lacks() {
    let tmp = crate::testing::board().await;
    let home = &tmp.config.home;
    let (_, src, _) = checkout(home).await;
    let mut noise = vec![0u8; 1 << 20];
    rand::RngCore::fill_bytes(&mut rand::rng(), &mut noise);
    std::fs::write(format!("{src}/big.bin"), noise).unwrap();
    run_git(&src, &["add", "big.bin"]).await;
    let theirs = commit(&src, "big").await;
    run_git(home, &["clone", "-q", &src, "host"]).await;
    let head = commit(&src, "second").await;
    let (_, board) = host(|c| on_checkout(c, &src)).await;
    let thin = request_for(&board, Some(&theirs)).await.unwrap();
    assert_eq!((thin.branch.as_deref(), thin.commit.as_ref()), (Some("master"), Some(&head)));
    assert!(thin.bundle.as_ref().unwrap().len() < 64 << 10);
    for since in [None, Some(head.as_str()), Some("0123456789abcdef0123456789abcdef01234567"), Some("not a commit")] {
        assert!(request_for(&board, since).await.unwrap().bundle.unwrap().len() > 1 << 20, "{since:?}");
    }
    // The host takes it, on its own checkout.
    let (_, other) = host(|c| on_checkout(c, &format!("{home}/host"))).await;
    assert_eq!(update(&other, &thin).await.unwrap().commit.as_ref(), Some(&head));
    assert_eq!(run_git(&format!("{home}/host"), &["rev-parse", "HEAD"]).await, head);

    let (_, release) = host(|_| ()).await;
    assert_eq!(request_for(&release, None).await.unwrap(), UpdateRequest { version: some("0.1.0"), ..UpdateRequest::default() });
    let (_, bare) = host(|c| c.release_repo = None).await;
    assert!(why(request_for(&bare, None).await).contains("HUNTAWAY_COMMIT"));
    assert!(why(update(&bare, &UpdateRequest { commit: some("abc"), ..UpdateRequest::default() }).await).contains("isn't running from a source checkout"));
}

#[test]
fn reads_and_writes_units() {
    let user = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/huntaway-7878.service\n";
    assert_eq!(service_of(user), Some(("huntaway-7878.service".into(), true)));
    assert_eq!(service_of("0::/system.slice/huntaway.service\n"), Some(("huntaway.service".into(), false)));
    let old = "12:pids:/x\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/huntaway-7900.service\n";
    assert_eq!(service_of(old), Some(("huntaway-7900.service".into(), true)));
    for none in ["0::/user.slice/user-1000.slice/session-254.scope\n", "0::/user.slice/user@1000.service/app.slice/app-foot-1.scope\n", ""] {
        assert_eq!(service_of(none), None, "{none}");
    }
    let env = ["HUNTAWAY_RELEASE_UPDATES", "HUNTAWAY_DATA_DIR", "HUNTAWAY_RESTART_FILE", "HUNTAWAY_BUNDLED_SERVER", "HUNTAWAY_DESKTOP_SHELL", "PATH"];
    let kept = kept_env(&env.map(|k| (k.to_owned(), "x".to_owned())));
    assert_eq!(kept.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["HUNTAWAY_DATA_DIR", "HUNTAWAY_RELEASE_UPDATES"]);

    let words = |w: &[&str]| w.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let spec = Spec {
        exe: "/home/a b/it's/huntaway".into(),
        args: words(&["serve", "--name", "my \"box\" 100%", "--data-dir", "/d/$HOME"]),
        env: vec![("HUNTAWAY_TOKEN".into(), "a\"b%c$d\\e".into())],
        shell: "/bin/bash".into(),
        port: 7878,
        cwd: "/home/me/100% a".into(),
    };
    let unit = spec.unit().unwrap();
    for line in [
        "KillMode=process",
        "WantedBy=default.target",
        "WorkingDirectory=-/home/me/100%% a",
        r#"Environment="HUNTAWAY_TOKEN=a\"b%%c$d\\e""#,
        r#"ExecStart="/bin/bash" -lc "exec '/home/a b/it'\\''s/huntaway' 'serve' '--name' 'my \"box\" 100%%' '--data-dir' '/d/$$HOME'""#,
    ] {
        assert!(unit.lines().any(|l| l == line), "{line}\n{unit}");
    }
    assert!(Spec { args: words(&["a\nb"]), ..spec }.unit().unwrap_err().contains("can't go in a unit file"));
    let of = |args: &[&str], bundled: Option<&str>| {
        let config = Config { args: words(args), exe: "/x".into(), bundled_server: bundled.map(str::to_owned), ..Config::default() };
        let spec = Spec::of(&config, 7900);
        (spec.exe, spec.args.join(" "))
    };
    assert_eq!(of(&["--host", "::1", "--port", "0"], None), ("/x".into(), "serve --host ::1 --port 7900".into()));
    assert_eq!(of(&["--port=1"], Some("/opt/huntaway")), ("/opt/huntaway".into(), "serve --port 7900".into()));
}

/// A host on a computer with systemd, whose tools note what they are given.
async fn with_systemd(answer: &str, change: impl FnOnce(&mut Config)) -> Board {
    let answer = answer.to_owned();
    let (_, board) = host(|c| {
        (c.desktop_version, c.bundled_server, c.port, c.user) = (None, None, 7878, "me".into());
        c.path = format!("{}/bin", c.home);
        c.config_home = format!("{}/config", c.home);
        std::fs::create_dir_all(&c.path).unwrap();
        std::fs::create_dir_all(format!("{}/run/systemd/system", c.system_root)).unwrap();
        for tool in ["systemctl", "loginctl"] {
            script(&format!("{}/{tool}", c.path), &format!("#!/bin/sh\necho \"{tool} $*\" >> {}/calls\n{answer}\n", c.home));
        }
        change(c);
    })
    .await;
    board
}

#[tokio::test]
async fn installs_itself_as_a_service() {
    let board = with_systemd("", |_| ()).await;
    let said = Mutex::new(vec![]);
    let say = |line: &str| held(&said).push(line.to_owned());
    let spec = || Spec::of(&board.config, 7878);
    let status = install(&board.config, &spec(), &say).await.unwrap();
    assert_eq!((status.installed, status.enabled, status.running, status.other), (true, false, false, None));
    let calls = || std::fs::read_to_string(format!("{}/calls", board.config.home)).unwrap();
    assert_eq!(calls(), "loginctl enable-linger\nsystemctl --user daemon-reload\nsystemctl --user enable huntaway-7878.service\n");
    assert!(std::fs::read_to_string(&status.path).unwrap().contains("exec '/usr/lib/huntaway/huntaway' 'serve' '--port' '7878'"));
    assert!(held(&said)[0].starts_with("wrote ") && held(&said)[1].contains("starts at boot"));

    let mut heard = Heard::of(&board);
    service::install_and_switch(&board).unwrap();
    while restarts::current(&board).unwrap().phase != RestartPhase::Restarting {
        heard.next("restart").await;
    }
    while became(&board).is_empty() {
        tokio::task::yield_now().await;
    }
    assert_eq!(became(&board)[0].args, ["start", "huntaway-7878.service"]);

    let own = "0::/user.slice/user@1000.service/app.slice/huntaway-7878.service\n";
    std::fs::create_dir_all(format!("{}/proc/self", board.config.system_root)).unwrap();
    let in_cgroup = |text: &str| {
        std::fs::write(format!("{}/proc/self/cgroup", board.config.system_root), text).unwrap();
        service::status(&board.config, 7878).map(|s| (s.running, s.other))
    };
    assert_eq!(in_cgroup(own), Some((true, None)));
    assert_eq!(in_cgroup("0::/system.slice/other.service\n"), Some((false, some("other.service (system)"))));

    let denied = with_systemd("case \"$*\" in *enable-linger*) echo Access denied >&2; exit 1 ;; *enable*) echo it failed; exit 1 ;; esac", |_| ()).await;
    let why = install(&denied.config, &Spec::of(&denied.config, 7878), &say).await.unwrap_err();
    assert_eq!(why, "systemctl --user enable huntaway-7878.service failed: it failed");
    assert!(held(&said).iter().any(|l| l.contains("Access denied") && l.contains("sudo loginctl enable-linger me")));
    for change in [|c: &mut Config| c.desktop_version = some("0.5.0"), |c: &mut Config| c.port = 0, |c: &mut Config| c.system_root = "/nowhere".into()] {
        let none = with_systemd("", change).await;
        assert!(service::status(&none.config, none.config.port).is_none());
    }
}
