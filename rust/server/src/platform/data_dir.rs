//! The board's data folder and where everything is in it. Only its owner may look.

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct DataDir {
    pub root: PathBuf,
}

impl DataDir {
    pub fn open(wanted: &str) -> Result<Self, String> {
        let make = || -> std::io::Result<PathBuf> {
            let path = std::path::absolute(wanted)?;
            private_dir(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
            path.canonicalize()
        };
        make().map(|root| Self { root }).map_err(|e| format!("can't use the data folder {wanted}: {e}"))
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    pub fn text(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }
    pub fn database(&self) -> PathBuf {
        self.file("board.db")
    }
    pub fn backups(&self) -> PathBuf {
        self.file("backups")
    }
    pub fn attachments(&self) -> PathBuf {
        self.file("attachments")
    }
    pub fn attachment(&self, id: &str) -> PathBuf {
        self.attachments().join(id)
    }
    pub fn runs(&self) -> PathBuf {
        self.file("runs")
    }
    pub fn run(&self, id: &str) -> PathBuf {
        self.runs().join(id)
    }
    pub fn project(&self, id: &str) -> PathBuf {
        self.file("projects").join(id)
    }
    pub fn profile(&self, id: &str) -> PathBuf {
        self.file("profiles").join(id)
    }
    pub fn documents(&self, task: &str) -> PathBuf {
        self.file("documents").join(task)
    }
}

pub fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Writes a file only its owner may read, all at once: whoever reads it has the old text or the new.
pub fn write_private(path: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let next = path.with_file_name(format!(".{}.{}", path.file_name().unwrap_or_default().to_string_lossy(), super::text::random_hex(4)));
    let write = || {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&next)?;
        file.write_all(text.as_ref())?;
        std::fs::rename(&next, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&next);
    })
}
