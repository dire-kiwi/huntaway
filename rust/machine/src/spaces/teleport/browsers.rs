//! The browsers teleport can read on the host (teleport/browsers.ts), and how their profiles are laid out. Chromium-
//! family browsers keep the same profile shape (a `Cookies` SQLite and a `Local Storage/leveldb`) under their own config
//! folder; Firefox keeps `cookies.sqlite`. A browser's profiles are listed from its `Local State` (Chromium) or
//! `profiles.ini` (Firefox). No I/O here: it takes the files' contents.

use huntaway_protocol::contracts::{BrowserKind, BrowserProfile};
use serde_json::Value;

use super::bundle::TeleportApp;

/// A browser the host may have, by how its profile is read and where it keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCatalog {
    pub key: &'static str,
    pub kind: BrowserKind,
    pub label: &'static str,
    /// Its user-data dir (Chromium) or profiles root (Firefox) under the config folder.
    pub config: &'static str,
    /// Other places it may keep it, under the home, tried in order after the config folder's.
    pub elsewhere: &'static [&'static str],
    /// The spacesd teleport provider the bundle goes to.
    pub app: TeleportApp,
    /// The `application` its libsecret Safe Storage secret is kept under; None for Firefox.
    pub keyring: Option<&'static str>,
}

/// The browsers teleport knows, in the order the dialog offers them.
pub const CATALOG: [BrowserCatalog; 6] = [
    BrowserCatalog {
        key: "google-chrome",
        kind: BrowserKind::Chromium,
        label: "Google Chrome",
        config: "google-chrome",
        elsewhere: &[],
        app: TeleportApp::Chrome,
        keyring: Some("chrome"),
    },
    BrowserCatalog {
        key: "chromium",
        kind: BrowserKind::Chromium,
        label: "Chromium",
        config: "chromium",
        elsewhere: &[
            "snap/chromium/common/chromium",
            ".var/app/org.chromium.Chromium/config/chromium",
        ],
        app: TeleportApp::Chrome,
        keyring: Some("chromium"),
    },
    BrowserCatalog {
        key: "brave",
        kind: BrowserKind::Chromium,
        label: "Brave",
        config: "BraveSoftware/Brave-Browser",
        elsewhere: &[],
        app: TeleportApp::Chrome,
        keyring: Some("brave"),
    },
    BrowserCatalog {
        key: "microsoft-edge",
        kind: BrowserKind::Chromium,
        label: "Microsoft Edge",
        config: "microsoft-edge",
        elsewhere: &[],
        app: TeleportApp::Chrome,
        keyring: Some("microsoft-edge"),
    },
    BrowserCatalog {
        key: "vivaldi",
        kind: BrowserKind::Chromium,
        label: "Vivaldi",
        config: "vivaldi",
        elsewhere: &[],
        app: TeleportApp::Chrome,
        keyring: Some("vivaldi"),
    },
    BrowserCatalog {
        key: "firefox",
        kind: BrowserKind::Firefox,
        label: "Firefox",
        // Firefox 147 and later keep new profiles under the config folder; older ones, and snap and flatpak builds, elsewhere.
        config: "mozilla/firefox",
        elsewhere: &[
            ".mozilla/firefox",
            "snap/firefox/common/.mozilla/firefox",
            ".var/app/org.mozilla.firefox/config/mozilla/firefox",
            ".var/app/org.mozilla.firefox/.mozilla/firefox",
        ],
        app: TeleportApp::Firefox,
        keyring: None,
    },
];

/// Where a browser may keep its profiles, in the order they're tried: its config folder's place first.
pub fn roots_of(b: &BrowserCatalog, home: &str, config_home: &str) -> Vec<String> {
    std::iter::once(format!("{config_home}/{}", b.config))
        .chain(b.elsewhere.iter().map(|d| format!("{home}/{d}")))
        .collect()
}

pub fn catalog_for(key: &str) -> Option<&'static BrowserCatalog> {
    CATALOG.iter().find(|b| b.key == key)
}

fn profile(id: &str, label: &str) -> BrowserProfile {
    BrowserProfile {
        id: id.to_owned(),
        label: label.to_owned(),
    }
}

/// A Chromium directory's profiles, from its `Local State` JSON, `Default` first. Falls back to `Default`.
pub fn chromium_profiles(local_state: Option<&str>) -> Vec<BrowserProfile> {
    let fallback = || vec![profile("Default", "Default")];
    let Some(v) = local_state.and_then(|s| huntaway_protocol::json_text::from_str::<Value>(s).ok())
    else {
        return fallback();
    };
    // The schema: `profile` and `info_cache` optional, each entry a struct with an optional string `name`; a value of
    // another shape fails the whole decode, as Effect's does.
    let cache = match v.get("profile") {
        None => return fallback(),
        Some(Value::Object(p)) => match p.get("info_cache") {
            None => return fallback(),
            Some(Value::Object(c)) => c,
            Some(_) => return fallback(),
        },
        Some(_) => return fallback(),
    };
    let mut out = Vec::new();
    for (id, info) in cache {
        let Value::Object(info) = info else {
            return fallback();
        };
        let name = match info.get("name") {
            None => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return fallback(),
        };
        out.push(match name {
            Some(n) if !n.trim().is_empty() => profile(id, n),
            _ => profile(id, id),
        });
    }
    if out.is_empty() {
        return fallback();
    }
    out.sort_by(|a, b| match (a.id == "Default", b.id == "Default") {
        (true, _) => std::cmp::Ordering::Less,
        (_, true) => std::cmp::Ordering::Greater,
        _ => js_locale_compare(&a.id, &b.id),
    });
    out
}

/// `a.localeCompare(b)` for profile folder names (`Profile 1`, `Profile 10`): case-insensitive first, as ICU's root
/// collation orders plain ASCII names, then by case (lower first) and code point.
fn js_locale_compare(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// Firefox profiles from `profiles.ini`: `id` the path (relative ones joined to the firefox dir by the reader).
pub fn firefox_profiles(ini: Option<&str>) -> Vec<BrowserProfile> {
    let Some(ini) = ini else {
        return Vec::new();
    };
    struct Current {
        name: Option<String>,
        path: Option<String>,
    }
    let mut out = Vec::new();
    let mut current: Option<Current> = None;
    let flush = |c: &mut Option<Current>, out: &mut Vec<BrowserProfile>| {
        if let Some(Current {
            name,
            path: Some(path),
        }) = c.take()
        {
            let label = name
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path.clone());
            out.push(profile(&path, &label));
        }
    };
    for raw in ini.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw).trim();
        if line
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("[profile"))
        {
            flush(&mut current, &mut out);
            current = Some(Current {
                name: None,
                path: None,
            });
        } else if let Some(c) = current.as_mut() {
            let Some(eq) = line.find('=') else {
                continue;
            };
            let k = line[..eq].trim().to_lowercase();
            let v = line[eq + 1..].trim().to_owned();
            match k.as_str() {
                "name" => c.name = Some(v),
                "path" => c.path = Some(v),
                _ => {}
            }
        }
    }
    flush(&mut current, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firefox_is_looked_for_under_the_config_folder_first() {
        let firefox = catalog_for("firefox").unwrap();
        assert_eq!(
            roots_of(firefox, "/h", "/h/.config")[..3],
            [
                "/h/.config/mozilla/firefox",
                "/h/.mozilla/firefox",
                "/h/snap/firefox/common/.mozilla/firefox"
            ]
        );
        let chrome = catalog_for("google-chrome").unwrap();
        assert_eq!(roots_of(chrome, "/h", "/x"), ["/x/google-chrome"]);
    }

    #[test]
    fn each_chromium_browser_has_its_own_keyring_name() {
        assert_eq!(
            catalog_for("google-chrome").unwrap().keyring,
            Some("chrome")
        );
        assert_eq!(catalog_for("chromium").unwrap().keyring, Some("chromium"));
        assert_eq!(catalog_for("firefox").unwrap().keyring, None);
        let named: Vec<_> = CATALOG
            .iter()
            .filter(|b| b.kind == BrowserKind::Chromium)
            .map(|b| b.keyring)
            .collect();
        let unique: std::collections::HashSet<_> = named.iter().collect();
        assert_eq!(unique.len(), named.len());
    }

    #[test]
    fn chromium_profiles_from_local_state_default_first() {
        let ls =
            r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"},"Default":{"name":"Me"}}}}"#;
        assert_eq!(
            chromium_profiles(Some(ls)),
            [profile("Default", "Me"), profile("Profile 1", "Work")]
        );
        assert_eq!(chromium_profiles(None), [profile("Default", "Default")]);
    }

    #[test]
    fn firefox_profiles_from_profiles_ini() {
        let ini = "[Profile0]\nName=default\nIsRelative=1\nPath=abcd.default\n\n[Profile1]\nName=dev\nPath=/abs/dev\n";
        assert_eq!(
            firefox_profiles(Some(ini)),
            [
                profile("abcd.default", "default"),
                profile("/abs/dev", "dev")
            ]
        );
    }
}
