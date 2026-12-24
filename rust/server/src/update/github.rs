//! What GitHub says of a repository's releases, and which of them has a server for this computer.

use reqwest::header::HeaderMap;
use serde::Deserialize;

use super::semver::{Version, same};
use crate::contract::types::{DesktopShell, ReleaseAsset};
use crate::platform::config::Config;
use crate::platform::time;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub digest: Option<String>,
}
impl Asset {
    pub fn sha256(&self) -> Option<&str> {
        self.digest.as_deref()?.strip_prefix("sha256:").filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    }
    pub fn wire(&self) -> ReleaseAsset {
        ReleaseAsset {
            name: self.name.clone(),
            url: self.browser_download_url.clone(),
            size: self.size.unwrap_or_default(),
            sha256: self.sha256().map(str::to_owned),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Release {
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
    pub assets: Option<Vec<Asset>>,
}
impl Release {
    pub fn version(&self) -> &str {
        self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name)
    }
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().flatten().find(|a| a.name == name)
    }
}

#[derive(Clone, Debug)]
pub struct Offer {
    pub version: Version,
    pub release: Release,
    /// This computer's server: always with its SHA-256.
    pub asset: Asset,
}

/// Those that this host could go to.
pub fn offered(releases: &[Release], platform: &str, prereleases: bool, bad: &[String]) -> Vec<Offer> {
    let offer = |r: &Release| {
        if r.draft == Some(true) || (!prereleases && r.prerelease == Some(true)) {
            return None;
        }
        let version = Version::read(r.version()).filter(|v| !bad.iter().any(|b| same(b, v)))?;
        let asset = r.asset(&format!("huntaway-server-{}-{platform}.tar.gz", r.version())).filter(|a| a.sha256().is_some())?.clone();
        Some(Offer { version, release: r.clone(), asset })
    };
    releases.iter().filter_map(offer).collect()
}
pub fn pick(releases: &[Release], platform: &str, prereleases: bool, bad: &[String]) -> Option<Offer> {
    offered(releases, platform, prereleases, bad).into_iter().max_by(|a, b| a.version.cmp(&b.version))
}

/// The desktop app's package in a release, by how the app was installed.
pub fn package_name(kind: &str, version: &str, platform: &str) -> Option<String> {
    match kind {
        "pacman" => Some(format!("huntaway-{version}-{platform}.pacman")),
        "appimage" => {
            let (os, arch) = platform.split_once('-')?;
            Some(format!("huntaway-{version}-{os}-{}.AppImage", if arch == "x64" { "x86_64" } else { arch }))
        }
        _ => None,
    }
}

/// The desktop app that started this server, and whether the latest release has a newer one of it: `shell` is that
/// release's.
pub fn shell_status(config: &Config, latest: Option<(&Offer, Option<&str>)>) -> Option<DesktopShell> {
    let version = config.desktop_version.as_deref();
    if version.is_none() && config.desktop_install.is_none() && config.desktop_shell.is_none() {
        return None;
    }
    let install = config.desktop_install.as_deref().unwrap_or("other");
    let (kind, path) = install.split_once(':').map_or((install, None), |(kind, path)| (kind, Some(path.to_owned())));
    let own = version.and_then(Version::loose);
    let is_newer = |o: &Offer| version.is_none() || own.as_ref().is_some_and(|own| o.version > *own);
    let theirs = latest.filter(|(o, _)| is_newer(o)).and_then(|(_, shell)| shell);
    let package = latest.and_then(|(o, _)| o.release.asset(&package_name(kind, o.release.version(), &config.platform)?));
    Some(DesktopShell {
        version: config.desktop_version.clone(),
        install: kind.to_owned(),
        path,
        outdated: theirs.is_some_and(|theirs| config.desktop_shell.as_deref().is_some_and(|own| own != theirs)),
        package: package.map(Asset::wire),
    })
}

/// Whether GitHub refused because too much was asked, and when it answers again.
pub fn rate_limit(status: u16, headers: &HeaderMap) -> Option<Option<String>> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim);
    if ![403, 429].contains(&status) || header("x-ratelimit-remaining") != Some("0") {
        return None;
    }
    let at = header("x-ratelimit-reset").and_then(|s| s.parse::<i64>().ok());
    Some(at.map(|s| time::iso(s * 1000).replace(".000Z", "Z")))
}

/// Why a release's archive can't be unpacked: it is one folder, of files and folders only.
pub fn why_not(names: &str, lines: &str) -> Option<String> {
    let mut top: Option<&str> = None;
    for name in names.lines().filter(|l| !l.is_empty()) {
        let mut parts = name.split('/').enumerate().filter(|(i, p)| !p.is_empty() && !(*i > 0 && *p == ".")).map(|(_, p)| p);
        let first = parts.next().filter(|f| !name.starts_with('/') && ![".", ".."].contains(f));
        let Some(first) = first.filter(|_| !parts.any(|p| p == "..")) else {
            return Some(format!("it has an entry outside its folder: {name}"));
        };
        if let Some(top) = top.filter(|t| *t != first) {
            return Some(format!("it has more than one top folder ({top} and {first})"));
        }
        top = Some(first);
    }
    if top.is_none() {
        return Some("it's empty".into());
    }
    let odd = lines.lines().find(|l| !l.is_empty() && !l.starts_with(['-', 'd']));
    odd.map(|l| format!("it has an entry that isn't a file or a folder: {l}"))
}

/// Whether what `huntaway --version` printed names this version.
pub fn prints(output: &str, version: &str) -> bool {
    output.split_whitespace().any(|w| w.strip_prefix('v').unwrap_or(w) == version)
}
