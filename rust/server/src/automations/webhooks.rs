//! `POST /api/hooks/<automation>/<token>`: a delivery to an automation, from anybody who has its URL.

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use serde_json::{Value, json};

use super::delivery::Delivery;
use super::model::MAX_BODY;
use super::{Raw, receive, signed, store};
use crate::app::App;
use crate::contract::types::{AutomationRunStatus as Ran, Trigger};
use crate::error::Res;
use crate::platform::lock::held;
use crate::platform::text::same_secret;
use crate::platform::time;
use crate::{http, warn};

pub const RATE_PER_MINUTE: usize = 60;

fn allows(app: &App, bucket: String, now: i64) -> bool {
    let mut recent = held(&app.automations.recent);
    recent.retain(|_, times| {
        times.retain(|t| now - t <= 60_000);
        !times.is_empty()
    });
    let times = recent.entry(bucket).or_default();
    let allowed = times.len() < RATE_PER_MINUTE;
    if allowed {
        times.push(now);
    }
    allowed
}

pub async fn deliver(app: &App, id: &str, token: &str, headers: &HeaderMap, query: Option<&str>, body: &[u8], now: i64) -> Res<(StatusCode, Value)> {
    let found = app.read(|t| store::get(t, id))?;
    let Some(a) = found.filter(|a| matches!(a.trigger, Trigger::Webhook { .. }) && same_secret(&a.token, token)) else {
        return Ok((StatusCode::NOT_FOUND, json!({"error": "no such webhook"})));
    };
    let raw = Raw { body, signature: headers.get("x-hub-signature-256").and_then(|v| v.to_str().ok()) };
    // What anybody can send doesn't use up what the real sender may.
    let genuine = !a.is_signed() || a.secret.as_ref().is_some_and(|s| signed(s, raw));
    if !allows(app, if genuine { a.id.clone() } else { format!("{}:unsigned", a.id) }, now) {
        let error = format!("too many deliveries: at most {RATE_PER_MINUTE} a minute");
        return Ok((StatusCode::TOO_MANY_REQUESTS, json!({"error": error})));
    }
    Ok(match receive(app, &a, Delivery::read(headers, query, body), Some(raw), now).await? {
        Err(why) => (StatusCode::TOO_MANY_REQUESTS, json!({"error": why})),
        Ok(run) => {
            let status = match run.status {
                Ran::Rejected => StatusCode::UNAUTHORIZED,
                Ran::Skipped => StatusCode::CONFLICT,
                Ran::Failed => StatusCode::INTERNAL_SERVER_ERROR,
                Ran::Duplicate => StatusCode::OK,
                _ => StatusCode::ACCEPTED,
            };
            (status, json!({"run": run.id, "status": run.status, "detail": run.detail}))
        }
    })
}

pub async fn hook(
    State(app): State<App>,
    Path((id, token)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(body) = body else { return http::json(StatusCode::PAYLOAD_TOO_LARGE, &json!({"error": format!("the body is over {MAX_BODY} bytes")})) };
    // Whoever sends it may go away once it is sent.
    let answer = tokio::spawn(async move {
        let answer = deliver(&app, &id, &token, &headers, uri.query(), &body, time::now_ms()).await;
        answer.map_err(|e| warn!("automations", "webhook delivery to automation {id}: {e}")).ok()
    });
    let failed = || (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": "the delivery couldn't be taken"}));
    let (status, body) = answer.await.ok().flatten().unwrap_or_else(failed);
    http::json(status, &body)
}
