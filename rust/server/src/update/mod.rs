//! What this server runs and what it could: started again, rebuilt from its checkout, updated by the board that it is a
//! host of, or from GitHub releases (`releases`); and run as a service (`service`).

mod github;
mod installed;
pub mod releases;
pub mod restarts;
mod semver;
pub mod service;

use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

use crate::app::App;
use crate::contract::types::{Deployed, RestartJob, RestartPhase, ServerStatus, UpdateRequest, UpdateResult, UpdatesFrom};
use crate::error::{Error, Res, invalid, unavailable};
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::proc::{Group, Out, code, on_path, proc};
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::{info, warn};

const FOLLOW: Duration = Duration::from_secs(5 * 60);

pub struct State {
    boot: String,
    started_at: String,
    job: Mutex<Option<RestartJob>>,
    /// What the server of `--update-from` runs.
    deployed: Mutex<Option<Deployed>>,
    asking: tokio::sync::Mutex<()>,
    bundling: tokio::sync::Mutex<()>,
    releases: releases::State,
    /// What it would have become.
    #[cfg(test)]
    pub became: Mutex<Vec<restarts::Next>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            boot: uuid(),
            started_at: time::now(),
            job: Mutex::default(),
            deployed: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
            bundling: tokio::sync::Mutex::default(),
            releases: releases::State::default(),
            #[cfg(test)]
            became: Mutex::default(),
        }
    }
}

fn refuse(why: impl Into<String>) -> Error {
    unavailable("update", why)
}

/// The checkout this server runs from.
struct Checkout<'a>(&'a str);
impl Checkout<'_> {
    async fn try_git(&self, args: &[&str], limit: u64) -> Out {
        let run = proc("git").args(args.iter().copied()).cwd(self.0).limit(Duration::from_secs(limit)).run().await;
        run.unwrap_or_else(|why| Out { code: 1, stdout: String::new(), stderr: why })
    }
    async fn line(&self, args: &[&str]) -> Option<String> {
        Some(self.try_git(args, 60).await).filter(Out::ok).map(|o| o.stdout.trim().to_owned())
    }
    async fn head(&self) -> Option<String> {
        self.line(&["rev-parse", "HEAD"]).await
    }
    async fn branch(&self) -> Option<String> {
        self.line(&["symbolic-ref", "--short", "HEAD"]).await
    }
    async fn is_dirty(&self) -> bool {
        !self.try_git(&["status", "--porcelain", "--untracked-files=no"], 60).await.stdout.trim().is_empty()
    }
    async fn is_ancestor(&self, a: &str, b: &str) -> bool {
        self.try_git(&["merge-base", "--is-ancestor", a, b], 60).await.ok()
    }
    async fn log(&self, from: &str, to: &str) -> Vec<String> {
        let out = self.try_git(&["log", "--format=%h %s", "-n", "30", &format!("{from}..{to}")], 60).await;
        out.stdout.lines().map(str::to_owned).collect()
    }
    async fn fetch(&self) -> Result<(), String> {
        let out = self.try_git(&["fetch", "--quiet", "origin"], 120).await;
        if out.ok() { Ok(()) } else { Err(format!("git fetch origin failed: {}", out.stderr.trim())) }
    }
}

pub async fn status(app: &App) -> Res<ServerStatus> {
    let (config, running) = (&app.config, app.about.health.commit.clone());
    #[expect(clippy::cast_precision_loss, reason = "runs, of which there are a few")]
    let running_agents = app.read(|c| crate::runs::run::active(c))?.len() as f64;
    let mut status = ServerStatus {
        boot_id: app.update.boot.clone(),
        started_at: app.update.started_at.clone(),
        version: config.version.clone(),
        updates_from: app.about.updates_from,
        source_dir: config.source_dir.clone(),
        running_commit: running.clone(),
        running_agents,
        restart: restarts::current(app),
        release: releases::status(app),
        service: service::status(config, config.port),
        ..ServerStatus::default()
    };
    let Some(src) = config.source_dir.as_deref().map(Checkout) else { return Ok(status) };
    let head = src.head().await;
    status.new_commits = Some(match (&running, &head) {
        (Some(running), Some(head)) if running != head => src.log(running, head).await,
        _ => vec![],
    });
    status.source_commit = head;
    status.source_branch = src.branch().await;
    status.dirty = Some(src.is_dirty().await);
    if config.update_from.is_some() {
        status.update_from.clone_from(&config.update_from);
        status.deployed = held(&app.update.deployed).clone();
        let commit = status.deployed.as_ref().and_then(|d| d.commit.clone());
        status.deployed_commits = Some(match (&running, &commit) {
            (Some(running), Some(commit)) if running != commit && src.is_ancestor(running, commit).await => src.log(running, commit).await,
            _ => vec![],
        });
    }
    Ok(status)
}

async fn ask_deployed(app: &App, url: &str, src: &Checkout<'_>) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Health {
        #[serde(default)]
        commit: Option<String>,
    }
    let health = format!("{url}/api/health");
    let said = |e: reqwest::Error| crate::error::request(&e);
    let answer = app.http.get(&health).timeout(Duration::from_secs(15)).send().await.map_err(said)?;
    if !answer.status().is_success() {
        return Err(format!("HTTP status {} for url ({health})", answer.status().as_u16()));
    }
    let commit = answer.json::<Health>().await.map_err(said)?.commit.as_deref().and_then(some);
    let commit = commit.ok_or_else(|| format!("{url} doesn't say which commit it runs (HUNTAWAY_COMMIT, without a checkout)"))?;
    let object = format!("{commit}^{{commit}}");
    let has = async || src.try_git(&["cat-file", "-e", &object], 60).await.ok();
    if app.about.health.commit.as_ref() != Some(&commit) && !has().await {
        src.fetch().await?;
        if !has().await {
            return Err(format!("{url} runs {}, which isn't on this checkout's origin", short(&commit)));
        }
    }
    Ok(commit)
}
fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// Asks the server that this one follows which commit it runs.
pub async fn check_deployed(app: &App) {
    let (Some(url), Some(src)) = (&app.config.update_from, &app.config.source_dir) else { return };
    let _one = app.update.asking.lock().await;
    let checked_at = time::now();
    let asked = ask_deployed(app, url, &Checkout(src)).await;
    if let Err(why) = &asked {
        warn!("update", "checking {url} for updates: {why}");
    }
    let mut deployed = held(&app.update.deployed);
    *deployed = Some(match asked {
        Ok(commit) => Deployed { commit: Some(commit), checked_at, error: None },
        Err(why) => Deployed { commit: deployed.take().and_then(|d| d.commit), checked_at, error: Some(why) },
    });
}
pub async fn following(app: App) -> Res<()> {
    let Some(url) = &app.config.update_from else { return Ok(()) };
    if app.config.source_dir.is_none() {
        warn!("update", "--update-from needs a source checkout to update; ignoring it");
        return Ok(());
    }
    info!("update", "following the commit deployed at {url}");
    loop {
        check_deployed(&app).await;
        tokio::time::sleep(FOLLOW).await;
    }
}

async fn each_line(pipe: Option<impl AsyncRead + Unpin>, app: &App) {
    let Some(pipe) = pipe else { return };
    let mut lines = BufReader::new(pipe).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        restarts::log(app, String::from_utf8_lossy(&line).trim_end_matches('\r'));
    }
}
/// One command of a rebuild, with what it prints in the log.
async fn step(app: &App, src: &str, path: &str, program: &str, args: &[&str]) -> Result<(), String> {
    let command = [&[program], args].concat().join(" ");
    restarts::log(app, &format!("$ {command}"));
    let failed = |e: std::io::Error| format!("failed to run {program}: {e}");
    let mut run = proc(program).args(args.iter().copied()).cwd(src).env("PATH", path).command();
    let mut child = run.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn().map_err(failed)?;
    let _group = Group::of(child.id());
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let all = async { tokio::join!(each_line(out, app), each_line(err, app), child.wait()).2 };
    let status = tokio::time::timeout(Duration::from_secs(30 * 60), all).await.map_err(|_| format!("{program} took too long"))?.map_err(failed)?;
    if status.success() { Ok(()) } else { Err(format!("`{command}` failed with exit status: {}", code(status))) }
}

/// The pnpm there is, else the one the checkout names, by npx.
fn pnpm(path: &str, src: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Package {
        #[serde(rename = "packageManager")]
        manager: Option<String>,
    }
    if on_path(path, "pnpm") {
        return vec!["pnpm".into()];
    }
    let package = std::fs::read_to_string(format!("{src}/package.json")).ok().and_then(|text| json::from_str::<Package>(&text).ok());
    let pinned = package.and_then(|p| p.manager).unwrap_or_else(|| "pnpm".into());
    vec!["npx".into(), "--yes".into(), pinned.split('+').next().unwrap_or("pnpm").to_owned()]
}

/// Builds the UI and the server of the checkout: the program it makes.
async fn rebuild(app: &App, src: &str) -> Result<String, String> {
    let (own, cargo) = (&app.config.path, format!("{}/.cargo/bin", app.config.home));
    let is_missing = std::path::Path::new(&cargo).exists() && !own.split(':').any(|d| d == cargo);
    let path = if is_missing { [own.as_str(), &cargo].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(":") } else { own.clone() };
    let pnpm = pnpm(&path, src);
    let with = |args: &[&'static str]| pnpm[1..].iter().map(String::as_str).chain(args.iter().copied()).map(str::to_owned).collect::<Vec<_>>();
    let run = async |program: &str, args: Vec<String>| step(app, src, &path, program, &args.iter().map(String::as_str).collect::<Vec<_>>()).await;
    restarts::phase(app, RestartPhase::BuildingUi, None);
    run(&pnpm[0], with(&["install", "--frozen-lockfile", "--filter", "huntaway-server...", "--filter", "huntaway-web..."])).await?;
    run(&pnpm[0], with(&["--filter", "huntaway-web", "run", "build"])).await?;
    restarts::phase(app, RestartPhase::BuildingServer, None);
    let args = ["build", "--release", "--target-dir", "target", "-p", "huntaway-server", "-p", "ia-shim"];
    run("cargo", args.map(str::to_owned).to_vec()).await?;
    Ok(format!("{src}/target/release/huntaway"))
}

pub fn restart(app: &App, with_build: bool) -> Res<()> {
    if with_build && app.config.source_dir.is_none() {
        return Err(unavailable("rebuild", "source checkout not found; start the server with --source-dir"));
    }
    let own = app.clone();
    restarts::begin(app, async move {
        let exe = match &own.config.source_dir {
            Some(src) if with_build => rebuild(&own, src).await?,
            _ => own.config.exe.clone(),
        };
        Err(restarts::restart_into(&own, &exe, vec![]).await)
    })
}

/// The board this is a host of has it go to what that runs.
pub async fn update(app: &App, request: &UpdateRequest) -> Res<UpdateResult> {
    if app.about.updates_from == Some(UpdatesFrom::Releases) {
        let version =
            request.version.as_deref().ok_or_else(|| invalid("version", "this host updates from releases, and the board didn't say which version it runs"))?;
        return releases::update_to(app, version).await;
    }
    let Some(dir) = &app.config.source_dir else { return Err(refuse("this host isn't running from a source checkout; update it by hand")) };
    let src = Checkout(dir);
    let commit = request
        .commit
        .as_deref()
        .and_then(some)
        .ok_or_else(|| invalid("commit", "the board runs a release rather than a checkout, so it can't say which commit to update this host to"))?;
    let bundled = request.bundle.as_deref().zip(request.branch.as_deref());
    let current = src.branch().await;
    if let Some((_, branch)) = bundled
        && current.as_deref() != Some(branch)
    {
        return Err(refuse(format!("this host's checkout is on {}, the hub's on {branch}", current.unwrap_or_default())));
    }
    if let Some(running) = &app.about.health.commit
        && src.is_ancestor(&commit, running).await
    {
        return Ok(UpdateResult { ok: true, up_to_date: Some(true), ..UpdateResult::default() });
    }
    let branch = current.ok_or_else(|| refuse("this host's checkout isn't on a branch"))?;
    restarts::is_free(app)?;
    if src.is_dirty().await {
        return Err(refuse("this host's checkout has uncommitted changes"));
    }
    if let Some((bundle, _)) = bundled {
        let bytes = BASE64_STANDARD.decode(bundle.trim()).map_err(|e| invalid("bundle", format!("bad bundle: {e}")))?;
        let file = app.dir.file("incoming.bundle");
        std::fs::write(&file, bytes).map_err(|e| refuse(format!("writing {}: {e}", file.display())))?;
        let refs = format!("refs/heads/{branch}:refs/remotes/hub/{branch}");
        let fetched = src.try_git(&["fetch", "--quiet", &file.to_string_lossy(), &refs], 60).await;
        let _ = std::fs::remove_file(&file);
        if !fetched.ok() {
            return Err(invalid("bundle", format!("fetching the hub's bundle failed: {}", fetched.stderr.trim())));
        }
    } else {
        src.fetch().await.map_err(refuse)?;
        if !src.is_ancestor(&commit, &format!("origin/{branch}")).await {
            return Err(refuse(format!("{} isn't on origin/{branch}; push it, or update this host by hand", short(&commit))));
        }
    }
    if src.head().await.as_ref() != Some(&commit) {
        let merged = src.try_git(&["merge", "--ff-only", &commit], 60).await;
        if !merged.ok() {
            let to = if bundled.is_some() { format!("to the hub's {branch}") } else { branch };
            return Err(refuse(format!("can't fast-forward {to}: {}", merged.stderr.trim())));
        }
    }
    restart(app, true)?;
    Ok(UpdateResult { ok: true, commit: Some(commit), ..UpdateResult::default() })
}

/// What a host that runs this commit is to be asked for, to go to what this server runs.
pub async fn request_for(app: &App, host_commit: Option<&str>) -> Res<UpdateRequest> {
    let version = Some(app.config.version.clone());
    let Some(dir) = &app.config.source_dir else {
        return match (&app.about.health.commit, app.about.updates_from) {
            (Some(commit), _) => Ok(UpdateRequest { commit: Some(commit.clone()), version, ..UpdateRequest::default() }),
            (None, Some(UpdatesFrom::Releases)) => Ok(UpdateRequest { version, ..UpdateRequest::default() }),
            _ => Err(refuse("this hub doesn't know which commit it runs (set HUNTAWAY_COMMIT)")),
        };
    };
    let src = Checkout(dir);
    let _one = app.update.bundling.lock().await;
    let branch = src.branch().await.ok_or_else(|| refuse("the hub's checkout isn't on a branch"))?;
    let commit = src.head().await.ok_or_else(|| refuse("can't read the hub's commit"))?;
    let file = app.dir.file("outgoing.bundle");
    let path = file.to_string_lossy().into_owned();
    let mut args = vec!["bundle", "create", &path, &branch];
    let is_commit = |c: &&str| c.len() == 40 && c.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let has = match host_commit.filter(is_commit).filter(|c| *c != commit) {
        Some(theirs) if src.is_ancestor(theirs, &commit).await => Some(format!("^{theirs}")),
        _ => None,
    };
    args.extend(has.as_deref());
    let made = src.try_git(&args, 60).await;
    if !made.ok() {
        return Err(refuse(format!("git bundle failed: {}", made.stderr.trim())));
    }
    let bytes = std::fs::read(&file);
    let _ = std::fs::remove_file(&file);
    let bundle = BASE64_STANDARD.encode(bytes.map_err(|e| refuse(format!("reading {path}: {e}")))?);
    Ok(UpdateRequest { commit: Some(commit), bundle: Some(bundle), branch: Some(branch), version })
}

#[cfg(test)]
mod tests;
