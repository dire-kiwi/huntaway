//! Updating from GitHub releases: looked for every few hours, fetched into the data folder's `app/` and tried there
//! before it is offered, started in this server's place, and gone back from.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::watch;

use super::github::{self, Asset, Offer, Release};
use super::installed::{self, Installed};
use super::restarts;
use super::semver::{Version, older};
use crate::app::{App, Inner};
use crate::contract::types::{ReleaseDownload, ReleaseDownloadPhase as Phase, ReleaseStatus, ReleaseStatusLatest, RestartPhase, UpdateResult};
use crate::error::{Error, Res, invalid, unavailable};
use crate::platform::archive::{self, Fetch};
use crate::platform::config::Config;
use crate::platform::lock::held;
use crate::platform::proc::proc;
use crate::platform::time;
use crate::{info, warn};

const FIRST: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const OFF: &str = "this server doesn't update from releases (start it with --release-updates OWNER/REPO)";

#[derive(Clone, Default)]
struct Checked {
    etag: Option<String>,
    releases: Option<Vec<Release>>,
    latest: Option<Offer>,
    /// The desktop app's own version in the latest one.
    shell: Option<String>,
    at: Option<String>,
    error: Option<String>,
    rate_limit_reset: Option<String>,
}

/// The last download there was. One that ended well is `staged`, and no longer told of.
#[derive(Clone)]
struct Download {
    now: ReleaseDownload,
    staged: bool,
}
impl Download {
    fn is_active(&self) -> bool {
        !self.staged && self.now.phase != Phase::Failed
    }
}

pub struct State {
    last: Mutex<Checked>,
    checking: tokio::sync::Mutex<()>,
    staging: Arc<tokio::sync::Mutex<()>>,
    /// Held while `app/state.json` changes.
    changing: Mutex<()>,
    download: watch::Sender<Option<Download>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            last: Mutex::default(),
            checking: tokio::sync::Mutex::default(),
            staging: Arc::default(),
            changing: Mutex::default(),
            download: watch::Sender::new(None),
        }
    }
}

struct Failed {
    why: String,
    reset: Option<String>,
}
impl From<String> for Failed {
    fn from(why: String) -> Self {
        Self { why, reset: None }
    }
}

enum Started {
    Now,
    Already,
    Busy,
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\\\""))
}
fn folder(app: &Inner) -> PathBuf {
    app.dir.file("app")
}
fn running(app: &Inner) -> Version {
    Version::read(&app.config.version).unwrap_or_default()
}
/// The release of `app/` that this server is.
fn own(app: &Inner) -> Option<String> {
    installed::running(&folder(app), &app.config.exe)
}
fn prereleases(app: &Inner) -> bool {
    app.read(|c| crate::settings::host::get(c)).is_ok_and(|s| s.release_prereleases)
}
/// Changes `app/state.json`: as it was, and as it is.
fn change(app: &Inner, f: impl FnOnce(Installed) -> Installed) -> Result<(Installed, Installed), String> {
    let _one = held(&app.update.releases.changing);
    let dir = folder(app);
    let old = Installed::read(&dir);
    let next = f(old.clone());
    if next != old {
        next.write(&dir)?;
    }
    Ok((old, next))
}
fn remove(dir: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!("release", "removing {}: {e}", dir.display());
    }
}
/// The version that is ready to start.
fn staged(app: &Inner, s: &Installed) -> Option<String> {
    let version = s.staged.as_ref().filter(|v| !s.is_bad(v))?;
    installed::dir_of(&folder(app), version).filter(|d| installed::is_whole(d)).map(|_| version.clone())
}
fn is_staged(app: &Inner, version: &str) -> bool {
    staged(app, &Installed::read(&folder(app))).as_deref() == Some(version)
}

async fn ask(app: &Inner, url: &str, headers: &[(&'static str, &str)]) -> Result<reqwest::Response, Failed> {
    let mut request = app.http.get(url).header("user-agent", format!("huntaway/{}", app.config.version)).timeout(Duration::from_secs(30));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let answer = request.send().await;
    answer.map_err(|e| format!("asking {url}: {}", crate::error::request(&e)).into())
}
async fn refused(answer: reqwest::Response) -> Failed {
    let status = answer.status();
    if let Some(reset) = github::rate_limit(status.as_u16(), answer.headers()) {
        let until = reset.as_ref().map(|r| format!(" until {r}")).unwrap_or_default();
        return Failed { why: format!("GitHub's rate limit for release checks is used up{until}"), reset };
    }
    let said = answer.json::<serde_json::Value>().await.ok().and_then(|v| Some(format!(": {}", v["message"].as_str()?)));
    format!("GitHub answered {status}{}", said.unwrap_or_default()).into()
}

async fn look(app: &Inner, repo: &str, from: Checked) -> Result<Checked, Failed> {
    let mut headers = vec![("accept", "application/vnd.github+json"), ("x-github-api-version", "2022-11-28")];
    if let (Some(etag), Some(_)) = (&from.etag, &from.releases) {
        headers.push(("if-none-match", etag));
    }
    let answer = ask(app, &format!("{}/repos/{repo}/releases?per_page=20", app.config.release_api), &headers).await?;
    let reading = |e: reqwest::Error| format!("reading the releases: {}", crate::error::request(&e));
    let (etag, releases) = match answer.status().as_u16() {
        304 => (from.etag.clone(), from.releases.ok_or_else(|| "GitHub said the releases hadn't changed, but there's no earlier list".to_owned())?),
        200..300 => {
            let etag = answer.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
            (etag, answer.json::<Vec<Release>>().await.map_err(reading)?)
        }
        _ => return Err(refused(answer).await),
    };
    let latest = github::pick(&releases, &app.config.platform, prereleases(app), &Installed::read(&folder(app)).bad);
    let shell = match &latest {
        None => None,
        Some(latest) => {
            let name = format!("huntaway-{}-release.json", latest.release.version());
            let known = from.latest.filter(|l| l.release.tag_name == latest.release.tag_name && l.version == latest.version).and(from.shell);
            match latest.release.asset(&name) {
                None => None,
                Some(_) if known.is_some() => known,
                Some(asset) => Some(manifest(app, asset).await.map_err(|e| Failed { why: format!("reading {name}: {}", e.why), ..e })?),
            }
        }
    };
    Ok(Checked { etag, releases: Some(releases), latest, shell, ..Checked::default() })
}
async fn manifest(app: &Inner, asset: &Asset) -> Result<String, Failed> {
    #[derive(Deserialize)]
    struct Manifest {
        shell: String,
    }
    let answer = ask(app, &asset.browser_download_url, &[]).await?;
    if !answer.status().is_success() {
        return Err(refused(answer).await);
    }
    Ok(answer.json::<Manifest>().await.map_err(|e| crate::error::request(&e))?.shell)
}

/// What the last check offers, if it went well.
fn offers(app: &Inner) -> Option<Vec<Version>> {
    let last = held(&app.update.releases.last).clone();
    let releases = last.releases.filter(|_| last.at.is_some() && last.error.is_none())?;
    let bad = Installed::read(&folder(app)).bad;
    Some(github::offered(&releases, &app.config.platform, prereleases(app), &bad).into_iter().map(|o| o.version).collect())
}

/// Lets go of a staged version that isn't offered any more.
fn unstage(app: &Inner) {
    let Some(still) = offers(app) else { return };
    let gone = |v: &String| !Version::read(v).is_some_and(|v| still.contains(&v));
    let (old, next) = match change(app, |s| Installed { staged: s.staged.clone().filter(|v| !gone(v)), ..s }) {
        Ok(both) => both,
        Err(why) => return warn!("release", "unstaging a release: {why}"),
    };
    let Some(version) = old.staged.filter(|_| next.staged.is_none()) else { return };
    info!("release", "unstaging release {version}, which the last check didn't offer");
    if let Some(dir) = installed::dir_of(&folder(app), &version).filter(|_| !next.uses(&version)) {
        remove(&dir);
    }
}

fn tell(app: &Inner, f: impl FnOnce(&mut Option<Download>)) {
    app.update.releases.download.send_modify(f);
    let now = app.update.releases.download.borrow().clone().filter(|d| !d.staged).map(|d| d.now);
    app.events.publish(json!({"type": "release_download", "download": now}));
}
fn tell_phase(app: &Inner, phase: Phase) {
    tell(app, |d| {
        if let Some(d) = d {
            d.now.phase = phase;
        }
    });
}

#[expect(clippy::cast_precision_loss, reason = "no release is that big")]
async fn stage_into(app: &Inner, partial: &Path, version: &str, asset: &Asset) -> Result<(), String> {
    let dir = folder(app);
    let dest = installed::dir_of(&dir, version).ok_or_else(|| format!("{} isn't a version", quoted(version)))?;
    if own(app).as_deref() == Some(version) {
        return Err(format!("{version} is the version running"));
    }
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().ends_with(".partial") {
            remove(&entry.path());
        }
    }
    std::fs::create_dir_all(partial).map_err(|e| format!("making {}: {e}", partial.display()))?;
    let (tarball, name, url) = (partial.join("download.tar.gz"), &asset.name, &asset.browser_download_url);
    let agent = HeaderValue::from_str(&format!("huntaway/{}", app.config.version)).map_err(|e| e.to_string())?;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a size that GitHub gives")]
    let size = asset.size.filter(|s| *s > 0.0).map(|s| s as u64);
    let fetch = Fetch {
        url,
        to: &tarball,
        headers: HeaderMap::from_iter([(HeaderName::from_static("user-agent"), agent)]),
        stall: Duration::from_secs(60),
        most: None,
        size,
    };
    let mut told = Instant::now();
    let mut on = |bytes: u64, total: Option<u64>| {
        let set = |d: &mut Option<Download>| {
            if let Some(d) = d {
                (d.now.bytes, d.now.total) = (bytes as f64, total.map(|t| t as f64));
            }
        };
        if bytes == 0 || told.elapsed() > Duration::from_millis(500) {
            told = Instant::now();
            tell(app, set);
        } else {
            app.update.releases.download.send_modify(set);
        }
    };
    let (_, sum) = archive::fetch(&app.http, fetch, &mut on).await.map_err(|why| format!("downloading {name}: {why}"))?;
    tell_phase(app, Phase::Verifying);
    let listed = asset.sha256().unwrap_or_default();
    if !sum.eq_ignore_ascii_case(listed) {
        return Err(format!("{name} has sha256 {sum}, not the {listed} GitHub lists for it"));
    }
    let (names, lines) = archive::tar_list(&tarball).await?;
    if let Some(why) = github::why_not(&names, &lines) {
        return Err(format!("{name} can't be unpacked: {why}"));
    }
    tell_phase(app, Phase::Installing);
    archive::untar(&tarball, partial, 1).await?;
    let _ = std::fs::remove_file(&tarball);
    if !installed::is_whole(partial) {
        return Err(format!("{name} doesn't have huntaway, ia-shim and ui/index.html"));
    }
    let bin = partial.join("huntaway").to_string_lossy().into_owned();
    let tried = proc(&bin).arg("--version").stdin("").limit(Duration::from_secs(30)).run().await.map_err(|e| format!("running {bin} --version: {e}"))?;
    if !tried.ok() {
        return Err(format!("huntaway --version failed with exit status: {}: {}", tried.code, tried.stderr.trim()));
    }
    if !github::prints(&tried.stdout, version) {
        return Err(format!("huntaway --version printed {}, not {version}", quoted(tried.stdout.trim())));
    }
    remove(&dest);
    std::fs::rename(partial, &dest).map_err(|e| format!("staging {}: {e}", dest.display()))?;
    let (old, next) = change(app, |s| Installed { staged: Some(version.to_owned()), ..s })?;
    if let Some(before) = old.staged.filter(|v| v != version && !next.uses(v))
        && let Some(dir) = installed::dir_of(&dir, &before)
    {
        info!("release", "removing {}, which {version} replaces", dir.display());
        remove(&dir);
    }
    info!("release", "release {version} is staged");
    Ok(())
}

fn start_download(app: &App, version: &str, asset: &Asset) -> Started {
    let Ok(one) = app.update.releases.staging.clone().try_lock_owned() else { return Started::Busy };
    if is_staged(app, version) {
        return Started::Already;
    }
    let total = asset.size.filter(|s| *s > 0.0);
    let now = ReleaseDownload { version: version.to_owned(), phase: Phase::Downloading, bytes: 0.0, total, error: None };
    tell(app, |d| *d = Some(Download { now, staged: false }));
    let (app, version, asset) = (app.clone(), version.to_owned(), asset.clone());
    let work: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
        let partial = folder(&app).join(format!("{version}.partial"));
        match stage_into(&app, &partial, &version, &asset).await {
            Ok(()) => tell(&app, |d| {
                if let Some(d) = d {
                    d.staged = true;
                }
            }),
            Err(why) => {
                warn!("release", "staging release {version}: {why}");
                remove(&partial);
                tell(&app, |d| {
                    if let Some(d) = d {
                        (d.now.phase, d.now.error) = (Phase::Failed, Some(why));
                    }
                });
            }
        }
        drop(one);
        unstage(&app);
        let latest = held(&app.update.releases.last).latest.as_ref().map(|l| l.version.to_string());
        if latest.is_some_and(|latest| latest != version) {
            stage_latest(&app);
        }
    });
    tokio::spawn(work);
    Started::Now
}
fn stage_latest(app: &App) {
    let latest = held(&app.update.releases.last).latest.clone();
    if let Some(latest) = latest.filter(|l| l.version > running(app)) {
        let version = latest.version.to_string();
        if matches!(start_download(app, &version, &latest.asset), Started::Now) {
            info!("release", "downloading release {version}");
        }
    }
}

pub async fn check(app: &App) -> Res<()> {
    let Some(repo) = &app.config.release_repo else { return Err(unavailable("release updates", OFF)) };
    let _one = app.update.releases.checking.lock().await;
    let at = Some(time::now());
    let before = held(&app.update.releases.last).clone();
    let next = match look(app, repo, before.clone()).await {
        Ok(next) => Checked { at, ..next },
        Err(e) => {
            warn!("release", "checking {repo} for releases: {}", e.why);
            Checked { at, error: Some(e.why), rate_limit_reset: e.reset, ..before }
        }
    };
    *held(&app.update.releases.last) = next;
    unstage(app);
    app.events.publish(json!({"type": "release_checked"}));
    stage_latest(app);
    Ok(())
}

/// The new version backs the database up before it changes it, so there must be room for that.
fn make_room(app: &Inner, to: Option<&str>) -> Result<(), String> {
    let dir = app.dir.backups();
    let room = || {
        crate::platform::data_dir::private_dir(&dir).map_err(|e| e.to_string())?;
        let size = std::fs::metadata(app.dir.database()).map_or(0, |m| m.len());
        match crate::analytics::disk::free(&dir) {
            Some(free) if free < size => Err(format!("not enough room in {} for a copy of the database ({size} bytes)", dir.display())),
            _ => Ok(()),
        }
    };
    let to = to.unwrap_or("unknown");
    match room() {
        Err(why) if app.config.skip_db_backup => {
            warn!("release", "couldn't make room for a backup before switching to {to}, going on (--skip-db-backup): {why}");
            Ok(())
        }
        Err(why) => Err(format!(
            "couldn't back up the database before switching to {to}, so it didn't go ahead: {why}; start with --skip-db-backup to go on without one"
        )),
        Ok(()) => Ok(()),
    }
}

async fn restart_onto(app: &App, version: &str) -> Result<(), String> {
    let dir = installed::dir_of(&folder(app), version).ok_or("not a version")?;
    make_room(app, Some(version))?;
    let (old, _) = change(app, |s| Installed { trying: Some(version.to_owned()), ..s })?;
    let is_first = app.config.bundled_server.is_none() && own(app).is_none();
    let env = is_first.then(|| ("HUNTAWAY_BUNDLED_SERVER".to_owned(), app.config.exe.clone())).into_iter().collect();
    let why = restarts::restart_into(app, &dir.join("huntaway").to_string_lossy(), env).await;
    change(app, |s| if s.trying.as_deref() == Some(version) { Installed { trying: old.trying, ..s } } else { s })?;
    Err(why)
}

/// Until this version is staged, with what its download does in the restart's log.
async fn wait_for(app: &App, version: &str, asset: Option<&Asset>) -> Result<(), String> {
    let mb = |bytes: f64| format!("{:.1} MB", bytes / 1e6);
    let mut downloads = app.update.releases.download.subscribe();
    let (mut started, mut logged) = (false, None);
    loop {
        let now = downloads.borrow_and_update().clone();
        if is_staged(app, version) {
            return Ok(());
        }
        let ours = now.as_ref().filter(|d| d.now.version == version);
        if let Some(ours) = ours.filter(|d| d.is_active()) {
            let (d, total) = (&ours.now, ours.now.total.filter(|t| *t > 0.0));
            #[expect(clippy::cast_possible_truncation, reason = "from 0 to 10")]
            let tenth = total.map_or(0, |t| (d.bytes * 10.0 / t) as i64);
            if logged.is_none_or(|(phase, _)| phase != d.phase) {
                let (phase, line) = match d.phase {
                    Phase::Verifying => (RestartPhase::Verifying, "Checking its sha256 and what it holds".into()),
                    Phase::Installing => {
                        (RestartPhase::Installing, format!("Unpacking it into {}/{version}, and checking that it runs", folder(app).display()))
                    }
                    _ => (RestartPhase::Downloading, format!("Downloading {version}{}", total.map(|t| format!(" ({})", mb(t))).unwrap_or_default())),
                };
                restarts::phase(app, phase, None);
                restarts::log(app, &line);
            } else if let Some(total) = total.filter(|_| logged.is_some_and(|(_, before)| before != tenth)) {
                restarts::log(app, &format!("{tenth}0% ({} of {})", mb(d.bytes), mb(total)));
            }
            logged = Some((d.phase, tenth));
            downloads.changed().await.map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(ours) = ours.filter(|_| started) {
            return Err(ours.now.error.clone().unwrap_or_else(|| format!("{version} wasn't staged")));
        }
        let own = Version::read(version).ok_or_else(|| format!("{} isn't a version", quoted(version)))?;
        if offers(app).is_some_and(|offers| !offers.contains(&own)) {
            return Err(format!("{version} isn't offered any more (prereleases were turned off, or the release was taken down)"));
        }
        let asset = asset.ok_or_else(|| format!("{version} isn't staged any more; check for releases again"))?;
        match start_download(app, version, asset) {
            Started::Now => started = true,
            Started::Already => return Ok(()),
            Started::Busy => {
                let other = app.update.releases.download.borrow().clone().filter(Download::is_active).map(|d| d.now.version);
                if other.as_deref() != Some(version) {
                    if let Some(other) = other {
                        restarts::log(app, &format!("Waiting for the download of {other} to finish"));
                    }
                    drop(app.update.releases.staging.lock().await);
                }
            }
        }
    }
}

pub fn update(app: &App, version: &str) -> Res<()> {
    let bad = |why: String| Err(invalid("version", why));
    if app.config.release_repo.is_none() {
        return Err(unavailable("release updates", OFF));
    }
    let Some(target) = Version::loose(version) else { return bad(format!("{} isn't a version", quoted(version))) };
    let version = target.to_string();
    if target <= running(app) {
        return bad(format!("this server runs {}, which isn't older than {version}", app.config.version));
    }
    if Installed::read(&folder(app)).is_bad(&version) {
        return bad(format!("{version} was rolled back from or didn't start, so it isn't offered again"));
    }
    let asset = held(&app.update.releases.last).latest.as_ref().filter(|l| l.version == target).map(|l| l.asset.clone());
    if asset.is_none() && !is_staged(app, &version) {
        return bad(format!("{version} isn't the latest release; check for releases again"));
    }
    let own = app.clone();
    restarts::begin(app, async move {
        wait_for(&own, &version, asset.as_ref()).await?;
        restart_onto(&own, &version).await
    })
}

/// To the version of the board that asks for it.
pub async fn update_to(app: &App, version: &str) -> Res<UpdateResult> {
    let bad = |why: String| -> Res<UpdateResult> { Err(invalid("version", why)) };
    let Some(target) = Version::loose(version) else { return bad(format!("the board's version {} isn't a version", quoted(version))) };
    let (own, version) = (running(app), target.to_string());
    if target == own {
        return Ok(UpdateResult { ok: true, up_to_date: Some(true), ..UpdateResult::default() });
    }
    if target < own {
        return bad(format!("this host runs {}, which is newer than the board's {version}", app.config.version));
    }
    let latest = || held(&app.update.releases.last).latest.as_ref().map(|l| l.version.clone());
    if latest().as_ref() != Some(&target) && !is_staged(app, &version) {
        check(app).await?;
        if let Some(newer) = latest().filter(|l| *l > target && !is_staged(app, &version)) {
            return bad(format!("the latest release is {newer}, newer than the board's {version}: update the board first, or this host from its own board"));
        }
    }
    update(app, &version)?;
    Ok(UpdateResult { ok: true, version: Some(version), ..UpdateResult::default() })
}

/// What a rollback starts: an earlier release, or the server this host was installed as (which has no version here).
fn earlier(app: &Inner) -> Option<(String, Option<String>)> {
    let current = own(app)?;
    app.config.release_repo.as_ref()?;
    let s = Installed::read(&folder(app));
    let desktop = app.config.desktop_version.as_deref().and_then(Version::loose);
    let ok = |v: &&String| **v != current && !s.is_bad(v) && !desktop.as_ref().is_some_and(|d| older(Some(v), d));
    let previous = s.previous.as_ref().filter(ok).and_then(|v| Some((installed::dir_of(&folder(app), v)?, v)));
    if let Some((dir, version)) = previous.filter(|(dir, _)| installed::is_whole(dir)) {
        return Some((dir.join("huntaway").to_string_lossy().into_owned(), Some(version.clone())));
    }
    app.config.bundled_server.clone().filter(|exe| Path::new(exe).is_file()).map(|exe| (exe, None))
}

pub fn rollback(app: &App) -> Res<()> {
    let none = "there's no earlier version to roll back to";
    let no = |why: &str| -> Error { unavailable("rollback", why) };
    if app.config.release_repo.is_none() {
        return Err(unavailable("release updates", OFF));
    }
    let current = own(app).ok_or_else(|| no("this server isn't an installed release, so there's nothing to roll back"))?;
    earlier(app).ok_or_else(|| no(none))?;
    let app_ = app.clone();
    restarts::begin(app, async move {
        let app = &app_;
        let (exe, version) = earlier(app).ok_or(none)?;
        let to = version.as_deref();
        restarts::log(app, &format!("Rolling back from {current} to {}", to.unwrap_or("the server this host was installed as")));
        make_room(app, to.or_else(|| app.config.desktop_version.as_deref().map(|v| v.trim().trim_start_matches('v'))))?;
        let (old, _) = change(app, |s| s.rolled_back(&current, to))?;
        let why = restarts::restart_into(app, &exe, vec![]).await;
        change(app, |s| s.not_rolled_back(&old, &current, to))?;
        Err(why)
    })
}

/// Once this server is up: what it runs is the current one, and what isn't used any more goes.
pub fn settle(app: &Inner) -> Result<(), String> {
    let Some(version) = own(app) else {
        if app.config.release_repo.is_some() && folder(app).exists() {
            let (old, next) = change(app, |s| s.superseded(&running(app)))?;
            if old != next {
                info!("release", "this server ({}) is newer than the releases installed in app/ before it; forgetting them", app.config.version);
            }
        }
        return Ok(());
    };
    let (_, next) = change(app, |s| s.settled(&version))?;
    info!("release", "running release {version} (previous {})", next.previous.as_deref().unwrap_or("none"));
    let entries = std::fs::read_dir(folder(app)).into_iter().flatten().flatten();
    for name in next.to_prune(entries.map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).collect()) {
        let path = folder(app).join(name);
        info!("release", "removing {}", path.display());
        if path.is_dir() { remove(&path) } else { drop(std::fs::remove_file(&path)) }
    }
    Ok(())
}

pub fn status(app: &Inner) -> Option<ReleaseStatus> {
    let repo = app.config.release_repo.clone()?;
    let s = Installed::read(&folder(app));
    let last = held(&app.update.releases.last).clone();
    let shell = github::shell_status(&app.config, last.latest.as_ref().map(|l| (l, last.shell.as_deref())));
    let newer = |l: &Offer| l.version > running(app);
    let latest = |l: Offer| ReleaseStatusLatest {
        newer: newer(&l),
        version: l.version.to_string(),
        prerelease: l.release.prerelease == Some(true),
        published_at: l.release.published_at,
        notes: l.release.body,
        url: l.release.html_url.unwrap_or_default(),
        asset: l.asset.wire(),
    };
    Some(ReleaseStatus {
        repo,
        running: app.config.version.clone(),
        exe: Some(app.config.exe.clone()),
        latest: last.latest.map(latest),
        prereleases: prereleases(app),
        checked_at: last.at,
        error: last.error,
        rate_limit_reset: last.rate_limit_reset,
        shell,
        bundled_server: app.config.bundled_server.clone(),
        staged: staged(app, &s),
        download: app.update.releases.download.borrow().clone().filter(|d| !d.staged).map(|d| d.now),
        previous: s.previous,
        bad: s.bad,
        rollback_to: earlier(app).map(|(_, version)| version.unwrap_or_else(|| "bundled".into())),
    })
}

/// Looks for releases by itself, and again once prereleases are turned on or off.
pub async fn watching(app: App) -> Res<()> {
    let Some(repo) = &app.config.release_repo else { return Ok(()) };
    info!("release", "checking {repo}'s GitHub releases for updates");
    let mut with = prereleases(&app);
    let mut next = tokio::time::Instant::now() + FIRST;
    loop {
        let mut live = app.events.watch(None).live;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next) => break,
                event = live.recv() => {
                    let Some(event) = event else { break };
                    let now = event["settings"]["release_prereleases"].as_bool();
                    if event["type"] == "settings_changed" && now.is_some_and(|now| now != with) {
                        with = !with;
                        check(&app).await?;
                    }
                }
            }
        }
        if tokio::time::Instant::now() >= next {
            check(&app).await?;
            next = tokio::time::Instant::now() + EVERY;
        }
    }
}

/// Before anything of the board is opened: a host started again as the server it was installed as goes on as the
/// release it last updated to.
pub fn start_installed(config: &Config, app: &Path) {
    let (None, None, Some(_)) = (&config.desktop_version, installed::running(app, &config.exe), &config.release_repo) else { return };
    let Some(own) = Version::read(&config.version).filter(|_| app.exists()) else { return };
    let old = Installed::read(app);
    let (next, chosen, failed) = old.clone().chosen(&own, |v| installed::dir_of(app, v).is_some_and(|d| installed::is_whole(&d)));
    if let Some(failed) = failed {
        warn!("release", "release {failed} didn't start last time, so it isn't started or offered again");
    }
    if next != old
        && let Err(why) = next.write(app)
    {
        return warn!("release", "choosing a release in app/ to start: {why}");
    }
    let Some(chosen) = chosen else { return };
    let exe = app.join(&chosen).join("huntaway").to_string_lossy().into_owned();
    info!("release", "starting release {chosen}, which this host last updated to, from {exe}");
    let env = if config.bundled_server.is_none() { vec![("HUNTAWAY_BUNDLED_SERVER".into(), config.exe.clone())] } else { vec![] };
    let args = std::iter::once("serve".to_owned()).chain(config.args.iter().cloned()).collect();
    let why = restarts::become_it(&restarts::Next { exe, args, env });
    warn!("release", "{why}; running {} instead", config.version);
    let s = Installed::read(app);
    if s.trying.as_ref() == Some(&chosen) {
        let mut s = Installed { trying: None, ..s };
        if !s.is_bad(&chosen) {
            s.bad.push(chosen);
        }
        if let Err(why) = s.write(app) {
            warn!("release", "{why}");
        }
    }
}
