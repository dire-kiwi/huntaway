//! The Chrome the headless browser is: the one that is set, or one of Google's for testing, fetched when it is wanted.

use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use crate::app::Inner;
use crate::platform::archive::{Kind, Wanted, install};
use crate::platform::config::ChromeRelease;
use crate::platform::lock::held;

const VERSION: &str = "157.0.8103.78";
/// How long one that failed isn't tried again.
const REST: Duration = Duration::from_secs(300);

/// What Google has for a platform.
pub fn pinned(platform: &str) -> Option<ChromeRelease> {
    let (name, bytes, sha256) = match platform {
        "linux-x64" => ("linux64", 127_965_683, "f90329720fb61e5a76da9b6b509b6ad12a484c9c5df0359403e935177c6d153a"),
        "linux-arm64" => ("linux-arm64", 128_047_138, "912fbf877e53de34d7b3cca5104f3b95607d41bd35412ccc6cd2a599ff0c0dbf"),
        "mac-arm64" => ("mac-arm64", 104_822_985, "17bf66d53c1b1104dcb641c5b331cd4ac5d200c778f5feed0934a0b92deaf8d6"),
        "mac-x64" => ("mac-x64", 110_132_547, "f1a6a9561eaf1f409849538de663695d36d72fbf1ebca4d42e47c7b5f2a157f3"),
        _ => return None,
    };
    Some(ChromeRelease {
        version: VERSION.into(),
        url: format!("https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{name}/chrome-headless-shell-{name}.zip"),
        bytes,
        sha256: sha256.into(),
        program: format!("chrome-headless-shell-{name}/chrome-headless-shell"),
    })
}

/// What is being done, how much of it has come, and how much there is.
pub type Installing = (&'static str, u64, u64);

#[derive(Default)]
pub struct State {
    now: Mutex<Option<Installing>>,
    failed: Mutex<Option<(Instant, String)>>,
    one: tokio::sync::Mutex<()>,
}
impl State {
    pub fn installing(&self) -> Option<Installing> {
        *held(&self.now)
    }
}

pub async fn executable(app: &Inner) -> Result<String, String> {
    let config = &app.config;
    if let Some(own) = &config.chrome_bin {
        return Ok(own.clone());
    }
    let release = config.chrome_release.clone().or_else(|| pinned(&config.platform));
    let r =
        release.ok_or_else(|| format!("Chrome for Testing has no headless Chrome for {}: set HUNTAWAY_CHROME to a Chrome or Chromium.", config.platform))?;
    let (s, root) = (&app.browsers.install, app.dir.file("browser/chrome"));
    let path = root.join(&r.version).join(&r.program);
    let _one = s.one.lock().await;
    if path.exists() {
        return Ok(path.to_string_lossy().into_owned());
    }
    if let Some((_, why)) = held(&s.failed).as_ref().filter(|(at, _)| at.elapsed() < REST) {
        return Err(format!("{why} (It's tried again five minutes after it failed.)"));
    }
    let wanted = Wanted {
        version: &r.version,
        url: &r.url,
        bytes: r.bytes,
        sha256: &r.sha256,
        kind: Kind::Zip,
        program: &r.program,
        too_big: format!("the download is bigger than Chrome's {} bytes", r.bytes),
    };
    let done = install(&app.http, &root, &wanted, &mut |phase, received| *held(&s.now) = Some((phase, received, r.bytes))).await;
    *held(&s.now) = None;
    if let Err(why) = &done {
        crate::error!("browser", "installing Chrome {} failed: {why}", r.version);
        *held(&s.failed) = Some((Instant::now(), why.clone()));
    }
    done.map(|()| path.to_string_lossy().into_owned())
}
