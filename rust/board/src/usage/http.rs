//! The one request usage makes of the network, behind a trait so tests answer it themselves: the usage endpoint, and a
//! proxy's management API (what `HttpClient` is to Usage.ts).

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;

/// A request: GET, or a POST of `json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub json: Option<Value>,
}

/// What came back: its status and its body as text.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

pub type Sending = Pin<Box<dyn Future<Output = Result<Response, String>> + Send>>;

/// Sends a request, failing with why it couldn't be made (not for a status: every status is a response).
pub trait Http: Send + Sync {
    fn send(&self, request: Request) -> Sending;
}

/// Each request to the usage endpoint or a proxy.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// The real network: reqwest over rustls, made on first use. Each request and its body get `timeout` (default
/// [`REQUEST_TIMEOUT`]; Asana's is 15 s).
pub struct Network {
    client: OnceLock<reqwest::Client>,
    timeout: Duration,
}

impl Default for Network {
    fn default() -> Network {
        Network::with_timeout(REQUEST_TIMEOUT)
    }
}

impl Network {
    pub fn with_timeout(timeout: Duration) -> Network {
        Network {
            client: OnceLock::new(),
            timeout,
        }
    }
}

impl Http for Network {
    fn send(&self, r: Request) -> Sending {
        let client = self
            .client
            .get_or_init(huntaway_platform::http::client)
            .clone();
        let timeout = self.timeout;
        Box::pin(async move {
            let mut req = match &r.json {
                Some(body) => client
                    .post(&r.url)
                    .header("content-type", "application/json")
                    .body(body.to_string()),
                None => client.get(&r.url),
            };
            for (k, v) in &r.headers {
                req = req.header(k, v);
            }
            let res = tokio::time::timeout(timeout, req.send())
                .await
                .map_err(|_| "timed out".to_owned())?
                .map_err(|e| e.to_string())?;
            let status = res.status().as_u16();
            let body = tokio::time::timeout(timeout, res.text())
                .await
                .map_err(|_| "timed out".to_owned())?
                .unwrap_or_default();
            Ok(Response { status, body })
        })
    }
}
