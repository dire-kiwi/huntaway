//! Claude Code's own login of a config's folder: a file, or on a Mac an entry in its keychain.

use std::path::Path;

use serde_json::Value;

use crate::app::Inner;
use crate::error::{Res, external};
use crate::platform::config::expand;
use crate::platform::json;
use crate::platform::proc::proc;
use crate::platform::text::{hash, secs, some};
use crate::profiles::configs::claude_dir;

const SERVICE: &str = "Claude Code-credentials";

pub fn file(app: &Inner, config_dir: &str) -> String {
    format!("{}/.credentials.json", claude_dir(config_dir, &app.config.home))
}
pub fn on_mac(app: &Inner) -> bool {
    app.config.platform.starts_with("mac-")
}
fn account(user: &str) -> &str {
    let plain = !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if plain { user } else { "claude-code-user" }
}
fn services(app: &Inner, config_dir: &str) -> Vec<String> {
    let Some(given) = some(config_dir) else { return vec![SERVICE.to_owned()] };
    let dir = expand(&given, &app.config.home);
    let own = format!("{SERVICE}-{}", &hash(&dir)[..8]);
    if dir.trim_end_matches('/') == format!("{}/.claude", app.config.home) { vec![own, SERVICE.to_owned()] } else { vec![own] }
}

async fn from_keychain(app: &Inner, service: &str) -> Option<String> {
    let find = proc(&app.config.security_bin).args(["find-generic-password", "-a", account(&app.config.user), "-w", "-s", service]).limit(secs(30));
    match find.run().await {
        Ok(out) => some(&out.stdout).filter(|text| out.ok() && json::from_str::<Value>(text).is_ok_and(|v| v.is_object())),
        Err(why) => {
            crate::warn!("profiles", "reading a Claude login from the keychain: {why}");
            None
        }
    }
}
/// The login, as its JSON.
pub async fn read(app: &Inner, config_dir: &str) -> Option<String> {
    if on_mac(app) {
        for service in services(app, config_dir) {
            if let Some(found) = from_keychain(app, &service).await {
                return Some(found);
            }
        }
    }
    std::fs::read_to_string(Path::new(&file(app, config_dir))).ok()
}
pub async fn save_in_keychain(app: &Inner, config_dir: &str, json: &str) -> Res<()> {
    let failed = |why: String| external("security", why);
    for service in services(app, config_dir) {
        // Given on its input, where other programs don't see it, unless it is too long for that.
        let secret = hex::encode(json);
        let line = format!("add-generic-password -U -a \"{}\" -s \"{service}\" -X \"{secret}\"\n", account(&app.config.user));
        let security = proc(&app.config.security_bin).limit(secs(30));
        let add = if line.len() < 4000 {
            security.arg("-i").stdin(line)
        } else {
            security.args(["add-generic-password", "-U", "-a", account(&app.config.user), "-s", &service, "-X", &secret])
        };
        add.run().await.map_err(failed)?;
        if from_keychain(app, &service).await.as_deref() != Some(json.trim()) {
            return Err(failed(format!("couldn't save the login in the macOS keychain as \"{service}\" (is the keychain locked?)")));
        }
    }
    Ok(())
}
