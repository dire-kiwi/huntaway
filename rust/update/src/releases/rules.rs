//! The release rules as plain functions (apps/server/src/update/releases/{semver,installed,github,tarball}.ts):
//! versions as the `semver` crate orders them, `app/state.json` and what changes it, picking a release from GitHub's
//! list, the desktop shell, and the tarball's safety rules.

use std::cmp::Ordering;

use huntaway_protocol::contracts::update::{DesktopShell, ReleaseAsset};
use serde::Deserialize;
use serde_json::{Map, Value};

// ---------- versions ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semver {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
    /// Build metadata (`+…`), compared last, as a tiebreaker.
    pub build: String,
}

fn number(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    s.parse().ok()
}

fn idents(s: &str) -> Option<Vec<String>> {
    let parts: Vec<String> = s.split('.').map(str::to_owned).collect();
    parts
        .iter()
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .then_some(parts)
}

/// A semver version (`1.2.3`, `1.2.3-rc.1`, `1.2.3+build`), or None.
pub fn parse_version(v: &str) -> Option<Semver> {
    let (rest, build) = match v.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (v, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (rest, None),
    };
    let mut nums = core.split('.');
    let (major, minor, patch) = (
        number(nums.next()?)?,
        number(nums.next()?)?,
        number(nums.next()?)?,
    );
    if nums.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => vec![],
        Some(p) => idents(p)?,
    };
    let build = match build {
        None => String::new(),
        Some(b) => idents(b)?.join("."),
    };
    Some(Semver {
        major,
        minor,
        patch,
        pre,
        build,
    })
}

/// A version as a user or a hub may write it: trimmed, without leading `v`s.
pub fn parse_loose(v: &str) -> Option<Semver> {
    parse_version(v.trim().trim_start_matches('v'))
}

fn compare_pre(a: &[String], b: &[String]) -> Ordering {
    if a.is_empty() != b.is_empty() {
        return if a.is_empty() {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    for i in 0..a.len().max(b.len()) {
        let (Some(x), Some(y)) = (a.get(i), b.get(i)) else {
            return if a.get(i).is_none() {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        };
        let nx = x.bytes().all(|c| c.is_ascii_digit());
        let ny = y.bytes().all(|c| c.is_ascii_digit());
        if nx && ny {
            let (p, q) = (
                x.parse::<f64>().unwrap_or(0.0),
                y.parse::<f64>().unwrap_or(0.0),
            );
            if p != q {
                return p.partial_cmp(&q).unwrap_or(Ordering::Equal);
            }
        }
        if nx != ny {
            return if nx {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        if x != y {
            return x.cmp(y);
        }
    }
    Ordering::Equal
}

/// Semver precedence.
pub fn compare(a: &Semver, b: &Semver) -> Ordering {
    a.major
        .cmp(&b.major)
        .then(a.minor.cmp(&b.minor))
        .then(a.patch.cmp(&b.patch))
        .then_with(|| compare_pre(&a.pre, &b.pre))
        .then_with(|| a.build.cmp(&b.build))
}

/// A version as semver writes it.
pub fn version_string(v: &Semver) -> String {
    let mut s = format!("{}.{}.{}", v.major, v.minor, v.patch);
    if !v.pre.is_empty() {
        s.push('-');
        s.push_str(&v.pre.join("."));
    }
    if !v.build.is_empty() {
        s.push('+');
        s.push_str(&v.build);
    }
    s
}

pub fn same_version(a: &str, b: &Semver) -> bool {
    parse_version(a).is_some_and(|v| compare(&v, b) == Ordering::Equal)
}

pub fn newer_than(v: Option<&str>, than: &Semver) -> bool {
    v.and_then(parse_version)
        .is_some_and(|p| compare(&p, than) == Ordering::Greater)
}

pub fn older_than(v: Option<&str>, than: &Semver) -> bool {
    v.and_then(parse_version)
        .is_some_and(|p| compare(&p, than) == Ordering::Less)
}

// ---------- app/state.json ----------

/// `<data dir>/app/state.json`, shared with the desktop app: the keys it doesn't know are kept (`other`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Installed {
    pub current: Option<String>,
    pub previous: Option<String>,
    pub staged: Option<String>,
    pub trying: Option<String>,
    pub bad: Vec<String>,
    pub other: Map<String, Value>,
}

const KNOWN: [&str; 5] = ["current", "previous", "staged", "trying", "bad"];

impl Installed {
    /// The file's object: an odd value is none.
    pub fn from_record(r: &Map<String, Value>) -> Installed {
        let s = |k: &str| r.get(k).and_then(Value::as_str).map(str::to_owned);
        Installed {
            current: s("current"),
            previous: s("previous"),
            staged: s("staged"),
            trying: s("trying"),
            bad: r
                .get("bad")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|b| b.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            other: r
                .iter()
                .filter(|(k, _)| !KNOWN.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        }
    }

    /// As written: the known fields first, then the others by name.
    pub fn to_record(&self) -> Map<String, Value> {
        let o = |v: &Option<String>| v.clone().map_or(Value::Null, Value::String);
        let mut out = Map::new();
        out.insert("current".into(), o(&self.current));
        out.insert("previous".into(), o(&self.previous));
        out.insert("staged".into(), o(&self.staged));
        out.insert("trying".into(), o(&self.trying));
        out.insert(
            "bad".into(),
            Value::Array(self.bad.iter().cloned().map(Value::String).collect()),
        );
        let mut keys: Vec<&String> = self.other.keys().collect();
        keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        for k in keys {
            out.insert(k.clone(), self.other[k].clone());
        }
        out
    }

    pub fn is_bad(&self, v: &str) -> bool {
        self.bad.iter().any(|b| b == v)
    }

    fn with_bad(mut self, v: &str) -> Installed {
        if !self.is_bad(v) {
            self.bad.push(v.to_owned());
        }
        self
    }

    /// The versions it names, which stay in `app/`.
    pub fn kept(&self) -> Vec<String> {
        [&self.current, &self.previous, &self.staged, &self.trying]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }
}

/// A server running from `app/<v>` has come up: `v` is current (and, after an Update, the one it replaced previous),
/// `trying` is cleared, and a staged version that isn't newer (or is bad) is dropped.
pub fn settled(s: &Installed, v: &str) -> Installed {
    let mut next = s.clone();
    if next.trying.as_deref() == Some(v) {
        if next.current.as_deref() != Some(v) {
            next.previous = next.current.clone();
        }
        next.trying = None;
    }
    next.current = Some(v.to_owned());
    let running = parse_version(v);
    if let Some(staged) = next.staged.clone() {
        let not_newer = match (parse_version(&staged), &running) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(sv), Some(r)) => compare(&sv, r) != Ordering::Greater,
        };
        if not_newer || next.is_bad(&staged) {
            next.staged = None;
        }
    }
    next
}

/// What a server nothing else chose (a tarball's, started again) execs at startup instead: `current`, else
/// `previous`, the first newer than `running`, not bad and complete. A `trying` still set never came up: bad.
pub fn choose_at_startup(
    s: &Installed,
    running: &Semver,
    complete: impl Fn(&str) -> bool,
) -> (Installed, Option<String>, Option<String>) {
    let failed = s.trying.clone();
    let mut next = Installed {
        trying: None,
        ..s.clone()
    };
    if let Some(f) = &failed {
        next = next.with_bad(f);
    }
    let ok = |v: &Option<String>, n: &Installed| {
        v.as_deref()
            .is_some_and(|v| !n.is_bad(v) && newer_than(Some(v), running) && complete(v))
    };
    let pick = if ok(&next.current, &next) {
        next.current.clone()
    } else if ok(&next.previous, &next) {
        next.previous.clone()
    } else {
        None
    };
    if pick.is_some() && pick != next.current {
        next.current = pick.clone();
        next.previous = None;
    }
    next.trying = pick.clone();
    (next, pick, failed)
}

/// For a server not running from `app/`: forget `current` and `previous` where they are older than it.
pub fn superseded(s: &Installed, running: &Semver) -> Installed {
    let mut next = s.clone();
    if older_than(s.current.as_deref(), running) {
        next.current = None;
    }
    if older_than(s.previous.as_deref(), running) {
        next.previous = None;
    }
    next
}

/// `s` once `current` is rolled back from to `previous` (None for the bundled server).
pub fn rolled_back(s: &Installed, current: &str, previous: Option<&str>) -> Installed {
    let mut next = s.clone().with_bad(current);
    next.current = previous.map(str::to_owned);
    next.previous = None;
    if s.trying.as_deref() == Some(current) {
        next.trying = None;
    }
    next
}

/// Undoes `rolled_back(old, current, previous)` on `s`, for the fields nothing has changed since.
pub fn not_rolled_back(
    s: &Installed,
    old: &Installed,
    current: &str,
    previous: Option<&str>,
) -> Installed {
    let mut next = s.clone();
    if !old.is_bad(current) {
        next.bad.retain(|b| b != current);
    }
    if s.current.as_deref() == previous {
        next.current = old.current.clone();
    }
    if s.previous.is_none() {
        next.previous = old.previous.clone();
    }
    if old.trying.as_deref() == Some(current) && s.trying.is_none() {
        next.trying = old.trying.clone();
    }
    next
}

/// What to delete in `app/`: folders but those `s` names, and `state.json`'s temp files.
pub fn to_prune(entries: &[(String, bool)], s: &Installed) -> Vec<String> {
    let keep = s.kept();
    entries
        .iter()
        .filter(|(name, dir)| {
            name != "state.json"
                && !keep.contains(name)
                && (*dir || (name.starts_with("state.json.") && name.ends_with(".tmp")))
        })
        .map(|(n, _)| n.clone())
        .collect()
}

// ---------- GitHub's list ----------

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GhAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: Option<bool>,
    #[serde(default)]
    pub prerelease: Option<bool>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub assets: Option<Vec<GhAsset>>,
}

/// The sha256 (hex) GitHub lists for an asset.
pub fn sha256_of(a: &GhAsset) -> Option<String> {
    let hex = a.digest.as_deref()?.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_owned())
}

pub fn asset_json(a: &GhAsset) -> ReleaseAsset {
    ReleaseAsset {
        name: a.name.clone(),
        url: a.browser_download_url.clone(),
        size: a.size.unwrap_or(0.0),
        sha256: sha256_of(a),
    }
}

/// A release's server tarball to download: only one with a sha256.
#[derive(Debug, Clone, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: f64,
    pub sha256: String,
}

pub fn to_asset(a: &GhAsset) -> Option<Asset> {
    Some(Asset {
        sha256: sha256_of(a)?,
        name: a.name.clone(),
        url: a.browser_download_url.clone(),
        size: a.size.unwrap_or(0.0),
    })
}

pub fn tag_version(tag: &str) -> &str {
    tag.strip_prefix('v').unwrap_or(tag)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub version: Semver,
    pub release: GhRelease,
    pub asset: GhAsset,
}

/// The package a TypeScript host updates from: `huntaway-server-<v>-<platform>.tar.gz`.
pub const TS_PACKAGE: &str = "huntaway-server";
/// The package a Rust host updates from (HE-141): `huntaway-rs-server-<v>-<platform>.tar.gz`, `scripts/package-rust.sh`'s.
/// A Rust host takes only this one, so an Update never takes it back to the TypeScript server.
pub const RUST_PACKAGE: &str = "huntaway-rs-server";

/// A release's tarball of `package` for `platform`, as the release workflow names it.
pub fn package_asset_name(package: &str, version: &str, platform: &str) -> String {
    format!("{package}-{version}-{platform}.tar.gz")
}

/// The releases a check could pick: not drafts, not prereleases unless included, not bad, with a semver tag and a
/// server tarball of `package` (this host's kind: [`RUST_PACKAGE`] on the Rust host) for `platform` that has a sha256
/// digest.
pub fn offered(
    releases: &[GhRelease],
    package: &str,
    platform: &str,
    pre: bool,
    bad: &[String],
) -> Vec<Offer> {
    releases
        .iter()
        .filter_map(|r| {
            if r.draft == Some(true) || (!pre && r.prerelease == Some(true)) {
                return None;
            }
            let text = tag_version(&r.tag_name);
            let version = parse_version(text)?;
            if bad.iter().any(|b| same_version(b, &version)) {
                return None;
            }
            let name = package_asset_name(package, text, platform);
            let asset = r
                .assets
                .iter()
                .flatten()
                .find(|a| a.name == name && sha256_of(a).is_some())?
                .clone();
            Some(Offer {
                version,
                release: r.clone(),
                asset,
            })
        })
        .collect()
}

/// The highest of `offered` (the last of equals).
pub fn pick(
    releases: &[GhRelease],
    package: &str,
    platform: &str,
    pre: bool,
    bad: &[String],
) -> Option<Offer> {
    offered(releases, package, platform, pre, bad)
        .into_iter()
        .fold(None, |best: Option<Offer>, o| match best {
            Some(b) if compare(&o.version, &b.version) == Ordering::Less => Some(b),
            _ => Some(o),
        })
}

/// The release a check picked, with its manifest's shell when it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Latest {
    pub offer: Offer,
    pub manifest: Option<String>,
}

/// The desktop package for an install kind, as electron-builder names it.
pub fn package_name(kind: &str, version: &str, platform: &str) -> Option<String> {
    match kind {
        "pacman" => Some(format!("huntaway-{version}-{platform}.pacman")),
        "appimage" => {
            let (os, arch) = platform.split_once('-')?;
            Some(format!(
                "huntaway-{version}-{os}-{}.AppImage",
                if arch == "x64" { "x86_64" } else { arch }
            ))
        }
        _ => None,
    }
}

/// What the update area knows of the desktop app that started this server.
pub struct Desktop<'a> {
    pub version: Option<&'a str>,
    pub shell: Option<&'a str>,
    pub install: Option<&'a str>,
    pub platform: &'a str,
}

/// The desktop app this server was started by, and whether the latest release has a newer shell.
pub fn shell_status(desktop: &Desktop, latest: Option<&Latest>) -> Option<DesktopShell> {
    if desktop.version.is_none() && desktop.install.is_none() && desktop.shell.is_none() {
        return None;
    }
    let install = desktop.install.unwrap_or("other");
    let (kind, path) = match install.split_once(':') {
        Some((k, p)) => (k, Some(p.to_owned())),
        None => (install, None),
    };
    let app = desktop.version.and_then(parse_loose);
    let newer = |l: &Latest| {
        desktop.version.is_none()
            || app
                .as_ref()
                .is_some_and(|a| compare(&l.offer.version, a) == Ordering::Greater)
    };
    let theirs = latest.filter(|l| newer(l)).and_then(|l| l.manifest.clone());
    let outdated = match (&theirs, desktop.shell) {
        (Some(t), Some(s)) => t != s,
        _ => false,
    };
    let package = latest.and_then(|l| {
        let name = package_name(
            kind,
            tag_version(&l.offer.release.tag_name),
            desktop.platform,
        )?;
        l.offer
            .release
            .assets
            .iter()
            .flatten()
            .find(|a| a.name == name)
            .map(asset_json)
    });
    Some(DesktopShell {
        version: desktop.version.map(str::to_owned),
        install: kind.to_owned(),
        path,
        outdated,
        package,
    })
}

/// A status as `500 Internal Server Error`.
pub fn status_text(status: u16) -> String {
    let reason = match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => return status.to_string(),
    };
    format!("{status} {reason}")
}

/// When GitHub turned a request away for its rate limit: `Some(reset)` (ISO, or None when it didn't say).
pub fn rate_limit(
    status: u16,
    remaining: Option<&str>,
    reset: Option<&str>,
) -> Option<Option<String>> {
    if (status != 403 && status != 429) || remaining.map(str::trim) != Some("0") {
        return None;
    }
    let seconds = reset
        .map(str::trim)
        .filter(|r| {
            let d = r.strip_prefix('-').unwrap_or(r);
            !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
        })
        .and_then(|r| r.parse::<i64>().ok());
    Some(seconds.and_then(|s| {
        chrono::DateTime::from_timestamp(s, 0).map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
    }))
}

// ---------- the tarball ----------

/// What a release's server needs beside it: its launcher and the Rust server the launcher runs (a TypeScript
/// release has `server/` there instead, so it never counts as one a Rust host can run), the shim its agents run
/// under, and the UI it serves.
pub const RELEASE_FILES: [&str; 4] = ["huntaway", "huntaway-rs", "ia-shim", "ui/index.html"];

/// The tarball's entries (`tar -tzf`) must all be in one top folder, with nothing leading out of it.
pub fn check_entries(listing: &str) -> Option<String> {
    let mut top: Option<String> = None;
    for name in listing.split('\n').filter(|l| !l.is_empty()) {
        let parts: Vec<&str> = name
            .split('/')
            .enumerate()
            .filter(|(i, p)| !p.is_empty() && !(*i > 0 && *p == "."))
            .map(|(_, p)| p)
            .collect();
        let first = parts.first().copied();
        if name.starts_with('/')
            || first.is_none()
            || first == Some(".")
            || first == Some("..")
            || parts[1..].contains(&"..")
        {
            return Some(format!("it has an entry outside its folder: {name}"));
        }
        let first = first.unwrap_or_default();
        if let Some(t) = &top
            && t != first
        {
            return Some(format!("it has more than one top folder ({t} and {first})"));
        }
        top = Some(first.to_owned());
    }
    top.is_none().then(|| "it's empty".to_owned())
}

/// The tarball's entries (`tar -tvzf`) must be files and folders.
pub fn check_types(listing: &str) -> Option<String> {
    listing
        .split('\n')
        .find(|l| !l.is_empty() && !l.starts_with('-') && !l.starts_with('d'))
        .map(|odd| format!("it has an entry that isn't a file or a folder: {odd}"))
}

/// Whether `huntaway --version`'s output names `version`.
pub fn prints_version(stdout: &str, version: &str) -> bool {
    stdout
        .split_whitespace()
        .any(|w| w.strip_prefix('v').unwrap_or(w) == version)
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
