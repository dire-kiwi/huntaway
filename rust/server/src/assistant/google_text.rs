//! The Google server of the assistant's, in words: its configuration, its sign-in files and what is wrong with them.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::contract::types::{GoogleAccount, GoogleFile, GoogleServer, GoogleStatus};
use crate::platform::json;
use crate::platform::text::some;
use crate::platform::time;

pub const SERVER: &str = "google";
const PACKAGE: &str = "workspace-mcp@2.3.0";
pub const CLIENT_SECRET_ENV: &str = "GOOGLE_CLIENT_SECRET_PATH";
pub const CREDENTIALS_ENV: &str = "WORKSPACE_MCP_CREDENTIALS_DIR";
const EMAIL_ENV: &str = "USER_GOOGLE_EMAIL";
pub const CONSENT_PORT: u16 = 8765;
const AUTH_URI: &str = "https://accounts.google.com/o/oauth2/auth";
pub const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

pub const SCOPES: [&str; 15] = [
    "openid",
    "https://www.googleapis.com/auth/userinfo.email",
    "https://www.googleapis.com/auth/userinfo.profile",
    "https://www.googleapis.com/auth/gmail.readonly",
    "https://www.googleapis.com/auth/gmail.send",
    "https://www.googleapis.com/auth/gmail.compose",
    "https://www.googleapis.com/auth/gmail.modify",
    "https://www.googleapis.com/auth/gmail.labels",
    "https://www.googleapis.com/auth/gmail.settings.basic",
    "https://www.googleapis.com/auth/calendar",
    "https://www.googleapis.com/auth/calendar.readonly",
    "https://www.googleapis.com/auth/calendar.events",
    "https://www.googleapis.com/auth/drive",
    "https://www.googleapis.com/auth/drive.readonly",
    "https://www.googleapis.com/auth/drive.file",
];
/// What the brief reads, and the broader ones that cover it.
const NEEDED: [(&str, &[&str]); 3] = [
    ("https://www.googleapis.com/auth/gmail.readonly", &["https://www.googleapis.com/auth/gmail.modify", "https://mail.google.com/"]),
    ("https://www.googleapis.com/auth/calendar.readonly", &["https://www.googleapis.com/auth/calendar"]),
    ("https://www.googleapis.com/auth/drive.readonly", &["https://www.googleapis.com/auth/drive"]),
];
fn missing_scopes(scopes: &[String]) -> Vec<String> {
    let has = |s: &str| scopes.iter().any(|g| g == s);
    NEEDED.iter().filter(|(s, broader)| !has(s) && !broader.iter().any(|b| has(b))).map(|(s, _)| (*s).into()).collect()
}

pub fn default_client_secret(home: &str) -> String {
    format!("{home}/.google_workspace_mcp/client_secret.json")
}
pub fn default_credentials_dir(home: &str) -> String {
    format!("{home}/.google_workspace_mcp/credentials")
}
pub fn server_config(home: &str, email: Option<&str>) -> Value {
    let mut env = json!({CLIENT_SECRET_ENV: default_client_secret(home), CREDENTIALS_ENV: default_credentials_dir(home)});
    if let Some(email) = email {
        env[EMAIL_ENV] = email.into();
    }
    let args = [PACKAGE, "--single-user", "--tools", "gmail", "calendar", "drive", "--tool-tier", "extended"];
    json!({"type": "stdio", "command": "uvx", "args": args, "env": env})
}

/// The name that the server gives an account's credentials.
pub fn credentials_file(email: &str) -> String {
    let mut name = String::new();
    for b in email.bytes() {
        if b.is_ascii_alphanumeric() || b"@._-".contains(&b) {
            name.push(char::from(b));
        } else {
            _ = write!(name, "%{b:02X}");
        }
    }
    name + ".json"
}
pub fn account_of(file: &str) -> Option<String> {
    let name = file.strip_suffix(".json")?.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < name.len() {
        let coded = name.get(i + 1..i + 3).filter(|h| name[i] == b'%' && h.iter().all(u8::is_ascii_hexdigit));
        match coded.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(name[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok().filter(|email| email.contains('@'))
}

/// An account's credentials as the server's Python keeps them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credentials {
    pub token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_uri: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub scopes: Option<Vec<Value>>,
    pub expiry: Option<String>,
}
impl Credentials {
    pub fn granted(&self) -> Vec<String> {
        self.scopes.iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect()
    }
}
pub fn account(email: String, file: String, private: bool, credentials: Option<&Credentials>) -> GoogleAccount {
    let scopes = credentials.map(Credentials::granted).unwrap_or_default();
    let refresh_token = credentials.and_then(|c| c.refresh_token.as_ref()).is_some_and(|t| !t.is_empty());
    GoogleAccount { email, file, refresh_token, private, missing_scopes: missing_scopes(&scopes), scopes }
}

pub struct Facts {
    pub server: Option<GoogleServer>,
    pub env: BTreeMap<String, String>,
    pub client_secret: GoogleFile,
    pub credentials_dir: String,
    pub accounts: Vec<GoogleAccount>,
    pub host: String,
}
impl Facts {
    fn env(&self, name: &str) -> Option<String> {
        self.env.get(name).and_then(|v| some(v))
    }
    fn problem(&self, account: Option<&GoogleAccount>, consent: &str) -> Option<String> {
        let Some(server) = &self.server else { return Some("There's no Google server on this host yet: add it here.".into()) };
        if !server.enabled {
            return Some("The Google server is switched off (Settings → Agent tools).".into());
        }
        if !server.on {
            return Some("The Google server isn't switched on for this profile: switch it on here.".into());
        }
        if !server.command_found {
            return Some(format!("{} isn't on this host's PATH: install uv (https://docs.astral.sh/uv/) for the user the host runs as.", server.command));
        }
        let has_client_in_env = self.env("GOOGLE_OAUTH_CLIENT_ID").is_some() && self.env("GOOGLE_OAUTH_CLIENT_SECRET").is_some();
        if !self.client_secret.exists && !has_client_in_env {
            return Some(format!("There's no OAuth client at {}: download your Desktop app client's JSON there.", self.client_secret.path));
        }
        match (account, self.env(EMAIL_ENV)) {
            (Some(a), _) if a.refresh_token => None,
            (Some(a), _) => {
                Some(format!("{}'s credentials have no refresh token, so they stop working within the hour: sign in again with {consent}.", a.email))
            }
            (None, Some(wanted)) => Some(format!("There are no credentials for {wanted} in {}: sign in with {consent}.", self.credentials_dir)),
            (None, None) => Some(format!("Not signed in to Google yet: run {consent} on this host (see An assistant host in docs/guide/assistant.md).")),
        }
    }
}
pub fn status_of(f: Facts) -> GoogleStatus {
    let wanted = f.env(EMAIL_ENV);
    let account = match &wanted {
        Some(w) => f.accounts.iter().find(|a| a.email.to_lowercase() == w.to_lowercase()),
        None => f.accounts.iter().find(|a| a.refresh_token).or(f.accounts.first()),
    };
    let consent = format!("huntaway google-auth --client-secret {}", f.client_secret.path);
    let problem = f.problem(account, &consent);
    let mut warnings = vec![];
    let open = |file: &str| format!("{file} can be read by other users on this host: chmod 600 it.");
    if let Some(a) = account {
        if !a.private {
            warnings.push(open(&a.file));
        }
        if !a.missing_scopes.is_empty() {
            let missing = a.missing_scopes.join(", ");
            warnings.push(format!("{} wasn't given everything the brief reads ({missing}): sign in again and tick every box.", a.email));
        }
    }
    if f.client_secret.exists && !f.client_secret.private {
        warnings.push(open(&f.client_secret.path));
    }
    if wanted.is_none() && f.accounts.len() > 1 {
        warnings.push(format!("There are credentials for {} accounts: set {EMAIL_ENV} in the server's env to pick one.", f.accounts.len()));
    }
    GoogleStatus {
        connected: problem.is_none(),
        account: account.filter(|_| problem.is_none()).map(|a| a.email.clone()),
        problem,
        warnings,
        server: f.server,
        client_secret: f.client_secret,
        credentials_dir: f.credentials_dir,
        accounts: f.accounts,
        consent_command: consent,
        host: f.host,
        consent_port: f64::from(CONSENT_PORT),
        verified: None,
        verify_error: None,
    }
}
pub fn status_line(st: &GoogleStatus) -> String {
    if st.connected {
        format!("connected as {}", st.account.as_deref().unwrap_or_default())
    } else {
        format!("not connected: {}", st.problem.as_deref().unwrap_or_default())
    }
}

/// The OAuth client that the user downloaded.
#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub id: String,
    pub secret: String,
    pub auth_uri: String,
    pub token_uri: String,
    pub is_web: bool,
}
pub fn read_client(text: &str) -> Result<Client, String> {
    let file: Value = json::from_str(text).map_err(|_| "the client secret file isn't JSON")?;
    let (of, is_web) = if file["installed"].is_object() { (&file["installed"], false) } else { (&file["web"], true) };
    if !of.is_object() {
        return Err("the client secret file has no \"installed\" (Desktop app) or \"web\" client in it".into());
    }
    let field = |name: &str| of[name].as_str().and_then(some);
    Ok(Client {
        id: field("client_id").ok_or("the client secret file has no client_id")?,
        secret: field("client_secret").ok_or("the client secret file has no client_secret")?,
        auth_uri: field("auth_uri").unwrap_or_else(|| AUTH_URI.into()),
        token_uri: field("token_uri").unwrap_or_else(|| TOKEN_URI.into()),
        is_web,
    })
}

pub fn consent_url(c: &Client, redirect: &str, state: &str, challenge: &str) -> Result<String, String> {
    let params = [
        ("client_id", &*c.id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("scope", &SCOPES.join(" ")),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("include_granted_scopes", "true"),
        ("state", state),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
    ];
    Url::parse_with_params(&c.auth_uri, params).map(String::from).map_err(|e| format!("{} isn't an address: {e}", c.auth_uri))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Callback {
    Code(String),
    Denied(String),
    /// Not the browser coming back from Google.
    Other,
}
pub fn read_callback(target: &str, state: &str) -> Callback {
    let Some(url) = Url::parse("http://localhost").and_then(|u| u.join(target)).ok().filter(|u| u.path() == "/") else { return Callback::Other };
    let of = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    if of("state").as_deref() != Some(state) {
        return Callback::Other;
    }
    match (of("code").filter(|c| !c.is_empty()), of("error")) {
        (Some(code), _) => Callback::Code(code),
        (None, Some(error)) => Callback::Denied(error),
        (None, None) => Callback::Other,
    }
}

/// What Google's token address answers.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TokenAnswer {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    scope: Option<String>,
    expires_in: Option<f64>,
    error: Option<String>,
    error_description: Option<String>,
}
fn id_token_email(token: &str) -> Option<String> {
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?.trim_end_matches('=')).ok()?;
    json::from_slice::<Value>(&payload).ok()?["email"].as_str().map(str::to_owned)
}
/// Whose credentials an answer has, and them.
pub fn credentials(c: &Client, token: TokenAnswer, now: i64) -> Result<(String, Credentials), String> {
    let refresh = token.refresh_token.filter(|t| !t.is_empty());
    let refresh = refresh.ok_or("Google gave no refresh token. Remove the app's access at https://myaccount.google.com/permissions and sign in again.")?;
    let email = token.id_token.as_deref().and_then(id_token_email);
    let email = email.ok_or("Google didn't say which account this is (no email in its ID token)")?;
    let scopes = token.scope.map_or_else(|| SCOPES.map(Value::from).to_vec(), |s| s.split_whitespace().map(Value::from).collect());
    #[allow(clippy::cast_possible_truncation)]
    let expiry = token.expires_in.filter(|s| s.fract() == 0.0).map(|s| time::iso(now + s as i64 * 1000)[..19].to_owned());
    let kept = Credentials {
        token: token.access_token,
        refresh_token: Some(refresh),
        token_uri: Some(c.token_uri.clone()),
        client_id: Some(c.id.clone()),
        client_secret: Some(c.secret.clone()),
        scopes: Some(scopes),
        expiry,
    };
    Ok((email, kept))
}
pub fn token_error(status: u16, answer: Option<&TokenAnswer>) -> String {
    let why: Vec<&str> = answer.into_iter().flat_map(|a| [&a.error, &a.error_description]).flatten().map(String::as_str).collect();
    let why = if why.is_empty() { String::new() } else { format!(" ({})", why.join(": ")) };
    format!("Google said {status}{why}")
}
