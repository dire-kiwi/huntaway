//! The Chrome the tasks' browser runs (apps/server/src/browser/ChromeInstall.ts), as T3 Code does it: Google's
//! chrome-headless-shell from Chrome for Testing, one pinned build, downloaded the first time a task opens a page
//! (about 120 MB), its size and SHA-256 checked, unpacked (`unzip`) into a folder of its own and renamed into place
//! under `<data>/browser/chrome/<version>`, so an interrupted install leaves nothing half-written where the program is
//! looked for. Older versions go once the new one is in place. `HUNTAWAY_CHROME` names a Chrome or Chromium to run
//! instead, and nothing is downloaded. The same folders as the TypeScript host's: either host finds the other's build.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use futures_util::StreamExt;
use futures_util::future::{BoxFuture, Shared};
use huntaway_platform::config::ChromeReleaseConfig;
use huntaway_platform::proc::{Proc, RunOptions};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use super::BrowserError;

/// The pinned build: update the version, sizes and hashes from Chrome for Testing's chrome-headless-shell zips.
pub const CHROME_VERSION: &str = "157.0.8103.78";

/// `(platform, its name at Chrome for Testing, the zip's bytes, its SHA-256)`.
const ARCHIVES: &[(&str, &str, i64, &str)] = &[
    (
        "linux-x64",
        "linux64",
        127_965_683,
        "f90329720fb61e5a76da9b6b509b6ad12a484c9c5df0359403e935177c6d153a",
    ),
    (
        "linux-arm64",
        "linux-arm64",
        128_047_138,
        "912fbf877e53de34d7b3cca5104f3b95607d41bd35412ccc6cd2a599ff0c0dbf",
    ),
    (
        "mac-arm64",
        "mac-arm64",
        104_822_985,
        "17bf66d53c1b1104dcb641c5b331cd4ac5d200c778f5feed0934a0b92deaf8d6",
    ),
    (
        "mac-x64",
        "mac-x64",
        110_132_547,
        "f1a6a9561eaf1f409849538de663695d36d72fbf1ebca4d42e47c7b5f2a157f3",
    ),
];

/// The pinned build for `<os>-<arch>` (`ServerConfig::platform`), or None where Chrome for Testing has none.
pub fn pinned_release(platform: &str) -> Option<ChromeReleaseConfig> {
    let (_, p, bytes, sha) = ARCHIVES.iter().find(|a| a.0 == platform)?;
    Some(ChromeReleaseConfig {
        version: CHROME_VERSION.into(),
        url: format!(
            "https://storage.googleapis.com/chrome-for-testing-public/{CHROME_VERSION}/{p}/chrome-headless-shell-{p}.zip"
        ),
        bytes: *bytes,
        sha256: (*sha).into(),
        program: format!("chrome-headless-shell-{p}/chrome-headless-shell"),
    })
}

/// How a download is going, for the pane and the agent while they wait.
#[derive(Debug, Clone, PartialEq)]
pub struct Installing {
    /// "downloading", "verifying" or "unpacking".
    pub phase: &'static str,
    pub received: i64,
    pub total: i64,
}

/// How long a failed install isn't tried again.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

/// A path in an archive that must not be unpacked: absolute, or with `..` in it (`unsafeArchivePath`).
pub fn unsafe_archive_path(listing: &str) -> Option<&str> {
    listing
        .split('\n')
        .find(|p| p.starts_with('/') || p.split('/').any(|s| s == ".."))
}

type Going = Shared<BoxFuture<'static, Result<String, String>>>;

pub struct ChromeInstall {
    root: PathBuf,
    chrome_bin: Option<PathBuf>,
    release: Option<ChromeReleaseConfig>,
    platform: String,
    progress: std::sync::Arc<Mutex<Option<Installing>>>,
    /// The install going, which later callers wait for rather than start another.
    going: Mutex<Option<Going>>,
    /// The last install that failed, which isn't tried again for [`RETRY_AFTER`] (each try downloads 125 MB).
    failed: std::sync::Arc<Mutex<Option<(Instant, String)>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

impl ChromeInstall {
    /// Under `<data_dir>/browser/chrome`; `chrome_bin` is `HUNTAWAY_CHROME`, `release` `HUNTAWAY_CHROME_RELEASE`.
    pub fn new(
        data_dir: &Path,
        chrome_bin: Option<PathBuf>,
        release: Option<ChromeReleaseConfig>,
        platform: &str,
    ) -> ChromeInstall {
        ChromeInstall {
            root: data_dir.join("browser").join("chrome"),
            chrome_bin,
            release: release.or_else(|| pinned_release(platform)),
            platform: platform.into(),
            progress: Default::default(),
            going: Mutex::new(None),
            failed: Default::default(),
        }
    }

    /// Whether a headless Chrome can run here: one is named, or Chrome for Testing has one for this platform.
    pub fn can_run(&self) -> bool {
        self.chrome_bin.is_some() || pinned_release(&self.platform).is_some()
    }

    /// The download going, if one is.
    pub fn installing(&self) -> Option<Installing> {
        lock(&self.progress).clone()
    }

    /// The program to run: `HUNTAWAY_CHROME`'s, else the installed build, installed first if it isn't (waiting for one
    /// going).
    pub async fn executable(&self) -> Result<PathBuf, BrowserError> {
        if let Some(bin) = &self.chrome_bin {
            return Ok(bin.clone());
        }
        let Some(release) = self.release.clone() else {
            return Err(BrowserError::Unavailable(format!(
                "Chrome for Testing has no headless Chrome for {}: set HUNTAWAY_CHROME to a Chrome or Chromium.",
                self.platform
            )));
        };
        let path = self.root.join(&release.version).join(&release.program);
        if path.exists() {
            return Ok(path);
        }
        if let Some((at, reason)) = lock(&self.failed).clone()
            && at.elapsed() < RETRY_AFTER
        {
            return Err(BrowserError::Unavailable(format!(
                "{reason} (It's tried again five minutes after it failed.)"
            )));
        }
        // One install at a time: a caller while one is going waits for it.
        let going = {
            let mut g = lock(&self.going);
            match &*g {
                Some(f) => f.clone(),
                None => {
                    let root = self.root.clone();
                    let progress = self.progress.clone();
                    let failed = self.failed.clone();
                    let f: BoxFuture<'static, Result<String, String>> = Box::pin(async move {
                        let r = install(&root, &release, &progress).await;
                        *lock(&progress) = None;
                        match &r {
                            Err(e) => {
                                tracing::error!(
                                    module = "browser",
                                    "installing Chrome {} failed: {e}",
                                    release.version
                                );
                                *lock(&failed) = Some((Instant::now(), e.clone()));
                            }
                            Ok(_) => *lock(&failed) = None,
                        }
                        r
                    });
                    let shared = f.shared();
                    *g = Some(shared.clone());
                    shared
                }
            }
        };
        let r = going.await;
        lock(&self.going).take();
        r.map(PathBuf::from).map_err(BrowserError::Unavailable)
    }
}

async fn download(
    r: &ChromeReleaseConfig,
    to: &Path,
    progress: &Mutex<Option<Installing>>,
) -> Result<i64, String> {
    let client = huntaway_platform::http::client();
    let response = client
        .get(&r.url)
        .send()
        .await
        .map_err(|e| format!("downloading Chrome: {e}"))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("downloading {}: HTTP {status}", r.url));
    }
    let mut file = tokio::fs::File::create(to)
        .await
        .map_err(|e| format!("saving the download: {e}"))?;
    let mut received: i64 = 0;
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| format!("downloading Chrome: {e}"))?;
        received += chunk.len() as i64;
        if received > r.bytes {
            return Err(format!(
                "the download is bigger than Chrome's {} bytes",
                r.bytes
            ));
        }
        *lock(progress) = Some(Installing {
            phase: "downloading",
            received,
            total: r.bytes,
        });
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("saving the download: {e}"))?;
    }
    file.flush()
        .await
        .map_err(|e| format!("saving the download: {e}"))?;
    Ok(received)
}

async fn unzip(args: &[&str]) -> Result<huntaway_platform::proc::ProcResult, String> {
    Proc::new()
        .run(
            "unzip",
            args,
            RunOptions {
                timeout: Some(Duration::from_secs(300)),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.to_string())
}

async fn install_into(
    work: &Path,
    dest: &Path,
    r: &ChromeReleaseConfig,
    progress: &Mutex<Option<Installing>>,
) -> Result<(), String> {
    let archive = work.join("chrome.zip");
    let at = |phase, received| {
        *lock(progress) = Some(Installing {
            phase,
            received,
            total: r.bytes,
        })
    };
    at("downloading", 0);
    let got = download(r, &archive, progress).await?;
    at("verifying", got);
    if got != r.bytes {
        return Err(format!("downloaded {got} bytes of Chrome, not {}", r.bytes));
    }
    let bytes = tokio::fs::read(&archive)
        .await
        .map_err(|e| format!("reading the download: {e}"))?;
    let sum: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if sum != r.sha256 {
        return Err(format!("the download's SHA-256 is {sum}, not {}", r.sha256));
    }
    at("unpacking", got);
    let archive_s = archive.to_string_lossy().into_owned();
    let list = unzip(&["-Z1", &archive_s])
        .await
        .map_err(|e| format!("reading the archive: {e}"))?;
    if list.code != 0 {
        return Err(format!(
            "reading the archive (is unzip installed?): {}",
            list.stderr.trim()
        ));
    }
    if let Some(bad) = unsafe_archive_path(&list.stdout) {
        return Err(format!("the archive has an unsafe path: {bad}"));
    }
    let files = work.join("files");
    let files_s = files.to_string_lossy().into_owned();
    let x = unzip(&["-q", &archive_s, "-d", &files_s])
        .await
        .map_err(|e| format!("unpacking Chrome: {e}"))?;
    if x.code != 0 {
        return Err(format!("unpacking Chrome: {}", x.stderr.trim()));
    }
    if !files.join(&r.program).is_file() {
        return Err(format!("the archive has no {}", r.program));
    }
    match tokio::fs::remove_dir_all(dest).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("removing the old copy: {e}")),
    }
    tokio::fs::rename(&files, dest)
        .await
        .map_err(|e| format!("putting Chrome in place: {e}"))
}

async fn install(
    root: &Path,
    r: &ChromeReleaseConfig,
    progress: &Mutex<Option<Installing>>,
) -> Result<String, String> {
    let dest = root.join(&r.version);
    let work = root.join(format!(".install-{}-{}", r.version, millis()));
    tokio::fs::create_dir_all(&work)
        .await
        .map_err(|e| format!("making the install's folder: {e}"))?;
    let done = install_into(&work, &dest, r, progress).await;
    let _ = tokio::fs::remove_dir_all(&work).await;
    done?;
    if let Ok(mut entries) = tokio::fs::read_dir(root).await {
        while let Ok(Some(e)) = entries.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            if name != r.version && !name.starts_with('.') {
                let _ = tokio::fs::remove_dir_all(e.path()).await;
            }
        }
    }
    Ok(dest.join(&r.program).to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_builds() {
        let r = pinned_release("linux-x64").unwrap();
        assert_eq!(
            r.url,
            "https://storage.googleapis.com/chrome-for-testing-public/157.0.8103.78/linux64/chrome-headless-shell-linux64.zip"
        );
        assert_eq!(
            r.program,
            "chrome-headless-shell-linux64/chrome-headless-shell"
        );
        assert!(pinned_release("win-x64").is_none());
        assert_eq!(unsafe_archive_path("a/b\n/etc/x"), Some("/etc/x"));
        assert_eq!(unsafe_archive_path("a/../b"), Some("a/../b"));
        assert_eq!(unsafe_archive_path("a/b..c/d"), None);
    }

    // Browsers.test.ts, "installing Chrome": a failed install isn't tried again for a while.
    #[tokio::test]
    async fn a_failed_install_isnt_tried_again_for_a_while() {
        let tmp = tempfile::tempdir().unwrap();
        let install = ChromeInstall::new(
            tmp.path(),
            None,
            Some(ChromeReleaseConfig {
                version: "0".into(),
                url: "http://127.0.0.1:2/chrome.zip".into(),
                bytes: 1,
                sha256: "0".into(),
                program: "chrome".into(),
            }),
            "linux-x64",
        );
        let first = install.executable().await.unwrap_err().reason();
        assert!(first.contains("downloading"), "{first}");
        let again = install.executable().await.unwrap_err().reason();
        assert!(
            again.contains("tried again five minutes after it failed"),
            "{again}"
        );
        assert!(install.installing().is_none());
    }
}
