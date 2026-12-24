//! What a Space is given of the agents' configs: their logins without what renews them (which stays this host's, as a
//! renewal elsewhere would end it here), and their settings without what runs this host's programs.

use serde_json::{Map, Value, json};

use crate::platform::json;

/// A file of the desktop user's home folder.
#[derive(Clone, Debug, PartialEq)]
pub struct HomeFile {
    pub path: &'static str,
    pub contents: String,
    pub is_secret: bool,
}

fn object(text: &str) -> Option<Map<String, Value>> {
    json::from_str(text).ok()
}
fn pretty(v: Map<String, Value>) -> String {
    serde_json::to_string_pretty(&Value::from(v)).unwrap_or_default()
}

fn claude_credentials(text: &str) -> Option<String> {
    let mut all = object(text)?;
    if let Some(login) = all.get_mut("claudeAiOauth").and_then(Value::as_object_mut) {
        login.shift_remove("refreshToken");
    }
    Some(pretty(all))
}
fn codex_auth(text: &str) -> Option<String> {
    let mut all = object(text)?;
    if let Some(tokens) = all.get_mut("tokens").and_then(Value::as_object_mut) {
        tokens.insert("refresh_token".into(), "".into());
    }
    Some(pretty(all))
}
fn claude_settings(text: Option<&str>, api: Vec<(String, String)>) -> String {
    let mut all = text.and_then(object).unwrap_or_default();
    for own in ["hooks", "statusLine", "apiKeyHelper"] {
        all.shift_remove(own);
    }
    if !api.is_empty() {
        let mut env = all.get("env").and_then(Value::as_object).cloned().unwrap_or_default();
        env.extend(api.into_iter().map(|(k, v)| (k, v.into())));
        all.insert("env".into(), env.into());
    }
    pretty(all)
}

/// Claude Code's, from the config's folder, with the environment of an API of its own.
pub fn claude(read: impl Fn(&str) -> Option<String>, api: Vec<(String, String)>) -> Vec<HomeFile> {
    let login = read(".credentials.json").and_then(|t| claude_credentials(&t));
    let is_secret = !api.is_empty();
    let settings = claude_settings(read("settings.json").as_deref(), api);
    let file = |path, contents, is_secret| HomeFile { path, contents, is_secret };
    [
        login.map(|c| file(".claude/.credentials.json", c, true)),
        Some(file(".claude/settings.json", settings, is_secret)),
        read("CLAUDE.md").map(|c| file(".claude/CLAUDE.md", c, false)),
    ]
    .into_iter()
    .flatten()
    .collect()
}
/// What Claude Code asks at its first start, answered.
pub fn claude_state() -> HomeFile {
    let state = json!({"hasCompletedOnboarding": true, "theme": "dark", "bypassPermissionsModeAccepted": false});
    HomeFile { path: ".claude.json", contents: serde_json::to_string_pretty(&state).unwrap_or_default(), is_secret: false }
}
pub fn codex(read: impl Fn(&str) -> Option<String>) -> Vec<HomeFile> {
    let login = read("auth.json").and_then(|t| codex_auth(&t)).map(|contents| HomeFile { path: ".codex/auth.json", contents, is_secret: true });
    let config = read("config.toml").map(|contents| HomeFile { path: ".codex/config.toml", contents, is_secret: false });
    login.into_iter().chain(config).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_goes_without_what_renews_it() {
        let all = json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt", "expiresAt": 5}}).to_string();
        let found = claude(|f| (f == ".credentials.json").then(|| all.clone()), vec![]);
        assert_eq!(found.iter().map(|f| (f.path, f.is_secret)).collect::<Vec<_>>(), [(".claude/.credentials.json", true), (".claude/settings.json", false)]);
        assert!(found[0].contents.contains("\"accessToken\": \"at\"") && !found[0].contents.contains("rt\""));
        let auth = json!({"tokens": {"access_token": "at", "refresh_token": "rt"}}).to_string();
        assert!(codex(|f| (f == "auth.json").then(|| auth.clone()))[0].contents.contains("\"refresh_token\": \"\""));
        assert_eq!(claude_credentials("not json"), None);
    }

    #[test]
    fn settings_go_without_this_hosts_programs() {
        let own = json!({"model": "opus", "hooks": {"Stop": []}, "statusLine": {"command": "x"}, "env": {"A": "1"}}).to_string();
        let read = |text: String| serde_json::from_str::<Value>(&text).unwrap();
        let api = vec![("ANTHROPIC_BASE_URL".to_owned(), "http://p".to_owned())];
        assert_eq!(read(claude_settings(Some(&own), api)), json!({"model": "opus", "env": {"A": "1", "ANTHROPIC_BASE_URL": "http://p"}}));
        assert_eq!(read(claude_settings(None, vec![])), json!({}));
        let found = claude(|f| (f == "CLAUDE.md").then(|| "be kind".into()), vec![]);
        assert_eq!(found.iter().map(|f| f.path).collect::<Vec<_>>(), [".claude/settings.json", ".claude/CLAUDE.md"]);
    }
}
