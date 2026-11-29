//! What `space_request_sign_ins` asks the user (teleport/request.ts): the sites an agent names are checked (each must
//! be a registrable domain the chosen browser profile holds), the profile holding most of them is picked, and the
//! card's input lists them, identity providers unticked. What comes back is what the user left ticked, and only sites
//! that were on the card: the user can trim the list, or tick an identity provider back, but nothing can be added.
//! No I/O here.

use huntaway_protocol::contracts::TeleportSite;
use serde::Serialize;
use serde_json::Value;

use super::sites::{is_public_suffix, normalize_host, site_of};

/// The tool's name as its prompt is raised (`McpHooks.askRule`).
pub const REQUEST_TOOL: &str = "mcp__spaces__space_request_sign_ins";

/// Site names an agent gave, checked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CheckedSites {
    pub valid: Vec<String>,
    pub invalid: Vec<String>,
}

/// Each must be a site as [`site_of`] names one (`github.com`, `localhost`, an IP), not a subdomain (`api.github.com`)
/// or a public suffix (`com`, `co.kr`). Whether the profile holds it is checked after.
pub fn check_sites<S: AsRef<str>>(sites: &[S]) -> CheckedSites {
    let mut out = CheckedSites::default();
    for raw in sites {
        let s = normalize_host(raw.as_ref());
        if s.is_empty() {
            continue;
        }
        if site_of(&s) != s || is_public_suffix(&s) {
            out.invalid.push(raw.as_ref().trim().to_owned());
        } else if !out.valid.contains(&s) {
            out.valid.push(s);
        }
    }
    out
}

/// A browser profile on the host, with its sites.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub browser: String,
    pub browser_label: String,
    pub profile: String,
    pub profile_label: String,
    pub sites: Vec<TeleportSite>,
}

/// The profile holding most of `wanted` (then most of their cookies); None when none holds any.
pub fn pick_profile<'a>(candidates: &'a [Candidate], wanted: &[String]) -> Option<&'a Candidate> {
    let mut best: Option<(&Candidate, usize, i64)> = None;
    for c in candidates {
        let held: Vec<_> = c
            .sites
            .iter()
            .filter(|s| wanted.contains(&s.site))
            .collect();
        let n = held.len();
        let cookies: i64 = held.iter().map(|s| s.cookie_count).sum();
        let better = match best {
            None => true,
            Some((_, bn, bc)) => n > bn || (n == bn && cookies > bc),
        };
        if n > 0 && better {
            best = Some((c, n, cookies));
        }
    }
    best.map(|(c, _, _)| c)
}

/// A site the card offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Offered {
    pub site: String,
    pub cookie_count: i64,
    pub storage_count: i64,
    pub identity_provider: bool,
}

/// The card's input: the Space, the profile, the sites offered (those the profile holds) and ticked (no identity
/// provider), and the ones it doesn't hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AskInput {
    pub space: String,
    pub space_name: String,
    pub browser: String,
    pub browser_label: String,
    pub profile: String,
    pub profile_label: String,
    pub sites: Vec<String>,
    pub offered: Vec<Offered>,
    pub not_found: Vec<String>,
}

pub fn ask_input(space_id: &str, space_name: &str, c: &Candidate, wanted: &[String]) -> AskInput {
    let offered: Vec<&TeleportSite> = c
        .sites
        .iter()
        .filter(|s| wanted.contains(&s.site))
        .collect();
    AskInput {
        space: space_id.to_owned(),
        space_name: space_name.to_owned(),
        browser: c.browser.clone(),
        browser_label: c.browser_label.clone(),
        profile: c.profile.clone(),
        profile_label: c.profile_label.clone(),
        sites: offered
            .iter()
            .filter(|s| !s.identity_provider)
            .map(|s| s.site.clone())
            .collect(),
        offered: offered
            .iter()
            .map(|s| Offered {
                site: s.site.clone(),
                cookie_count: s.cookie_count,
                storage_count: s.storage_count,
                identity_provider: s.identity_provider,
            })
            .collect(),
        not_found: wanted
            .iter()
            .filter(|w| !offered.iter().any(|s| &s.site == *w))
            .cloned()
            .collect(),
    }
}

/// The sites the user left ticked on the card (`{sites: string[]}`), kept to those it offered.
pub fn approved_sites(input: &Value, offered: &[String]) -> Vec<String> {
    let Some(Value::Array(sites)) = input.get("sites") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for s in sites {
        // Every one must be a string, or the answer doesn't decode at all.
        let Value::String(s) = s else {
            return Vec::new();
        };
        let n = normalize_host(s);
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names.into_iter().filter(|s| offered.contains(s)).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn site(s: &str, cookies: i64, identity: bool) -> TeleportSite {
        TeleportSite {
            site: s.into(),
            cookie_count: cookies,
            storage_count: 0,
            signed_in: true,
            identity_provider: identity,
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn takes_only_sites() {
        let checked = check_sites(&[
            "GitHub.com",
            "com",
            "api.github.com",
            "github.com",
            "co.uk",
            "bbc.co.uk",
            " ",
            "com.mx",
            "co.kr",
            "amazon.com.mx",
            "localhost",
            "127.0.0.1",
        ]);
        assert_eq!(
            checked.valid,
            [
                "github.com",
                "bbc.co.uk",
                "amazon.com.mx",
                "localhost",
                "127.0.0.1"
            ]
        );
        assert_eq!(
            checked.invalid,
            ["com", "api.github.com", "co.uk", "com.mx", "co.kr"]
        );
    }

    #[test]
    fn picks_the_profile_holding_most_and_offers_only_those() {
        let work = Candidate {
            browser: "google-chrome".into(),
            browser_label: "Google Chrome".into(),
            profile: "Profile 1".into(),
            profile_label: "Work".into(),
            sites: vec![site("github.com", 3, false)],
        };
        let me = Candidate {
            browser: "chromium".into(),
            browser_label: "Chromium".into(),
            profile: "Default".into(),
            profile_label: "Me".into(),
            sites: vec![
                site("github.com", 9, false),
                site("google.com", 4, true),
                site("figma.com", 1, false),
            ],
        };
        let wanted = strings(&["github.com", "google.com", "nothere.com"]);
        let both = [work.clone(), me.clone()];
        assert_eq!(
            pick_profile(&both, &wanted).map(|c| c.profile.as_str()),
            Some("Default")
        );
        assert_eq!(pick_profile(&[work], &strings(&["nothere.com"])), None);
        let input = ask_input("s1", "Signed", &me, &wanted);
        assert_eq!(input.sites, ["github.com"]);
        assert_eq!(
            input
                .offered
                .iter()
                .map(|o| o.site.as_str())
                .collect::<Vec<_>>(),
            ["github.com", "google.com"]
        );
        assert_eq!(input.not_found, ["nothere.com"]);
        assert_eq!(
            serde_json::to_value(&input)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            [
                "space",
                "space_name",
                "browser",
                "browser_label",
                "profile",
                "profile_label",
                "sites",
                "offered",
                "not_found"
            ]
        );
    }

    #[test]
    fn sends_back_only_what_was_offered_and_left_ticked() {
        let offered = strings(&["github.com", "google.com"]);
        assert_eq!(
            approved_sites(
                &json!({"sites": ["google.com", "evil.com", "GitHub.com"]}),
                &offered
            ),
            ["google.com", "github.com"]
        );
        assert!(approved_sites(&json!({"sites": []}), &offered).is_empty());
        assert!(approved_sites(&json!("garbage"), &offered).is_empty());
    }
}
