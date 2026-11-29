//! The run folders (`RunDir`, apps/server/src/runs/RunDir.ts): where they are, this boot's id, and the operations on a
//! whole folder. What is in one folder is [`RunFolder`]'s (huntaway-store), the TypeScript's files byte for byte.

use std::path::{Path, PathBuf};

use huntaway_store::datadir::DataDir;
use huntaway_store::datadir::run::{Launch, RunFolder, boot_id};

pub struct RunDir {
    root: PathBuf,
    /// This boot's id, read once: what `run.json` records, so pids are never trusted after a reboot.
    boot: Option<String>,
    /// The server's version, for `run.json`.
    version: String,
}

impl RunDir {
    /// The data folder's `runs/`, with this machine's boot id.
    pub fn new(data: &DataDir, version: &str) -> RunDir {
        RunDir::with_boot(data.runs(), boot_id(), version)
    }

    /// With the boot id given (tests).
    pub fn with_boot(root: impl Into<PathBuf>, boot: Option<String>, version: &str) -> RunDir {
        RunDir {
            root: root.into(),
            boot,
            version: version.to_owned(),
        }
    }

    /// The folder of every run.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn boot(&self) -> Option<&str> {
        self.boot.as_deref()
    }

    pub fn path(&self, run: &str) -> PathBuf {
        self.root.join(run)
    }

    /// One run's folder and its files.
    pub fn folder(&self, run: &str) -> RunFolder {
        RunFolder::new(self.path(run))
    }

    /// The names of the folders under `runs/` (for the pruner and re-attaching), sorted; none if it can't be read.
    pub fn list(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.root)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok()?.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn exists(&self, run: &str) -> bool {
        self.path(run).exists()
    }

    /// Removes the folder and everything in it; nothing if it isn't there.
    pub fn remove(&self, run: &str) -> std::io::Result<()> {
        match std::fs::remove_dir_all(self.path(run)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// `run.json` for this boot, at `RUN_FORMAT`.
    pub fn write_header(&self, run: &str) -> huntaway_store::Result<()> {
        self.folder(run).write_header(self.boot(), &self.version)
    }

    /// The machine has rebooted since the run started, so its recorded pids may be other processes now.
    pub fn rebooted(&self, run: &str) -> bool {
        self.folder(run).rebooted(self.boot())
    }

    /// Everything the shim needs, `spec.json` last (`prepare`).
    pub fn prepare(&self, run: &str, launch: &Launch) -> huntaway_store::Result<()> {
        self.folder(run).prepare(launch, self.boot(), &self.version)
    }
}
