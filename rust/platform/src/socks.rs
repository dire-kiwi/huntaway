//! HE-67: the host's SOCKS proxy (apps/server/src/platform/socks.ts): what `socks_proxy` (Settings → the host's page)
//! may be, and which pages go through it. Names are resolved at the proxy, as Chrome does with a SOCKS5 proxy; pages
//! on this machine never go through it. The client that sends the preview checks through it is
//! `huntaway_git::github::preview`'s.

use url::Url;

/// The port a SOCKS proxy given without one is on.
const SOCKS_PORT: u16 = 1080;

const SCHEMES: &[&str] = &["socks5", "socks5h", "socks"];

/// A SOCKS proxy as stored (`checkSocksProxy`): `socks5://host:port`, from `socks5://`, `socks5h://` or `socks://`,
/// on port 1080 when it has none; None for blank. Without a user or password, which Chrome can't give. `Err` is the
/// reason for `Invalid { field: "socks_proxy" }`.
pub fn check_socks_proxy(given: &str) -> Result<Option<String>, &'static str> {
    let text = given.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let url = match Url::parse(text) {
        Ok(u) if SCHEMES.contains(&u.scheme()) && u.host_str().is_some_and(|h| !h.is_empty()) => u,
        _ => return Err("give a SOCKS5 proxy's address, like socks5://127.0.0.1:1080"),
    };
    if !url.username().is_empty() || url.password().is_some_and(|p| !p.is_empty()) {
        return Err("no user or password: the browser can't sign in to a SOCKS proxy");
    }
    if !(url.path().is_empty() || url.path() == "/")
        || url.query().is_some_and(|q| !q.is_empty())
        || url.fragment().is_some_and(|f| !f.is_empty())
    {
        return Err("a host and port only, like socks5://127.0.0.1:1080");
    }
    let host = url.host_str().unwrap_or_default();
    Ok(Some(format!(
        "socks5://{host}:{}",
        url.port().unwrap_or(SOCKS_PORT)
    )))
}

/// A URL's host name without the brackets an IPv6 address has there (`[::1]` is `::1`).
fn bare(hostname: &str) -> &str {
    hostname
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(hostname)
}

/// Whether a host name is this machine's (localhost, 127.0.0.0/8, ::1): its pages aren't proxied.
pub fn is_loopback(hostname: &str) -> bool {
    let lower = hostname.to_lowercase();
    let h = bare(&lower);
    if h == "localhost" || h.ends_with(".localhost") || h == "::1" {
        return true;
    }
    let parts: Vec<&str> = h.split('.').collect();
    parts.len() == 4
        && parts[0] == "127"
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a request to `url` goes through `proxy`: there is one, and the page isn't on this machine.
pub fn proxied_to(proxy: Option<&str>, url: &str) -> bool {
    proxy.is_some()
        && Url::parse(url)
            .ok()
            .is_some_and(|u| !is_loopback(u.host_str().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_a_socks_proxy_as_socks5_host_and_port() {
        for (given, want) in [
            ("socks5://127.0.0.1:1080", "socks5://127.0.0.1:1080"),
            (" socks5h://proxy.lan ", "socks5://proxy.lan:1080"),
            ("socks://[::1]:9050/", "socks5://[::1]:9050"),
        ] {
            assert_eq!(
                check_socks_proxy(given),
                Ok(Some(want.to_owned())),
                "{given}"
            );
        }
        assert_eq!(check_socks_proxy("  "), Ok(None));
        for bad in ["http://x:1", "proxy:1080", "socks5://", "socks5://h:99999"] {
            assert_eq!(
                check_socks_proxy(bad),
                Err("give a SOCKS5 proxy's address, like socks5://127.0.0.1:1080"),
                "{bad}"
            );
        }
        assert_eq!(
            check_socks_proxy("socks5://me:pw@h:1"),
            Err("no user or password: the browser can't sign in to a SOCKS proxy")
        );
        for bad in ["socks5://h:1/x", "socks5://h:1?a=b", "socks5://h:1#f"] {
            assert_eq!(
                check_socks_proxy(bad),
                Err("a host and port only, like socks5://127.0.0.1:1080"),
                "{bad}"
            );
        }
    }

    #[test]
    fn pages_on_this_machine_are_not_proxied() {
        for h in [
            "localhost",
            "a.localhost",
            "127.0.0.1",
            "127.1.2.3",
            "[::1]",
            "LOCALHOST",
        ] {
            assert!(is_loopback(h), "{h}");
        }
        for h in ["example.com", "128.0.0.1", "127.0.0.1.nip.io", "10.0.0.1"] {
            assert!(!is_loopback(h), "{h}");
        }
        let proxy = Some("socks5://127.0.0.1:1080");
        assert!(proxied_to(proxy, "https://preview.example.com/x"));
        assert!(!proxied_to(proxy, "http://localhost:5173/"));
        assert!(!proxied_to(None, "https://preview.example.com/x"));
        assert!(!proxied_to(proxy, "not a url"));
    }
}
