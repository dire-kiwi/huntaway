//! googleAuth.test.ts's cases: against a token endpoint of the test's own (never Google's), with the test as the browser.

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use huntaway_assistant::assistant::BoxFuture;

use super::*;

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn id_token(email: &str) -> String {
    let b = |v: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
    format!(
        "{}.{}.sig",
        b(r#"{"alg":"none"}"#),
        b(&format!(r#"{{"email":"{email}"}}"#))
    )
}

/// A token endpoint like Google's: it takes `the-code` (with a verifier) for the flow's tokens; the forms it was sent.
#[derive(Default)]
struct FakeGoogle {
    seen: Mutex<Vec<Vec<(String, String)>>>,
}

impl TokenClient for FakeGoogle {
    fn post<'a>(
        &'a self,
        uri: &'a str,
        form: Vec<(String, String)>,
    ) -> BoxFuture<'a, Result<(u16, String), String>> {
        Box::pin(async move {
            let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            self.seen.lock().unwrap().push(form.clone());
            let ok = uri.ends_with("/token")
                && get("grant_type").as_deref() == Some("authorization_code")
                && get("code").as_deref() == Some("the-code")
                && get("code_verifier").is_some_and(|v| !v.is_empty());
            if !ok {
                return Ok((
                    400,
                    r#"{"error":"invalid_grant","error_description":"Bad code."}"#.into(),
                ));
            }
            let scope = SCOPES
                .iter()
                .filter(|s| !s.contains("drive"))
                .copied()
                .collect::<Vec<_>>()
                .join(" ");
            Ok((
                200,
                serde_json::json!({
                    "access_token": "at", "expires_in": 3599, "refresh_token": "rt", "scope": scope,
                    "id_token": id_token("sam@example.com"),
                })
                .to_string(),
            ))
        })
    }
}

fn client() -> Client {
    read_client(r#"{"installed":{"client_id":"id","client_secret":"shh","token_uri":"http://127.0.0.1:9/token"}}"#)
        .unwrap()
}

async fn get(url: &str) -> (u16, String) {
    let r = huntaway_platform::http::client()
        .get(url)
        .send()
        .await
        .unwrap();
    (r.status().as_u16(), r.text().await.unwrap())
}

fn state_of(url: &str) -> String {
    let q = url.split_once('?').unwrap().1;
    url::form_urlencoded::parse(q.as_bytes())
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned()
}

#[test]
fn pkces_challenge_is_rfc_7636s() {
    assert_eq!(
        challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[tokio::test]
async fn signing_in_takes_the_browsers_code_to_the_token_endpoint_and_keeps_the_tokens_for_the_user_alone()
 {
    let dir = tempfile::tempdir().unwrap();
    let creds = dir.path().join("credentials");
    let google = Arc::new(FakeGoogle::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<(String, String)>();
    let browser = tokio::spawn(async move {
        let (url, redirect) = rx.await.unwrap();
        let state = state_of(&url);
        // A stray request first, then another flow's answer: neither ends it.
        assert_eq!(get(&format!("{redirect}favicon.ico")).await.0, 404);
        assert_eq!(
            get(&format!("{redirect}?state=nope&code=the-code")).await.0,
            404
        );
        assert!(
            get(&format!("{redirect}?state={state}&code=the-code"))
                .await
                .1
                .contains("Signed in")
        );
    });
    let done = sign_in(
        listener,
        &client(),
        &creds,
        google.as_ref(),
        |url, redirect| {
            tx.send((url.to_owned(), redirect.to_owned())).unwrap();
        },
    )
    .await
    .unwrap();
    browser.await.unwrap();
    assert_eq!(done.email, "sam@example.com");
    assert_eq!(
        done.file,
        creds.join("sam@example.com.json").display().to_string()
    );
    assert!(done.missing.len() == 3 && done.missing.iter().all(|s| s.contains("drive")));
    let form = google.seen.lock().unwrap()[0].clone();
    let get = |k: &str| {
        form.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    assert!(get("redirect_uri").starts_with("http://127.0.0.1:") && get("client_secret") == "shh");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&done.file).unwrap()).unwrap();
    assert_eq!(
        (v["refresh_token"].as_str(), v["token_uri"].as_str()),
        (Some("rt"), Some("http://127.0.0.1:9/token"))
    );
    assert_eq!(mode(Path::new(&done.file)), 0o600);
    assert_eq!(mode(&creds), 0o700);
}

#[tokio::test]
async fn a_denied_consent_ends_the_flow_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let google = FakeGoogle::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<(String, String)>();
    let browser = tokio::spawn(async move {
        let (url, redirect) = rx.await.unwrap();
        get(&format!(
            "{redirect}?state={}&error=access_denied",
            state_of(&url)
        ))
        .await;
    });
    let done = sign_in(listener, &client(), dir.path(), &google, |url, redirect| {
        tx.send((url.to_owned(), redirect.to_owned())).unwrap();
    })
    .await;
    browser.await.unwrap();
    assert!(done.unwrap_err().contains("access_denied"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_file_written_over_stays_private_with_nothing_left_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("new/credentials/sam@example.com.json");
    write_private(&file, "{}").unwrap();
    assert_eq!(mode(&file), 0o600);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(&file, "old").unwrap();
    write_private(&file, r#"{"a":1}"#).unwrap();
    assert_eq!(mode(&file), 0o600);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"a":1}"#);
    assert_eq!(
        std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
        1
    );
}
