//! Grouping a browser profile's cookies and localStorage into "sites" (teleport/sites.ts), and the rules for what the
//! Bring-sign-ins dialog pre-ticks. A site is a registrable domain by the public suffix list (the `psl` crate, its
//! ICANN and private sections, as browsers and the TypeScript's `tldts` read it: `github.com`, `bbc.co.uk`,
//! `amazon.com.mx`, `someone.github.io`). A cookie or a localStorage origin belongs to the site [`site_of`] names for
//! its host, and to no other. A host with no registrable domain (an IP address, `localhost`, a bare suffix, a name under
//! an unknown last label) is a site of its own. No I/O here.

use std::net::IpAddr;

/// A host as a bare, lower-case name: trimmed, its leading cookie dot gone.
pub fn normalize_host(host: &str) -> String {
    let t = host.trim();
    t.strip_prefix('.').unwrap_or(t).to_lowercase()
}

/// Whether `host` is an IP address (v4, or v6 with or without its brackets).
fn is_ip(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<IpAddr>().is_ok()
}

/// A host's registrable domain under a suffix the list knows; None for an IP address, a single label, a bare suffix,
/// or a name under an unknown last label (`0.1`, `foo.local`).
fn registrable(host: &str) -> Option<String> {
    if is_ip(host) {
        return None;
    }
    let d = psl::domain(host.as_bytes())?;
    if !d.suffix().is_known() {
        return None;
    }
    String::from_utf8(d.as_bytes().to_vec()).ok()
}

/// The site of `host`: its registrable domain (`api.github.com` → `github.com`), or the host itself when it has none.
pub fn site_of(host: &str) -> String {
    let h = normalize_host(host);
    if h.is_empty() {
        return h;
    }
    registrable(&h).unwrap_or(h)
}

/// Whether `s` is a public suffix (`com`, `co.kr`, `github.io`): never a site to send, it would hold everyone's cookies.
pub fn is_public_suffix(s: &str) -> bool {
    let h = normalize_host(s);
    if h.is_empty() || is_ip(&h) {
        return false;
    }
    psl::suffix(h.as_bytes()).is_some_and(|x| x.is_known() && x.as_bytes() == h.as_bytes())
}

/// The host of an origin (`https://github.com:443` → `github.com`), or "" when it doesn't parse.
pub fn origin_host(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_lowercase))
        .unwrap_or_default()
}

/// The name before the public suffix (tldts' `domainWithoutSuffix`: `google.co.nz` → `google`), by the list's rules
/// and its default rule for an unknown last label.
fn name_before_suffix(site: &str) -> Option<String> {
    if is_ip(site) {
        return None;
    }
    let d = psl::domain(site.as_bytes())?;
    let domain = std::str::from_utf8(d.as_bytes()).ok()?;
    let suffix = std::str::from_utf8(d.suffix().as_bytes()).ok()?;
    domain
        .strip_suffix(suffix)
        .and_then(|n| n.strip_suffix('.'))
        .map(str::to_owned)
}

/// Providers with country domains, by the name before the public suffix.
const PROVIDER_NAMES: [&str; 9] = [
    "google",
    "gstatic",
    "microsoft",
    "microsoftonline",
    "apple",
    "okta",
    "oktapreview",
    "okta-emea",
    "auth0",
];
/// The rest, by whole domain.
const PROVIDER_DOMAINS: [&str; 4] = ["live.com", "office.com", "icloud.com", "oktacdn.com"];

/// Whether `site` is an identity provider's (any of its subdomains or country domains): never pre-ticked.
pub fn is_identity_provider(site: &str) -> bool {
    let s = site_of(site);
    PROVIDER_DOMAINS.contains(&s.as_str())
        || name_before_suffix(&s).is_some_and(|n| PROVIDER_NAMES.contains(&n.as_str()))
}

const SIGNED_IN_HINTS: [&str; 12] = [
    "session",
    "sess",
    "sid",
    "auth",
    "token",
    "login",
    "logged_in",
    "secure_",
    "remember",
    "oauth",
    "jwt",
    "account",
];

/// Whether a site's cookies look like a sign-in, so the dialog pre-ticks it: a `__Host-`/`__Secure-` prefixed cookie,
/// or a name that reads as a session or auth cookie. Nothing is decrypted to make it.
pub fn looks_signed_in<S: AsRef<str>>(cookie_names: &[S]) -> bool {
    cookie_names.iter().any(|raw| {
        let name = raw.as_ref().to_lowercase();
        name.starts_with("__host-")
            || name.starts_with("__secure-")
            || SIGNED_IN_HINTS.iter().any(|h| name.contains(h))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(host: &str, site: &str) -> bool {
        site_of(host) == site
    }

    #[test]
    fn names_a_hosts_site_by_the_public_suffix_list() {
        assert_eq!(site_of("api.github.com"), "github.com");
        assert_eq!(site_of("www.example.co.uk"), "example.co.uk");
        assert_eq!(site_of("github.com"), "github.com");
        assert_eq!(site_of("www.amazon.com.mx"), "amazon.com.mx");
        assert_eq!(site_of("bank.com.mx"), "bank.com.mx");
        assert_eq!(site_of("someone.github.io"), "someone.github.io");
        assert_eq!(site_of("127.0.0.1"), "127.0.0.1");
        assert_eq!(site_of("192.168.0.1"), "192.168.0.1");
        assert_eq!(site_of("localhost"), "localhost");
        assert_eq!(site_of("foo.local"), "foo.local");
    }

    #[test]
    fn puts_a_host_in_its_own_site_only() {
        assert!(of(".github.com", "github.com"));
        assert!(of("api.github.com", "github.com"));
        assert!(!of("evilgithub.com", "github.com"));
        assert!(!of("github.com.evil.example", "github.com"));
        assert!(!of("bank.com.mx", "com.mx"));
        assert!(!of("10.0.0.1", "0.1"));
        assert!(of("127.0.0.1", "127.0.0.1"));
        assert!(!of("10.127.0.0.1", "127.0.0.1"));
        assert!(of("localhost", "localhost"));
        assert!(!of("app.localhost", "localhost"));
        assert!(of("sts.amazonaws.com", "amazonaws.com"));
        assert_eq!(
            site_of("mybucket.s3.amazonaws.com"),
            "mybucket.s3.amazonaws.com"
        );
        assert_eq!(
            site_of("acct.blob.core.windows.net"),
            "acct.blob.core.windows.net"
        );
    }

    #[test]
    fn knows_a_public_suffix() {
        for s in ["com", "com.mx", "co.kr", "co.uk", "github.io"] {
            assert!(is_public_suffix(s), "{s}");
        }
        for s in ["github.com", "amazon.com.mx", "localhost", "127.0.0.1"] {
            assert!(!is_public_suffix(s), "{s}");
        }
    }

    #[test]
    fn knows_identity_providers() {
        for s in [
            "accounts.google.com",
            "my-tenant.okta.com",
            "google.co.nz",
            "google.de",
            "google.com.au",
            "login.microsoftonline.com",
            "live.com",
        ] {
            assert!(is_identity_provider(s), "{s}");
        }
        assert!(!is_identity_provider("github.com"));
        assert!(!is_identity_provider("googleblog.example"));
    }

    #[test]
    fn guesses_a_sign_in_from_cookie_names() {
        assert!(looks_signed_in(&["__Host-session"]));
        assert!(looks_signed_in(&["auth_token"]));
        assert!(!looks_signed_in(&["theme", "locale"]));
    }

    #[test]
    fn normalizes_a_host_and_reads_an_origins_host() {
        assert_eq!(normalize_host(".GitHub.com"), "github.com");
        assert_eq!(origin_host("https://github.com:443"), "github.com");
        assert_eq!(origin_host("not a url"), "");
    }
}
