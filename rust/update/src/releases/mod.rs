//! Updates for release installs (apps/server/src/update/Releases.ts; inventory 05 §2.6, §9): with `--release-updates
//! OWNER/REPO`, check that repository's GitHub releases (`HUNTAWAY_RELEASE_API` in tests: a fake GitHub), download the
//! newest this server could run into `<data dir>/app/<v>/` in the background (sha256, the tarball's safety rules, a
//! smoke test), restart onto it on Update through the launcher, settle it as current once it is up, and roll back.
//! `app/state.json` is shared with the desktop shell. The rules are [`rules`]; this is the service over them.
//!
//! The Rust host (HE-141) updates onto Rust releases only: a release's `huntaway-rs-server-<v>-<platform>.tar.gz`
//! ([`RUST_PACKAGE`]), into `<data dir>/app-rs/` ([`APP_DIR`]) rather than the TypeScript host's `app/`, so neither
//! host ever execs, stages over, prunes or rolls back to the other's releases on a folder both have run on. The rules
//! (`state.json`, staging, startup, Roll back) are the same in either folder.

pub mod rules;
#[cfg(test)]
mod tests;

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::config::ServerConfig;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::lit;
use huntaway_protocol::contracts::update::{
    ReleaseDownload, ReleaseDownloadPhase, ReleaseLatest, ReleaseStatus, RestartPhase, UpdateResult,
};
use huntaway_protocol::errors::RpcError;
use rules::*;
use serde_json::{Map, Value};
use sha2::Digest;

use crate::restarts::{JobFailed, Restarts};
use crate::supervisor::{Supervisor, quoted};

const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a download may go without a byte before it is given up on.
const STALLED: Duration = Duration::from_secs(60);
/// A download's progress event goes at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);
const TAR_TIMEOUT: Duration = Duration::from_secs(300);
const SMOKE_TIMEOUT: Duration = Duration::from_secs(30);

const OFF: &str =
    "this server doesn't update from releases (start it with --release-updates OWNER/REPO)";

/// What the checks found. The list is kept with its ETag, so a 304 can be picked from again.
#[derive(Default, Clone)]
struct Checked {
    etag: Option<String>,
    releases: Option<Vec<GhRelease>>,
    latest: Option<Latest>,
    checked_at: Option<String>,
    error: Option<String>,
    rate_limit_reset: Option<String>,
}

/// The download in progress, or the last one: `staged` once it's done (reported as none).
#[derive(Debug, Clone, PartialEq)]
struct Download {
    version: String,
    /// None: staged.
    phase: Option<ReleaseDownloadPhase>,
    bytes: f64,
    total: Option<f64>,
    error: Option<String>,
}

fn downloading(d: &Option<Download>) -> bool {
    matches!(
        d.as_ref().and_then(|d| d.phase),
        Some(
            ReleaseDownloadPhase::Downloading
                | ReleaseDownloadPhase::Verifying
                | ReleaseDownloadPhase::Installing
        )
    )
}

fn reported(d: &Option<Download>) -> Option<ReleaseDownload> {
    let d = d.as_ref()?;
    Some(ReleaseDownload {
        version: d.version.clone(),
        phase: d.phase?,
        bytes: d.bytes,
        total: d.total,
        error: d.error.clone(),
    })
}

/// A check that failed: why, and when GitHub's rate limit resets if it was that.
struct CheckFailed(String, Option<String>);

/// What the release area reads of the server's configuration.
#[derive(Clone)]
pub struct ReleaseConfig {
    pub repo: Option<String>,
    pub api: String,
    pub version: String,
    pub exe: Option<String>,
    pub platform: String,
    pub desktop_version: Option<String>,
    pub desktop_shell: Option<String>,
    pub desktop_install: Option<String>,
    pub bundled_server: Option<String>,
    pub skip_db_backup: bool,
    pub args: Vec<String>,
    /// The release package this host updates from ([`RUST_PACKAGE`]).
    pub package: String,
    pub app: PathBuf,
    pub backups: PathBuf,
    pub database: PathBuf,
}

/// The folder of the data folder the Rust host keeps the releases it downloaded in, with their `state.json`. The
/// TypeScript host keeps its own in `app/` (which it prunes of anything its `state.json` doesn't name).
pub const APP_DIR: &str = "app-rs";

/// `<data dir>/app-rs`.
pub fn app_dir(data_dir: &Path) -> PathBuf {
    huntaway_store::datadir::DataDir::at(data_dir).file(APP_DIR)
}

impl ReleaseConfig {
    pub fn of(config: &ServerConfig) -> ReleaseConfig {
        let data = huntaway_store::datadir::DataDir::at(&config.data_dir);
        ReleaseConfig {
            package: RUST_PACKAGE.into(),
            repo: config.release_repo.clone(),
            api: config.release_api.clone(),
            version: config.version.clone(),
            exe: config.exe.as_ref().map(|e| e.display().to_string()),
            platform: config.platform.clone(),
            desktop_version: config.desktop_version.clone(),
            desktop_shell: config.desktop_shell.clone(),
            desktop_install: config.desktop_install.clone(),
            bundled_server: config.bundled_server.clone(),
            skip_db_backup: config.skip_db_backup,
            args: config.args.clone(),
            app: app_dir(&config.data_dir),
            backups: data.backups(),
            database: data.database(),
        }
    }
}

/// `app/<v>`, for a `v` that is a version.
pub fn version_dir(app: &Path, v: &str) -> Option<PathBuf> {
    parse_version(v).map(|_| app.join(v))
}

/// Whether `dir` has what a server needs.
pub fn complete(dir: &Path) -> bool {
    RELEASE_FILES.iter().all(|f| dir.join(f).is_file())
}

/// `app/state.json`, or the default when there's none or it can't be read.
pub fn read_installed(app: &Path) -> Installed {
    let Ok(text) = huntaway_platform::files::read_text(app.join("state.json")) else {
        return Installed::default();
    };
    match huntaway_protocol::json_text::from_str::<Map<String, Value>>(&text) {
        Ok(r) => Installed::from_record(&r),
        Err(e) => {
            tracing::warn!(
                module = "release",
                "ignoring {}/state.json: {e}",
                app.display()
            );
            Installed::default()
        }
    }
}

/// Writes `app/state.json` through a temp file and a rename.
pub fn write_installed(app: &Path, s: &Installed) -> std::io::Result<()> {
    std::fs::create_dir_all(app)?;
    let tmp = app.join(format!("state.json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, format!("{}\n", Value::Object(s.to_record())))?;
    std::fs::rename(&tmp, app.join("state.json")).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The version this server runs from `app/`, when its launcher (`exe`) is `<app>/<v>/huntaway`.
pub fn running_from_app(app: &Path, exe: Option<&str>) -> Option<String> {
    let real = std::fs::canonicalize(exe?).ok()?;
    let root = std::fs::canonicalize(app).ok()?;
    if real.file_name()? != "huntaway" {
        return None;
    }
    let dir = real.parent()?;
    let v = dir.file_name()?.to_str()?;
    (dir.parent()? == root && parse_version(v).is_some()).then(|| v.to_owned())
}

fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// What `startDownload` came to.
#[derive(PartialEq)]
enum Started {
    Busy,
    Staged,
    Began,
}

pub struct Releases {
    c: ReleaseConfig,
    running: Semver,
    events: Arc<Events>,
    restarts: Arc<Restarts>,
    /// Whether the host's settings include prereleases.
    prereleases: Arc<dyn Fn() -> bool + Send + Sync>,
    http: reqwest::Client,
    last: Mutex<Checked>,
    checking: tokio::sync::Mutex<()>,
    staging: Arc<tokio::sync::Semaphore>,
    /// `app/state.json` is changed one change at a time in this server.
    state_lock: Mutex<()>,
    /// The download, numbered so a waiter can wait for the next change.
    download: tokio::sync::watch::Sender<(Option<Download>, u64)>,
}

impl Releases {
    pub fn new(
        c: ReleaseConfig,
        events: Arc<Events>,
        restarts: Arc<Restarts>,
        prereleases: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Arc<Releases> {
        let running = parse_version(&c.version).unwrap_or(Semver {
            major: 0,
            minor: 0,
            patch: 0,
            pre: vec![],
            build: String::new(),
        });
        Arc::new(Releases {
            running,
            events,
            restarts,
            prereleases,
            http: reqwest::Client::new(),
            last: Mutex::default(),
            checking: tokio::sync::Mutex::new(()),
            staging: Arc::new(tokio::sync::Semaphore::new(1)),
            state_lock: Mutex::new(()),
            download: tokio::sync::watch::channel((None, 0)).0,
            c,
        })
    }

    fn last(&self) -> std::sync::MutexGuard<'_, Checked> {
        self.last.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> Installed {
        read_installed(&self.c.app)
    }

    /// Changes `app/state.json`: it as it was and as it is.
    fn change(
        &self,
        f: impl FnOnce(&Installed) -> Installed,
    ) -> Result<(Installed, Installed), JobFailed> {
        let _held = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        let old = self.read();
        let next = f(&old);
        if next != old {
            write_installed(&self.c.app, &next).map_err(|e| {
                JobFailed(format!("writing {}/state.json: {e}", self.c.app.display()))
            })?;
        }
        Ok((old, next))
    }

    fn remove_dir(dir: &Path) {
        if let Err(e) = std::fs::remove_dir_all(dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(module = "release", "removing {}: {e}", dir.display());
        }
    }

    fn running_release(&self) -> Option<String> {
        running_from_app(&self.c.app, self.c.exe.as_deref())
    }

    /// The staged version, if it has all its files and isn't bad.
    fn staged_of(&self, s: &Installed) -> Option<String> {
        let v = s.staged.as_ref()?;
        if s.is_bad(v) {
            return None;
        }
        version_dir(&self.c.app, v)
            .filter(|d| complete(d))
            .map(|_| v.clone())
    }

    fn is_staged(&self, v: &str) -> bool {
        self.staged_of(&self.read()).as_deref() == Some(v)
    }

    // ---------- checks ----------

    async fn request(
        &self,
        url: &str,
        headers: &[(&str, String)],
    ) -> Result<reqwest::Response, CheckFailed> {
        let mut r = self
            .http
            .get(url)
            .header("user-agent", format!("huntaway/{}", self.c.version))
            .timeout(REQUEST_TIMEOUT);
        for (k, v) in headers {
            r = r.header(*k, v);
        }
        r.send().await.map_err(|e| {
            CheckFailed(
                if e.is_timeout() {
                    format!("asking {url}: timed out")
                } else {
                    format!("asking {url}: {e}")
                },
                None,
            )
        })
    }

    async fn refused(res: reqwest::Response) -> CheckFailed {
        let status = res.status().as_u16();
        let h = |k: &str| {
            res.headers()
                .get(k)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        if let Some(reset) = rate_limit(
            status,
            h("x-ratelimit-remaining").as_deref(),
            h("x-ratelimit-reset").as_deref(),
        ) {
            return CheckFailed(
                match &reset {
                    None => "GitHub's rate limit for release checks is used up".into(),
                    Some(r) => {
                        format!("GitHub's rate limit for release checks is used up until {r}")
                    }
                },
                reset,
            );
        }
        let text = res.text().await.unwrap_or_default();
        let message = huntaway_protocol::json_text::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned));
        CheckFailed(
            match message {
                Some(m) => format!("GitHub answered {}: {m}", status_text(status)),
                None => format!("GitHub answered {}", status_text(status)),
            },
            None,
        )
    }

    async fn read_manifest(&self, asset: &GhAsset) -> Result<String, CheckFailed> {
        let res = self.request(&asset.browser_download_url, &[]).await?;
        if !res.status().is_success() {
            return Err(Self::refused(res).await);
        }
        let text = res
            .text()
            .await
            .map_err(|e| CheckFailed(e.to_string(), None))?;
        huntaway_protocol::json_text::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("shell").and_then(Value::as_str).map(str::to_owned))
            .ok_or_else(|| CheckFailed("Expected an object with a shell".into(), None))
    }

    async fn check_with(&self, from: &Checked) -> Result<Checked, CheckFailed> {
        let Some(repo) = &self.c.repo else {
            return Err(CheckFailed(OFF.into(), None));
        };
        let pre = (self.prereleases)();
        let bad = self.read().bad;
        let url = format!("{}/repos/{repo}/releases?per_page=20", self.c.api);
        let mut headers = vec![
            ("accept", "application/vnd.github+json".to_owned()),
            ("x-github-api-version", "2022-11-28".to_owned()),
        ];
        if let (Some(etag), Some(_)) = (&from.etag, &from.releases) {
            headers.push(("if-none-match", etag.clone()));
        }
        let res = self.request(&url, &headers).await?;
        let status = res.status().as_u16();
        let (etag, releases) = if status == 304 {
            let Some(r) = &from.releases else {
                return Err(CheckFailed(
                    "GitHub said the releases hadn't changed, but there's no earlier list".into(),
                    None,
                ));
            };
            (from.etag.clone(), r.clone())
        } else if res.status().is_success() {
            let etag = res
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let text = res
                .text()
                .await
                .map_err(|e| CheckFailed(format!("reading the releases: {e}"), None))?;
            let releases: Vec<GhRelease> = huntaway_protocol::json_text::from_str(&text)
                .map_err(|e| CheckFailed(format!("reading the releases: {e}"), None))?;
            (etag, releases)
        } else {
            return Err(Self::refused(res).await);
        };
        let Some(picked) = pick(&releases, &self.c.package, &self.c.platform, pre, &bad) else {
            return Ok(Checked {
                etag,
                releases: Some(releases),
                ..Checked::default()
            });
        };
        let name = format!(
            "huntaway-{}-release.json",
            tag_version(&picked.release.tag_name)
        );
        let manifest_asset = picked
            .release
            .assets
            .iter()
            .flatten()
            .find(|a| a.name == name)
            .cloned();
        let kept = from
            .latest
            .as_ref()
            .filter(|b| {
                compare(&b.offer.version, &picked.version) == Ordering::Equal
                    && b.offer.release.tag_name == picked.release.tag_name
            })
            .and_then(|b| b.manifest.clone());
        let manifest = match (manifest_asset, kept) {
            (None, _) => None,
            (Some(_), Some(k)) => Some(k),
            (Some(a), None) => Some(self.read_manifest(&a).await.map_err(
                |CheckFailed(r, reset)| CheckFailed(format!("reading {name}: {r}"), reset),
            )?),
        };
        Ok(Checked {
            etag,
            releases: Some(releases),
            latest: Some(Latest {
                offer: picked,
                manifest,
            }),
            ..Checked::default()
        })
    }

    /// The versions the last check would offer under the settings as they are now; none until a check succeeded.
    fn offered_now(&self) -> Option<Vec<Semver>> {
        let checked = self.last().clone();
        if self.c.repo.is_none() || checked.checked_at.is_none() || checked.error.is_some() {
            return None;
        }
        let bad = self.read().bad;
        Some(
            offered(
                checked.releases.as_deref().unwrap_or_default(),
                &self.c.package,
                &self.c.platform,
                (self.prereleases)(),
                &bad,
            )
            .into_iter()
            .map(|o| o.version)
            .collect(),
        )
    }

    /// Unstages a staged version the last check no longer offers.
    fn unstage_unpicked(&self) {
        let Some(still) = self.offered_now() else {
            return;
        };
        let changed = self.change(|s| {
            let Some(v) = &s.staged else { return s.clone() };
            let offered = parse_version(v)
                .is_some_and(|sv| still.iter().any(|o| compare(o, &sv) == Ordering::Equal));
            if offered {
                s.clone()
            } else {
                Installed {
                    staged: None,
                    ..s.clone()
                }
            }
        });
        match changed {
            Ok((old, next)) => {
                let Some(v) = old.staged else { return };
                if next.staged.is_some() {
                    return;
                }
                tracing::info!(
                    module = "release",
                    "unstaging release {v}, which the last check didn't offer"
                );
                if let Some(dir) = version_dir(&self.c.app, &v)
                    && ![&next.current, &next.previous, &next.trying]
                        .iter()
                        .any(|x| x.as_deref() == Some(v.as_str()))
                {
                    Self::remove_dir(&dir);
                }
            }
            Err(JobFailed(e)) => tracing::warn!(module = "release", "unstaging a release: {e}"),
        }
    }

    fn still_offered(&self, v: &str) -> Result<(), JobFailed> {
        let version =
            parse_version(v).ok_or_else(|| JobFailed(format!("{} isn't a version", quoted(v))))?;
        if let Some(offers) = self.offered_now()
            && !offers
                .iter()
                .any(|o| compare(o, &version) == Ordering::Equal)
        {
            return Err(JobFailed(format!(
                "{v} isn't offered any more (prereleases were turned off, or the release was taken down)"
            )));
        }
        Ok(())
    }

    // ---------- downloads ----------

    fn set_download(&self, f: impl FnOnce(Option<Download>) -> Option<Download>) {
        let mut now = None;
        self.download.send_modify(|(d, n)| {
            *d = f(d.take());
            *n += 1;
            now = d.clone();
        });
        self.events.emit(
            "release_download",
            [(
                "download".to_owned(),
                serde_json::to_value(reported(&now)).unwrap_or(Value::Null),
            )],
        );
    }

    fn set_phase(&self, phase: Option<ReleaseDownloadPhase>, error: Option<String>) {
        self.set_download(|d| d.map(|d| Download { phase, error, ..d }));
    }

    /// Streams `asset` to `file`: its sha256 (hex).
    async fn fetch_to(&self, asset: &Asset, file: &Path) -> Result<String, JobFailed> {
        use futures_util::StreamExt;
        use tokio::io::AsyncWriteExt;
        let res = tokio::time::timeout(
            STALLED,
            self.http
                .get(&asset.url)
                .header("user-agent", format!("huntaway/{}", self.c.version))
                .send(),
        )
        .await
        .map_err(|_| JobFailed("no answer".into()))?
        .map_err(|e| JobFailed(e.to_string()))?;
        if !res.status().is_success() {
            return Err(JobFailed(format!(
                "{} answered {}",
                asset.url,
                status_text(res.status().as_u16())
            )));
        }
        let length = res.content_length().map(|n| n as f64);
        let total = length.or((asset.size > 0.0).then_some(asset.size));
        self.set_download(|d| d.map(|d| Download { total, ..d }));
        let mut out = tokio::fs::File::create(file)
            .await
            .map_err(|e| JobFailed(format!("writing {}: {e}", file.display())))?;
        let mut hash = sha2::Sha256::new();
        let mut bytes: u64 = 0;
        let mut emitted = tokio::time::Instant::now();
        let mut stream = res.bytes_stream();
        loop {
            let next = tokio::time::timeout(STALLED, stream.next())
                .await
                .map_err(|_| JobFailed(format!("it stalled at {bytes} bytes")))?;
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|_| JobFailed(format!("it was cut off at {bytes} bytes")))?;
            hash.update(&chunk);
            out.write_all(&chunk)
                .await
                .map_err(|e| JobFailed(format!("writing {}: {e}", file.display())))?;
            bytes += chunk.len() as u64;
            let n = bytes as f64;
            if emitted.elapsed() > PROGRESS_EVERY {
                emitted = tokio::time::Instant::now();
                self.set_download(|d| d.map(|d| Download { bytes: n, ..d }));
            } else {
                self.download.send_modify(|(d, _)| {
                    if let Some(d) = d.as_mut() {
                        d.bytes = n;
                    }
                });
            }
        }
        out.flush()
            .await
            .map_err(|e| JobFailed(format!("writing {}: {e}", file.display())))?;
        if let Some(t) = total
            && t != bytes as f64
        {
            return Err(JobFailed(format!("it was cut off at {bytes} of {t} bytes")));
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    async fn tar(args: &[&str]) -> Result<String, JobFailed> {
        let run = tokio::process::Command::new("tar")
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(TAR_TIMEOUT, run)
            .await
            .map_err(|_| JobFailed("tar took too long".into()))?
            .map_err(|e| JobFailed(e.to_string()))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(JobFailed(format!(
                "tar {} failed: {}",
                args[0],
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    }

    /// `huntaway --version` must succeed and print `version`.
    async fn smoke_test(bin: &Path, version: &str) -> Result<(), JobFailed> {
        let run = tokio::process::Command::new(bin)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(SMOKE_TIMEOUT, run)
            .await
            .map_err(|_| JobFailed(format!("running {} --version: timed out", bin.display())))?
            .map_err(|e| JobFailed(format!("running {} --version: {e}", bin.display())))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(JobFailed(format!(
                "huntaway --version failed with exit status: {}: {}",
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        if !prints_version(&stdout, version) {
            return Err(JobFailed(format!(
                "huntaway --version printed {}, not {version}",
                quoted(stdout.trim())
            )));
        }
        Ok(())
    }

    async fn stage_into(
        &self,
        partial: &Path,
        version: &str,
        asset: &Asset,
    ) -> Result<(), JobFailed> {
        let dest = version_dir(&self.c.app, version)
            .ok_or_else(|| JobFailed(format!("{} isn't a version", quoted(version))))?;
        if self.running_release().as_deref() == Some(version) {
            return Err(JobFailed(format!("{version} is the version running")));
        }
        // One download at a time: any other `.partial` is one a restart cut off.
        for e in std::fs::read_dir(&self.c.app)
            .into_iter()
            .flatten()
            .flatten()
        {
            if e.file_name().to_string_lossy().ends_with(".partial") {
                Self::remove_dir(&e.path());
            }
        }
        std::fs::create_dir_all(partial)
            .map_err(|e| JobFailed(format!("making {}: {e}", partial.display())))?;
        let tarball = partial.join("download.tar.gz");
        let sha256 = self
            .fetch_to(asset, &tarball)
            .await
            .map_err(|JobFailed(e)| JobFailed(format!("downloading {}: {e}", asset.name)))?;
        self.set_phase(Some(ReleaseDownloadPhase::Verifying), None);
        if sha256.to_lowercase() != asset.sha256.to_lowercase() {
            return Err(JobFailed(format!(
                "{} has sha256 {sha256}, not the {} GitHub lists for it",
                asset.name, asset.sha256
            )));
        }
        let t = tarball.to_string_lossy().into_owned();
        let why = match check_entries(&Self::tar(&["-tzf", &t]).await?) {
            Some(w) => Some(w),
            None => check_types(&Self::tar(&["-tvzf", &t]).await?),
        };
        if let Some(why) = why {
            return Err(JobFailed(format!(
                "{} can't be unpacked: {why}",
                asset.name
            )));
        }
        self.set_phase(Some(ReleaseDownloadPhase::Installing), None);
        let p = partial.to_string_lossy().into_owned();
        Self::tar(&[
            "-xzf",
            &t,
            "-C",
            &p,
            "--strip-components=1",
            "--no-same-owner",
        ])
        .await?;
        let _ = std::fs::remove_file(&tarball);
        if !complete(partial) {
            return Err(JobFailed(format!(
                "{} doesn't have huntaway, huntaway-rs, ia-shim and ui/index.html",
                asset.name
            )));
        }
        Self::smoke_test(&partial.join("huntaway"), version).await?;
        let (old, next) = {
            let _held = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
            let staged = (|| -> std::io::Result<(Installed, Installed)> {
                if dest.exists() {
                    std::fs::remove_dir_all(&dest)?;
                }
                std::fs::rename(partial, &dest)?;
                let s = self.read();
                let staged = Installed {
                    staged: Some(version.to_owned()),
                    ..s.clone()
                };
                write_installed(&self.c.app, &staged)?;
                Ok((s, staged))
            })();
            staged.map_err(|e| JobFailed(format!("staging {}: {e}", dest.display())))?
        };
        if let Some(replaced) = old.staged
            && replaced != version
            && ![&next.current, &next.previous, &next.trying]
                .iter()
                .any(|x| x.as_deref() == Some(replaced.as_str()))
            && let Some(dir) = version_dir(&self.c.app, &replaced)
        {
            tracing::info!(
                module = "release",
                "removing {}, which {version} replaces",
                dir.display()
            );
            Self::remove_dir(&dir);
        }
        tracing::info!(module = "release", "release {version} is staged");
        Ok(())
    }

    /// Downloads, checks and unpacks `version` in the background, then stages it, unless a download runs already.
    fn start_download(self: &Arc<Self>, version: &str, asset: &Asset) -> Started {
        let Ok(permit) = self.staging.clone().try_acquire_owned() else {
            return Started::Busy;
        };
        if self.is_staged(version) {
            return Started::Staged;
        }
        self.set_download(|_| {
            Some(Download {
                version: version.to_owned(),
                phase: Some(ReleaseDownloadPhase::Downloading),
                bytes: 0.0,
                total: (asset.size > 0.0).then_some(asset.size),
                error: None,
            })
        });
        let partial = self.c.app.join(format!("{version}.partial"));
        let (me, version, asset) = (self.clone(), version.to_owned(), asset.clone());
        tokio::spawn(async move {
            match me.stage_into(&partial, &version, &asset).await {
                Ok(()) => me.set_phase(None, None),
                Err(JobFailed(e)) => {
                    tracing::warn!(module = "release", "staging release {version}: {e}");
                    Self::remove_dir(&partial);
                    me.set_phase(Some(ReleaseDownloadPhase::Failed), Some(e));
                }
            }
            drop(permit);
            me.downloaded(&version);
        });
        Started::Began
    }

    /// Downloads the latest release, if it is newer than this server and not staged yet.
    fn stage_latest(self: &Arc<Self>) {
        let Some(latest) = self.last().latest.clone() else {
            return;
        };
        if compare(&latest.offer.version, &self.running) != Ordering::Greater {
            return;
        }
        let Some(asset) = to_asset(&latest.offer.asset) else {
            return;
        };
        let version = version_string(&latest.offer.version);
        if self.start_download(&version, &asset) == Started::Began {
            tracing::info!(module = "release", "downloading release {version}");
        }
    }

    /// After a download of `version`: a check meanwhile may have stopped picking it, or found a newer one.
    fn downloaded(self: &Arc<Self>, version: &str) {
        self.unstage_unpicked();
        let latest = self.last().latest.clone();
        if latest.is_some_and(|l| version_string(&l.offer.version) != version) {
            self.stage_latest();
        }
    }

    /// Asks GitHub now, then downloads the newest release in the background. A failed check keeps the last result.
    async fn check_now(self: &Arc<Self>) {
        let _held = self.checking.lock().await;
        let from = self.last().clone();
        let checked_at = now_iso();
        let next = match self.check_with(&from).await {
            Ok(c) => Checked {
                checked_at: Some(checked_at),
                error: None,
                rate_limit_reset: None,
                ..c
            },
            Err(CheckFailed(reason, reset)) => {
                tracing::warn!(
                    module = "release",
                    "checking {} for releases: {reason}",
                    self.c.repo.as_deref().unwrap_or("")
                );
                Checked {
                    checked_at: Some(checked_at),
                    error: Some(reason),
                    rate_limit_reset: reset,
                    ..from
                }
            }
        };
        *self.last() = next;
        self.unstage_unpicked();
        self.events.emit("release_checked", []);
        self.stage_latest();
    }

    fn off() -> RpcError {
        RpcError::Unavailable {
            what: "release updates".into(),
            reason: OFF.into(),
        }
    }

    /// `admin.checkRelease`'s check.
    pub async fn check(self: &Arc<Self>) -> Result<(), RpcError> {
        if self.c.repo.is_none() {
            return Err(Self::off());
        }
        self.check_now().await;
        Ok(())
    }

    // ---------- Update and Roll back ----------

    /// Room for the backup the next server makes before it migrates, or the switch doesn't go ahead.
    async fn before_switch(&self, to: Option<&str>) -> Result<(), JobFailed> {
        let target = to.unwrap_or("unknown");
        let why = (|| -> Result<(), String> {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.c.backups)
                .map_err(|e| e.to_string())?;
            let size = std::fs::metadata(&self.c.database)
                .map(|m| m.len())
                .unwrap_or(0);
            let df = std::process::Command::new("df")
                .arg("-Pk")
                .arg(&self.c.backups)
                .output()
                .ok()
                .filter(|o| o.status.success());
            let free = df.and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .lines()
                    .nth(1)
                    .and_then(|l| {
                        l.split_whitespace()
                            .nth(3)
                            .and_then(|n| n.parse::<u64>().ok())
                    })
                    .map(|k| k * 1024)
            });
            if let Some(free) = free
                && free < size
            {
                return Err(format!(
                    "not enough room in {} for a copy of the database ({size} bytes)",
                    self.c.backups.display()
                ));
            }
            Ok(())
        })();
        let Err(why) = why else { return Ok(()) };
        if self.c.skip_db_backup {
            tracing::warn!(
                module = "release",
                "couldn't make room for a backup before switching to {target}, going on (--skip-db-backup): {why}"
            );
            return Ok(());
        }
        Err(JobFailed(format!(
            "couldn't back up the database before switching to {target}, so it didn't go ahead: {why}; start with --skip-db-backup to go on without one"
        )))
    }

    /// What an Update adds for the version it execs: a tarball's server passes itself, so Roll back can come back.
    fn bundled_env(&self) -> Vec<(String, String)> {
        match (&self.c.repo, &self.c.bundled_server, &self.c.exe) {
            (Some(_), None, Some(exe)) if self.running_release().is_none() => {
                vec![("HUNTAWAY_BUNDLED_SERVER".into(), exe.clone())]
            }
            _ => vec![],
        }
    }

    /// Sets `trying` and execs `app/<v>/huntaway`; when that fails, `trying` is put back.
    async fn restart_onto(&self, v: &str) -> Result<(), JobFailed> {
        let dir = version_dir(&self.c.app, v).ok_or_else(|| JobFailed("not a version".into()))?;
        self.before_switch(Some(v)).await?;
        let (old, _) = self.change(|s| Installed {
            trying: Some(v.to_owned()),
            ..s.clone()
        })?;
        let failed = self
            .restarts
            .restart_into(&dir.join("huntaway").to_string_lossy(), &self.bundled_env())
            .await;
        self.change(|s| {
            if s.trying.as_deref() == Some(v) {
                Installed {
                    trying: old.trying.clone(),
                    ..s.clone()
                }
            } else {
                s.clone()
            }
        })?;
        Err(failed)
    }

    /// Until `v` is staged: follows its download (starting one if none runs) in the job's phases and log.
    async fn wait_for_staging(
        self: &Arc<Self>,
        v: &str,
        asset: Option<Asset>,
    ) -> Result<(), JobFailed> {
        let mut started = false;
        let mut logged: Option<(Option<ReleaseDownloadPhase>, u64)> = None;
        let mut rx = self.download.subscribe();
        loop {
            if self.is_staged(v) {
                return Ok(());
            }
            let (d, _) = rx.borrow_and_update().clone();
            let ours = d.filter(|d| d.version == v);
            if downloading(&ours) {
                let o = ours.clone().unwrap_or_else(|| unreachable!());
                let tenth = match o.total {
                    Some(t) if t > 0.0 => ((o.bytes * 10.0) / t).floor() as u64,
                    _ => 0,
                };
                let mb = |n: f64| format!("{:.1}", n / 1e6);
                if logged.as_ref().is_none_or(|(p, _)| *p != o.phase) {
                    let phase = match o.phase {
                        Some(ReleaseDownloadPhase::Verifying) => RestartPhase::Verifying,
                        Some(ReleaseDownloadPhase::Installing) => RestartPhase::Installing,
                        _ => RestartPhase::Downloading,
                    };
                    self.restarts.phase(phase, None);
                    self.restarts.log(&match o.phase {
                        Some(ReleaseDownloadPhase::Downloading) => format!(
                            "Downloading {v}{}",
                            o.total
                                .map(|t| format!(" ({} MB)", mb(t)))
                                .unwrap_or_default()
                        ),
                        Some(ReleaseDownloadPhase::Verifying) => {
                            "Checking its sha256 and what it holds".into()
                        }
                        _ => format!(
                            "Unpacking it into {}/{v}, and checking that it runs",
                            self.c.app.display()
                        ),
                    });
                } else if logged.as_ref().is_some_and(|(_, t)| *t != tenth)
                    && let Some(t) = o.total
                {
                    self.restarts
                        .log(&format!("{tenth}0% ({} MB of {} MB)", mb(o.bytes), mb(t)));
                }
                logged = Some((o.phase, tenth));
                if rx.changed().await.is_err() {
                    return Err(JobFailed(format!("{v} wasn't staged")));
                }
                continue;
            }
            if let Some(o) = &ours
                && started
            {
                return Err(JobFailed(
                    o.error
                        .clone()
                        .unwrap_or_else(|| format!("{v} wasn't staged")),
                ));
            }
            self.still_offered(v)?;
            let Some(asset) = &asset else {
                return Err(JobFailed(format!(
                    "{v} isn't staged any more; check for releases again"
                )));
            };
            match self.start_download(v, asset) {
                Started::Began => started = true,
                Started::Staged => return Ok(()),
                Started::Busy => {
                    let other = self.download.borrow().0.clone();
                    if let Some(o) = &other
                        && downloading(&other)
                        && o.version != v
                    {
                        self.restarts.log(&format!(
                            "Waiting for the download of {} to finish",
                            o.version
                        ));
                    }
                    // Until the download that holds it is done.
                    let _ = self.staging.acquire().await;
                }
            }
        }
    }

    /// Why `version` can't be updated to when the last check listed it without this host's package (a hub on a
    /// release whose Rust package wasn't attached, say).
    fn without_package(&self, version: &Semver) -> Option<String> {
        let checked = self.last().clone();
        let release = checked.releases.iter().flatten().find(|r| {
            r.draft != Some(true)
                && parse_version(tag_version(&r.tag_name))
                    .is_some_and(|rv| compare(&rv, version) == Ordering::Equal)
        })?;
        let name = package_asset_name(
            &self.c.package,
            tag_version(&release.tag_name),
            &self.c.platform,
        );
        let has = release
            .assets
            .iter()
            .flatten()
            .any(|a| a.name == name && sha256_of(a).is_some());
        (!has).then(|| {
            format!(
                "release {} has no {name} with a sha256, the package this host updates from",
                version_string(version)
            )
        })
    }

    /// Restarts onto `version` (a restart job): at once if staged, after its download otherwise.
    pub fn update(self: &Arc<Self>, version: &str) -> Result<(), RpcError> {
        if self.c.repo.is_none() {
            return Err(Self::off());
        }
        let Some(parsed) = parse_loose(version) else {
            return Err(RpcError::invalid(
                "version",
                format!("{} isn't a version", quoted(version)),
            ));
        };
        if compare(&parsed, &self.running) != Ordering::Greater {
            return Err(RpcError::invalid(
                "version",
                format!(
                    "this server runs {}, which isn't older than {}",
                    self.c.version,
                    version_string(&parsed)
                ),
            ));
        }
        let v = version_string(&parsed);
        if self.read().is_bad(&v) {
            return Err(RpcError::invalid(
                "version",
                format!("{v} was rolled back from or didn't start, so it isn't offered again"),
            ));
        }
        let latest = self.last().latest.clone();
        let asset = latest
            .filter(|l| compare(&l.offer.version, &parsed) == Ordering::Equal)
            .and_then(|l| to_asset(&l.offer.asset));
        if asset.is_none() && !self.is_staged(&v) {
            return Err(RpcError::invalid(
                "version",
                self.without_package(&parsed).unwrap_or_else(|| {
                    format!("{v} isn't the latest release; check for releases again")
                }),
            ));
        }
        let me = self.clone();
        self.restarts.begin(async move {
            me.wait_for_staging(&v, asset).await?;
            me.restart_onto(&v).await
        })
    }

    /// A hub's Update for a release install: restart onto the release the hub runs.
    pub async fn update_from_hub(
        self: &Arc<Self>,
        version: &str,
    ) -> Result<UpdateResult, RpcError> {
        let Some(target) = parse_loose(version) else {
            return Err(RpcError::invalid(
                "version",
                format!("the board's version {} isn't a version", quoted(version)),
            ));
        };
        match compare(&target, &self.running) {
            Ordering::Equal => {
                return Ok(UpdateResult {
                    ok: lit::True,
                    up_to_date: Some(true),
                    commit: None,
                    version: None,
                });
            }
            Ordering::Less => {
                return Err(RpcError::invalid(
                    "version",
                    format!(
                        "this host runs {}, which is newer than the board's {}",
                        self.c.version,
                        version_string(&target)
                    ),
                ));
            }
            Ordering::Greater => {}
        }
        let v = version_string(&target);
        let latest_version =
            |me: &Releases| me.last().latest.as_ref().map(|l| l.offer.version.clone());
        let is_latest = |l: &Option<Semver>| {
            l.as_ref()
                .is_some_and(|l| compare(l, &target) == Ordering::Equal)
        };
        if !is_latest(&latest_version(self)) && !self.is_staged(&v) {
            self.check_now().await;
            if let Some(newer) = latest_version(self)
                && compare(&newer, &target) == Ordering::Greater
                && !self.is_staged(&v)
            {
                return Err(RpcError::invalid(
                    "version",
                    format!(
                        "the latest release is {}, newer than the board's {v}: update the board first, or this host from its own board",
                        version_string(&newer)
                    ),
                ));
            }
        }
        self.update(&v)?;
        Ok(UpdateResult {
            ok: lit::True,
            up_to_date: None,
            commit: None,
            version: Some(v),
        })
    }

    /// What Roll back would exec, and its version (None for the bundled server). Only from `app/`.
    fn rollback_target(&self) -> Option<(String, Option<String>)> {
        let current = self.running_release()?;
        self.c.repo.as_ref()?;
        let s = self.read();
        let desktop = self.c.desktop_version.as_deref().and_then(parse_loose);
        let at_least_the_apps = |p: &str| desktop.as_ref().is_none_or(|d| !older_than(Some(p), d));
        if let Some(p) = &s.previous
            && *p != current
            && !s.is_bad(p)
            && parse_version(p).is_some()
            && at_least_the_apps(p)
            && let Some(dir) = version_dir(&self.c.app, p)
            && complete(&dir)
        {
            return Some((
                dir.join("huntaway").to_string_lossy().into_owned(),
                Some(p.clone()),
            ));
        }
        let bundled = self.c.bundled_server.as_ref()?;
        Path::new(bundled)
            .is_file()
            .then(|| (bundled.clone(), None))
    }

    /// Marks the running release bad and restarts onto the one before it (or the bundled server).
    pub fn rollback(self: &Arc<Self>) -> Result<(), RpcError> {
        if self.c.repo.is_none() {
            return Err(Self::off());
        }
        let Some(current) = self.running_release() else {
            return Err(RpcError::Unavailable {
                what: "rollback".into(),
                reason: "this server isn't an installed release, so there's nothing to roll back"
                    .into(),
            });
        };
        if self.rollback_target().is_none() {
            return Err(RpcError::Unavailable {
                what: "rollback".into(),
                reason: "there's no earlier version to roll back to".into(),
            });
        }
        let me = self.clone();
        self.restarts.begin(async move {
            let (exe, version) = me
                .rollback_target()
                .ok_or_else(|| JobFailed("there's no earlier version to roll back to".into()))?;
            me.restarts.log(&format!(
                "Rolling back from {current} to {}",
                version
                    .as_deref()
                    .unwrap_or("the server this host was installed as")
            ));
            let desktop =
                me.c.desktop_version
                    .as_deref()
                    .map(|d| d.trim().trim_start_matches('v').to_owned());
            me.before_switch(version.as_deref().or(desktop.as_deref()))
                .await?;
            let (old, _) = me.change(|s| rolled_back(s, &current, version.as_deref()))?;
            let failed = me.restarts.restart_into(&exe, &[]).await;
            me.change(|s| not_rolled_back(s, &old, &current, version.as_deref()))?;
            Err(failed)
        })
    }

    /// Startup step 5: a server running from `app/<v>` makes `v` current and prunes `app/`.
    pub fn settle(&self) -> Option<String> {
        let settle = || -> Result<Option<String>, JobFailed> {
            let Some(v) = self.running_release() else {
                if self.c.repo.is_none() {
                    return Ok(None);
                }
                let (old, next) = self.change(|s| superseded(s, &self.running))?;
                if old != next {
                    tracing::info!(
                        module = "release",
                        "this server ({}) is newer than the releases installed in {} before it; forgetting them",
                        self.c.version,
                        self.c.app.display()
                    );
                }
                return Ok(None);
            };
            let (_, next) = self.change(|s| settled(s, &v))?;
            tracing::info!(
                module = "release",
                "running release {v} (previous {})",
                next.previous.as_deref().unwrap_or("none")
            );
            let entries: Vec<(String, bool)> = std::fs::read_dir(&self.c.app)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        e.file_type().is_ok_and(|t| t.is_dir()),
                    )
                })
                .collect();
            for name in to_prune(&entries, &next) {
                tracing::info!(
                    module = "release",
                    "removing {}/{name}",
                    self.c.app.display()
                );
                let path = self.c.app.join(&name);
                if path.is_dir() {
                    Self::remove_dir(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
            Ok(Some(v))
        };
        settle().unwrap_or_else(|JobFailed(e)| {
            tracing::warn!(
                module = "release",
                "settling the release this server runs: {e}"
            );
            None
        })
    }

    /// `admin.status`'s `release`.
    pub fn status(&self) -> Option<ReleaseStatus> {
        let repo = self.c.repo.clone()?;
        let checked = self.last().clone();
        let s = self.read();
        let l = checked.latest.as_ref();
        let target = self.rollback_target();
        let desktop = Desktop {
            version: self.c.desktop_version.as_deref(),
            shell: self.c.desktop_shell.as_deref(),
            install: self.c.desktop_install.as_deref(),
            platform: &self.c.platform,
        };
        Some(ReleaseStatus {
            repo,
            running: self.c.version.clone(),
            exe: self.c.exe.clone(),
            latest: l.map(|l| ReleaseLatest {
                version: version_string(&l.offer.version),
                prerelease: l.offer.release.prerelease == Some(true),
                published_at: l.offer.release.published_at.clone(),
                notes: l.offer.release.body.clone(),
                url: l.offer.release.html_url.clone().unwrap_or_default(),
                asset: asset_json(&l.offer.asset),
                newer: compare(&l.offer.version, &self.running) == Ordering::Greater,
            }),
            prereleases: (self.prereleases)(),
            checked_at: checked.checked_at.clone(),
            error: checked.error.clone(),
            rate_limit_reset: checked.rate_limit_reset.clone(),
            shell: shell_status(&desktop, l),
            bundled_server: self.c.bundled_server.clone(),
            staged: self.staged_of(&s),
            download: reported(&self.download.borrow().0),
            previous: s.previous.clone(),
            bad: s.bad.clone(),
            rollback_to: target.map(|(_, v)| v.unwrap_or_else(|| "bundled".into())),
        })
    }

    /// The checks: the first after 30 s, then every 6 hours, and again when "Include prereleases" changes.
    pub fn spawn(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        let repo = self.c.repo.clone()?;
        tracing::info!(
            module = "release",
            "checking {repo}'s GitHub releases for updates"
        );
        let me = self.clone();
        let mut watch = self.events.watch(None);
        let mut seen = (self.prereleases)();
        Some(tokio::spawn(async move {
            let checks = {
                let me = me.clone();
                async move {
                    tokio::time::sleep(FIRST_CHECK).await;
                    loop {
                        me.check_now().await;
                        tokio::time::sleep(CHECK_EVERY).await;
                    }
                }
            };
            let follow = async move {
                while let Some(event) = watch.live.recv().await {
                    if event.kind() != "settings_changed" {
                        continue;
                    }
                    let now = event
                        .0
                        .get("settings")
                        .and_then(|s| s.get("release_prereleases"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if now != seen {
                        seen = now;
                        let me = me.clone();
                        tokio::spawn(async move { me.check_now().await });
                    }
                }
            };
            tokio::join!(checks, follow);
        }))
    }
}

/// Startup step 1 (`Releases.execInstalled`), before the identity and the database: a server with release updates
/// that the desktop app didn't start execs the release in `app/` it last updated to, when that is newer than itself,
/// passing itself as `HUNTAWAY_BUNDLED_SERVER` so Roll back can come back to it. A `trying` still set never came up
/// and is marked bad. Returns when there's nothing to start, or the exec failed.
///
/// Only the Rust releases in `app-rs/` count: a newer TypeScript release the host updated to before it switched (in
/// `app/`) is never started by a Rust host.
pub fn exec_installed(config: &ServerConfig, supervisor: &Supervisor) {
    if supervisor.pid.is_none() {
        return;
    }
    let Some((chosen, bin, env)) = chosen_at_startup(config) else {
        return;
    };
    let app = app_dir(&config.data_dir);
    let failure = supervisor.exec(&bin.to_string_lossy(), &config.args, &env);
    tracing::warn!(
        module = "release",
        "starting {}: {failure}; running {} instead",
        bin.display(),
        config.version
    );
    let s = read_installed(&app);
    if s.trying.as_deref() == Some(chosen.as_str()) {
        let mut bad = s.bad.clone();
        if !s.is_bad(&chosen) {
            bad.push(chosen.clone());
        }
        let _ = write_installed(
            &app,
            &Installed {
                trying: None,
                bad,
                ..s
            },
        );
    }
}

/// The release a server starts in its place: its version, its `huntaway` and what to add to its environment.
pub type StartupChoice = (String, PathBuf, Vec<(String, String)>);

/// [`exec_installed`]'s choice, with `state.json` changed for it (`trying` set, a `trying` left over marked bad):
/// the version, the `huntaway` to exec and what to add to its environment. None when there's nothing to start.
pub fn chosen_at_startup(config: &ServerConfig) -> Option<StartupChoice> {
    let (Some(_), None, Some(exe)) = (
        &config.release_repo,
        &config.desktop_version,
        config.exe.as_ref().map(|e| e.display().to_string()),
    ) else {
        return None;
    };
    let app = app_dir(&config.data_dir);
    if running_from_app(&app, Some(&exe)).is_some() {
        return None;
    }
    let running = parse_version(&config.version)?;
    let old = read_installed(&app);
    let ok: Vec<String> = [&old.current, &old.previous, &old.trying]
        .into_iter()
        .flatten()
        .filter(|v| complete(&app.join(v)))
        .cloned()
        .collect();
    let (next, chosen, failed) = choose_at_startup(&old, &running, |v| {
        ok.iter().any(|o| o == v) && version_dir(&app, v).is_some()
    });
    if let Some(f) = failed {
        tracing::warn!(
            module = "release",
            "release {f} didn't start last time, so it isn't started or offered again"
        );
    }
    if next != old
        && let Err(e) = write_installed(&app, &next)
    {
        tracing::warn!(
            module = "release",
            "choosing a release in {} to start: {e}",
            app.display()
        );
        return None;
    }
    let chosen = chosen?;
    let bin = app.join(&chosen).join("huntaway");
    tracing::info!(
        module = "release",
        "starting release {chosen}, which this host last updated to, from {}",
        bin.display()
    );
    let env = if config.bundled_server.is_none() {
        vec![("HUNTAWAY_BUNDLED_SERVER".to_owned(), exe.clone())]
    } else {
        vec![]
    };
    Some((chosen, bin, env))
}
