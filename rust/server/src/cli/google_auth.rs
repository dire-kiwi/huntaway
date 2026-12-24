//! `huntaway google-auth`: signs in to Google for the assistant's Google server, on a host that may have no browser.

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::response::Html;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::assistant::google::token_request;
use crate::assistant::google_text::*;
use crate::platform::config::{Args, Flag, process_env};
use crate::platform::data_dir::{private_dir, write_private};
use crate::platform::lock::held;
use crate::platform::text::{secs, some};
use crate::platform::time;

pub const FLAGS: &[Flag] = &[
    Flag { name: "client-secret", env: "", value: true, about: "The OAuth client's JSON (default ~/.google_workspace_mcp/client_secret.json)" },
    Flag { name: "credentials-dir", env: "", value: true, about: "Where the credentials go (default ~/.google_workspace_mcp/credentials)" },
    Flag { name: "port", env: "", value: true, about: "The local port that Google sends the browser back to (default 8765)" },
];

struct SignedIn {
    email: String,
    file: String,
    /// What Google wasn't allowed of what it was asked for.
    missing: Vec<&'static str>,
}

fn page(body: &str) -> Html<String> {
    Html(format!("<!doctype html><meta charset=utf-8><title>Huntaway</title><p style=\"font:16px system-ui;margin:3em\">{body}</p>"))
}
fn random(bytes: usize) -> String {
    URL_SAFE_NO_PAD.encode((0..bytes).map(|_| rand::random::<u8>()).collect::<Vec<_>>())
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Shows the address to sign in at, waits for the browser to come back, and keeps the credentials it brings.
async fn sign_in(client: &Client, dir: &str, listener: TcpListener, show: impl FnOnce(&str, &str)) -> Result<SignedIn, String> {
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/");
    let (state, verifier) = (random(24), random(48));
    let (tell, answered) = oneshot::channel();
    let (tell, expected) = (Arc::new(Mutex::new(Some(tell))), state.clone());
    let answer = move |request: Request| async move {
        let target = request.uri().path_and_query().map(ToString::to_string).unwrap_or_default();
        let back = if request.method() == Method::GET { read_callback(&target, &expected) } else { Callback::Other };
        let said = match &back {
            Callback::Other => return (StatusCode::NOT_FOUND, page("Not found.")),
            Callback::Code(_) => "Signed in. You can close this tab and go back to the terminal.",
            Callback::Denied(_) => "Google didn't sign you in. See the terminal.",
        };
        if let Some(tell) = held(&tell).take() {
            let _ = tell.send(back);
        }
        (StatusCode::OK, page(said))
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = axum::serve(listener, axum::Router::new().fallback(answer)).with_graceful_shutdown(async move {
        let _ = stopped.await;
    });
    let serving = tokio::spawn(async move { serving.await });
    show(&consent_url(client, &redirect, &state, &challenge(&verifier))?, &redirect);
    let back = tokio::time::timeout(secs(15 * 60), answered).await;
    // The page that says so is sent first.
    let _ = stop.send(());
    let _ = tokio::time::timeout(secs(5), serving).await;
    let code = match back {
        Err(_) => return Err("gave up waiting for the browser".into()),
        Ok(Ok(Callback::Code(code))) => code,
        Ok(Ok(Callback::Denied(error))) => return Err(format!("Google said: {error}")),
        Ok(_) => return Err("Google said: nothing".into()),
    };
    let form = [
        ("code", &*code),
        ("client_id", &client.id),
        ("client_secret", &client.secret),
        ("redirect_uri", &redirect),
        ("grant_type", "authorization_code"),
        ("code_verifier", &verifier),
    ];
    let token = token_request(&reqwest::Client::new(), &client.token_uri, &form).await;
    let token = token.map_err(|e| format!("exchanging Google's code for tokens: {e}"))?;
    let (email, kept) = credentials(client, token, time::now_ms())?;
    let file = format!("{dir}/{}", credentials_file(&email));
    let text = serde_json::to_string(&kept).map_err(|e| e.to_string())?;
    let made = if Path::new(dir).exists() { Ok(()) } else { private_dir(Path::new(dir)) };
    made.and_then(|()| write_private(Path::new(&file), text)).map_err(|e| format!("writing {file}: {e}"))?;
    let granted = kept.granted();
    Ok(SignedIn { email, file, missing: SCOPES.into_iter().filter(|s| !granted.iter().any(|g| g == s)).collect() })
}

async fn guided(own: &[String]) -> Result<(), String> {
    let args = Args::read(FLAGS, own)?;
    let given = |name: &str| args.text(name, &process_env, FLAGS);
    let home = process_env("HOME").unwrap_or_else(|| "/".into());
    let port = match given("port") {
        Some(p) => p.parse::<u16>().map_err(|_| format!("--port takes a port, not {p}"))?,
        None => CONSENT_PORT,
    };
    let secret = given("client-secret").unwrap_or_else(|| default_client_secret(&home));
    let text = std::fs::read_to_string(&secret).map_err(|e| format!("reading the OAuth client from {secret}: {e}"))?;
    let client = read_client(&text).map_err(|why| format!("in {secret}: {why}"))?;
    let dir = given("credentials-dir").unwrap_or_else(|| default_credentials_dir(&home));
    let host = std::fs::read_to_string("/etc/hostname").ok().and_then(|h| some(&h)).unwrap_or_else(|| "<this host>".into());
    println!("Signing in to Google for the assistant's Google server, with the OAuth client in {secret}.");
    let listening = TcpListener::bind(("127.0.0.1", port)).await;
    let listener = listening.map_err(|_| format!("listening on 127.0.0.1:{port} (pick another with --port, and forward that one)"))?;
    let at = listener.local_addr().map_or(port, |a| a.port());
    let done = sign_in(&client, &dir, listener, |url, redirect| {
        if client.is_web {
            println!(
                "\nThat's a Web application client: Google sends the browser back only to its registered redirect URIs, so add {redirect} to them (or use a Desktop app client)."
            );
        }
        println!(
            "\n1. Forward this port from the machine your browser is on, if you haven't (in another terminal there):\n\n     ssh -N -L {at}:127.0.0.1:{at} {host}\n\n2. Open this in that browser, sign in and allow access:\n\n     {url}\n\nWaiting for Google to send the browser back to {redirect} (up to 15 minutes)…"
        );
    });
    let done = done.await?;
    println!("\nSigned in as {}. Its credentials are in {} (readable by you alone).", done.email, done.file);
    if !done.missing.is_empty() {
        let missing = done.missing.join(", ");
        println!("Google didn't grant all it was asked for (some boxes were left unticked): {missing}. Run this again to give them.");
    }
    println!("The assistant's Google card shows it as connected. The Google server picks it up from its next run.");
    Ok(())
}
pub async fn run(own: &[String]) -> u8 {
    match guided(own).await {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("huntaway google-auth: {why}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;

    /// Signs in at a fake Google, whose browser does what it is told with the state.
    async fn flow(dir: &str, back: fn(&str) -> String) -> (Result<SignedIn, String>, Vec<String>) {
        let seen = Arc::new(Mutex::new(vec![]));
        let asked = seen.clone();
        let id = format!("h.{}.s", URL_SAFE_NO_PAD.encode("{\"email\": \"sam@example.com\"}"));
        let granted: Vec<&str> = SCOPES.into_iter().filter(|s| !s.contains("drive")).collect();
        let token = json!({"access_token": "at", "expires_in": 3599, "refresh_token": "rt", "scope": granted.join(" "), "id_token": id}).to_string();
        let answer = async move |body: String| {
            asked.lock().unwrap().push(body);
            token
        };
        let google = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}/token", google.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(google, axum::Router::new().route("/token", axum::routing::post(answer))).await });
        let client = json!({"installed": {"client_id": "id", "client_secret": "shh", "token_uri": uri}}).to_string();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let browse = |url: &str, redirect: &str| {
            let state = reqwest::Url::parse(url).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
            let redirect = redirect.to_owned();
            tokio::spawn(async move {
                let get = async |rest: &str| reqwest::get(format!("{redirect}{rest}")).await.unwrap().status().as_u16();
                assert_eq!([get("favicon.ico").await, get("?state=nope&code=the-code").await], [404, 404]);
                assert_eq!(get(&back(&state)).await, 200);
            });
        };
        let done = sign_in(&read_client(&client).unwrap(), dir, listener, browse).await;
        let seen = seen.lock().unwrap().clone();
        (done, seen)
    }

    #[tokio::test]
    async fn signing_in_keeps_the_accounts_credentials_to_the_user() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let root = format!("{}/huntaway-test-{}", std::env::temp_dir().display(), crate::platform::text::uuid());
        let dir = format!("{root}/credentials");
        std::fs::create_dir(&root).unwrap();
        let (done, seen) = flow(&dir, |state| format!("?state={state}&code=the-code")).await;
        let done = done.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((&*done.email, &done.file), ("sam@example.com", &format!("{dir}/sam@example.com.json")));
        assert!(done.missing.len() == 3 && done.missing.iter().all(|s| s.contains("drive")));
        assert!(seen[0].contains("code=the-code") && seen[0].contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A") && seen[0].contains("code_verifier="));
        let kept: Credentials = serde_json::from_str(&std::fs::read_to_string(&done.file).unwrap()).unwrap();
        assert_eq!((kept.refresh_token.as_deref(), kept.expiry.map(|e| e.len())), (Some("rt"), Some(19)));
        let mode = |path: &str| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&done.file), mode(&dir)), (0o600, 0o700));

        let (denied, _) = flow(&format!("{root}/denied"), |state| format!("?state={state}&error=access_denied")).await;
        assert!(denied.err().unwrap().contains("access_denied") && !Path::new(&format!("{root}/denied")).exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
