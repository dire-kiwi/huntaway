//! What of a host's Claude Code and Codex configs goes into a Space (apps/server/src/spaces/agentFiles.ts, HE-35),
//! plainly. Their sign-ins go in without their refresh tokens: Anthropic and OpenAI rotate a refresh token when it is
//! used, so a Space that refreshed would sign the host out. A Space's agents use the access token until it expires,
//! and the board copies a fresh one in when asked (`spaces.syncAgents`) and whenever the Space starts. No I/O here.

use huntaway_mcp::js;
use serde_json::{Map, Value, json};

/// A file to write in the desktop user's home: its path under it and its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeFile {
    pub path: String,
    pub contents: String,
    /// Readable by its owner only.
    pub secret: bool,
}

fn object(text: &str) -> Option<Map<String, Value>> {
    match huntaway_protocol::json_text::from_str(text) {
        Ok(Value::Object(o)) => Some(o),
        _ => None,
    }
}

fn encode(v: Map<String, Value>) -> String {
    js::pretty(&Value::Object(v))
}

/// Claude Code's `.credentials.json` without its refresh token; None if it isn't one.
pub fn claude_credentials(text: &str) -> Option<String> {
    let mut creds = object(text)?;
    if let Some(Value::Object(oauth)) = creds.get_mut("claudeAiOauth") {
        oauth.shift_remove("refreshToken");
    }
    Some(encode(creds))
}

/// Codex's `auth.json` with its refresh token emptied (kept as a field, which Codex expects); None if it isn't one.
pub fn codex_auth(text: &str) -> Option<String> {
    let mut auth = object(text)?;
    if let Some(Value::Object(tokens)) = auth.get_mut("tokens") {
        tokens.insert("refresh_token".into(), json!(""));
    }
    Some(encode(auth))
}

/// Claude Code's `settings.json` for a Space: the host's (if it has one), with the config's proxy in its `env` so the
/// Space's agents go through it too. Hooks and status lines that run programs are left out: they name the host's paths.
pub fn claude_settings(text: Option<&str>, proxy_env: &[(String, String)]) -> String {
    let mut settings = text.and_then(object).unwrap_or_default();
    for k in ["hooks", "statusLine", "apiKeyHelper"] {
        settings.shift_remove(k);
    }
    if proxy_env.is_empty() {
        return encode(settings);
    }
    let mut env = match settings.get("env") {
        Some(Value::Object(e)) => e.clone(),
        _ => Map::new(),
    };
    for (k, v) in proxy_env {
        env.insert(k.clone(), json!(v));
    }
    settings.insert("env".into(), Value::Object(env));
    encode(settings)
}

/// `~/.claude.json` for a Space whose Claude Code hasn't run: past its first-run questions.
pub fn claude_state() -> String {
    js::pretty(
        &json!({"hasCompletedOnboarding": true, "theme": "dark", "bypassPermissionsModeAccepted": false}),
    )
}

/// What a Claude Code config folder gives a Space, from the files read in it (None where one isn't there).
pub fn claude_files(
    credentials: Option<&str>,
    settings: Option<&str>,
    memory: Option<&str>,
    proxy_env: &[(String, String)],
) -> Vec<HomeFile> {
    let mut out = Vec::new();
    if let Some(creds) = credentials.and_then(claude_credentials) {
        out.push(HomeFile {
            path: ".claude/.credentials.json".into(),
            contents: creds,
            secret: true,
        });
    }
    out.push(HomeFile {
        path: ".claude/settings.json".into(),
        contents: claude_settings(settings, proxy_env),
        secret: !proxy_env.is_empty(),
    });
    if let Some(m) = memory {
        out.push(HomeFile {
            path: ".claude/CLAUDE.md".into(),
            contents: m.to_owned(),
            secret: false,
        });
    }
    out
}

/// What a Codex config folder gives a Space.
pub fn codex_files(auth: Option<&str>, config: Option<&str>) -> Vec<HomeFile> {
    let mut out = Vec::new();
    if let Some(a) = auth.and_then(codex_auth) {
        out.push(HomeFile {
            path: ".codex/auth.json".into(),
            contents: a,
            secret: true,
        });
    }
    if let Some(c) = config {
        out.push(HomeFile {
            path: ".codex/config.toml".into(),
            contents: c.to_owned(),
            secret: false,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // plain.test.ts, "what of a config goes into a Space".
    #[test]
    fn leaves_the_refresh_tokens_out() {
        let claude = claude_credentials(
            r#"{"claudeAiOauth":{"accessToken":"at","refreshToken":"rt","expiresAt":5}}"#,
        )
        .expect("credentials");
        assert!(!claude.contains("rt"));
        assert!(claude.contains(r#""accessToken": "at""#));
        let codex =
            codex_auth(r#"{"tokens":{"access_token":"at","refresh_token":"rt"}}"#).expect("auth");
        assert!(codex.contains(r#""refresh_token": """#));
        assert_eq!(claude_credentials("not json"), None);
    }

    #[test]
    fn keeps_the_settings_but_not_the_hooks_and_adds_the_configs_proxy() {
        let s = claude_settings(
            Some(
                r#"{"model":"opus","hooks":{"Stop":[]},"statusLine":{"command":"x"},"env":{"A":"1"}}"#,
            ),
            &[("ANTHROPIC_BASE_URL".into(), "http://p".into())],
        );
        assert_eq!(
            serde_json::from_str::<Value>(&s).unwrap(),
            json!({"model": "opus", "env": {"A": "1", "ANTHROPIC_BASE_URL": "http://p"}})
        );
        assert_eq!(claude_settings(None, &[]), "{}");
    }

    #[test]
    fn gives_no_credentials_file_for_a_config_folder_without_one() {
        let files = claude_files(None, None, Some("be kind"), &[]);
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, [".claude/settings.json", ".claude/CLAUDE.md"]);
    }
}
