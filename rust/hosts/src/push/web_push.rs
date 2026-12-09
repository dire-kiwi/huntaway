//! Web Push itself (apps/server/src/push/WebPush.ts): the board's VAPID key, and one message delivered to one
//! browser's push service, encrypted for it (RFC 8291) and signed (RFC 8292).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use huntaway_platform::secrets::Secrets;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::crypto::{self, Vapid, VapidJwk};

/// Where the board's VAPID key is kept (`Secrets`), made the first time it's needed.
pub const VAPID_SECRET: &str = "vapid_key";

/// Who runs the board, for push services to contact (RFC 8292's `sub`).
pub const SUBJECT: &str = "https://github.com/dire-kiwi/huntaway";

/// How long a push service has to answer.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(30);

/// What a push says: the notification's title and text, the page tapping it opens, and its tag (a task's notification
/// replaces the one before it). `task_id`, `event` and `request_id` are left out when there are none. Written in this
/// order, as the TypeScript's schema writes it: the service worker (`sw.js`) reads it.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Message {
    pub title: String,
    pub body: String,
    pub url: String,
    pub tag: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub event: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub request_id: Option<String>,
}

/// Why a push wasn't delivered: `gone` when the push service no longer has the subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct Undelivered {
    pub gone: bool,
    pub error: String,
}

fn failed(error: impl Into<String>) -> Undelivered {
    Undelivered {
        gone: false,
        error: error.into(),
    }
}

/// Where a push goes: a browser's subscription (its keys base64url).
#[derive(Debug, Clone)]
pub struct Target {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

pub struct WebPush {
    secrets: Secrets,
    http: reqwest::Client,
    loaded: OnceLock<Vapid>,
}

impl WebPush {
    pub fn new(db: Arc<huntaway_platform::db::Db>) -> WebPush {
        WebPush {
            secrets: Secrets::new(db),
            http: huntaway_platform::http::builder()
                .timeout(PUSH_TIMEOUT)
                .build()
                .expect("an HTTP client"),
            loaded: OnceLock::new(),
        }
    }

    /// The board's key, made and kept the first time. One that doesn't read is a defect: the stored key was changed
    /// by hand.
    pub fn vapid(&self) -> Result<&Vapid, String> {
        if let Some(v) = self.loaded.get() {
            return Ok(v);
        }
        let text = self
            .secrets
            .get_or_make(VAPID_SECRET, || {
                serde_json::to_string(&crypto::new_vapid()).expect("a JWK writes")
            })
            .map_err(|e| format!("reading the VAPID key: {e}"))?;
        let jwk: VapidJwk = serde_json::from_str(text.expose())
            .map_err(|e| format!("the VAPID key doesn't read: {e}"))?;
        let key = crypto::vapid_from(&jwk)?;
        Ok(self.loaded.get_or_init(|| key))
    }

    /// The board's public key, for browsers to subscribe with (base64url of the uncompressed point).
    pub fn public_key(&self) -> Result<String, String> {
        Ok(crypto::b64(&self.vapid()?.public_key))
    }

    /// A browser's keys, checked (a P-256 public key and a 16-byte auth secret) and written without padding; None if
    /// they aren't.
    pub fn check_keys(&self, p256dh: &str, auth: &str) -> Option<(String, String)> {
        let public = crypto::unb64(p256dh)?;
        let secret = crypto::unb64(auth)?;
        if secret.len() != 16 || !crypto::is_public_key(&public) {
            return None;
        }
        Some((crypto::b64(&public), crypto::b64(&secret)))
    }

    /// Sends `message` to `target`; None once its push service took it.
    pub async fn deliver(
        &self,
        target: &Target,
        message: &Message,
        urgent: bool,
    ) -> Option<Undelivered> {
        let (Some(public), Some(secret)) =
            (crypto::unb64(&target.p256dh), crypto::unb64(&target.auth))
        else {
            return Some(failed("the subscription's keys don't read"));
        };
        let text = serde_json::to_string(message).expect("a message writes");
        let sealed =
            match crypto::encrypt(&crypto::random_bytes(16), &public, &secret, text.as_bytes()) {
                Ok(b) => b,
                Err(e) => return Some(failed(e)),
            };
        let now = chrono::Utc::now().timestamp();
        let vapid = match self.vapid() {
            Ok(v) => v,
            Err(e) => return Some(failed(e)),
        };
        let auth = match crypto::authorization(vapid, &target.endpoint, SUBJECT, now) {
            Ok(a) => a,
            Err(e) => return Some(failed(e)),
        };
        // A newer message about the same task replaces one still waiting to be delivered.
        let digest = Sha256::digest(message.tag.as_bytes());
        let topic: String = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()[..32]
            .to_string();
        let sent = self
            .http
            .post(&target.endpoint)
            .header("authorization", auth)
            .header("content-encoding", "aes128gcm")
            // Kept for a day while the device is offline.
            .header("ttl", "86400")
            .header("urgency", if urgent { "high" } else { "normal" })
            .header("topic", topic)
            .header("content-type", "application/octet-stream")
            .body(sealed)
            .send()
            .await;
        let response = match sent {
            Ok(r) => r,
            Err(e) => {
                // Effect's `HttpClient` words every failure to reach it so (its `TransportError`).
                let why = if e.is_timeout() {
                    "timed out".to_string()
                } else {
                    format!("Transport error (POST {})", target.endpoint)
                };
                return Some(failed(format!("couldn't reach the push service: {why}")));
            }
        };
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        let body: String = body.chars().take(300).collect();
        let body = body.trim();
        if (200..300).contains(&status) {
            return None;
        }
        Some(Undelivered {
            gone: status == 404 || status == 410,
            error: if body.is_empty() {
                format!("the push service answered {status}")
            } else {
                format!("the push service answered {status}: {body}")
            },
        })
    }
}
