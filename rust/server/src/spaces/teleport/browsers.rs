//! The browsers of this computer, and the profiles they have.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::contract::types::{BrowserKind, BrowserSourceProfile as Profile};
use crate::platform::config::Config;
use crate::platform::json;

pub struct Browser {
    pub key: &'static str,
    pub kind: BrowserKind,
    pub label: &'static str,
    /// Its folder among the user's configs, and the others it may be in, in their home folder.
    folder: &'static str,
    elsewhere: &'static [&'static str],
    /// What the browser of a Space's that takes its sign-ins is called there.
    pub app: &'static str,
    pub keyring: Option<&'static str>,
}
const fn chromium(key: &'static str, label: &'static str, folder: &'static str, keyring: &'static str) -> Browser {
    Browser { key, kind: BrowserKind::Chromium, label, folder, elsewhere: &[], app: "chrome", keyring: Some(keyring) }
}
pub static ALL: [Browser; 6] = [
    chromium("google-chrome", "Google Chrome", "google-chrome", "chrome"),
    Browser {
        elsewhere: &["snap/chromium/common/chromium", ".var/app/org.chromium.Chromium/config/chromium"],
        ..chromium("chromium", "Chromium", "chromium", "chromium")
    },
    chromium("brave", "Brave", "BraveSoftware/Brave-Browser", "brave"),
    chromium("microsoft-edge", "Microsoft Edge", "microsoft-edge", "microsoft-edge"),
    chromium("vivaldi", "Vivaldi", "vivaldi", "vivaldi"),
    Browser {
        key: "firefox",
        kind: BrowserKind::Firefox,
        label: "Firefox",
        folder: "mozilla/firefox",
        elsewhere: &[
            ".mozilla/firefox",
            "snap/firefox/common/.mozilla/firefox",
            ".var/app/org.mozilla.firefox/config/mozilla/firefox",
            ".var/app/org.mozilla.firefox/.mozilla/firefox",
        ],
        app: "firefox",
        keyring: None,
    },
];

fn profile(id: &str, label: Option<&str>) -> Profile {
    Profile { id: id.to_owned(), label: label.filter(|l| !l.trim().is_empty()).unwrap_or(id).to_owned() }
}
fn of_chromium(state: &str) -> Vec<Profile> {
    let state: Value = json::from_str(state).unwrap_or_default();
    let known = state["profile"]["info_cache"].as_object().into_iter().flatten();
    let mut all: Vec<Profile> = known.map(|(id, about)| profile(id, about["name"].as_str())).collect();
    if all.is_empty() {
        all.push(profile("Default", None));
    }
    all.sort_by(|a, b| (a.id != "Default", &a.id).cmp(&(b.id != "Default", &b.id)));
    all
}
fn of_firefox(ini: &str) -> Vec<Profile> {
    let mut all: Vec<(Option<&str>, Option<&str>)> = vec![];
    let mut within = false;
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            within = line.to_lowercase().starts_with("[profile");
            if within {
                all.push((None, None));
            }
        } else if let Some((key, value)) = line.split_once('=').filter(|_| within)
            && let Some(last) = all.last_mut()
        {
            match key.trim().to_lowercase().as_str() {
                "path" => last.0 = Some(value.trim()),
                "name" => last.1 = Some(value.trim()),
                _ => {}
            }
        }
    }
    all.into_iter().filter_map(|(path, name)| Some(profile(path?, name))).collect()
}

impl Browser {
    pub fn find(key: &str) -> Option<&'static Self> {
        ALL.iter().find(|b| b.key == key)
    }
    /// The folder of a profile, which may be anywhere.
    pub fn dir(root: &Path, profile: &str) -> PathBuf {
        root.join(profile)
    }
    /// Where it has its profiles, and those with cookies.
    pub fn profiles(&self, config: &Config) -> Option<(PathBuf, Vec<Profile>)> {
        let (list, cookies): (_, &[&str]) = match self.kind {
            BrowserKind::Firefox => ("profiles.ini", &["cookies.sqlite"]),
            BrowserKind::Chromium => ("Local State", &["Cookies", "Network/Cookies"]),
        };
        let own = Path::new(&config.config_home).join(self.folder);
        let others = self.elsewhere.iter().map(|d| Path::new(&config.home).join(d));
        std::iter::once(own).chain(others).filter(|root| root.exists()).find_map(|root| {
            let text = std::fs::read_to_string(root.join(list)).unwrap_or_default();
            let mut all = if self.kind == BrowserKind::Firefox { of_firefox(&text) } else { of_chromium(&text) };
            all.retain(|p| cookies.iter().any(|c| Self::dir(&root, &p.id).join(c).exists()));
            (!all.is_empty()).then_some((root, all))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_by_their_names() {
        let names = |all: Vec<Profile>| all.into_iter().map(|p| format!("{}={}", p.id, p.label)).collect::<Vec<_>>();
        let state = r#"{"profile": {"info_cache": {"Profile 1": {"name": "Work"}, "Default": {"name": " "}}}}"#;
        assert_eq!(names(of_chromium(state)), ["Default=Default", "Profile 1=Work"]);
        assert_eq!(names(of_chromium("nothing")), ["Default=Default"]);
        let ini = "[Install4F]\nDefault=a.b\nPath=not/one\n\n[Profile1]\r\nName=two\r\nPath=/else/where\n[Profile0]\nPath=a.b\n[General]\nName=x";
        assert_eq!(names(of_firefox(ini)), ["/else/where=two", "a.b=a.b"]);
        assert_eq!(Browser::dir(Path::new("/root"), "/else/where"), Path::new("/else/where"));
    }
}
