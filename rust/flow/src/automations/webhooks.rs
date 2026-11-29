//! A webhook delivery, `POST /api/hooks/<id>/<token>` (apps/server/src/automations/Webhooks.ts): the one route that
//! doesn't take the board's token. The checks, in order: the token (an unknown id, a wrong token and a schedule are
//! the same 404, compared in constant time), the rate (counted after the signature check, with a bucket of its own for
//! unsigned deliveries), then `receive` (signature, on, ping, filters, dedupe, coalesce). Answered 202 once a run is
//! recorded, before its action runs. The body's size (`MAX_BODY`, 413) is the route's.

use std::sync::Arc;

use huntaway_protocol::contracts::Trigger;
use serde_json::{Value, json};

use super::delivery::parse_delivery;
use super::model::RATE_PER_MINUTE;
use super::service::{Automations, Raw, ReceiveError, same_secret};

/// An answer to the sender: its HTTP status and JSON body.
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookAnswer {
    pub status: u16,
    pub body: Value,
}

fn status_of(run: &str) -> u16 {
    match run {
        "rejected" => 401,
        "skipped" => 409,
        "failed" => 500,
        "duplicate" => 200,
        _ => 202,
    }
}

impl Automations {
    /// Whether an automation's bucket can take another delivery this minute (and counts it if so).
    fn allow(&self, bucket: &str) -> bool {
        let now = self.now();
        let mut all = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, times| {
            times.retain(|t| now - *t <= 60_000);
            !times.is_empty()
        });
        let times = all.entry(bucket.to_owned()).or_default();
        if times.len() >= RATE_PER_MINUTE {
            return false;
        }
        times.push(now);
        true
    }

    /// A delivery: the path's id and token, its headers, its query string and its body as sent.
    pub async fn deliver(
        self: &Arc<Self>,
        id: &str,
        token: &str,
        headers: &[(String, String)],
        query: Option<&str>,
        body: &[u8],
    ) -> WebhookAnswer {
        let not_found = WebhookAnswer {
            status: 404,
            body: json!({"error": "no such webhook"}),
        };
        let a = match self.get_row(id) {
            Ok(Some(a)) => a,
            _ => return not_found,
        };
        if !matches!(a.trigger, Trigger::Webhook { .. }) || !same_secret(&a.row.token, token) {
            return not_found;
        }
        let signature = headers
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-hub-signature-256"))
            .map(|(_, v)| v.clone());
        let secret = a.row.secret.as_deref().filter(|s| !s.is_empty());
        let genuine = secret.is_none_or(|s| self.signed(s, body, signature.as_deref()));
        let bucket = if genuine {
            a.row.id.clone()
        } else {
            format!("{}:unsigned", a.row.id)
        };
        if !self.allow(&bucket) {
            return WebhookAnswer {
                status: 429,
                body: json!({"error": format!("too many deliveries: at most {RATE_PER_MINUTE} a minute")}),
            };
        }
        let delivery = parse_delivery(headers, query, body);
        let raw = Raw {
            body: body.to_vec(),
            signature,
        };
        match self.receive(&a, &delivery, Some(&raw)).await {
            Ok(run) => {
                let detail = if run.status == "failed" {
                    Some(
                        "the automation's action failed: see its deliveries on the board"
                            .to_owned(),
                    )
                } else {
                    run.detail.clone()
                };
                WebhookAnswer {
                    status: status_of(&run.status),
                    body: json!({"run": run.id, "status": run.status, "detail": detail}),
                }
            }
            Err(ReceiveError::TooManyWaiting(reason)) => WebhookAnswer {
                status: 429,
                body: json!({"error": reason}),
            },
            Err(ReceiveError::Fail(e)) => {
                tracing::warn!(
                    module = "webhooks",
                    "webhook delivery to automation {}: {e:?}",
                    a.id()
                );
                WebhookAnswer {
                    status: 500,
                    body: json!({"error": "the delivery couldn't be taken"}),
                }
            }
        }
    }
}
