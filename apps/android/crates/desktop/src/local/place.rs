//! Where this computer's server is and what it is started with: `desktop.json` and the environment, both shared with the
//! Electron app (apps/desktop/src/main/Desktop.ts, src/shared/paths.ts).

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::versions;

pub const PORT: u16 = 7879;
const FOLDER: &str = "huntaway-effect";
const EXE: &str = if cfg!(windows) { "huntaway.exe" } else { "huntaway" };
const SHIM: &str = if cfg!(windows) { "ia-shim.exe" } else { "ia-shim" };

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// Where `desktop.json` is and what this app notes of the server goes.
    pub config: PathBuf,
    pub data: PathBuf,
    /// The data folder was asked for, so the server is told.
    pub data_given: bool,
    pub port: u16,
    pub host: Option<String>,
    /// The server to start instead of any other.
    pub server: Option<PathBuf>,
    /// The folder of the server that the app was packed with.
    pub bundle: Option<PathBuf>,
    /// The top of the checkout that this was built in.
    pub checkout: Option<PathBuf>,
    pub skip_backup: bool,
    pub releases: Option<String>,
    pub shell: String,
    pub path: String,
    /// The board that `desktop.json` names instead of this computer's, and its token.
    pub elsewhere: Option<(String, String)>,
}

/// A server that can be started.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub bin: PathBuf,
    /// The installed release that it is.
    pub version: Option<String>,
    pub bundled: bool,
}

fn json(file: &Path) -> Value {
    std::fs::read(file).ok().and_then(|had| serde_json::from_slice(&had).ok()).unwrap_or_default()
}

fn at_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home.to_owned(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => path.into(),
    }
}

impl Place {
    /// As this process's environment has it.
    pub fn here() -> Option<Self> {
        Self::of(|name| std::env::var(name).ok().filter(|v| !v.is_empty()), std::env::current_exe().ok().as_deref())
    }

    fn of(var: impl Fn(&str) -> Option<String>, exe: Option<&Path>) -> Option<Self> {
        let home = PathBuf::from(var("HOME").or_else(|| var("USERPROFILE"))?);
        let config = var("HUNTAWAY_DESKTOP_DIR").map_or_else(
            || {
                let all = match () {
                    () if cfg!(windows) => var("APPDATA").map(PathBuf::from),
                    () if cfg!(target_os = "macos") => Some(home.join("Library/Application Support")),
                    () => var("XDG_CONFIG_HOME").map(PathBuf::from),
                };
                all.unwrap_or_else(|| home.join(".config")).join(FOLDER)
            },
            PathBuf::from,
        );
        let file = json(&config.join("desktop.json"));
        let text = |key: &str| file[key].as_str().filter(|v| !v.is_empty()).map(str::to_owned);
        let port = |of: Option<u64>| of.and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
        let data = var("HUNTAWAY_DATA_DIR").map(PathBuf::from).or_else(|| text("dataDir").map(|d| at_home(&d, &home)));
        let usual = || var("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from).join(FOLDER);
        let bundle = var("HUNTAWAY_PACKAGED_RESOURCES").map(PathBuf::from).or_else(|| exe?.parent().map(|at| at.join("resources")));
        let bundle = bundle.filter(|at| at.join(EXE).is_file());
        let checkout = || exe?.ancestors().find(|at| at.join("apps/server/bin/huntaway").is_file()).map(Path::to_owned);
        Some(Self {
            data_given: data.is_some(),
            data: data.unwrap_or_else(usual),
            port: port(var("HUNTAWAY_PORT").and_then(|p| p.parse().ok())).or_else(|| port(file["port"].as_u64())).unwrap_or(PORT),
            host: text("host"),
            server: var("HUNTAWAY_SERVER_BIN").or_else(|| text("serverBin")).map(PathBuf::from),
            checkout: if bundle.is_some() { None } else { checkout() },
            bundle,
            skip_backup: file["skipDbBackup"] == true,
            releases: var("HUNTAWAY_RELEASE_UPDATES"),
            shell: var("SHELL").unwrap_or_else(|| "/bin/sh".into()),
            path: var("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
            elsewhere: text("serverUrl").map(|url| (url.trim_end_matches('/').to_owned(), text("token").unwrap_or_default())),
            config,
        })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The token of the board in the data folder.
    pub fn token(&self) -> Option<String> {
        let had = std::fs::read_to_string(self.data.join("auth_token")).ok()?;
        Some(had.trim().to_owned()).filter(|t| !t.is_empty())
    }

    fn state_file(&self) -> PathBuf {
        self.data.join("app/state.json")
    }

    /// The installed release that an update left for this start to try.
    pub fn trying(&self) -> Option<String> {
        self.bundle.as_ref()?;
        json(&self.state_file())["trying"].as_str().map(str::to_owned)
    }

    /// The server to start, without those of `skip`.
    pub fn choose(&self, skip: &[String]) -> Option<Choice> {
        let own = |bin: PathBuf| Choice { bin, version: None, bundled: false };
        if let Some(bin) = self.server.as_ref().filter(|bin| bin.is_file()) {
            return Some(own(bin.clone()));
        }
        if let Some(bundle) = &self.bundle {
            let app = self.data.join("app");
            let whole = |v: &str| versions::is_version(v) && [EXE, SHIM, "ui/index.html"].iter().all(|f| app.join(v).join(f).is_file());
            if let Some(version) = versions::choose(&json(&self.state_file()), env!("CARGO_PKG_VERSION"), skip, whole) {
                return Some(Choice { bin: app.join(&version).join(EXE), version: Some(version), bundled: false });
            }
            return Some(Choice { bin: bundle.join(EXE), version: None, bundled: true }).filter(|c| c.bin.is_file());
        }
        let top = self.checkout.as_ref()?;
        // One whose packages aren't installed can't run.
        top.join("apps/server/node_modules/effect/package.json").is_file().then(|| own(top.join("apps/server/bin/huntaway")))
    }

    /// Has no later start try `version` again.
    pub fn mark_bad(&self, version: &str) -> std::io::Result<()> {
        let to = self.state_file();
        let part = to.with_file_name(format!("state.json.{}.tmp", std::process::id()));
        std::fs::write(&part, format!("{:#}\n", versions::mark_bad(json(&to), version)))?;
        std::fs::rename(part, to)
    }

    pub fn arguments(&self) -> Vec<String> {
        let mut all = vec!["serve".to_owned(), "--port".into(), self.port.to_string()];
        if self.data_given {
            all.extend(["--data-dir".into(), self.data.display().to_string()]);
        }
        all.extend(self.host.iter().flat_map(|host| ["--host".to_owned(), host.clone()]));
        all
    }

    /// What a server that came with the app is told, so that it updates itself from the releases. Nothing says how this
    /// app was installed, so none offers the Electron app's package in its place.
    pub fn release_vars(&self) -> Vec<(&'static str, String)> {
        let Some(bundle) = &self.bundle else { return Vec::new() };
        vec![
            ("HUNTAWAY_RELEASE_UPDATES", self.releases.clone().unwrap_or_else(|| "dire-kiwi/huntaway".into())),
            ("HUNTAWAY_DESKTOP_VERSION", env!("CARGO_PKG_VERSION").into()),
            ("HUNTAWAY_BUNDLED_SERVER", bundle.join(EXE).display().to_string()),
        ]
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder of its own for a test, gone with it.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let at = std::env::temp_dir().join(format!("huntaway-{name}-{}", std::process::id()));
            let _none = std::fs::remove_dir_all(&at);
            assert!(std::fs::create_dir_all(&at).is_ok());
            Self(at)
        }

        pub fn put(&self, file: &str, text: &str) -> PathBuf {
            let at = self.0.join(file);
            assert!(at.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok()));
            assert!(std::fs::write(&at, text).is_ok());
            at
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _gone = std::fs::remove_dir_all(&self.0);
        }
    }

    fn of(vars: &[(&str, &str)], exe: Option<&Path>) -> Place {
        let had = |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned());
        Place::of(had, exe).unwrap_or_else(|| panic!("no home"))
    }

    #[test]
    fn the_file_says_where_and_the_environment_goes_before_it() {
        let dir = Folder::new("place");
        dir.put(
            "desktop.json",
            r#"{"port": 9000, "dataDir": "~/d", "host": "0.0.0.0", "serverBin": 3, "serverUrl": "https://b.example/", "token": "t", "skipDbBackup": true}"#,
        );
        let at = dir.0.display().to_string();
        let place = of(&[("HOME", "/home/a"), ("HUNTAWAY_DESKTOP_DIR", &at)], None);
        assert_eq!((place.port, place.data.as_path(), place.server.clone()), (9000, Path::new("/home/a/d"), None));
        assert_eq!(place.elsewhere, Some(("https://b.example".into(), "t".into())));
        assert_eq!(place.arguments(), ["serve", "--port", "9000", "--data-dir", "/home/a/d", "--host", "0.0.0.0"]);
        assert!(place.skip_backup);

        let place = of(&[("HOME", "/home/a"), ("HUNTAWAY_DESKTOP_DIR", &at), ("HUNTAWAY_PORT", "9001"), ("HUNTAWAY_DATA_DIR", "/e")], None);
        assert_eq!((place.port, place.data.as_path()), (9001, Path::new("/e")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn it_has_the_electron_apps_places_when_nothing_is_said() {
        let place = of(&[("HOME", "/home/a")], None);
        assert_eq!(place.config, Path::new("/home/a/.config/huntaway-effect"));
        assert_eq!(place.data, Path::new("/home/a/.local/share/huntaway-effect"));
        assert_eq!((place.port, place.data_given, place.choose(&[])), (PORT, false, None));
        assert_eq!(place.arguments(), ["serve", "--port", "7879"]);
        let place = of(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "/c"), ("XDG_DATA_HOME", "/s")], None);
        assert_eq!((place.config.as_path(), place.data.as_path()), (Path::new("/c/huntaway-effect"), Path::new("/s/huntaway-effect")));
    }

    #[test]
    fn a_checkouts_server_needs_its_packages() {
        let dir = Folder::new("checkout");
        let bin = dir.put("apps/server/bin/huntaway", "");
        let exe = dir.put("apps/android/target/debug/huntaway-desktop", "");
        let place = of(&[("HOME", "/home/a"), ("HUNTAWAY_DESKTOP_DIR", "/none")], Some(&exe));
        assert_eq!(place.choose(&[]), None);
        dir.put("apps/server/node_modules/effect/package.json", "{}");
        assert_eq!(place.choose(&[]), Some(Choice { bin, version: None, bundled: false }));
        assert!(place.release_vars().is_empty(), "a checkout isn't updated from the releases");
    }

    #[test]
    fn an_update_goes_before_the_server_the_app_came_with() {
        let dir = Folder::new("bundle");
        let bundled = dir.put("bin/resources/huntaway", "");
        let exe = dir.put("bin/huntaway-desktop", "");
        for file in ["huntaway", "ia-shim", "ui/index.html"] {
            dir.put(&format!("data/app/9.0.0/{file}"), "");
        }
        dir.put("data/app/9.1.0/huntaway", "");
        dir.put("data/app/state.json", r#"{"trying": "9.1.0", "current": "9.0.0"}"#);
        dir.put("data/auth_token", " secret\n");
        let data = dir.0.join("data").display().to_string();
        let place = of(&[("HOME", "/home/a"), ("HUNTAWAY_DESKTOP_DIR", "/none"), ("HUNTAWAY_DATA_DIR", &data)], Some(&exe));
        assert_eq!(place.token().as_deref(), Some("secret"));
        assert_eq!(place.trying().as_deref(), Some("9.1.0"));
        let update = place.choose(&[]);
        assert_eq!(update.and_then(|c| c.version).as_deref(), Some("9.0.0"), "9.1.0 isn't whole");
        assert!(place.mark_bad("9.0.0").is_ok());
        assert_eq!(place.choose(&[]), Some(Choice { bin: bundled, version: None, bundled: true }));
        assert!(place.release_vars().iter().any(|(name, _)| *name == "HUNTAWAY_BUNDLED_SERVER"));
    }
}
