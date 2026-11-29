//! A fake Docker CLI for the Spaces' tests (packages/testing's fakeDocker, ported): this crate's `fake-docker` over a
//! folder of its own, which keeps its containers there, logs what it was asked and runs nothing.

use std::path::{Path, PathBuf};

use serde_json::Value;

const FAKE_DOCKER: &str = env!("CARGO_BIN_EXE_fake-docker");

/// A fake Docker CLI in a folder of its own.
pub struct FakeDocker {
    pub dir: PathBuf,
    /// The CLI to give the server (`HUNTAWAY_DOCKER`).
    pub bin: String,
}

impl FakeDocker {
    pub fn new(dir: &Path) -> FakeDocker {
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join("docker");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_DOCKER_DIR='{}' exec '{FAKE_DOCKER}' \"$@\"\n",
                dir.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeDocker {
            dir: dir.to_path_buf(),
            bin: bin.display().to_string(),
        }
    }

    /// Every command it was given (its arguments), in order.
    pub fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The files written into container `name`'s home, by path.
    pub fn files(&self, name: &str) -> serde_json::Map<String, Value> {
        let state: Value = serde_json::from_str(
            &std::fs::read_to_string(self.dir.join("state.json")).unwrap_or_else(|_| "{}".into()),
        )
        .unwrap();
        state["containers"][name]["files"]
            .as_object()
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_spacesd_port(&self, port: u16) {
        std::fs::write(self.dir.join("spacesd-port"), port.to_string()).unwrap();
    }

    /// Make `command` fail with `reason` from now on, or (None) work again.
    pub fn set_fail(&self, command: &str, reason: Option<&str>) {
        let f = self.dir.join(format!("fail-{command}"));
        match reason {
            Some(r) => std::fs::write(f, r).unwrap(),
            None => {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    pub fn set_down(&self, down: bool) {
        let f = self.dir.join("down");
        if down {
            std::fs::write(f, "").unwrap();
        } else {
            let _ = std::fs::remove_file(f);
        }
    }
}

