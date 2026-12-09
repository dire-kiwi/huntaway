//! The assistant's Google card (apps/server/src/assistant/Google.ts and googleText.ts; inventory 02, 2.12): a set-up
//! helper around a global MCP server named `google` (workspace-mcp under `uvx`, switched on for the profile), and what
//! the card shows of it, read from the server's config and the files it reads, on this host. With `check`, the
//! account's refresh token is tried with Google once, through a [`TokenClient`] (tests give their own; nothing here
//! reaches Google but `ReqwestToken`).
//!
//! The global server's row and the profile's switch are the agent tools' (`AgentTools`, which keeps no cache): they're
//! read and written here with its SQL, and `agent_tools_changed` published as it does. The consent flow (`huntaway
//! google-auth`, `cli/googleAuth.ts`) is the server's `cli::google_auth`.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_protocol::contracts::{GoogleAccount, GoogleFile, GoogleServer, GoogleStatus};
use huntaway_protocol::errors::RpcError;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Assistant, BoxFuture};

/// The MCP server's name, so its tools are `mcp__google__<tool>`.
pub const SERVER: &str = "google";
/// The package `uvx` runs, pinned.
pub const PACKAGE: &str = "workspace-mcp@2.3.0";
pub const SERVER_ARGS: [&str; 7] = [
    "--single-user",
    "--tools",
    "gmail",
    "calendar",
    "drive",
    "--tool-tier",
    "extended",
];
pub const CLIENT_SECRET_ENV: &str = "GOOGLE_CLIENT_SECRET_PATH";
pub const CREDENTIALS_ENV: &str = "WORKSPACE_MCP_CREDENTIALS_DIR";
pub const EMAIL_ENV: &str = "USER_GOOGLE_EMAIL";
/// The port `huntaway google-auth` listens on by default (on 127.0.0.1), which `ssh -L` forwards.
pub const CONSENT_PORT: u16 = 8765;
pub const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

/// The scopes the brief can't do without (a broader one covers each).
const NEEDED: [(&str, &[&str]); 3] = [
    (
        "https://www.googleapis.com/auth/gmail.readonly",
        &[
            "https://www.googleapis.com/auth/gmail.modify",
            "https://mail.google.com/",
        ],
    ),
    (
        "https://www.googleapis.com/auth/calendar.readonly",
        &["https://www.googleapis.com/auth/calendar"],
    ),
    (
        "https://www.googleapis.com/auth/drive.readonly",
        &["https://www.googleapis.com/auth/drive"],
    ),
];

/// What the brief needs that `scopes` doesn't grant.
pub fn missing_scopes(scopes: &[String]) -> Vec<String> {
    NEEDED
        .iter()
        .filter(|(s, broader)| {
            !scopes
                .iter()
                .any(|g| g == s || broader.contains(&g.as_str()))
        })
        .map(|(s, _)| s.to_string())
        .collect()
}

pub fn home_dir(home: &str) -> String {
    format!("{home}/.google_workspace_mcp")
}
pub fn default_client_secret(home: &str) -> String {
    format!("{}/client_secret.json", home_dir(home))
}
pub fn default_credentials_dir(home: &str) -> String {
    format!("{}/credentials", home_dir(home))
}

/// The server's `mcpServers` entry: `uvx` running workspace-mcp, with absolute paths, and the account when it's known.
pub fn server_config(home: &str, email: Option<&str>) -> Value {
    let mut env = Map::new();
    env.insert(CLIENT_SECRET_ENV.into(), json!(default_client_secret(home)));
    env.insert(CREDENTIALS_ENV.into(), json!(default_credentials_dir(home)));
    if let Some(e) = email {
        env.insert(EMAIL_ENV.into(), json!(e));
    }
    let mut args = vec![PACKAGE];
    args.extend(SERVER_ARGS);
    json!({ "type": "stdio", "command": "uvx", "args": args, "env": env })
}

/// A credentials file's name for an account, as workspace-mcp makes it (Python's `quote(email, safe="@._-")`).
pub fn credentials_file(email: &str) -> String {
    let mut name = String::new();
    for b in email.bytes() {
        if b.is_ascii_alphanumeric() || b"@._-".contains(&b) {
            name.push(b as char);
        } else {
            name += &format!("%{b:02X}");
        }
    }
    format!("{name}.json")
}

/// The account a credentials file is for, from its name (undoing `credentials_file`), if it's one.
pub fn account_of(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".json")?;
    let bytes = stem.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 3 <= bytes.len()
            && let Ok(h) = u8::from_str_radix(
                std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"),
                16,
            )
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push(h);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().filter(|e| e.contains('@'))
}

/// A credentials file as workspace-mcp keeps it.
#[derive(Default, Deserialize)]
pub struct Credentials {
    pub refresh_token: Option<String>,
    pub token_uri: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub scopes: Option<Vec<Value>>,
}

fn credentials(text: &str) -> Option<Credentials> {
    huntaway_protocol::json_text::from_str(text).ok()
}

fn account_from(
    email: String,
    file: String,
    private: bool,
    c: Option<&Credentials>,
) -> GoogleAccount {
    let scopes: Vec<String> = c
        .and_then(|c| c.scopes.as_ref())
        .map(|s| {
            s.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    GoogleAccount {
        email,
        file,
        refresh_token: c
            .and_then(|c| c.refresh_token.as_deref())
            .is_some_and(|r| !r.is_empty()),
        private,
        missing_scopes: missing_scopes(&scopes),
        scopes,
    }
}

/// A config's env value, if it sets it (and it isn't blank).
fn env_of<'a>(env: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    env.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// What the card's status is made from.
pub struct StatusFacts {
    pub server: Option<GoogleServer>,
    pub env: Map<String, Value>,
    pub client_secret: GoogleFile,
    pub credentials_dir: String,
    pub accounts: Vec<GoogleAccount>,
    pub host: String,
}

/// Whether Google is connected for a profile's assistant here, and if not, why not.
pub fn status_of(f: StatusFacts) -> GoogleStatus {
    let secret_in_env = env_of(&f.env, "GOOGLE_OAUTH_CLIENT_ID").is_some()
        && env_of(&f.env, "GOOGLE_OAUTH_CLIENT_SECRET").is_some();
    let wanted = env_of(&f.env, EMAIL_ENV).map(str::to_owned);
    let accounts = &f.accounts;
    let account = match &wanted {
        Some(w) => accounts
            .iter()
            .find(|a| a.email.to_lowercase() == w.to_lowercase()),
        None => accounts
            .iter()
            .find(|a| a.refresh_token)
            .or(accounts.first()),
    };
    let consent = format!(
        "huntaway google-auth --client-secret {}",
        f.client_secret.path
    );
    let problem = match &f.server {
        None => Some("There's no Google server on this host yet: add it here.".to_owned()),
        Some(s) if !s.enabled => {
            Some("The Google server is switched off (Settings → Agent tools).".to_owned())
        }
        Some(s) if !s.on => Some(
            "The Google server isn't switched on for this profile: switch it on here.".to_owned(),
        ),
        Some(s) if !s.command_found => Some(format!(
            "{} isn't on this host's PATH: install uv (https://docs.astral.sh/uv/) for the user the host runs as.",
            s.command
        )),
        _ if !f.client_secret.exists && !secret_in_env => Some(format!(
            "There's no OAuth client at {}: download your Desktop app client's JSON there.",
            f.client_secret.path
        )),
        _ => match (account, &wanted) {
            (None, Some(w)) => Some(format!(
                "There are no credentials for {w} in {}: sign in with {consent}.",
                f.credentials_dir
            )),
            (None, None) => Some(format!(
                "Not signed in to Google yet: run {consent} on this host (see An assistant host in docs/guide/assistant.md)."
            )),
            (Some(a), _) if !a.refresh_token => Some(format!(
                "{}'s credentials have no refresh token, so they stop working within the hour: sign in again with {consent}.",
                a.email
            )),
            _ => None,
        },
    };
    let mut warnings = vec![];
    if let Some(a) = account {
        if !a.private {
            warnings.push(format!(
                "{} can be read by other users on this host: chmod 600 it.",
                a.file
            ));
        }
        if !a.missing_scopes.is_empty() {
            warnings.push(format!(
                "{} wasn't given everything the brief reads ({}): sign in again and tick every box.",
                a.email,
                a.missing_scopes.join(", ")
            ));
        }
    }
    if f.client_secret.exists && !f.client_secret.private {
        warnings.push(format!(
            "{} can be read by other users on this host: chmod 600 it.",
            f.client_secret.path
        ));
    }
    if wanted.is_none() && accounts.len() > 1 {
        warnings.push(format!(
            "There are credentials for {} accounts: set {EMAIL_ENV} in the server's env to pick one.",
            accounts.len()
        ));
    }
    GoogleStatus {
        connected: problem.is_none(),
        account: if problem.is_none() {
            account.map(|a| a.email.clone())
        } else {
            None
        },
        problem,
        warnings,
        server: f.server,
        client_secret: f.client_secret,
        credentials_dir: f.credentials_dir,
        accounts: f.accounts,
        consent_command: consent,
        host: f.host,
        consent_port: CONSENT_PORT as f64,
        verified: None,
        verify_error: None,
    }
}

/// What a routine's `{{google}}` says: `connected as <email>`, or `not connected: <why>`.
pub fn status_line(st: &GoogleStatus) -> String {
    if st.connected {
        format!("connected as {}", st.account.as_deref().unwrap_or(""))
    } else {
        format!("not connected: {}", st.problem.as_deref().unwrap_or(""))
    }
}

/// What Google's token endpoint answers.
#[derive(Default, Deserialize)]
struct TokenAnswer {
    error: Option<String>,
    error_description: Option<String>,
}

/// Why the token endpoint said no, from its status and answer.
fn token_error(status: u16, body: &str) -> String {
    let answer: Option<TokenAnswer> = huntaway_protocol::json_text::from_str(body).ok();
    let why = answer
        .map(|a| {
            [a.error, a.error_description]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(": ")
        })
        .unwrap_or_default();
    if why.is_empty() {
        format!("Google said {status}")
    } else {
        format!("Google said {status} ({why})")
    }
}

/// Posts a form to a token endpoint: its status and body, or why it couldn't be reached.
pub trait TokenClient: Send + Sync + 'static {
    fn post<'a>(
        &'a self,
        uri: &'a str,
        form: Vec<(String, String)>,
    ) -> BoxFuture<'a, Result<(u16, String), String>>;
}

/// The real one: reqwest, 30 seconds.
pub struct ReqwestToken(pub reqwest::Client);

impl Default for ReqwestToken {
    fn default() -> Self {
        ReqwestToken(huntaway_platform::http::client())
    }
}

impl TokenClient for ReqwestToken {
    fn post<'a>(
        &'a self,
        uri: &'a str,
        form: Vec<(String, String)>,
    ) -> BoxFuture<'a, Result<(u16, String), String>> {
        Box::pin(async move {
            let body = form_urlencoded(&form);
            let sent = self
                .0
                .post(uri)
                .header("accept", "application/json")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await
                .map_err(|e| {
                    if e.is_timeout() {
                        format!("reaching {uri}: it took too long to answer")
                    } else {
                        format!("reaching {uri}: {e}")
                    }
                })?;
            let status = sent.status().as_u16();
            Ok((status, sent.text().await.unwrap_or_default()))
        })
    }
}

fn form_urlencoded(form: &[(String, String)]) -> String {
    fn enc(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                    out.push(b as char)
                }
                b' ' => out.push('+'),
                _ => out += &format!("%{b:02X}"),
            }
        }
        out
    }
    form.iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The client in a `client_secret.json` (`installed` or `web`): its id and secret.
fn read_client(text: &str) -> Option<(String, String)> {
    let v: Value = huntaway_protocol::json_text::from_str(text).ok()?;
    let c = v.get("installed").or_else(|| v.get("web"))?;
    let field = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Some((field("client_id")?, field("client_secret")?))
}

pub struct Google {
    pub assistant: Arc<Assistant>,
    pub events: Arc<huntaway_platform::events::Events>,
    pub home: String,
    pub host_name: String,
    /// Where the server's command is looked for.
    pub path: String,
    pub token: Arc<dyn TokenClient>,
}

fn mode_of(p: &str) -> Option<std::fs::Metadata> {
    std::fs::metadata(p).ok()
}

impl Google {
    fn expand(&self, p: &str) -> String {
        if p == "~" {
            self.home.clone()
        } else if let Some(rest) = p.strip_prefix("~/") {
            format!("{}/{rest}", self.home)
        } else {
            p.to_owned()
        }
    }

    fn runnable(p: &str) -> bool {
        mode_of(p).is_some_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    /// Whether `cmd` can be run: a path to a file, or a name found on PATH.
    fn command_found(&self, cmd: &str) -> bool {
        let c = cmd.trim();
        if c.is_empty() {
            return false;
        }
        if c.contains('/') {
            return Self::runnable(&self.expand(c));
        }
        self.path
            .split(':')
            .any(|d| Self::runnable(&format!("{}/{c}", if d.is_empty() { "." } else { d })))
    }

    fn file_state(p: &str) -> GoogleFile {
        let m = mode_of(p);
        GoogleFile {
            path: p.to_owned(),
            exists: m.as_ref().is_some_and(|m| m.is_file()),
            private: m
                .as_ref()
                .is_some_and(|m| m.permissions().mode() & 0o077 == 0),
        }
    }

    /// The accounts with credentials in `dir`, by email.
    fn accounts(dir: &str) -> Vec<GoogleAccount> {
        let mut out = vec![];
        let Ok(names) = std::fs::read_dir(dir) else {
            return out;
        };
        for name in names.filter_map(|e| e.ok().and_then(|e| e.file_name().into_string().ok())) {
            let Some(email) = account_of(&name) else {
                continue;
            };
            let file = format!("{dir}/{name}");
            let Some(m) = mode_of(&file).filter(|m| m.is_file()) else {
                continue;
            };
            let text = huntaway_platform::files::read_text(&file).unwrap_or_default();
            out.push(account_from(
                email,
                file,
                m.permissions().mode() & 0o077 == 0,
                credentials(&text).as_ref(),
            ));
        }
        out.sort_by(|a, b| a.email.encode_utf16().cmp(b.email.encode_utf16()));
        out
    }

    /// The host's `google` server, if it has one (its id, config and whether it's enabled), and whether the profile
    /// switches it on.
    fn server_of(&self, profile: &str) -> Result<Option<(String, Value, bool, bool)>, Fail> {
        let db = &self.assistant.db;
        let row: Option<(String, String, i64)> = db.read(|c| {
            c.query_row(
                "SELECT id, config, enabled FROM agent_mcp_servers WHERE project_id IS NULL AND name = ?1",
                [SERVER],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })
        })?;
        let Some((id, config, enabled)) = row else {
            return Ok(None);
        };
        let on: Option<i64> = db.read(|c| {
            c.query_row(
                "SELECT enabled FROM agent_tool_switches WHERE scope = 'profile' AND scope_id = ?1 AND item_id = ?2",
                [profile, id.as_str()],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })
        })?;
        let config = huntaway_protocol::json_text::from_str(&config).unwrap_or(Value::Null);
        Ok(Some((id, config, enabled != 0, on == Some(1))))
    }

    fn read(&self, profile: &str) -> Result<GoogleStatus, Fail> {
        let server = self.server_of(profile)?;
        let env: Map<String, Value> = server
            .as_ref()
            .and_then(|(_, c, _, _)| c.get("env"))
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter(|(_, v)| v.is_string())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let secret = env_of(&env, CLIENT_SECRET_ENV)
            .map_or_else(|| default_client_secret(&self.home), |p| self.expand(p));
        let creds = env_of(&env, CREDENTIALS_ENV)
            .map_or_else(|| default_credentials_dir(&self.home), |p| self.expand(p));
        let state = server.map(|(id, config, enabled, on)| {
            let command = config
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            GoogleServer {
                id,
                enabled,
                on,
                command_found: self.command_found(&command),
                command,
            }
        });
        Ok(status_of(StatusFacts {
            server: state,
            env,
            client_secret: Self::file_state(&secret),
            accounts: Self::accounts(&creds),
            credentials_dir: creds,
            host: self.host_name.clone(),
        }))
    }

    /// Uses the account's refresh token once.
    async fn verify(&self, file: &str, client_secret: Option<&str>) -> Result<(), String> {
        let text = huntaway_platform::files::read_text(file)
            .map_err(|e| format!("reading {file}: {e}"))?;
        let v = credentials(&text).unwrap_or_default();
        let Some(refresh) = v.refresh_token.clone() else {
            return Err("its credentials have no refresh token".into());
        };
        let from_file = client_secret
            .and_then(|p| huntaway_platform::files::read_text(p).ok())
            .and_then(|t| read_client(&t));
        let id = v
            .client_id
            .clone()
            .or_else(|| from_file.as_ref().map(|c| c.0.clone()))
            .ok_or("no client id")?;
        let secret = v
            .client_secret
            .clone()
            .or_else(|| from_file.as_ref().map(|c| c.1.clone()))
            .ok_or("no client secret")?;
        let uri = v.token_uri.clone().unwrap_or_else(|| TOKEN_URI.into());
        let form = vec![
            ("refresh_token".into(), refresh),
            ("client_id".into(), id),
            ("client_secret".into(), secret),
            ("grant_type".into(), "refresh_token".into()),
        ];
        let refused =
            |e: String| format!("Google turned its refresh token away: sign in again: {e}");
        let (status, body) = self.token.post(&uri, form).await.map_err(refused)?;
        let answered =
            huntaway_protocol::json_text::from_str::<Value>(&body).is_ok_and(|v| v.is_object());
        if (200..300).contains(&status) && answered {
            Ok(())
        } else {
            Err(refused(token_error(status, &body)))
        }
    }

    /// The card's status for the profile's assistant here; `check` also tries the refresh token with Google.
    pub async fn status(&self, profile: &str, check: bool) -> Result<GoogleStatus, Fail> {
        self.assistant.here(profile)?;
        let mut st = self.read(profile)?;
        if !check || !st.connected {
            return Ok(st);
        }
        let file = st
            .accounts
            .iter()
            .find(|a| Some(&a.email) == st.account.as_ref())
            .map(|a| a.file.clone());
        let Some(file) = file else {
            st.verified = Some(false);
            return Ok(st);
        };
        let secret = st
            .client_secret
            .exists
            .then(|| st.client_secret.path.clone());
        match self.verify(&file, secret.as_deref()).await {
            Ok(()) => st.verified = Some(true),
            Err(e) => {
                st.verified = Some(false);
                st.verify_error = Some(e);
            }
        }
        Ok(st)
    }

    /// Adds the host's Google server (unless it has one called `google`) and switches it on for the profile.
    pub async fn setup(&self, profile: &str) -> Result<GoogleStatus, Fail> {
        self.assistant.here(profile)?;
        let id = match self.server_of(profile)? {
            Some((id, ..)) => id,
            None => {
                // The account to act as, if there's one signed in already.
                let signed_in: Vec<GoogleAccount> =
                    Self::accounts(&default_credentials_dir(&self.home))
                        .into_iter()
                        .filter(|a| a.refresh_token)
                        .collect();
                let email = (signed_in.len() == 1).then(|| signed_in[0].email.clone());
                let config = server_config(&self.home, email.as_deref());
                let id = huntaway_board::new_id();
                let at = huntaway_board::now();
                let added = self.assistant.db.tx(|tx| -> Result<(), Fail> {
                    tx.execute(
                        "INSERT INTO agent_mcp_servers (id, project_id, name, config, enabled, auto_allow, created_at, updated_at) VALUES (?1, NULL, ?2, ?3, 1, 0, ?4, ?4)",
                        rusqlite::params![id, SERVER, config.to_string(), at],
                    )?;
                    tx.emit("agent_tools_changed", Vec::<(String, Value)>::new());
                    Ok(())
                });
                if let Err(e) = added {
                    return Err(match e {
                        Fail::Defect(d) if d.contains("UNIQUE") => {
                            Fail::Error(RpcError::Unavailable {
                                what: "google server".into(),
                                reason: format!("there's an MCP server named {SERVER} already"),
                            })
                        }
                        e => e,
                    });
                }
                id
            }
        };
        self.assistant.db.tx(|tx| -> Result<(), Fail> {
            tx.execute(
                "INSERT INTO agent_tool_switches (scope, scope_id, item_id, enabled) VALUES ('profile', ?1, ?2, 1) ON CONFLICT (scope, scope_id, item_id) DO UPDATE SET enabled = 1",
                [profile, id.as_str()],
            )?;
            tx.emit("agent_tools_changed", Vec::<(String, Value)>::new());
            Ok(())
        })?;
        self.read(profile)
    }

    /// What a routine's `{{google}}` says: `connected as <email>`, or `not connected: <why>`.
    pub fn line(&self, profile: &str) -> String {
        match self.read(profile) {
            Ok(st) => status_line(&st),
            Err(_) => "not connected: its status couldn't be read".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_files_are_named_as_workspace_mcp_names_them() {
        assert_eq!(credentials_file("sam@example.com"), "sam@example.com.json");
        assert_eq!(
            credentials_file("sam+news@example.com"),
            "sam%2Bnews@example.com.json"
        );
        assert_eq!(
            account_of("sam%2Bnews@example.com.json").as_deref(),
            Some("sam+news@example.com")
        );
        assert_eq!(
            account_of("sam@example.com.json").as_deref(),
            Some("sam@example.com")
        );
        assert_eq!(account_of("oauth_states.json"), None);
        assert_eq!(account_of("notes.txt"), None);
        assert_eq!(account_of("a%2@b.json").as_deref(), Some("a%2@b"));
    }

    #[test]
    fn the_server_runs_workspace_mcp_pinned() {
        let c = server_config("/home/sam", Some("sam@example.com"));
        assert_eq!(c["type"], "stdio");
        assert_eq!(c["command"], "uvx");
        assert_eq!(
            c["args"],
            json!([
                PACKAGE,
                "--single-user",
                "--tools",
                "gmail",
                "calendar",
                "drive",
                "--tool-tier",
                "extended"
            ])
        );
        assert_eq!(c["env"][EMAIL_ENV], "sam@example.com");
        assert_eq!(
            c["env"][CLIENT_SECRET_ENV],
            "/home/sam/.google_workspace_mcp/client_secret.json"
        );
        assert_eq!(
            c["env"][CREDENTIALS_ENV],
            "/home/sam/.google_workspace_mcp/credentials"
        );
        assert!(
            server_config("/home/sam", None)["env"]
                .get(EMAIL_ENV)
                .is_none()
        );
    }

    #[test]
    fn a_token_endpoints_refusal_is_told() {
        assert_eq!(
            token_error(
                400,
                r#"{"error": "invalid_grant", "error_description": "Token has been expired or revoked."}"#
            ),
            "Google said 400 (invalid_grant: Token has been expired or revoked.)"
        );
        assert_eq!(token_error(500, "oops"), "Google said 500");
        assert_eq!(
            form_urlencoded(&[("a b".into(), "x/y".into())]),
            "a+b=x%2Fy"
        );
    }
}
