//! The sites cookies and storage are of, by the public suffix list, and what of them an agent may ask for.

use std::net::IpAddr;

use psl::Type;
use serde_json::{Value, json};

use crate::contract::types::{Space, TeleportSite};

pub fn normal(host: &str) -> String {
    let host = host.trim();
    host.strip_prefix('.').unwrap_or(host).to_lowercase()
}
fn is_known(typ: Option<Type>) -> bool {
    typ.is_some()
}
fn is_ip(host: &str) -> bool {
    host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok()
}
/// The site a host is of: what one can register, or the host itself where that isn't known.
pub fn site_of(host: &str) -> String {
    let host = normal(host);
    let domain = psl::domain(host.as_bytes()).filter(|d| is_known(d.suffix().typ()) && !is_ip(&host));
    domain.map_or_else(|| host.clone(), |d| String::from_utf8_lossy(d.as_bytes()).into_owned())
}
fn is_public_suffix(host: &str) -> bool {
    let host = normal(host);
    !is_ip(&host) && psl::suffix(host.as_bytes()).is_some_and(|s| is_known(s.typ()) && s.as_bytes() == host.as_bytes())
}
pub fn host_of(origin: &str) -> String {
    reqwest::Url::parse(origin).ok().and_then(|u| Some(u.host_str()?.to_lowercase())).unwrap_or_default()
}

/// Who one signs in to other sites with: their sign-ins reach further than their own site.
pub fn is_identity_provider(site: &str) -> bool {
    let site = site_of(site);
    let suffix = psl::suffix(site.as_bytes()).map_or(0, |s| s.as_bytes().len() + 1);
    let name = site.get(..site.len().saturating_sub(suffix)).unwrap_or_default();
    ["live.com", "office.com", "icloud.com", "oktacdn.com"].contains(&site.as_str())
        || ["google", "gstatic", "microsoft", "microsoftonline", "apple", "okta", "oktapreview", "okta-emea", "auth0"].contains(&name)
}
/// Whether a cookie of this name is what one that is signed in has.
pub fn is_of_a_sign_in(cookie: &str) -> bool {
    const HINTS: [&str; 12] = ["session", "sess", "sid", "auth", "token", "login", "logged_in", "secure_", "remember", "oauth", "jwt", "account"];
    let name = cookie.to_lowercase();
    name.starts_with("__host-") || name.starts_with("__secure-") || HINTS.iter().any(|h| name.contains(h))
}

/// The sites that were asked for that are ones, and what isn't.
pub fn checked<'a>(asked: impl Iterator<Item = &'a str>) -> (Vec<String>, Vec<String>) {
    let (mut sites, mut others) = (vec![], vec![]);
    for raw in asked {
        let host = normal(raw);
        if host.is_empty() {
            continue;
        }
        if site_of(&host) != host || is_public_suffix(&host) {
            others.push(raw.trim().to_owned());
        } else if !sites.contains(&host) {
            sites.push(host);
        }
    }
    (sites, others)
}

/// A browser's profile, and the sites it has something of.
#[derive(Clone, Debug, Default)]
pub struct Held {
    pub browser: String,
    pub browser_label: String,
    pub profile: String,
    pub profile_label: String,
    pub sites: Vec<TeleportSite>,
}
/// The profile that has the most of these sites, and then the most of their cookies.
pub fn best(all: Vec<Held>, wanted: &[String]) -> Option<Held> {
    let of = |h: &Held| {
        let found = h.sites.iter().filter(|s| wanted.contains(&s.site));
        found.fold((0, 0), |(n, cookies), s| (n + 1, cookies + s.cookie_count))
    };
    let mut best = None;
    for held in all {
        let has = of(&held);
        if has.0 > 0 && best.as_ref().is_none_or(|(most, _)| has > *most) {
            best = Some((has, held));
        }
    }
    best.map(|(_, held)| held)
}
/// What the user is asked, with what they may tick.
pub fn question(space: &Space, held: &Held, wanted: &[String]) -> Value {
    let offered: Vec<&TeleportSite> = held.sites.iter().filter(|s| wanted.contains(&s.site)).collect();
    let ticked: Vec<&str> = offered.iter().filter(|s| !s.identity_provider).map(|s| s.site.as_str()).collect();
    let missing: Vec<&String> = wanted.iter().filter(|w| !offered.iter().any(|s| s.site == **w)).collect();
    let line =
        |s: &&TeleportSite| json!({"site": s.site, "cookie_count": s.cookie_count, "storage_count": s.storage_count, "identity_provider": s.identity_provider});
    json!({
        "space": space.id,
        "space_name": space.name,
        "browser": held.browser,
        "browser_label": held.browser_label,
        "profile": held.profile,
        "profile_label": held.profile_label,
        "sites": ticked,
        "offered": offered.iter().map(line).collect::<Vec<_>>(),
        "not_found": missing,
    })
}
/// Those the user left ticked, of those that were offered.
pub fn approved(input: &Value, question: &Value) -> Vec<String> {
    let offered: Vec<&str> = question["offered"].as_array().into_iter().flatten().filter_map(|o| o["site"].as_str()).collect();
    let mut out = vec![];
    for site in input["sites"].as_array().into_iter().flatten().filter_map(Value::as_str).map(normal) {
        if offered.contains(&site.as_str()) && !out.contains(&site) {
            out.push(site);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_what_one_can_register() {
        let of = [".www.Example.com", "news.bbc.co.uk", "mybucket.s3.amazonaws.com", "sts.amazonaws.com", "localhost", "127.0.0.1", "a.internal", "com"]
            .map(site_of);
        assert_eq!(of, ["example.com", "bbc.co.uk", "mybucket.s3.amazonaws.com", "amazonaws.com", "localhost", "127.0.0.1", "a.internal", "com"]);
        assert!(is_public_suffix("co.uk") && is_public_suffix("s3.amazonaws.com") && !is_public_suffix("bbc.co.uk") && !is_public_suffix("localhost"));
        assert_eq!((host_of("https://A.test:8/x"), host_of("nothing")), ("a.test".into(), String::new()));
        let (sites, others) = checked(["GitHub.com", "github.com", "com", " api.github.com ", "", "localhost"].into_iter());
        assert_eq!((sites, others), (vec!["github.com".to_owned(), "localhost".into()], vec!["com".to_owned(), "api.github.com".into()]));
    }

    #[test]
    fn who_one_signs_in_with() {
        assert!(["google.com", "google.co.nz", "accounts.google.com", "login.live.com", "acme.okta.com"].iter().all(|s| is_identity_provider(s)));
        assert!(!is_identity_provider("github.com") && !is_identity_provider("notgoogle.com"));
        assert!(is_of_a_sign_in("__Host-x") && is_of_a_sign_in("user_session") && is_of_a_sign_in("SID") && !is_of_a_sign_in("theme"));
    }

    #[test]
    fn a_profile_is_picked_and_only_what_was_offered_is_brought() {
        let site = |site: &str, cookie_count| TeleportSite {
            site: site.into(),
            cookie_count,
            identity_provider: is_identity_provider(site),
            ..TeleportSite::default()
        };
        let held = |profile: &str, sites| Held { profile: profile.into(), sites, ..Held::default() };
        let wanted = ["a.test", "google.com", "c.test"].map(str::to_owned);
        let all = vec![held("1", vec![site("a.test", 9)]), held("2", vec![site("a.test", 1), site("google.com", 1), site("d.test", 9)]), held("3", vec![])];
        let picked = best(all, &wanted).unwrap();
        assert_eq!(picked.profile, "2");
        assert!(best(vec![held("3", vec![site("d.test", 1)])], &wanted).is_none());
        let asked = question(&Space::default(), &picked, &wanted);
        assert_eq!((&asked["sites"], &asked["not_found"]), (&json!(["a.test"]), &json!(["c.test"])));
        assert_eq!(approved(&json!({"sites": ["google.com", "d.test", "google.com"]}), &asked), ["google.com"]);
        assert_eq!(approved(&json!({}), &asked), [""; 0]);
    }
}
