//! The releases in the data folder's `app/`, and `app/state.json`, which says which of them is which.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::semver::{Version, newer, older};
use crate::platform::data_dir::write_private;
use crate::platform::json;

/// What a release's folder has at least.
const FILES: [&str; 3] = ["huntaway", "ia-shim", "ui/index.html"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Installed {
    #[serde(deserialize_with = "word")]
    pub current: Option<String>,
    #[serde(deserialize_with = "word")]
    pub previous: Option<String>,
    #[serde(deserialize_with = "word")]
    pub staged: Option<String>,
    /// The one that was being started: still there at the next start, it didn't.
    #[serde(deserialize_with = "word")]
    pub trying: Option<String>,
    /// Those rolled back from, or that didn't start: never offered again.
    #[serde(deserialize_with = "all_words")]
    pub bad: Vec<String>,
    /// What other versions of Huntaway wrote there.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
fn word<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Value::deserialize(d)?.as_str().map(str::to_owned))
}
fn all_words<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let given = Value::deserialize(d)?;
    Ok(given.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

pub fn dir_of(app: &Path, version: &str) -> Option<PathBuf> {
    Version::read(version).map(|_| app.join(version))
}
pub fn is_whole(dir: &Path) -> bool {
    FILES.iter().all(|f| dir.join(f).is_file())
}
/// The version in `app/` that this program is, when it is one.
pub fn running(app: &Path, exe: &str) -> Option<String> {
    let (exe, app) = (Path::new(exe).canonicalize().ok()?, app.canonicalize().ok()?);
    let dir = exe.parent().filter(|_| exe.file_name().is_some_and(|n| n == "huntaway"))?;
    let version = dir.file_name()?.to_str()?;
    (dir.parent() == Some(&app) && Version::read(version).is_some()).then(|| version.to_owned())
}

impl Installed {
    pub fn read(app: &Path) -> Self {
        let file = app.join("state.json");
        let Ok(text) = std::fs::read_to_string(&file) else { return Self::default() };
        json::from_str(&text).unwrap_or_else(|e| {
            crate::warn!("release", "ignoring {}: {e}", file.display());
            Self::default()
        })
    }
    pub fn write(&self, app: &Path) -> Result<(), String> {
        let file = app.join("state.json");
        let write = || {
            std::fs::create_dir_all(app)?;
            write_private(&file, format!("{}\n", serde_json::to_string(self).map_err(std::io::Error::other)?))
        };
        write().map_err(|e| format!("writing {}: {e}", file.display()))
    }

    pub fn is_bad(&self, version: &str) -> bool {
        self.bad.iter().any(|b| b == version)
    }
    fn with_bad(mut self, version: &str) -> Self {
        if !self.is_bad(version) {
            self.bad.push(version.to_owned());
        }
        self
    }
    /// Whether a version is one of those in use, apart from the staged one.
    pub fn uses(&self, version: &str) -> bool {
        [&self.current, &self.previous, &self.trying].iter().any(|v| v.as_deref() == Some(version))
    }

    /// Once this version runs.
    #[must_use]
    pub fn settled(mut self, version: &str) -> Self {
        if self.trying.as_deref() == Some(version) {
            self.trying = None;
            if self.current.as_deref() != Some(version) {
                self.previous = self.current.take();
            }
        }
        self.current = Some(version.to_owned());
        let running = Version::read(version);
        let over = |s: &String| Version::read(s).is_none_or(|v| running.as_ref().is_some_and(|r| v <= *r)) || self.is_bad(s);
        if self.staged.as_ref().is_some_and(over) {
            self.staged = None;
        }
        self
    }
    /// Which one a server that isn't from `app/` starts instead of itself, and the one that failed to start before.
    pub fn chosen(self, running: &Version, whole: impl Fn(&str) -> bool) -> (Self, Option<String>, Option<String>) {
        let failed = self.trying.clone();
        let mut next = Self { trying: None, ..self };
        if let Some(failed) = &failed {
            next = next.with_bad(failed);
        }
        let ok = |v: &&String| !next.is_bad(v) && newer(Some(v), running) && whole(v);
        let pick = next.current.as_ref().filter(ok).or_else(|| next.previous.as_ref().filter(ok)).cloned();
        if pick.is_some() && pick != next.current {
            next.current.clone_from(&pick);
            next.previous = None;
        }
        next.trying.clone_from(&pick);
        (next, pick, failed)
    }
    /// Without those older than the server that runs, which isn't one of them.
    #[must_use]
    pub fn superseded(mut self, running: &Version) -> Self {
        self.current = self.current.filter(|v| !older(Some(v), running));
        self.previous = self.previous.filter(|v| !older(Some(v), running));
        self
    }
    #[must_use]
    pub fn rolled_back(self, from: &str, to: Option<&str>) -> Self {
        let mut next = self.with_bad(from);
        next.current = to.map(str::to_owned);
        next.previous = None;
        next.trying = next.trying.filter(|v| v != from);
        next
    }
    /// As it was before a rollback that failed, with what changed meanwhile.
    #[must_use]
    pub fn not_rolled_back(mut self, old: &Self, from: &str, to: Option<&str>) -> Self {
        if !old.is_bad(from) {
            self.bad.retain(|b| b != from);
        }
        if self.current.as_deref() == to {
            self.current.clone_from(&old.current);
        }
        if self.previous.is_none() {
            self.previous.clone_from(&old.previous);
        }
        if self.trying.is_none() && old.trying.as_deref() == Some(from) {
            self.trying.clone_from(&old.trying);
        }
        self
    }
    /// Which entries of `app/` (and whether each is a folder) can go.
    pub fn to_prune(&self, entries: Vec<(String, bool)>) -> Vec<String> {
        let gone = |(name, dir): &(String, bool)| {
            let left_over = name.starts_with(".state.json.") || (name.starts_with("state.json.") && name.ends_with(".tmp"));
            name != "state.json" && !self.uses(name) && self.staged.as_ref() != Some(name) && (*dir || left_over)
        };
        entries.into_iter().filter(gone).map(|(name, _)| name).collect()
    }
}
