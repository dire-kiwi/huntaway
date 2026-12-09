//! Updating the app's own package (apps/desktop/src/main/shellUpdate.ts, HA-68; docs/plan/rust/02-ui.md, The desktop
//! app): the release to install, its package, the download checked against its sha256 digest, unpacked and swapped
//! in place of the running app, then the new app started and the old one put back if it doesn't.
//!
//! Which release: the one the board's server found (its `admin.status`, which honours "Include prereleases"), once it
//! is newer than this app. The Electron app also waits for that release's shell stamp to differ from its own; this app
//! has no frame apart from the rest, so every newer release is a new app. Nothing comes from the page.
//!
//! The package: `huntaway-desktop-<version>-<os>-<arch>.tar.gz` of release `v<version>`, as GitHub's API lists it, with
//! the sha256 digest GitHub gives (the download is checked against it, and refused without one). It has one top folder:
//! on Linux the app's folder (`huntaway-desktop` with the server beside it, `build.json` saying its version), on macOS
//! `Huntaway.app` (the same files in `Contents/MacOS`). scripts/package-desktop.sh makes it.
//!
//! Where: the folder the app runs from (or its `.app`), replaced as a whole. The download and the unpacked folder go in a
//! new private folder beside it (the same file system, for the renames); the new app must answer `--version` with the
//! release's version before anything is moved; then the running app's folder is renamed to `.<name>.previous` and the
//! new one into its place, so a failure at any step before leaves the old app as it was. An app whose folder can't be
//! written (installed by a package manager into /usr or /opt) doesn't update itself: the board says to download it.
//!
//! Then [`relaunch`]: the new app is started and has 30 seconds to open its first window (it says so through the file
//! `HUNTAWAY_DESKTOP_UPDATE_READY` names); if it exits first or doesn't, it is stopped and the old folder put back.

#[doc(hidden)]
pub mod fake;
pub mod relaunch;
pub mod shell;
#[cfg(test)]
mod tests;

use std::cmp::Ordering;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The repository whose releases the app follows, unless `HUNTAWAY_RELEASE_UPDATES` says otherwise.
pub const REPO: &str = "dire-kiwi/huntaway";
/// GitHub's API, unless `HUNTAWAY_RELEASE_API` says otherwise (tests point it at a fake).
pub const API: &str = "https://api.github.com";
/// The app's binary.
pub const EXE: &str = "huntaway-desktop";
const USER_AGENT: &str = "huntaway-desktop";

// ---------------------------------------------------------------------------------------------------------------------
// Versions (apps/desktop/src/shared/versions.ts)

/// `v` as (major, minor, patch, prerelease identifiers), or None when it isn't semver.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64, Vec<String>)> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = v.split_once('+').map_or(v, |(a, _)| a);
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let mut parts = core.split('.');
    let mut num = || -> Option<u64> {
        let p = parts.next()?;
        (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    };
    let (major, minor, patch) = (num()?, num()?, num()?);
    if parts.next().is_some() {
        return None;
    }
    let pre: Vec<String> = match pre {
        None => vec![],
        Some(p) => {
            let ids: Vec<String> = p.split('.').map(str::to_owned).collect();
            let ok = |s: &String| {
                !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            };
            if !ids.iter().all(ok) {
                return None;
            }
            ids
        }
    };
    Some((major, minor, patch, pre))
}

/// Semver precedence of two versions, or None when either isn't semver. 1.0.0-rc.1 < 1.0.0.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (x, y) = (parse_version(a)?, parse_version(b)?);
    let core = (x.0, x.1, x.2).cmp(&(y.0, y.1, y.2));
    if core != Ordering::Equal {
        return Some(core);
    }
    let (p, q) = (&x.3, &y.3);
    // A release is above its prereleases.
    if p.is_empty() || q.is_empty() {
        return Some(q.len().cmp(&p.len()));
    }
    for (s, t) in p.iter().zip(q) {
        if s == t {
            continue;
        }
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        return Some(match (digits(s), digits(t)) {
            // Numeric identifiers compare as numbers, and below alphanumeric ones.
            (true, true) => s
                .parse::<u128>()
                .unwrap_or(0)
                .cmp(&t.parse::<u128>().unwrap_or(0)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => s.cmp(t),
        });
    }
    Some(p.len().cmp(&q.len()))
}

/// `<os>-<arch>` as a release's asset names have it (`linux-x64`, `mac-arm64`).
pub fn asset_platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "mac",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// The app's package in release `version` for `platform`.
pub fn asset_name(version: &str, platform: &str) -> String {
    format!("{EXE}-{version}-{platform}.tar.gz")
}

/// This app's version: `build.json`'s beside its binary (a release package's), else the crate's.
pub fn app_version(exe_dir: Option<&Path>) -> String {
    exe_dir
        .and_then(|d| std::fs::read_to_string(d.join("build.json")).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["version"].as_str().map(str::to_owned))
        .filter(|v| parse_version(v).is_some())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

// ---------------------------------------------------------------------------------------------------------------------
// How the app is installed

/// How the app's files are laid out, for replacing them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Linux: the folder the binary is in.
    Folder,
    /// macOS: the `.app` the binary is in (`Contents/MacOS`).
    MacApp,
}

/// A release package's app: what is replaced on an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub kind: Kind,
    /// The folder (or `.app`) that is replaced.
    pub root: PathBuf,
    /// The binary, relative to `root`.
    pub exe: PathBuf,
}

impl Install {
    /// The package `exe` (this binary) runs from: one with `build.json` and the server's `huntaway` beside it, as a
    /// release's has (so no folder that merely holds the binary is ever replaced). None for a build in a checkout.
    pub fn of(exe: &Path) -> Option<Install> {
        let dir = exe.parent()?;
        if !PACKAGE_FILES.iter().all(|f| dir.join(f).is_file()) {
            return None;
        }
        let name = PathBuf::from(exe.file_name()?);
        let bundle = dir
            .strip_suffix_components(&["Contents", "MacOS"])
            .filter(|b| b.extension().is_some_and(|e| e == "app"));
        Some(match bundle {
            Some(b) => Install {
                kind: Kind::MacApp,
                root: b,
                exe: Path::new("Contents/MacOS").join(name),
            },
            None => Install {
                kind: Kind::Folder,
                root: dir.to_path_buf(),
                exe: name,
            },
        })
    }

    /// The install kind the board's notice names (`folder`, `app`).
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            Kind::Folder => "folder",
            Kind::MacApp => "app",
        }
    }

    /// The binary.
    pub fn exe_path(&self) -> PathBuf {
        self.root.join(&self.exe)
    }

    fn parent(&self) -> &Path {
        self.root.parent().unwrap_or(Path::new("/"))
    }

    fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| EXE.into())
    }

    /// Where the running app's files go while the new one starts.
    pub fn backup(&self) -> PathBuf {
        self.parent().join(format!(".{}.previous", self.name()))
    }

    /// Whether the app can replace itself: the folder its folder is in is writable by this user.
    pub fn writable(&self) -> Result<(), String> {
        let dir = self.parent();
        if writable(dir) {
            Ok(())
        } else {
            Err(format!(
                "The app can't replace itself: {} isn't writable by you. {YOURSELF}",
                dir.display()
            ))
        }
    }
}

/// What a package has beside the app's binary.
const PACKAGE_FILES: [&str; 2] = ["build.json", "huntaway"];

const YOURSELF: &str =
    "Download the new version from the release's page and put it in place yourself.";

fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: access(2) on a NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

trait StripComponents {
    fn strip_suffix_components(&self, suffix: &[&str]) -> Option<PathBuf>;
}

impl StripComponents for Path {
    /// The path without its last components when they are `suffix`.
    fn strip_suffix_components(&self, suffix: &[&str]) -> Option<PathBuf> {
        let mut p = self;
        for s in suffix.iter().rev() {
            if p.file_name()? != *s {
                return None;
            }
            p = p.parent()?;
        }
        Some(p.to_path_buf())
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The release

/// What the update reports as it goes (`{phase, version, bytes, total}`, as the board's notice reads it).
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Checking,
    Downloading {
        version: String,
        bytes: u64,
        total: u64,
    },
    Restarting {
        version: String,
    },
}

impl Progress {
    pub fn to_json(&self) -> Value {
        match self {
            Progress::Checking => json!({"phase": "checking"}),
            Progress::Downloading {
                version,
                bytes,
                total,
            } => {
                json!({"phase": "downloading", "version": version, "bytes": bytes, "total": total})
            }
            Progress::Restarting { version } => json!({"phase": "restarting", "version": version}),
        }
    }
}

/// The release to install, from the server's release status (`admin.status`): the latest release its check found, once
/// that is newer than this app (`current`). Otherwise why there's nothing to install.
pub fn release_of(status: &Value, current: &str) -> Result<String, String> {
    let Some(version) = status["release"]["latest"]["version"].as_str() else {
        return Err(
            "The server hasn't found a release yet. Check for updates in Settings → Server first."
                .into(),
        );
    };
    if !current.is_empty() && compare_versions(version, current) != Some(Ordering::Greater) {
        return Err(format!(
            "This app (v{current}) isn't older than v{version}, so there's nothing to install."
        ));
    }
    Ok(version.to_owned())
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .user_agent(USER_AGENT)
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())
}

/// The release to install, as the server at `base` (with its `token`) reports it ([`release_of`]).
pub fn latest_release(base: &str, token: &str, current: &str) -> Result<String, String> {
    let asking = "Couldn't ask the server which release is the latest";
    let request = huntaway_client::wire::ClientMessage::Request {
        id: 0,
        tag: "admin.status".into(),
        payload: Value::Null,
        headers: (!token.is_empty())
            .then(|| ("authorization".to_owned(), format!("Bearer {token}")))
            .into_iter()
            .collect(),
    };
    let url = format!("{}/api/rpc", base.trim_end_matches('/'));
    let res = client(Duration::from_secs(10))?
        .post(&url)
        .header("content-type", "application/ndjson")
        .body(request.to_line())
        .send()
        .map_err(|e| {
            if e.is_timeout() {
                format!("{asking}: it didn't answer in time.")
            } else {
                format!("{asking}: {e}")
            }
        })?;
    let status = res.status();
    let text = res.text().map_err(|e| format!("{asking}: {e}"))?;
    if !status.is_success() {
        return Err(format!("{asking}: it answered {status}."));
    }
    let mut value = None;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        use huntaway_protocol::envelope::FromServer;
        match huntaway_protocol::json_text::from_str::<FromServer>(line) {
            Ok(FromServer::Exit { exit, .. }) => {
                value = Some(
                    huntaway_client::wire::exit_result(exit)
                        .map_err(|e| format!("{asking}: {e}"))?,
                );
                break;
            }
            Ok(FromServer::Defect { defect }) => return Err(format!("{asking}: {defect}")),
            _ => {}
        }
    }
    let status = value.ok_or_else(|| format!("{asking}: its answer had no result."))?;
    release_of(&status, current)
}

/// A package of a release: its asset's name, download URL, size and sha256 (hex).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// What GitHub answered when it wasn't a success: the rate limit, or its message.
fn refusal(res: reqwest::blocking::Response, what: &str) -> String {
    let status = res.status();
    let header = |k: &str| {
        res.headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    if (status.as_u16() == 403 || status.as_u16() == 429)
        && header("x-ratelimit-remaining").as_deref() == Some("0")
    {
        let at = header("x-ratelimit-reset")
            .and_then(|r| r.parse::<i64>().ok())
            .filter(|&r| r > 0)
            .map(|r| format!(" until {}", local_time(r)))
            .unwrap_or_default();
        return format!("GitHub's rate limit for this address is used up{at}.");
    }
    let message = res
        .text()
        .ok()
        .and_then(|t| huntaway_protocol::json_text::from_str::<Value>(&t).ok())
        .and_then(|v| v["message"].as_str().map(str::to_owned))
        .filter(|m| !m.is_empty());
    format!(
        "{what}: GitHub answered {}{}",
        status.as_u16(),
        message.map(|m| format!(": {m}")).unwrap_or_default()
    )
}

/// A Unix time as the local time of day (`14:05:09`).
fn local_time(secs: i64) -> String {
    let t = secs as libc::time_t;
    // SAFETY: localtime_r into a zeroed struct we own.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

/// The package for `platform` in release `version` of `repo`, from GitHub's API at `api`. It must have a sha256
/// digest, which the download is checked against.
pub fn find_package(
    api: &str,
    repo: &str,
    version: &str,
    platform: &str,
) -> Result<Package, String> {
    let name = asset_name(version, platform);
    let http = client(Duration::from_secs(30))?;
    let mut release: Option<Value> = None;
    // Release tags have a v; one without would be found too.
    for tag in [format!("v{version}"), version.to_owned()] {
        let url = format!(
            "{}/repos/{repo}/releases/tags/{}",
            api.trim_end_matches('/'),
            encode(&tag)
        );
        let res = http
            .get(&url)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .send()
            .map_err(|e| {
                if e.is_timeout() {
                    format!(
                        "Couldn't reach GitHub for release v{version}: it didn't answer in time."
                    )
                } else {
                    format!("Couldn't reach GitHub for release v{version}: {e}")
                }
            })?;
        if res.status().as_u16() == 404 {
            continue;
        }
        if !res.status().is_success() {
            return Err(refusal(res, &format!("Couldn't read release v{version}")));
        }
        release = Some(
            res.text()
                .ok()
                .and_then(|t| huntaway_protocol::json_text::from_str::<Value>(&t).ok())
                .filter(Value::is_object)
                .ok_or_else(|| {
                    format!("Couldn't read release v{version}: GitHub's answer isn't a release.")
                })?,
        );
        break;
    }
    let Some(release) = release else {
        return Err(format!("GitHub has no release v{version} in {repo}."));
    };
    let asset = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str() == Some(name.as_str()))
        .ok_or_else(|| format!("Release v{version} has no {name}."))?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| {
            format!("GitHub gives no sha256 digest for {name}, so its download can't be checked.")
        })?;
    Ok(Package {
        url: asset["browser_download_url"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        size: asset["size"].as_u64().unwrap_or(0),
        name,
        sha256,
    })
}

/// A URL path segment, percent-encoded.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn base_name(url: &str) -> &str {
    url.rsplit('/').next().unwrap_or(url)
}

/// Downloads `url` into `file` (created here, never through something already at that path), checking its sha256
/// against `sha256`. Reports `on_progress(bytes, total)` (total 0 when unknown). On a failure the file is removed.
pub fn download(
    url: &str,
    file: &Path,
    sha256: &str,
    size: u64,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let where_ = file
        .parent()
        .unwrap_or(Path::new("/"))
        .display()
        .to_string();
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(file)
        .map_err(|e| format!("Couldn't save the download in {where_}: {e}"))?;
    let result = (|| {
        let name = base_name(url);
        let cut_off = |why: String| format!("The download of {name} was cut off: {why}");
        let mut res = client(Duration::from_secs(30 * 60))?
            .get(url)
            .send()
            .map_err(|e| format!("Couldn't download {name}: {e}"))?;
        if !res.status().is_success() {
            return Err(format!(
                "Couldn't download the package: {url} answered {}.",
                res.status().as_u16()
            ));
        }
        let total = res.content_length().filter(|&n| n > 0).unwrap_or(size);
        let mut hash = Sha256::new();
        let mut bytes = 0u64;
        let mut buf = vec![0u8; 256 * 1024];
        on_progress(0, total);
        loop {
            let n = match res.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(cut_off(if e.to_string().contains("timed out") {
                        "it took more than 30 minutes.".into()
                    } else {
                        e.to_string()
                    }));
                }
            };
            out.write_all(&buf[..n])
                .map_err(|e| format!("Couldn't save the download in {where_}: {e}"))?;
            hash.update(&buf[..n]);
            bytes += n as u64;
            on_progress(bytes, total);
        }
        if total > 0 && bytes < total {
            return Err(cut_off(format!("{bytes} of {total} bytes.")));
        }
        out.flush()
            .map_err(|e| format!("Couldn't save the download in {where_}: {e}"))?;
        let got = hex(&hash.finalize());
        if got != sha256 {
            return Err(format!(
                "The download of {name} doesn't match its sha256 digest (got {got}, expected {sha256})."
            ));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(file);
    }
    result
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Runs `tar` with `args`, its output.
fn tar(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new("tar")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "tar failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Why a package's entries (`tar -t`'s lines) can't be unpacked, or its one top folder.
pub fn check_entries(listing: &str) -> Result<String, String> {
    let mut top: Option<&str> = None;
    for line in listing.lines().filter(|l| !l.is_empty()) {
        let path = line.trim_end_matches('/');
        let first = path.split('/').next().unwrap_or_default();
        if line.starts_with('/') || path.split('/').any(|c| c == "..") || first.is_empty() {
            return Err(format!(
                "The package has an entry outside its folder: {line}"
            ));
        }
        match top {
            None => top = Some(first),
            Some(t) if t != first => {
                return Err(format!(
                    "The package has more than one top folder ({t}, {first})."
                ));
            }
            _ => {}
        }
    }
    top.map(str::to_owned)
        .ok_or_else(|| "The package is empty.".to_owned())
}

/// Why a package's long listing (`tar -tv`'s lines) has something other than files and folders.
pub fn check_types(listing: &str) -> Result<(), String> {
    match listing
        .lines()
        .find(|l| !l.is_empty() && !l.starts_with('-') && !l.starts_with('d'))
    {
        Some(l) => Err(format!(
            "The package has something other than a file or folder: {l}"
        )),
        None => Ok(()),
    }
}

/// Runs `exe --version` (30 seconds at most), what it printed.
fn version_of(exe: &Path) -> Result<String, String> {
    let mut child = relaunch::spawn(
        Command::new(exe)
            .arg("--version")
            .env_remove(relaunch::READY_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let mut out = String::new();
            let mut err = String::new();
            if let Some(mut s) = child.stdout.take() {
                let _ = s.read_to_string(&mut out);
            }
            if let Some(mut s) = child.stderr.take() {
                let _ = s.read_to_string(&mut err);
            }
            return if status.success() {
                Ok(out.trim().to_owned())
            } else {
                Err(format!("it exited with {status}: {}", tail(&err, 4)))
            };
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("it didn't answer in 30 seconds".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The last `n` lines of `text`.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Unpacks the package `tarball` into the empty folder `into`: one top folder, nothing outside it, only files and
/// folders, with the app's binary where `install` has it, answering `--version` with `version`. The top folder.
pub fn unpack(
    tarball: &Path,
    into: &Path,
    install: &Install,
    version: &str,
) -> Result<PathBuf, String> {
    let t = tarball.as_os_str();
    let top = check_entries(&tar(&["-tzf".as_ref(), t])?)?;
    check_types(&tar(&["-tvzf".as_ref(), t])?)?;
    tar(&["-xzf".as_ref(), t, "-C".as_ref(), into.as_os_str()])?;
    let root = into.join(&top);
    no_links(&root)?;
    let exe = root.join(&install.exe);
    let beside = install.exe.parent().unwrap_or(Path::new(""));
    let missing = std::iter::once(install.exe.clone())
        .chain(PACKAGE_FILES.iter().map(|f| beside.join(f)))
        .find(|f| !root.join(f).is_file());
    if let Some(f) = missing {
        return Err(format!("The package has no {top}/{}.", f.display()));
    }
    let want = format!("{EXE} {version}");
    match version_of(&exe) {
        Ok(got) if got == want => Ok(root),
        Ok(got) => Err(format!(
            "The package's app says it is '{got}', not '{want}', so it wasn't installed."
        )),
        Err(e) => Err(format!(
            "v{version}'s app doesn't run here ({e}), so it wasn't installed."
        )),
    }
}

/// Refuses a symbolic link anywhere under `dir`.
fn no_links(dir: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "The package has a symbolic link, which isn't installed: {}",
            dir.display()
        ));
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
            no_links(&entry.map_err(|e| e.to_string())?.path())?;
        }
    }
    Ok(())
}

/// Puts the unpacked app `new_root` in place of the running one: the running app's folder becomes
/// [`Install::backup`] (an older one there is removed first), then `new_root` takes its name. If that fails, the old
/// folder goes back. The backup's path.
pub fn swap(install: &Install, new_root: &Path) -> Result<PathBuf, String> {
    let backup = install.backup();
    let _ = std::fs::remove_dir_all(&backup);
    let replace = |e: std::io::Error| {
        format!(
            "The app couldn't replace {}: {e}. {YOURSELF}",
            install.root.display()
        )
    };
    std::fs::rename(&install.root, &backup).map_err(replace)?;
    if let Err(e) = std::fs::rename(new_root, &install.root) {
        let _ = std::fs::rename(&backup, &install.root);
        return Err(replace(e));
    }
    Ok(backup)
}

/// Puts the app in `backup` back in place of the one that didn't start, which is removed.
pub fn roll_back(install: &Install, backup: &Path) -> Result<(), String> {
    let failed = install.parent().join(format!(".{}.failed", install.name()));
    let _ = std::fs::remove_dir_all(&failed);
    std::fs::rename(&install.root, &failed)
        .and_then(|()| std::fs::rename(backup, &install.root))
        .map_err(|e| {
            format!(
                "Couldn't put the app back from {} in {}: {e}",
                backup.display(),
                install.root.display()
            )
        })?;
    let _ = std::fs::remove_dir_all(&failed);
    Ok(())
}

/// What an update needs to know besides the install: the board's server, this app's version, where releases are.
#[derive(Debug, Clone)]
pub struct Options {
    pub base: String,
    pub token: String,
    pub current: String,
    pub api: String,
    pub repo: String,
    pub platform: String,
}

impl Options {
    /// `HUNTAWAY_RELEASE_UPDATES` (the repository) and `HUNTAWAY_RELEASE_API` from `var`, else GitHub's and
    /// [`REPO`].
    pub fn from_env(
        var: impl Fn(&str) -> Option<String>,
        base: String,
        token: String,
        current: String,
    ) -> Options {
        let api = var("HUNTAWAY_RELEASE_API")
            .map(|a| a.trim().trim_end_matches('/').to_owned())
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| API.into());
        let repo = var("HUNTAWAY_RELEASE_UPDATES")
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| REPO.into());
        Options {
            base,
            token,
            current,
            api,
            repo,
            platform: asset_platform(),
        }
    }
}

/// Whether this app doesn't update itself, as the Electron app's `releaseUpdatesOff`: a build in a checkout, a remote
/// board's app (desktop.json's `serverUrl`), or a blank `HUNTAWAY_RELEASE_UPDATES`.
pub fn updates_off(desktop: &crate::config::Desktop, var: impl Fn(&str) -> Option<String>) -> bool {
    desktop.checkout_root.is_some()
        || desktop.remote().is_some()
        || var("HUNTAWAY_RELEASE_UPDATES").is_some_and(|r| r.trim().is_empty())
}

/// An installed update: its version, and where the app it replaced is until the new one has started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    pub backup: PathBuf,
}

/// Installs the latest release's package in place of `install`, reporting `checking` and `downloading`: the release
/// the server reports, its package from GitHub, downloaded and checked, unpacked and swapped in. The caller starts it
/// ([`relaunch`]) and puts the backup back if it doesn't start.
pub fn install(
    install: &Install,
    o: &Options,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Installed, String> {
    on_progress(Progress::Checking);
    let version = latest_release(&o.base, &o.token, &o.current)?;
    let pkg = find_package(&o.api, &o.repo, &version, &o.platform)?;
    install.writable()?;
    let stage = stage_dir(install)?;
    let result = (|| {
        let file = stage.join(&pkg.name);
        download(
            &pkg.url,
            &file,
            &pkg.sha256,
            pkg.size,
            &mut |bytes, total| {
                on_progress(Progress::Downloading {
                    version: version.clone(),
                    bytes,
                    total,
                })
            },
        )?;
        let unpacked = stage.join("unpacked");
        std::fs::create_dir(&unpacked).map_err(|e| e.to_string())?;
        let root = unpack(&file, &unpacked, install, &version)?;
        let backup = swap(install, &root)?;
        Ok(Installed {
            version: version.clone(),
            backup,
        })
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// A new private folder beside the app's, for the download and the unpacked package.
fn stage_dir(install: &Install) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let dir = install.parent().join(format!(
        ".{}.update-{}-{nanos:08x}",
        install.name(),
        std::process::id()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("The app can't replace itself: {e}. {YOURSELF}"))?;
    Ok(dir)
}
