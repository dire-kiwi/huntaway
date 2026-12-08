//! The data folder (apps/server/src/platform/DataDir.ts and everything that writes in it): its layout, and readers and
//! writers for the files the server keeps there, byte-compatible with the TypeScript server's. FORMATS.md lists every
//! file and what covers it.
//!
//! - [`identity`]: `host_id`, `auth_token`, `hub_token`, and the run secrets derived from the token.
//! - [`run`]: a run's folder, `runs/<run id>/`, shared with ia-shim (rust/shim).
//! - [`attachments`]: uploaded files, `attachments/<id>/<name>`.
//! - [`files`]: the other small files (`import.json`, `app/state.json`).

pub mod attachments;
pub mod files;
pub mod identity;
pub mod run;

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// Where the data folder is by default: `$XDG_DATA_HOME/huntaway-effect`, else `~/.local/share/huntaway-effect`
/// (`ServerConfig`). None without a home folder.
pub fn default_root() -> Option<PathBuf> {
    let data_home = match std::env::var_os("XDG_DATA_HOME") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".local/share"),
    };
    Some(data_home.join("huntaway-effect"))
}

/// Every path under the data folder, as `DataDir.make` and the services that write there name them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDir {
    /// Absolute and resolved through symbolic links.
    pub root: PathBuf,
}

impl DataDir {
    /// The folder `root` as it is, without touching the file system.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        DataDir { root: root.into() }
    }

    /// Makes the folder if it isn't there (mode 0700, set again if it is), and resolves it, as `DataDir.layer` does.
    /// Fails with the TypeScript's StartupError reason.
    pub fn open(wanted: &Path) -> Result<Self> {
        let made = (|| -> std::io::Result<PathBuf> {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(wanted)?;
            std::fs::set_permissions(wanted, std::fs::Permissions::from_mode(0o700))?;
            std::fs::canonicalize(wanted)
        })();
        match made {
            Ok(root) => Ok(DataDir { root }),
            Err(e) => Err(Error::Startup(format!(
                "can't use the data folder {}: {e}",
                wanted.display()
            ))),
        }
    }

    /// A file at the top of the data folder (`host_id`, `auth_token`, `import.json`…).
    pub fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    /// The board's database, `board.db` (and its `-wal` and `-shm`).
    pub fn database(&self) -> PathBuf {
        self.root.join("board.db")
    }
    /// The backups made before migrating (`board-<from>-to-<to>-<time>Z.db`).
    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }
    pub fn attachments(&self) -> PathBuf {
        self.root.join("attachments")
    }
    /// An attachment's folder, which holds its one file.
    pub fn attachment(&self, id: &str) -> PathBuf {
        self.attachments().join(id)
    }
    pub fn runs(&self) -> PathBuf {
        self.root.join("runs")
    }
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs().join(run_id)
    }
    /// A run's folder, to read and write its files.
    pub fn run(&self, run_id: &str) -> run::RunFolder {
        run::RunFolder::new(self.run_dir(run_id))
    }
    /// A project's folder: `scratch/`, `worktrees/`, `agent/.claude/skills/`, `agent-threads/<thread>/`.
    pub fn project_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("projects").join(project_id)
    }
    /// A profile's folder: `scratch/`, `agent/`, `agent-threads/<thread>/`.
    pub fn profile_dir(&self, profile_id: &str) -> PathBuf {
        self.root.join("profiles").join(profile_id)
    }
    /// A task's documents' work folder (`plan.html`, `artifact.html`, `diagram.mmd`, a learning guide's `guide/`).
    pub fn documents(&self, task_id: &str) -> PathBuf {
        self.root.join("documents").join(task_id)
    }
    /// An assistant's workspace (`USER.md`, `MEMORY.md`, `memory/`…); its history is `<it>.git` beside it.
    pub fn assistant(&self, task_id: &str) -> PathBuf {
        self.root.join("assistants").join(task_id)
    }
    /// A plugin's folder: `plugin.db` and `files/` (0700).
    pub fn plugin(&self, plugin_id: &str) -> PathBuf {
        self.root.join("plugins").join(plugin_id)
    }
    pub fn plugin_database(&self, plugin_id: &str) -> PathBuf {
        self.plugin(plugin_id).join("plugin.db")
    }
    /// Cloned skill sources, `skill-sources/<source id>/`.
    pub fn skill_source(&self, source_id: &str) -> PathBuf {
        self.root.join("skill-sources").join(source_id)
    }
    /// The hub's SSH key and known hosts (`id_ed25519`, `id_ed25519.pub`, `known_hosts`), 0700.
    pub fn ssh(&self) -> PathBuf {
        self.root.join("ssh")
    }
    /// Downloaded releases, `app/<version>/`, and `app/state.json`.
    pub fn app(&self) -> PathBuf {
        self.root.join("app")
    }
    /// The data folder's own tmux server's socket.
    pub fn tmux_socket(&self) -> PathBuf {
        self.root.join("tmux.sock")
    }
}

/// Writes `text` to `dir/name` through `dir/.name.tmp` and a rename, so a reader never sees half of it (as ia-shim's
/// `write_atomic` and `RunDir.writeFile`).
pub(crate) fn write_atomic(dir: &Path, name: &str, text: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, dir.join(name))
}

/// Writes a new file with `mode` (when it's made) and sets the mode, as `writeFileString(…, { mode })` and `chmod` do.
pub(crate) fn write_private(path: &Path, text: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(path)?;
    file.write_all(text)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// A file's text as Effect's `readFileString` gives it (bytes that aren't UTF-8 as U+FFFD), None if it isn't there or
/// can't be read.
pub(crate) fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(crate::json_text::text_of(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_makes_the_folder_private() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("a/b");
        let data = DataDir::open(&wanted).unwrap();
        assert_eq!(data.root, std::fs::canonicalize(&wanted).unwrap());
        assert_eq!(
            std::fs::metadata(&wanted).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(data.database(), data.root.join("board.db"));
        assert_eq!(data.run_dir("r"), data.root.join("runs/r"));
        assert_eq!(
            data.plugin_database("docs"),
            data.root.join("plugins/docs/plugin.db")
        );
    }
}
