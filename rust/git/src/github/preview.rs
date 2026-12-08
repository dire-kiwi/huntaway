//! Whether a task's preview answers (apps/server/src/github/PullRequests.ts, `previewStatus`; platform/socks.ts,
//! `socksClient`): one GET, asked from here, as a browser can't read a cross-origin response's status. Only the
//! response's head is read. Through the host's SOCKS proxy if it has one (HE-67), as its tasks' browser opens the
//! preview; a page on this machine is asked directly.
//!
//! The TypeScript host asks directly with `fetch` and through the proxy with undici's client, and the two differ in
//! which redirects they follow, what they refuse and what their errors name. [`ask`] does as each does.

use std::sync::LazyLock;
use std::time::Duration;

use huntaway_platform::socks::proxied_to;
use huntaway_protocol::rpc::board::PreviewStatus;
use reqwest::header::LOCATION;
use reqwest::{Client, ClientBuilder, Proxy, Url};

/// How long a preview has to answer, its redirects and the proxy included.
const PATIENCE: Duration = Duration::from_secs(5);

/// How many redirects are followed.
const REDIRECTS: usize = 20;

/// The ports `fetch` (and a browser) won't ask for a page (the Fetch standard's "bad port").
const BAD_PORTS: &[u16] = &[
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
    512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
    995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6679, 6697, 10080,
];

/// The query parameters an error doesn't show the values of (Effect's `CurrentRedactedNames`: signed URLs').
const SIGNATURES: &[&str] = &[
    "X-Amz-Signature",
    "X-Amz-Credential",
    "X-Amz-Security-Token",
    "AWSAccessKeyId",
    "Signature",
    "sig",
    "X-Goog-Signature",
];

/// Redirects are `ask`'s to follow, and the environment's proxies (`HTTP_PROXY`) aren't used: Node doesn't either.
fn builder() -> ClientBuilder {
    Client::builder()
        .no_proxy()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
}

/// Direct requests' client, with `fetch`'s user agent: some sites refuse a request without one.
static DIRECT: LazyLock<reqwest::Result<Client>> =
    LazyLock::new(|| builder().user_agent("node").build());

/// A client whose requests all go through `proxy` (`socks5://host:port`), which resolves their names (`socks5h`).
fn through(proxy: &str) -> reqwest::Result<Client> {
    let proxy = Proxy::all(proxy.replacen("socks5://", "socks5h://", 1))?;
    builder().proxy(proxy).build()
}

/// Whether `url` answers 200, through `proxy` unless it's on this machine: its status, or none and why it couldn't be
/// asked.
pub async fn preview_status(proxy: Option<&str>, url: &str) -> PreviewStatus {
    let proxy = proxy.filter(|p| proxied_to(Some(p), url));
    let asked = tokio::time::timeout(PATIENCE, ask(proxy, url))
        .await
        .unwrap_or_else(|_| Err("timed out after 5 seconds".into()));
    match asked {
        Ok(status) => PreviewStatus {
            up: status == 200,
            status: Some(status.into()),
            error: None,
        },
        Err(why) => PreviewStatus {
            up: false,
            status: None,
            error: Some(match proxy {
                Some(p) => format!("{why}, through the SOCKS proxy {p}"),
                None => why,
            }),
        },
    }
}

/// The status `given` answers with once its redirects are followed, or why there is none, in the TypeScript's words:
/// which page, not what went wrong with it.
async fn ask(proxy: Option<&str>, given: &str) -> Result<u16, String> {
    let failed = |reason: &str, url: &str| format!("{reason} error (GET {})", redacted(url));
    let mut at = Url::parse(given).map_err(|_| failed("InvalidUrl", given))?;
    let client = match proxy {
        Some(p) => through(p).ok(),
        None => DIRECT.as_ref().ok().cloned(),
    }
    .ok_or_else(|| failed("Transport", given))?;
    // The page an error names: the one asked for, or through the proxy the one it was redirected to.
    let mut named = given.to_owned();
    let mut followed = 0;
    loop {
        let signed_in = !at.username().is_empty() || at.password().is_some();
        // `fetch` takes no user or password in a URL; the proxy's client leaves them out.
        if proxy.is_none() && (signed_in || at.port().is_some_and(|p| BAD_PORTS.contains(&p))) {
            return Err(failed("Transport", &named));
        }
        let mut page = at.clone();
        let _ = page.set_username("");
        let _ = page.set_password(None);
        // Dropped without reading its body, which closes a connection that has more to send.
        let res = client
            .get(page)
            .send()
            .await
            .map_err(|_| failed("Transport", &named))?;
        let status = res.status().as_u16();
        let redirect = match proxy {
            None => matches!(status, 301 | 302 | 303 | 307 | 308),
            Some(_) => (300..400).contains(&status),
        };
        let location = res.headers().get(LOCATION);
        let Some(location) = location.filter(|l| redirect && !l.is_empty()) else {
            return Ok(status);
        };
        let next = at.join(&String::from_utf8_lossy(location.as_bytes())).ok();
        match (next.filter(|_| followed < REDIRECTS), proxy) {
            (Some(next), _) => at = next,
            // One too many, or to no URL: an error for `fetch`, and the redirect itself is the proxy's client's answer.
            (None, None) => return Err(failed("Transport", &named)),
            (None, Some(_)) => return Ok(status),
        }
        at.set_fragment(None);
        if proxy.is_some() {
            named = at.to_string();
        }
        followed += 1;
    }
}

/// `url` (http or https) as an error shows it (Effect's `redactUrl`): without its user and password, and the values of
/// a signed URL's parameters.
fn redacted(url: &str) -> String {
    let mut url = url.to_owned();
    if let Some(colon) = url.find(':') {
        let rest = url[colon + 1..].trim_start_matches(['/', '\\']);
        let start = url.len() - rest.len();
        let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
        if let Some(user) = rest[..end].rfind('@') {
            url.replace_range(start..start + user, "REDACTED:REDACTED");
        }
    }
    let (page, hash) = url.split_at(url.find('#').unwrap_or(url.len()));
    let Some((path, query)) = page.split_once('?') else {
        return url;
    };
    let params: Vec<String> = query
        .split('&')
        .map(|param| match param.split_once('=') {
            Some((name, _)) if is_signature(name) => format!("{name}=REDACTED"),
            _ => param.to_owned(),
        })
        .collect();
    format!("{path}?{}{hash}", params.join("&"))
}

/// Whether a query parameter's name, as the URL spells it, is one of [`SIGNATURES`].
fn is_signature(name: &str) -> bool {
    let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
    SIGNATURES.iter().any(|s| s.eq_ignore_ascii_case(&name))
}

#[cfg(test)]
mod tests;
