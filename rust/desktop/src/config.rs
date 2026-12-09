//! Where the app finds things (apps/desktop/src/shared/paths.ts and main/Desktop.ts): its own folder and its
//! `desktop.json`, the port and data folder of the server it finds or starts, and the server to start. Read once at
//! start.

use std::path::{Path, PathBuf};

use huntaway_protocol::json_text;
use serde_json::Value;

/// The port the app looks for a server on, and starts one on: the new server's default.
pub const DEFAULT_PORT: u16 = 7879;

/// The folder of the app's own files (`desktop.json`, its window's place) under the system's configuration folder.
pub const CONFIG_FOLDER: &str = "huntaway-effect";

/// desktop.json (`<the app's folder>/desktop.json`, read only): where the board is. Each field is taken when it has
/// the right type, as the Electron app takes them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DesktopFile {
    pub port: Option<u16>,
    pub data_dir: Option<String>,
    pub host: Option<String>,
    pub server_bin: Option<String>,
    /// Remote mode: the board of a server on another machine; nothing is started here.
    pub server_url: Option<String>,
    pub token: Option<String>,
    pub skip_db_backup: bool,
}

impl DesktopFile {
    /// desktop.json's fields, from its parsed contents (anything but an object is no fields).
    pub fn from_value(value: &Value) -> DesktopFile {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        DesktopFile {
            port: value
                .get("port")
                .and_then(Value::as_u64)
                .filter(|&p| p > 0 && p <= u16::MAX as u64)
                .map(|p| p as u16),
            data_dir: text("dataDir"),
            host: text("host"),
            server_bin: text("serverBin"),
            server_url: text("serverUrl"),
            token: text("token"),
            skip_db_backup: value.get("skipDbBackup") == Some(&Value::Bool(true)),
        }
    }
}

/// What the app knows about itself and its machine.
#[derive(Debug, Clone)]
pub struct Desktop {
    /// The app's own folder (desktop.json, window.json).
    pub config_dir: PathBuf,
    pub config_path: PathBuf,
    pub file: DesktopFile,
    pub port: u16,
    /// The server's data folder, as the server finds it.
    pub data_dir: PathBuf,
    /// Whether the data folder was given (HUNTAWAY_DATA_DIR or desktop.json), so a server started here is given it too.
    pub data_dir_given: bool,
    /// `HUNTAWAY_SERVER_BIN` or desktop.json's `serverBin`: the server to start, whatever else there is.
    pub server_bin: Option<PathBuf>,
    /// The folder of this app's binary: a release's `huntaway` beside it is the bundled server.
    pub exe_dir: Option<PathBuf>,
    /// The checkout this app was built in (the first folder above its binary with a Cargo.toml and
    /// apps/server/bin/huntaway), or none for an installed app.
    pub checkout_root: Option<PathBuf>,
    pub home: PathBuf,
    /// `$XDG_CURRENT_DESKTOP`: on a tiling desktop the windows have no buttons of their own ([`crate::title_bar`]).
    pub desktop_env: Option<String>,
}

/// `~` and `~/…` in a path from desktop.json, against `home`.
pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(path)
    }
}

/// The server's data folder, as the server finds it: `HUNTAWAY_DATA_DIR`, else desktop.json's `dataDir`, else
/// `$XDG_DATA_HOME/huntaway-effect` (`~/.local/share/huntaway-effect`).
pub fn data_dir_for(
    env_data_dir: Option<&str>,
    config_data_dir: Option<&str>,
    home: &Path,
    xdg_data_home: Option<&str>,
) -> PathBuf {
    if let Some(d) = env_data_dir.filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    if let Some(d) = config_data_dir.filter(|d| !d.is_empty()) {
        return expand_home(d, home);
    }
    let base = match xdg_data_home.filter(|d| !d.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => home.join(".local/share"),
    };
    base.join(CONFIG_FOLDER)
}

/// The app's folder: `HUNTAWAY_DESKTOP_DIR`, else `<the system's configuration folder>/huntaway-effect` (where the
/// Electron app keeps its own, Electron's appData: `$XDG_CONFIG_HOME` or `~/.config`, or `~/Library/Application
/// Support` on macOS).
pub fn config_dir_for(
    env_dir: Option<&str>,
    home: &Path,
    xdg_config_home: Option<&str>,
) -> PathBuf {
    if let Some(d) = env_dir.filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let app_data = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        match xdg_config_home.filter(|d| !d.is_empty()) {
            Some(x) => PathBuf::from(x),
            None => home.join(".config"),
        }
    };
    app_data.join(CONFIG_FOLDER)
}

/// The checkout `exe` was built in: the first folder above it with a Cargo.toml and apps/server/bin/huntaway.
pub fn checkout_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file() && d.join("apps/server/bin/huntaway").is_file())
        .map(Path::to_path_buf)
}

impl Desktop {
    /// From the environment (`var`), desktop.json and where this binary is.
    pub fn read(var: impl Fn(&str) -> Option<String>, exe: Option<&Path>) -> Desktop {
        let home = PathBuf::from(var("HOME").unwrap_or_else(|| "/".into()));
        let config_dir = config_dir_for(
            var("HUNTAWAY_DESKTOP_DIR").as_deref(),
            &home,
            var("XDG_CONFIG_HOME").as_deref(),
        );
        let config_path = config_dir.join("desktop.json");
        let file = std::fs::read(&config_path)
            .ok()
            .and_then(|b| json_text::from_str::<Value>(&json_text::text_of(&b)).ok())
            .map(|v| DesktopFile::from_value(&v))
            .unwrap_or_default();
        let env_data_dir = var("HUNTAWAY_DATA_DIR");
        let port = var("HUNTAWAY_PORT")
            .and_then(|p| p.trim().parse().ok())
            .or(file.port)
            .unwrap_or(DEFAULT_PORT);
        Desktop {
            data_dir: data_dir_for(
                env_data_dir.as_deref(),
                file.data_dir.as_deref(),
                &home,
                var("XDG_DATA_HOME").as_deref(),
            ),
            data_dir_given: env_data_dir.is_some_and(|d| !d.is_empty()) || file.data_dir.is_some(),
            server_bin: var("HUNTAWAY_SERVER_BIN")
                .filter(|s| !s.is_empty())
                .or_else(|| file.server_bin.clone())
                .map(|s| expand_home(&s, &home)),
            exe_dir: exe.and_then(Path::parent).map(Path::to_path_buf),
            checkout_root: exe.and_then(checkout_of),
            port,
            config_dir,
            config_path,
            file,
            home,
            desktop_env: var("XDG_CURRENT_DESKTOP"),
        }
    }

    /// The board's address when it is a server on another machine (desktop.json's `serverUrl`).
    pub fn remote(&self) -> Option<String> {
        self.file
            .server_url
            .as_deref()
            .map(|u| u.trim_end_matches('/').to_owned())
    }

    /// For tests: a checkout-less app on `port` with the data folder `data_dir` (given).
    pub fn for_test(data_dir: &Path, port: u16) -> Desktop {
        Desktop {
            config_dir: data_dir.to_path_buf(),
            config_path: data_dir.join("desktop.json"),
            file: DesktopFile::default(),
            port,
            data_dir: data_dir.to_path_buf(),
            data_dir_given: true,
            server_bin: None,
            exe_dir: None,
            checkout_root: None,
            home: data_dir.to_path_buf(),
            desktop_env: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn takes_desktop_json_fields_of_the_right_type() {
        let f = DesktopFile::from_value(&json!({
            "port": 4000, "dataDir": "~/board", "host": "", "serverBin": 3, "serverUrl": "https://b.example/",
            "token": "t", "skipDbBackup": true
        }));
        assert_eq!(f.port, Some(4000));
        assert_eq!(f.data_dir.as_deref(), Some("~/board"));
        assert_eq!(f.host, None);
        assert_eq!(f.server_bin, None);
        assert_eq!(f.server_url.as_deref(), Some("https://b.example/"));
        assert!(f.skip_db_backup);
        assert_eq!(DesktopFile::from_value(&json!({"port": 1.5})).port, None);
        assert_eq!(DesktopFile::from_value(&json!([1])), DesktopFile::default());
    }

    #[test]
    fn finds_the_data_folder_as_the_server_does() {
        let home = Path::new("/home/u");
        assert_eq!(
            data_dir_for(Some("/d"), Some("~/x"), home, None),
            PathBuf::from("/d")
        );
        assert_eq!(
            data_dir_for(Some(""), Some("~/x"), home, None),
            PathBuf::from("/home/u/x")
        );
        assert_eq!(
            data_dir_for(None, None, home, Some("/xdg")),
            PathBuf::from("/xdg/huntaway-effect")
        );
        assert_eq!(
            data_dir_for(None, None, home, None),
            PathBuf::from("/home/u/.local/share/huntaway-effect")
        );
    }

    #[test]
    fn reads_the_environment_over_desktop_json() {
        let dir = std::env::temp_dir().join(format!("desktop-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("desktop.json"),
            r#"{"port": 4100, "serverUrl": "https://board.example/", "serverBin": "~/bin/huntaway"}"#,
        )
        .unwrap();
        let d = dir.to_string_lossy().into_owned();
        let env = |k: &str| match k {
            "HUNTAWAY_DESKTOP_DIR" => Some(d.clone()),
            "HOME" => Some("/home/u".into()),
            "HUNTAWAY_PORT" => Some("4200".into()),
            _ => None,
        };
        let desktop = Desktop::read(env, None);
        assert_eq!(desktop.port, 4200);
        assert_eq!(desktop.remote().as_deref(), Some("https://board.example"));
        assert_eq!(
            desktop.server_bin,
            Some(PathBuf::from("/home/u/bin/huntaway"))
        );
        assert!(!desktop.data_dir_given);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
