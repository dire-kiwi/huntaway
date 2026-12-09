//! Updating a host that runs from a source checkout (apps/server/src/update/Updater.ts; inventory 05 §2.6, §9): rebuild
//! and restart in place, follow a deployment (`--update-from`), take a hub's push (a git bundle of the commits this host
//! lacks, a commit fetched from its own origin, or a release version), and the body a hub sends a linked host
//! (`body_for`). Also the server's status, which `admin.status` gives (the stable core).
//!
//! The Rust server's rebuild builds what it runs: the React UI as the TypeScript's does, the GPUI web build
//! (`rust/web/build.sh`) when the checkout has one (`rust/web/dist`, which the server serves at `/`; a checkout without
//! it serves the React app there, and isn't made to need wasm-bindgen), then `cargo build -p huntaway-server` in `rust/`
//! and `cargo build -p ia-shim` at the top (its own workspace) in the profile whose `huntaway-rs` `bin/huntaway` runs under `HUNTAWAY_IMPL=rust` (`rebuild_profile`:
//! `HUNTAWAY_RS_BIN`'s, else the debug build), and restarts into `apps/server/bin/huntaway` as the TypeScript's does.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::files::read_text;
use huntaway_platform::lines::TextLines;
use huntaway_platform::proc::{Proc, RunOptions, Running};
use huntaway_protocol::contracts::host::UpdatesFrom;
use huntaway_protocol::contracts::lit;
use huntaway_protocol::contracts::update::{
    Deployed, RestartPhase, ServerStatus, UpdateRequest, UpdateResult,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::json_text;
use huntaway_protocol::ndjson::MAX_LINE;

use crate::releases::Releases;
use crate::restarts::{JobFailed, Restarts};
use crate::service::Service;

const DEPLOYED_EVERY: Duration = Duration::from_secs(300);
const DEPLOYED_TIMEOUT: Duration = Duration::from_secs(15);
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);
const STEP_TIMEOUT: Duration = Duration::from_secs(1800);

/// The largest bundle `admin.update` can carry (Updater.ts `MAX_BUNDLE`). It goes as base64 (4 characters for 3 bytes,
/// none of which JSON escapes) in one message, and a host closes the connection on a message over `MAX_LINE`; 64 KiB
/// are left for the rest of it.
const MAX_BUNDLE: u64 = (MAX_LINE as u64 - 64 * 1024) / 4 * 3;

fn refuse(reason: impl Into<String>) -> RpcError {
    RpcError::Unavailable {
        what: "update".into(),
        reason: reason.into(),
    }
}

/// The lines of git's output (Rust's `str::lines`).
fn lines(s: &str) -> Vec<String> {
    s.lines().map(str::to_owned).collect()
}

/// Whether `program` is a file in one of `path`'s folders.
pub fn on_path(path: &str, program: &str) -> bool {
    path.split(':')
        .filter(|d| !d.is_empty())
        .any(|d| Path::new(d).join(program).is_file())
}

/// How a rebuild runs pnpm: `pnpm` on `path`, else the version the checkout pins, through npx.
pub fn pnpm_command(path: &str, src: &Path) -> (String, Vec<String>) {
    if on_path(path, "pnpm") {
        return ("pnpm".into(), vec![]);
    }
    let pinned = read_text(src.join("package.json"))
        .ok()
        .and_then(|t| json_text::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v.get("packageManager")
                .and_then(|p| p.as_str())
                .map(str::to_owned)
        });
    let spec = pinned.unwrap_or_else(|| "pnpm".into());
    (
        "npx".into(),
        vec![
            "--yes".into(),
            spec.split('+').next().unwrap_or("pnpm").to_owned(),
        ],
    )
}

struct GitOut {
    ok: bool,
    stdout: String,
    stderr: String,
}

async fn git(dir: &Path, args: &[&str], timeout: Duration) -> GitOut {
    let options = RunOptions {
        cwd: Some(dir.to_owned()),
        timeout: Some(timeout),
        ..Default::default()
    };
    match Proc::new().run("git", args, options).await {
        Ok(o) => GitOut {
            ok: o.code == 0,
            stdout: o.stdout,
            stderr: o.stderr,
        },
        Err(e) => GitOut {
            ok: false,
            stdout: String::new(),
            stderr: e.reason,
        },
    }
}

const MINUTE: Duration = Duration::from_secs(60);

async fn line(dir: &Path, args: &[&str]) -> Option<String> {
    let o = git(dir, args, MINUTE).await;
    o.ok.then(|| o.stdout.trim().to_owned())
}

async fn head(dir: &Path) -> Option<String> {
    line(dir, &["rev-parse", "HEAD"]).await
}

async fn branch_of(dir: &Path) -> Option<String> {
    line(dir, &["symbolic-ref", "--short", "HEAD"]).await
}

/// Without git's optional locks: `status` would take the checkout's `index.lock` to write the index back, and a server
/// stopped meanwhile would leave it there, refusing the user's own commits.
async fn dirty(dir: &Path) -> bool {
    !git(
        dir,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=no",
        ],
        MINUTE,
    )
    .await
    .stdout
    .trim()
    .is_empty()
}

async fn has_commit(dir: &Path, commit: &str) -> bool {
    git(
        dir,
        &["cat-file", "-e", &format!("{commit}^{{commit}}")],
        MINUTE,
    )
    .await
    .ok
}

async fn is_ancestor(dir: &Path, a: &str, b: &str) -> bool {
    git(dir, &["merge-base", "--is-ancestor", a, b], MINUTE)
        .await
        .ok
}

/// What the updater reads of the server's configuration.
#[derive(Clone)]
pub struct UpdaterConfig {
    pub source_dir: Option<PathBuf>,
    pub update_from: Option<String>,
    pub release_repo: Option<String>,
    pub version: String,
    pub exe: Option<String>,
    pub home: PathBuf,
    pub path: String,
    pub data_dir: PathBuf,
    /// `HUNTAWAY_RS_BIN`: the `huntaway-rs` the launcher runs, when not the checkout's debug build.
    pub rs_bin: Option<String>,
    /// `CARGO_TARGET_DIR`, which the launcher and cargo both go by.
    pub cargo_target_dir: Option<PathBuf>,
}

impl UpdaterConfig {
    pub fn of(c: &ServerConfig) -> UpdaterConfig {
        UpdaterConfig {
            source_dir: c.source_dir.clone(),
            update_from: c.update_from.clone(),
            release_repo: c.release_repo.clone(),
            version: c.version.clone(),
            exe: c.exe.as_ref().map(|e| e.display().to_string()),
            home: c.home.clone(),
            path: c.path.clone(),
            data_dir: c.data_dir.clone(),
            rs_bin: c
                .huntaway_env
                .iter()
                .find(|(k, _)| k == "HUNTAWAY_RS_BIN")
                .map(|(_, v)| v.clone()),
            cargo_target_dir: std::env::var_os("CARGO_TARGET_DIR")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from),
        }
    }
}

/// The cargo profile a rebuild builds: the one whose `huntaway-rs` the launcher runs once the server restarts into it
/// (`HUNTAWAY_RS_BIN`, which the restart keeps, else `<target>/debug/huntaway-rs`), so that the restart runs what was
/// built. `HUNTAWAY_RS_BIN` naming any other file is refused: the restart would run it unchanged while the server said
/// it ran the checkout's new commit.
pub fn rebuild_profile(rs_bin: Option<&str>, target: &Path) -> Result<&'static str, String> {
    let Some(bin) = rs_bin.filter(|b| !b.is_empty()) else {
        return Ok("debug");
    };
    let same = |a: &Path, b: &Path| {
        a == b
            || matches!(
                (std::fs::canonicalize(a), std::fs::canonicalize(b)),
                (Ok(x), Ok(y)) if x == y
            )
    };
    for profile in ["debug", "release"] {
        if same(Path::new(bin), &target.join(profile).join("huntaway-rs")) {
            return Ok(profile);
        }
    }
    Err(format!(
        "HUNTAWAY_RS_BIN is {bin}, which a rebuild doesn't build (it builds {}/debug/huntaway-rs, or release/ for one \
         there): rebuild it by hand, or start the server with HUNTAWAY_RS_BIN at one of those",
        target.display()
    ))
}

pub struct Updater {
    c: UpdaterConfig,
    boot_id: String,
    started_at: String,
    /// The commit this process runs.
    running: Option<String>,
    updates_from: Option<UpdatesFrom>,
    restarts: Arc<Restarts>,
    releases: Arc<Releases>,
    service: Arc<Service>,
    /// How many agents run now (`RunRepo.active`).
    running_agents: Arc<dyn Fn() -> usize + Send + Sync>,
    deployed: Mutex<Option<Deployed>>,
    checking: tokio::sync::Mutex<()>,
    bundling: tokio::sync::Mutex<()>,
    http: reqwest::Client,
}

pub struct UpdaterParts {
    pub config: UpdaterConfig,
    pub boot_id: String,
    pub started_at: String,
    pub running: Option<String>,
    pub restarts: Arc<Restarts>,
    pub releases: Arc<Releases>,
    pub service: Arc<Service>,
    pub running_agents: Arc<dyn Fn() -> usize + Send + Sync>,
}

impl Updater {
    pub fn new(p: UpdaterParts) -> Arc<Updater> {
        let updates_from = if p.config.source_dir.is_some() {
            Some(UpdatesFrom::Checkout)
        } else if p.config.release_repo.is_some() {
            Some(UpdatesFrom::Releases)
        } else {
            None
        };
        Arc::new(Updater {
            c: p.config,
            boot_id: p.boot_id,
            started_at: p.started_at,
            running: p.running,
            updates_from,
            restarts: p.restarts,
            releases: p.releases,
            service: p.service,
            running_agents: p.running_agents,
            deployed: Mutex::new(None),
            checking: tokio::sync::Mutex::new(()),
            bundling: tokio::sync::Mutex::new(()),
            http: huntaway_platform::http::client(),
        })
    }

    pub fn restarts(&self) -> &Arc<Restarts> {
        &self.restarts
    }

    pub fn releases(&self) -> &Arc<Releases> {
        &self.releases
    }

    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }

    /// `rebuild_profile` for this server's checkout.
    fn profile(&self) -> Result<&'static str, String> {
        let Some(src) = &self.c.source_dir else {
            return Ok("debug");
        };
        let target = match &self.c.cargo_target_dir {
            Some(t) => src.join(t),
            None => src.join("target"),
        };
        rebuild_profile(self.c.rs_bin.as_deref(), &target)
    }

    fn deployed(&self) -> Option<Deployed> {
        self.deployed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// `admin.status`: this process, its restart job, and what it could update to.
    pub async fn status(&self) -> ServerStatus {
        let service = self.service.clone();
        let unit = tokio::task::spawn_blocking(move || service.status())
            .await
            .ok()
            .flatten();
        let mut status = ServerStatus {
            boot_id: self.boot_id.clone(),
            started_at: self.started_at.clone(),
            version: self.c.version.clone(),
            updates_from: self.updates_from,
            source_dir: self.c.source_dir.as_ref().map(|d| d.display().to_string()),
            running_commit: self.running.clone(),
            running_agents: (self.running_agents)() as f64,
            restart: self.restarts.current(),
            source_commit: None,
            source_branch: None,
            dirty: None,
            new_commits: None,
            update_from: None,
            deployed: None,
            deployed_commits: None,
            release: self.releases.status(),
            service: unit,
        };
        let Some(src) = self.c.source_dir.clone() else {
            return status;
        };
        let now = head(&src).await;
        let new_commits = match (&self.running, &now) {
            (Some(r), Some(n)) if r != n => lines(
                &git(
                    &src,
                    &["log", "--format=%h %s", "-n", "30", &format!("{r}..{n}")],
                    MINUTE,
                )
                .await
                .stdout,
            ),
            _ => vec![],
        };
        status.source_commit = Some(now);
        status.source_branch = Some(branch_of(&src).await);
        status.dirty = Some(dirty(&src).await);
        status.new_commits = Some(new_commits);
        let Some(url) = &self.c.update_from else {
            return status;
        };
        let d = self.deployed();
        let commit = d.as_ref().and_then(|d| d.commit.clone());
        let ahead = match (&self.running, &commit) {
            (Some(r), Some(c)) if r != c => is_ancestor(&src, r, c).await,
            _ => false,
        };
        let deployed_commits = match (ahead, &self.running, &commit) {
            (true, Some(r), Some(c)) => lines(
                &git(
                    &src,
                    &["log", "--format=%h %s", "-n", "30", &format!("{r}..{c}")],
                    MINUTE,
                )
                .await
                .stdout,
            ),
            _ => vec![],
        };
        status.update_from = Some(url.clone());
        status.deployed = Some(d);
        status.deployed_commits = Some(deployed_commits);
        status
    }

    /// Asks `--update-from`'s deployment which commit it runs, and fetches it from origin.
    pub async fn check_deployed(&self) {
        let (Some(url), Some(src)) = (&self.c.update_from, &self.c.source_dir) else {
            return;
        };
        let _held = self.checking.lock().await;
        let previous = self.deployed();
        let checked_at = crate::now_iso();
        let result: Result<String, String> = async {
            let res = tokio::time::timeout(
                DEPLOYED_TIMEOUT,
                self.http.get(format!("{url}/api/health")).send(),
            )
            .await
            .map_err(|_| "timed out".to_owned())?
            .map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                return Err(format!(
                    "HTTP status {} for url ({url}/api/health)",
                    res.status().as_u16()
                ));
            }
            let text = res.text().await.map_err(|e| e.to_string())?;
            let health: serde_json::Value =
                json_text::from_str(&text).map_err(|e| e.to_string())?;
            let c = health
                .get("commit")
                .and_then(|c| c.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            if c.is_empty() {
                return Err(format!(
                    "{url} doesn't say which commit it runs (HUNTAWAY_COMMIT, without a checkout)"
                ));
            }
            if self.running.as_deref() != Some(c.as_str()) && !has_commit(src, &c).await {
                let fetched = git(src, &["fetch", "--quiet", "origin"], FETCH_TIMEOUT).await;
                if !fetched.ok {
                    return Err(format!(
                        "git fetch origin failed: {}",
                        fetched.stderr.trim()
                    ));
                }
                if !has_commit(src, &c).await {
                    return Err(format!(
                        "{url} runs {}, which isn't on this checkout's origin",
                        &c[..c.len().min(7)]
                    ));
                }
            }
            Ok(c)
        }
        .await;
        let next = match result {
            Ok(commit) => Deployed {
                commit: Some(commit),
                checked_at,
                error: None,
            },
            Err(e) => {
                tracing::warn!(module = "update", "checking {url} for updates: {e}");
                Deployed {
                    commit: previous.and_then(|p| p.commit),
                    checked_at,
                    error: Some(e),
                }
            }
        };
        *self.deployed.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
    }

    /// Runs a build step in `dir`, its output into the restart log.
    async fn step(
        &self,
        dir: &Path,
        program: &str,
        args: &[String],
        path: &str,
    ) -> Result<(), JobFailed> {
        let command = std::iter::once(program)
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        self.restarts.log(&format!("$ {command}"));
        let failed = |e: String| JobFailed(format!("failed to run {program}: {e}"));
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .current_dir(dir)
            .env("PATH", path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut running = Running::spawn(&mut cmd).map_err(|e| failed(e.to_string()))?;
        let out = running.stdout.take();
        let err = running.stderr.take();
        let pipe = |r: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>| {
            let restarts = self.restarts.clone();
            async move {
                let Some(r) = r else { return };
                let mut lines = TextLines::new(tokio::io::BufReader::new(r));
                while let Some(l) = lines.next().await {
                    restarts.log(&l);
                }
            }
        };
        let run = async {
            let (_, _, code) = tokio::join!(
                pipe(out.map(|o| Box::new(o) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)),
                pipe(err.map(|o| Box::new(o) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)),
                running.wait()
            );
            code
        };
        let done = tokio::time::timeout(STEP_TIMEOUT, run).await;
        let Ok(code) = done else {
            // With the compilers it started, which would get in a retry's way.
            running.stop().await;
            return Err(JobFailed(format!("{program} took too long")));
        };
        running.ended();
        let code = code.map_err(|e| failed(e.to_string()))?;
        if !code.success() {
            return Err(JobFailed(format!(
                "`{command}` failed with exit status: {}",
                code.code().unwrap_or(-1)
            )));
        }
        Ok(())
    }

    async fn rebuild_and_restart(&self, rebuild: bool) -> Result<(), JobFailed> {
        let mut exe = self.c.exe.clone();
        if rebuild {
            let Some(src) = self.c.source_dir.clone() else {
                return Err(JobFailed("source checkout not found".into()));
            };
            let profile = self.profile().map_err(JobFailed)?;
            // Servers started from a desktop session may not have ~/.cargo/bin on PATH.
            let cargo_bin = self.c.home.join(".cargo/bin").display().to_string();
            let path = if Path::new(&cargo_bin).exists()
                && !self.c.path.split(':').any(|p| p == cargo_bin)
            {
                [self.c.path.as_str(), cargo_bin.as_str()]
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(":")
            } else {
                self.c.path.clone()
            };
            self.restarts.phase(RestartPhase::BuildingUi, None);
            let (pnpm, pre) = pnpm_command(&path, &src);
            let with = |more: &[&str]| -> Vec<String> {
                pre.iter()
                    .cloned()
                    .chain(more.iter().map(|s| (*s).to_owned()))
                    .collect()
            };
            self.step(
                &src,
                &pnpm,
                &with(&[
                    "install",
                    "--frozen-lockfile",
                    "--filter",
                    "huntaway-server...",
                    "--filter",
                    "huntaway-web...",
                ]),
                &path,
            )
            .await?;
            self.step(
                &src,
                &pnpm,
                &with(&["--filter", "huntaway-web", "run", "build"]),
                &path,
            )
            .await?;
            if src.join("rust/web/dist").is_dir() {
                let build = src.join("rust/web/build.sh").display().to_string();
                self.step(&src, &build, &[], &path).await?;
            } else {
                self.restarts.log(
                    "no rust/web/dist: the GPUI web build isn't rebuilt (rust/web/build.sh makes it; without it the React app is served at /)",
                );
            }
            self.restarts.phase(RestartPhase::BuildingServer, None);
            // The Rust server (rust/'s workspace) and the ia-shim its agents run under (the root's), in the profile
            // `bin/huntaway` runs. Each is built in its workspace's folder, which is where cargo takes its toolchain from.
            for (dir, package) in [
                (src.join("rust"), "huntaway-server"),
                (src.clone(), "ia-shim"),
            ] {
                let mut cargo = vec!["build"];
                if profile == "release" {
                    cargo.push("--release");
                }
                cargo.extend(["-p", package]);
                let cargo: Vec<String> = cargo.into_iter().map(str::to_owned).collect();
                self.step(&dir, "cargo", &cargo, &path).await?;
            }
            exe = Some(src.join("apps/server/bin/huntaway").display().to_string());
        }
        let Some(exe) = exe else {
            return Err(JobFailed(
                "not started by bin/huntaway, which execs for this server".into(),
            ));
        };
        Err(self.restarts.restart_into(&exe, &[]).await)
    }

    /// Restarts in place; with `rebuild`, after rebuilding from the source checkout.
    pub fn restart(self: &Arc<Self>, rebuild: bool) -> Result<(), RpcError> {
        if rebuild && self.c.source_dir.is_none() {
            return Err(RpcError::Unavailable {
                what: "rebuild".into(),
                reason: "source checkout not found; start the server with --source-dir".into(),
            });
        }
        if rebuild && let Err(reason) = self.profile() {
            return Err(RpcError::Unavailable {
                what: "rebuild".into(),
                reason,
            });
        }
        let me = self.clone();
        self.restarts
            .begin(async move { me.rebuild_and_restart(rebuild).await })
    }

    /// Whether the server runs the hub's `commit` already, or one after it.
    async fn runs_already(&self, dir: &Path, commit: &str) -> bool {
        match &self.running {
            None => false,
            Some(r) => is_ancestor(dir, commit, r).await,
        }
    }

    /// A job running already: say so before the checkout changes.
    fn not_busy(&self) -> Result<(), RpcError> {
        match self.restarts.current() {
            Some(j) if j.phase != RestartPhase::Failed => self.restarts.begin(async { Ok(()) }),
            _ => Ok(()),
        }
    }

    async fn update_from_bundle(
        self: &Arc<Self>,
        dir: &Path,
        branch: &str,
        commit: &str,
        bundle: &str,
    ) -> Result<UpdateResult, RpcError> {
        let current = branch_of(dir).await.unwrap_or_default();
        if current != branch {
            return Err(refuse(format!(
                "this host's checkout is on {current}, the hub's on {branch}"
            )));
        }
        if self.runs_already(dir, commit).await {
            return Ok(up_to_date());
        }
        // Before the checkout changes: a rebuild that wouldn't run what it builds isn't started.
        self.profile().map_err(refuse)?;
        self.not_busy()?;
        if dirty(dir).await {
            return Err(refuse("this host's checkout has uncommitted changes"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(bundle.trim())
            .map_err(|e| RpcError::invalid("bundle", format!("bad bundle: {e}")))?;
        let path = self.c.data_dir.join("incoming.bundle");
        std::fs::write(&path, bytes)
            .map_err(|e| refuse(format!("writing {}: {e}", path.display())))?;
        let fetched = git(
            dir,
            &[
                "fetch",
                "--quiet",
                &path.to_string_lossy(),
                &format!("refs/heads/{branch}:refs/remotes/hub/{branch}"),
            ],
            MINUTE,
        )
        .await;
        let _ = std::fs::remove_file(&path);
        if !fetched.ok {
            return Err(RpcError::invalid(
                "bundle",
                format!(
                    "fetching the hub's bundle failed: {}",
                    fetched.stderr.trim()
                ),
            ));
        }
        let merged = git(dir, &["merge", "--ff-only", commit], MINUTE).await;
        if !merged.ok {
            return Err(refuse(format!(
                "can't fast-forward to the hub's {branch}: {}",
                merged.stderr.trim()
            )));
        }
        self.restart(true)?;
        Ok(with_commit(commit))
    }

    async fn update_from_origin(
        self: &Arc<Self>,
        dir: &Path,
        commit: &str,
    ) -> Result<UpdateResult, RpcError> {
        if self.runs_already(dir, commit).await {
            return Ok(up_to_date());
        }
        let Some(branch) = branch_of(dir).await else {
            return Err(refuse("this host's checkout isn't on a branch"));
        };
        self.profile().map_err(refuse)?;
        self.not_busy()?;
        if dirty(dir).await {
            return Err(refuse("this host's checkout has uncommitted changes"));
        }
        let fetched = git(dir, &["fetch", "--quiet", "origin"], FETCH_TIMEOUT).await;
        if !fetched.ok {
            return Err(refuse(format!(
                "git fetch origin failed: {}",
                fetched.stderr.trim()
            )));
        }
        let upstream = format!("origin/{branch}");
        if !is_ancestor(dir, commit, &upstream).await {
            return Err(refuse(format!(
                "{} isn't on {upstream}; push it, or update this host by hand",
                &commit[..commit.len().min(7)]
            )));
        }
        if head(dir).await.as_deref() != Some(commit) {
            let merged = git(dir, &["merge", "--ff-only", commit], MINUTE).await;
            if !merged.ok {
                return Err(refuse(format!(
                    "can't fast-forward {branch}: {}",
                    merged.stderr.trim()
                )));
            }
        }
        self.restart(true)?;
        Ok(with_commit(commit))
    }

    /// A hub's Update (`admin.update`): its bundle, a commit from this host's origin, or the release it runs.
    pub async fn update(
        self: &Arc<Self>,
        request: UpdateRequest,
    ) -> Result<UpdateResult, RpcError> {
        let no_checkout =
            || refuse("this host isn't running from a source checkout; update it by hand");
        if self.updates_from == Some(UpdatesFrom::Releases) {
            let Some(version) = &request.version else {
                return Err(RpcError::invalid(
                    "version",
                    "this host updates from releases, and the board didn't say which version it runs",
                ));
            };
            return self.releases.update_from_hub(version).await;
        }
        let commit = request
            .commit
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let Some(src) = self.c.source_dir.clone() else {
            return Err(no_checkout());
        };
        if commit.is_empty() {
            return Err(RpcError::invalid(
                "commit",
                "the board runs a release rather than a checkout, so it can't say which commit to update this host to",
            ));
        }
        match (&request.bundle, &request.branch) {
            (Some(bundle), Some(branch)) => {
                self.update_from_bundle(&src, branch, &commit, bundle).await
            }
            _ => self.update_from_origin(&src, &commit).await,
        }
    }

    /// The checkout's branch and commit, as a git bundle (base64) of the commits after `since` when it's an ancestor;
    /// the commit alone when the bundle is over [`MAX_BUNDLE`]. A host takes that too, and fetches the commit from its
    /// own origin, or says that it isn't there and to push it or update the host by hand.
    async fn bundle_since(
        &self,
        dir: &Path,
        since: Option<&str>,
    ) -> Result<UpdateRequest, RpcError> {
        let _held = self.bundling.lock().await;
        let Some(branch) = branch_of(dir).await else {
            return Err(refuse("the hub's checkout isn't on a branch"));
        };
        let Some(commit) = head(dir).await else {
            return Err(refuse("can't read the hub's commit"));
        };
        let mut revs = vec![branch.clone()];
        if let Some(s) = since
            && s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && s != commit
            && is_ancestor(dir, s, &commit).await
        {
            revs.push(format!("^{s}"));
        }
        let path = self.c.data_dir.join("outgoing.bundle");
        let p = path.to_string_lossy().into_owned();
        let mut args = vec!["bundle", "create", p.as_str()];
        args.extend(revs.iter().map(String::as_str));
        let made = git(dir, &args, MINUTE).await;
        if !made.ok {
            return Err(refuse(format!("git bundle failed: {}", made.stderr.trim())));
        }
        let size = std::fs::metadata(&path).map(|m| m.len());
        let bytes = match size {
            Ok(n) if n > MAX_BUNDLE => Ok(None),
            Ok(_) => std::fs::read(&path).map(Some),
            Err(e) => Err(e),
        };
        let _ = std::fs::remove_file(&path);
        let bytes = bytes.map_err(|e| refuse(format!("reading {}: {e}", path.display())))?;
        if bytes.is_none() {
            tracing::info!(
                module = "update",
                "the update to {} is too large to send: the host is told to fetch it from its origin",
                commit.get(..7).unwrap_or(&commit)
            );
        }
        Ok(UpdateRequest {
            commit: Some(commit),
            branch: bytes.is_some().then_some(branch),
            bundle: bytes.map(|b| base64::engine::general_purpose::STANDARD.encode(b)),
            version: Some(self.c.version.clone()),
        })
    }

    /// What this host, as a hub, sends a linked host that runs `host_commit` to update it.
    pub async fn body_for(&self, host_commit: Option<&str>) -> Result<UpdateRequest, RpcError> {
        if let Some(src) = &self.c.source_dir {
            return self.bundle_since(src, host_commit).await;
        }
        if let Some(r) = &self.running {
            return Ok(UpdateRequest {
                commit: Some(r.clone()),
                bundle: None,
                branch: None,
                version: Some(self.c.version.clone()),
            });
        }
        if self.updates_from == Some(UpdatesFrom::Releases) {
            return Ok(UpdateRequest {
                commit: None,
                bundle: None,
                branch: None,
                version: Some(self.c.version.clone()),
            });
        }
        Err(refuse(
            "this hub doesn't know which commit it runs (set HUNTAWAY_COMMIT)",
        ))
    }

    /// `--update-from`'s loop: the deployment asked every 5 minutes.
    pub fn spawn(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        let url = self.c.update_from.clone()?;
        if self.c.source_dir.is_none() {
            tracing::warn!(
                module = "update",
                "--update-from needs a source checkout to update; ignoring it"
            );
            return None;
        }
        tracing::info!(module = "update", "following the commit deployed at {url}");
        let me = self.clone();
        Some(tokio::spawn(async move {
            loop {
                me.check_deployed().await;
                tokio::time::sleep(DEPLOYED_EVERY).await;
            }
        }))
    }
}

fn up_to_date() -> UpdateResult {
    UpdateResult {
        ok: lit::True,
        up_to_date: Some(true),
        commit: None,
        version: None,
    }
}

#[cfg(test)]
#[path = "updater_tests.rs"]
mod tests;

fn with_commit(commit: &str) -> UpdateResult {
    UpdateResult {
        ok: lit::True,
        up_to_date: None,
        commit: Some(commit.to_owned()),
        version: None,
    }
}
