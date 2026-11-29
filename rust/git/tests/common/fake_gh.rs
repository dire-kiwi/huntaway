//! The fake GitHub (src/bin/fake-gh.rs) for a test, and `Gh` over it, as github.rs has them. Not a module of
//! `common` (rust/machine's tests share that, without the fake): `#[path = "common/fake_gh.rs"] mod fake_gh;`.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;

use huntaway_git::Git;
use huntaway_git::github::gh::{Gh, GhConfig};
use serde_json::Value;
use tempfile::TempDir;

use crate::common::GIT_ENV;

/// A fake GitHub in a temp folder: its state's file and the `gh` that answers from it.
pub struct FakeGitHub {
    _dir: TempDir,
    pub path: PathBuf,
    pub bin: String,
}

impl FakeGitHub {
    pub fn new(state: Value) -> FakeGitHub {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("github.json");
        std::fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        let bin = dir.path().join("gh");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_GH_STATE='{}' exec '{}' \"$@\"\n",
                path.display(),
                env!("CARGO_BIN_EXE_fake-gh")
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeGitHub {
            bin: bin.to_string_lossy().into_owned(),
            _dir: dir,
            path,
        }
    }

    pub fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(&self.path).unwrap()).unwrap()
    }

    pub fn update(&self, f: impl FnOnce(&mut Value)) {
        let mut s = self.state();
        f(&mut s);
        std::fs::write(&self.path, serde_json::to_string(&s).unwrap()).unwrap();
    }

    /// Every call's arguments, joined with spaces, and who it was made as.
    pub fn calls(&self) -> Vec<(String, String)> {
        self.state()["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|c| {
                let args: Vec<&str> = c["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap())
                    .collect();
                (args.join(" "), c["as"].as_str().unwrap_or("").to_owned())
            })
            .collect()
    }
}

/// `Gh` running `bin`, with its cache and data folders in `root`, git as the tests' (none of the user's config).
pub fn gh_at(bin: &str, root: &std::path::Path) -> (Arc<Gh>, Git) {
    let mut agent_env: Vec<(String, Option<String>)> = GIT_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
        .collect();
    agent_env.push(("PATH".into(), std::env::var("PATH").ok()));
    let git = Git::new(agent_env.clone());
    let gh = Arc::new(Gh::new(
        GhConfig {
            gh_bin: bin.to_owned(),
            path: std::env::var("PATH").unwrap_or_default(),
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            exe: None,
            home: root.to_string_lossy().into_owned(),
            agent_env,
        },
        git.clone(),
    ));
    (gh, git)
}
