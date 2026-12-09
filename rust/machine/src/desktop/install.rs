//! Installing Cua Driver on this host (apps/server/src/desktop/CuaInstall.ts): a release archive downloaded (GitHub's,
//! or the fake one a test gives), its size and SHA-256 checked, unpacked beside the others (into a folder of its own
//! first, then renamed into place), so a failed or interrupted install leaves nothing half-written where the driver is
//! looked for. Older versions go once the new one is in place, and the driver is stopped so the new one takes over
//! from the next call. The latest install's progress is kept for the host's page until the next.

use std::path::Path;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_protocol::contracts::{DesktopInstall, DesktopInstallPhase as Phase};
use huntaway_store::columns::now_timestamp;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::cua::{CuaRelease, unsafe_archive_path};
use super::driver::CuaDriver;

/// An install failed: why, as the host's page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallError {
    pub reason: String,
}

fn fail<T>(reason: impl Into<String>) -> Result<T, InstallError> {
    Err(InstallError {
        reason: reason.into(),
    })
}

fn fs_error(what: &str) -> impl Fn(std::io::Error) -> InstallError + '_ {
    move |e| InstallError {
        reason: format!("{what}: {e}"),
    }
}

fn going(job: &Option<DesktopInstall>) -> bool {
    job.as_ref()
        .is_some_and(|j| j.phase != Phase::Done && j.phase != Phase::Failed)
}

pub struct CuaInstall {
    driver: Arc<CuaDriver>,
    http: reqwest::Client,
    job: Mutex<Option<DesktopInstall>>,
    /// Bumped when an install ends.
    ended: watch::Sender<u64>,
}

impl CuaInstall {
    pub fn new(driver: Arc<CuaDriver>) -> Arc<CuaInstall> {
        Arc::new(CuaInstall {
            driver,
            http: huntaway_platform::http::client(),
            job: Mutex::new(None),
            ended: watch::channel(0).0,
        })
    }

    fn progress(&self, f: impl FnOnce(&mut DesktopInstall)) {
        if let Some(j) = self.job.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            f(j);
        }
    }

    /// The latest install, which the host's page shows until the next.
    pub fn current(&self) -> Option<DesktopInstall> {
        self.job.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Waits until the install going (if any) has ended, and says how it went.
    pub async fn settled(&self) -> Option<DesktopInstall> {
        let mut rx = self.ended.subscribe();
        let _ = rx.wait_for(|_| !going(&self.current())).await;
        self.current()
    }

    /// The archive's bytes, refused once they pass the release's size.
    async fn download(&self, release: &CuaRelease) -> Result<Vec<u8>, InstallError> {
        let failed = |e: reqwest::Error| InstallError {
            reason: format!("downloading {}: {e}", release.url),
        };
        let response = self.http.get(&release.url).send().await.map_err(failed)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return fail(format!("downloading {}: HTTP {status}", release.url));
        }
        let mut all = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(failed)?;
            if (all.len() + chunk.len()) as u64 > release.bytes {
                return fail(format!(
                    "the download is bigger than the release's {} bytes",
                    release.bytes
                ));
            }
            all.extend_from_slice(&chunk);
            let received = all.len() as i64;
            self.progress(|j| j.received = received);
        }
        Ok(all)
    }

    async fn unpack(
        &self,
        release: &CuaRelease,
        work: &Path,
        dest: &Path,
    ) -> Result<(), InstallError> {
        let archive = work.join("archive.tar.gz");
        let bytes = self.download(release).await?;
        std::fs::write(&archive, &bytes).map_err(fs_error("saving the download"))?;
        self.progress(|j| j.phase = Phase::Verifying);
        if bytes.len() as u64 != release.bytes {
            return fail(format!(
                "downloaded {} bytes, but the release is {}",
                bytes.len(),
                release.bytes
            ));
        }
        let sum = hex(&Sha256::digest(&bytes));
        if sum != release.sha256 {
            return fail(format!(
                "the download's SHA-256 is {sum}, not the release's {}",
                release.sha256
            ));
        }
        self.progress(|j| j.phase = Phase::Unpacking);
        let files = work.join("files");
        std::fs::create_dir(&files).map_err(fs_error("unpacking the archive"))?;
        let archive_s = archive.to_string_lossy();
        let proc = Proc::new();
        // Refuse archives with absolute paths or `..` in them, before tar writes anything.
        let list = proc
            .run("tar", &["-tzf", &archive_s], RunOptions::default())
            .await
            .map_err(|e| InstallError {
                reason: format!("reading the archive: {}", e.reason),
            })?;
        if list.code != 0 {
            return fail(format!("reading the archive: {}", list.stderr.trim()));
        }
        if let Some(bad) = unsafe_archive_path(&list.stdout) {
            return fail(format!("the archive has an unsafe path: {bad}"));
        }
        let files_s = files.to_string_lossy();
        let x = proc
            .run(
                "tar",
                &["-xzf", &archive_s, "-C", &files_s, "--no-same-owner"],
                RunOptions::default(),
            )
            .await
            .map_err(|e| InstallError {
                reason: format!("unpacking the archive: {}", e.reason),
            })?;
        if x.code != 0 {
            return fail(format!("unpacking the archive: {}", x.stderr.trim()));
        }
        if !files.join("cua-driver").is_file() {
            return fail("the archive has no cua-driver at its top");
        }
        if dest.exists() {
            std::fs::remove_dir_all(dest).map_err(fs_error("removing the old copy"))?;
        }
        std::fs::rename(&files, dest).map_err(fs_error("putting the driver in place"))
    }

    /// Downloads, checks and unpacks `release` into `<root>/<version>`, now (`start` runs this).
    pub async fn install(&self, release: &CuaRelease) -> Result<(), InstallError> {
        let root = self.driver.install_root().to_owned();
        let dest = root.join(&release.version);
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let work = root.join(format!(
            ".install-{}-{}-{millis}",
            release.version,
            std::process::id()
        ));
        std::fs::create_dir_all(&work).map_err(fs_error("making the install's folder"))?;
        let done = self.unpack(release, &work, &dest).await;
        let _ = std::fs::remove_dir_all(&work);
        done?;
        // Older versions go once the new one is in place.
        if let Ok(names) = std::fs::read_dir(&root) {
            for e in names.flatten() {
                let v = e.file_name().to_string_lossy().into_owned();
                if v != release.version && !v.starts_with('.') {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        Ok(())
    }

    /// Starts installing `release` in the background (or keeps the install that's going), and says how it's going.
    pub fn start(self: &Arc<Self>, release: CuaRelease) -> DesktopInstall {
        let fresh = DesktopInstall {
            version: release.version.clone(),
            phase: Phase::Downloading,
            received: 0,
            total: release.bytes as i64,
            error: None,
            started_at: now_timestamp(),
            finished_at: None,
        };
        {
            let mut job = self.job.lock().unwrap_or_else(|e| e.into_inner());
            if going(&job)
                && let Some(j) = job.as_ref()
            {
                return j.clone();
            }
            *job = Some(fresh.clone());
        }
        let me = self.clone();
        tokio::spawn(async move {
            match me.install(&release).await {
                Ok(()) => {
                    let at = now_timestamp();
                    me.progress(|j| {
                        j.phase = Phase::Done;
                        j.finished_at = Some(at);
                    });
                    // The new version takes over from the next call.
                    me.driver.stop();
                }
                Err(e) => {
                    let at = now_timestamp();
                    me.progress(|j| {
                        j.phase = Phase::Failed;
                        j.error = Some(e.reason.clone());
                        j.finished_at = Some(at);
                    });
                    tracing::error!(
                        module = "desktop",
                        "installing Cua Driver {} failed: {}",
                        release.version,
                        e.reason
                    );
                }
            }
            me.ended.send_modify(|n| *n += 1);
        });
        fresh
    }

    /// Removes every installed version (and forgets the latest install).
    pub fn uninstall(&self) {
        let _ = std::fs::remove_dir_all(self.driver.install_root());
        *self.job.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
