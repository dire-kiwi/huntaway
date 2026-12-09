//! `huntaway google-auth [--client-secret <file>] [--credentials-dir <dir>] [--port <port>]`
//! (apps/server/src/cli/googleAuth.ts, assistant/googleText.ts's consent half; inventory 02 §2.12): the Google consent
//! step on a headless assistant host. Google's loopback flow for a Desktop app client with PKCE: it listens on
//! `127.0.0.1:<port>` (8765), prints the consent URL, waits up to 15 minutes for the browser to come back with a code,
//! swaps it for tokens and writes them as workspace-mcp keeps its credentials (`<dir>/<email>.json`, 0600).

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use huntaway_assistant::assistant::google::{TokenClient, credentials_file};
use serde_json::{Map, Value};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const CONSENT_PORT: u16 = 8765;
pub const AUTH_URI: &str = "https://accounts.google.com/o/oauth2/auth";
pub const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const WAIT: Duration = Duration::from_secs(15 * 60);

/// The scopes workspace-mcp asks for with Gmail, Calendar and Drive.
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

/// An OAuth client, from the JSON Google Cloud's console downloads. `web`: a Web application client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub client_id: String,
    pub client_secret: String,
    pub auth_uri: String,
    pub token_uri: String,
    pub web: bool,
}

/// The client in a `client_secret.json`.
pub fn read_client(text: &str) -> Result<Client, String> {
    let v: Value = huntaway_protocol::json_text::from_str(text)
        .map_err(|_| "the client secret file isn't JSON".to_owned())?;
    let (c, web) = match (v.get("installed"), v.get("web")) {
        (Some(c), _) if c.is_object() => (c, false),
        (_, Some(c)) if c.is_object() => (c, true),
        _ => {
            return Err(
                "the client secret file has no \"installed\" (Desktop app) or \"web\" client in it"
                    .into(),
            );
        }
    };
    let field = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let client_id = field("client_id").ok_or("the client secret file has no client_id")?;
    let client_secret =
        field("client_secret").ok_or("the client secret file has no client_secret")?;
    Ok(Client {
        client_id,
        client_secret,
        auth_uri: field("auth_uri").unwrap_or_else(|| AUTH_URI.into()),
        token_uri: field("token_uri").unwrap_or_else(|| TOKEN_URI.into()),
        web,
    })
}

/// `URLSearchParams`' encoding: `application/x-www-form-urlencoded`.
fn form(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// The consent URL: offline access, the consent screen every time, and PKCE's S256 `challenge`.
pub fn consent_url(c: &Client, redirect: &str, state: &str, challenge: &str) -> String {
    let scope = SCOPES.join(" ");
    format!(
        "{}?{}",
        c.auth_uri,
        form(&[
            ("client_id", &c.client_id),
            ("redirect_uri", redirect),
            ("response_type", "code"),
            ("scope", &scope),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("include_granted_scopes", "true"),
            ("state", state),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
        ])
    )
}

/// What the browser brought back to the redirect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callback {
    Code(String),
    Denied(String),
    Other,
}

/// Reads a request target (`/?state=…&code=…`) for the redirect's answer, if its state is `state`.
pub fn read_callback(target: &str, state: &str) -> Callback {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/" {
        return Callback::Other;
    }
    let q: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    if get("state").as_deref() != Some(state) {
        return Callback::Other;
    }
    match (get("code"), get("error")) {
        (Some(c), _) if !c.is_empty() => Callback::Code(c),
        (_, Some(e)) => Callback::Denied(e),
        _ => Callback::Other,
    }
}

/// The account an ID token is for: its `email` claim.
pub fn id_token_email(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?.trim_end_matches('=');
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let v: Value =
        huntaway_protocol::json_text::from_str(&huntaway_protocol::json_text::text_of(&bytes))
            .ok()?;
    v.get("email").and_then(Value::as_str).map(str::to_owned)
}

/// The credentials workspace-mcp reads, and the account's email; `now` in milliseconds.
pub fn credentials_json(c: &Client, token: &Value, now: i64) -> Result<(String, Value), String> {
    let s = |k: &str| token.get(k).and_then(Value::as_str);
    let refresh = s("refresh_token").filter(|r| !r.is_empty()).ok_or(
        "Google gave no refresh token. Remove the app's access at https://myaccount.google.com/permissions and sign in again.",
    )?;
    let email = s("id_token")
        .and_then(id_token_email)
        .ok_or("Google didn't say which account this is (no email in its ID token)")?;
    let scopes: Vec<Value> = match s("scope") {
        Some(sc) => sc
            .split_whitespace()
            .map(|x| Value::String(x.into()))
            .collect(),
        None => SCOPES.iter().map(|x| Value::String((*x).into())).collect(),
    };
    let expiry = token
        .get("expires_in")
        .and_then(Value::as_f64)
        .filter(|n| n.fract() == 0.0)
        .and_then(|n| chrono::DateTime::from_timestamp_millis(now + (n as i64) * 1000))
        .map(|t| Value::String(t.format("%Y-%m-%dT%H:%M:%S").to_string()))
        .unwrap_or(Value::Null);
    let mut creds = Map::new();
    creds.insert(
        "token".into(),
        s("access_token").map_or(Value::Null, |t| Value::String(t.into())),
    );
    creds.insert("refresh_token".into(), Value::String(refresh.into()));
    creds.insert("token_uri".into(), Value::String(c.token_uri.clone()));
    creds.insert("client_id".into(), Value::String(c.client_id.clone()));
    creds.insert(
        "client_secret".into(),
        Value::String(c.client_secret.clone()),
    );
    creds.insert("scopes".into(), Value::Array(scopes));
    creds.insert("expiry".into(), expiry);
    Ok((email, Value::Object(creds)))
}

/// Writes `content` to `path` readable by its owner alone, through a file beside it, in a folder made 0700.
pub fn write_private(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let dir = path.parent().unwrap_or(Path::new("/"));
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("making {}: {e}", dir.display()))?;
    }
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = std::fs::remove_file(&tmp);
    let wrote = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(content.as_bytes())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
    })();
    wrote.map_err(|e| format!("writing {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("writing {}: {e}", path.display()))
}

/// PKCE's S256 challenge for a verifier.
pub fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()))
}

fn random(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Who signing in signed in, where their credentials are, and the scopes Google didn't grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    pub email: String,
    pub file: String,
    pub missing: Vec<String>,
}

fn page(body: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><title>Huntaway</title><p style=\"font:16px system-ui;margin:3em\">{body}</p>"
    )
}

/// One request on the loopback listener: its target, answered; the flow's answer if it was the redirect.
async fn answer(mut stream: tokio::net::TcpStream, state: &str) -> Callback {
    let mut buf = vec![0u8; 16 * 1024];
    let mut got = 0;
    while got < buf.len() {
        match stream.read(&mut buf[got..]).await {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
        if buf[..got].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..got]);
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let cb = if method == "GET" {
        read_callback(target, state)
    } else {
        Callback::Other
    };
    let (status, body) = match &cb {
        Callback::Other => ("404 Not Found", page("Not found.")),
        Callback::Code(_) => (
            "200 OK",
            page("Signed in. You can close this tab and go back to the terminal."),
        ),
        Callback::Denied(_) => (
            "200 OK",
            page("Google didn't sign you in. See the terminal."),
        ),
    };
    let _ = stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await;
    let _ = stream.shutdown().await;
    cb
}

/// The flow on `listener` (its address is the redirect): `show` is given the consent URL and the redirect, then it
/// waits for the browser, swaps the code for tokens with `tokens` and writes them to `credentials_dir`.
pub async fn sign_in(
    listener: tokio::net::TcpListener,
    client: &Client,
    credentials_dir: &Path,
    tokens: &dyn TokenClient,
    show: impl FnOnce(&str, &str),
) -> Result<SignedIn, String> {
    let port = listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(CONSENT_PORT);
    let redirect = format!("http://127.0.0.1:{port}/");
    let state = random(24);
    let verifier = random(48);
    show(
        &consent_url(client, &redirect, &state, &challenge(&verifier)),
        &redirect,
    );
    let wait = async {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            match answer(stream, &state).await {
                Callback::Other => continue,
                cb => return cb,
            }
        }
    };
    let cb = tokio::time::timeout(WAIT, wait)
        .await
        .map_err(|_| "gave up waiting for the browser".to_owned())?;
    let code = match cb {
        Callback::Code(c) => c,
        Callback::Denied(e) => return Err(format!("Google said: {e}")),
        Callback::Other => return Err("Google said: nothing".into()),
    };
    let form: Vec<(String, String)> = [
        ("code", code.as_str()),
        ("client_id", &client.client_id),
        ("client_secret", &client.client_secret),
        ("redirect_uri", &redirect),
        ("grant_type", "authorization_code"),
        ("code_verifier", &verifier),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
    .collect();
    let (status, body) = tokens
        .post(&client.token_uri, form)
        .await
        .map_err(|e| format!("exchanging Google's code for tokens: {e}"))?;
    let answer: Option<Value> = huntaway_protocol::json_text::from_str(&body).ok();
    let token = match answer {
        Some(a) if (200..300).contains(&status) => a,
        a => {
            let why = a
                .map(|a| {
                    [a.get("error"), a.get("error_description")]
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(": ")
                })
                .unwrap_or_default();
            return Err(format!(
                "exchanging Google's code for tokens: Google said {status}{}",
                if why.is_empty() {
                    String::new()
                } else {
                    format!(" ({why})")
                }
            ));
        }
    };
    let (email, creds) = credentials_json(client, &token, chrono::Utc::now().timestamp_millis())?;
    let file = credentials_dir.join(credentials_file(&email));
    write_private(&file, &creds.to_string())?;
    let granted: Vec<&str> = creds["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    Ok(SignedIn {
        email,
        file: file.display().to_string(),
        missing: SCOPES
            .iter()
            .filter(|s| !granted.contains(s))
            .map(|s| (*s).to_owned())
            .collect(),
    })
}

fn host_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|h| h.trim().to_owned())
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "<this host>".into())
}

async fn google_auth(
    client_secret: Option<String>,
    credentials_dir: Option<String>,
    port: i64,
) -> Result<(), String> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let secret_path = client_secret
        .unwrap_or_else(|| huntaway_assistant::assistant::google::default_client_secret(&home));
    let text = huntaway_platform::files::read_text(&secret_path).map_err(|e| {
        // Effect's `PlatformError` message: its reason, the method and the path.
        let reason = match e.kind() {
            std::io::ErrorKind::NotFound => "NotFound",
            std::io::ErrorKind::PermissionDenied => "PermissionDenied",
            _ => "Unknown",
        };
        format!(
            "reading the OAuth client from {secret_path}: {reason}: FileSystem.readFile ({secret_path})"
        )
    })?;
    let client = read_client(&text).map_err(|e| format!("in {secret_path}: {e}"))?;
    let dir = credentials_dir
        .unwrap_or_else(|| huntaway_assistant::assistant::google::default_credentials_dir(&home));
    let host = host_name();
    println!(
        "Signing in to Google for the assistant's Google server, with the OAuth client in {secret_path}."
    );
    let listener = match u16::try_from(port) {
        Ok(p) => tokio::net::TcpListener::bind(("127.0.0.1", p)).await.ok(),
        Err(_) => None,
    }
    .ok_or_else(|| {
        format!("listening on 127.0.0.1:{port} (pick another with --port, and forward that one)")
    })?;
    let tokens = huntaway_assistant::assistant::google::ReqwestToken::default();
    let web = client.web;
    let done = sign_in(listener, &client, Path::new(&dir), &tokens, |url, redirect| {
        let at = redirect
            .trim_end_matches('/')
            .rsplit(':')
            .next()
            .unwrap_or("")
            .to_owned();
        if web {
            println!(
                "\nThat's a Web application client: Google sends the browser back only to its registered redirect URIs, so add {redirect} to them (or use a Desktop app client)."
            );
        }
        println!(
            "\n1. Forward this port from the machine your browser is on, if you haven't (in another terminal there):\n\n     ssh -N -L {at}:127.0.0.1:{at} {host}\n"
        );
        println!("2. Open this in that browser, sign in and allow access:\n\n     {url}\n");
        println!(
            "Waiting for Google to send the browser back to {redirect} (up to 15 minutes)…"
        );
    })
    .await?;
    println!(
        "\nSigned in as {}. Its credentials are in {} (readable by you alone).",
        done.email, done.file
    );
    if !done.missing.is_empty() {
        println!(
            "Google didn't grant all it was asked for (some boxes were left unticked): {}. Run this again to give them.",
            done.missing.join(", ")
        );
    }
    println!(
        "The assistant's Google card shows it as connected. The Google server picks it up from its next run."
    );
    Ok(())
}

/// `huntaway google-auth`: the exit code.
pub fn run(client_secret: Option<String>, credentials_dir: Option<String>, port: i64) -> i32 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    match rt.block_on(google_auth(client_secret, credentials_dir, port)) {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("huntaway google-auth: {reason}");
            1
        }
    }
}

#[cfg(test)]
#[path = "google_auth_tests.rs"]
mod tests;
