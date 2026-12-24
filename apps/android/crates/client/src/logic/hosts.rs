//! The computers of the board: how each is linked, what it can be updated to and what its settings say (`HostRow` and `hub`
//! of apps/web/src/components/settings/hosts, versions.ts and the sync's words in hostRows.tsx).

use std::cmp::Ordering;

use serde_json::Value;

use crate::model::Host;

/// How this board reaches a host.
pub fn mode_label(h: &Host) -> &'static str {
    match h.mode.as_str() {
        "outbound" => "linked by URL",
        "inbound" => "dials in",
        "ssh" => "over SSH",
        "reverse" => "links this host",
        "hub" => "this host dials in to it",
        "mesh" => "in the mesh",
        _ => "this host",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Well,
    Waiting,
    Bad,
}

pub fn standing(h: &Host) -> (&'static str, Standing) {
    match h.status.as_str() {
        _ if h.local && h.connected => ("Connected", Standing::Well),
        _ if h.local => ("Reconnecting…", Standing::Bad),
        "needs_update" => ("Needs an update", Standing::Waiting),
        "refused" => ("Refused", Standing::Bad),
        "offline" => ("Offline", Standing::Bad),
        "connecting" => ("Connecting…", Standing::Waiting),
        _ if !h.connected => ("Connecting…", Standing::Waiting),
        _ => ("Connected", Standing::Well),
    }
}

/// Whether it is only a way in to the board, and holds no projects.
pub fn is_access(h: &Host) -> bool {
    h.settings.role.as_ref().or(h.role.as_ref()).is_some_and(|r| r == "access")
}

/// The numbers of a version, and what comes before its release.
fn version(v: &str) -> Option<([u64; 3], Vec<&str>)> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = v.split_once('+').map_or(v, |(v, _)| v);
    let (core, pre) = v.split_once('-').map_or((v, None), |(core, pre)| (core, Some(pre)));
    let mut numbers = core.split('.').map(|n| n.parse().ok());
    let core = [numbers.next()??, numbers.next()??, numbers.next()??];
    if numbers.next().is_some() {
        return None;
    }
    Some((core, pre.map_or_else(Vec::new, |p| p.split('.').collect())))
}

/// How two versions come after each other, or nothing when one isn't a version.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let ((a, before_a), (b, before_b)) = (version(a)?, version(b)?);
    let identifier = |a: &&str, b: &&str| match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        // Numbers are below words.
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        _ => a.cmp(b),
    };
    let before = || match (before_a.is_empty(), before_b.is_empty()) {
        // A release is above what came before it.
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => {
            let pairs = before_a.iter().zip(&before_b).map(|(a, b)| identifier(a, b));
            pairs.into_iter().find(|o| o.is_ne()).unwrap_or(before_a.len().cmp(&before_b.len()))
        }
    };
    Some(a.cmp(&b).then_with(before))
}

pub fn is_newer(a: &str, than: &str) -> bool {
    compare_versions(a, than) == Some(Ordering::Greater)
}

/// What a host could be updated to from here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    pub can: bool,
    /// A release, which the host gets itself; otherwise this board's own code.
    pub release: bool,
    pub to: Option<String>,
}

impl Offer {
    pub fn is_on(&self, h: &Host) -> bool {
        self.to.is_some() && self.to.as_ref() == if self.release { h.version.as_ref() } else { h.commit.as_ref() }
    }
}

/// `target` is the commit that this board's own host has the code of.
pub fn offer(h: &Host, local: Option<&Host>, target: Option<&str>) -> Offer {
    let outdated = h.status == "needs_update";
    let release = h.updates_from.as_deref() == Some("releases");
    let newer = local.and_then(|l| l.version.clone()).filter(|v| h.version.as_ref().is_some_and(|had| is_newer(v, had)));
    let to = if release { newer } else { target.map(str::to_owned) };
    let live = h.connected || outdated;
    let worth = if release { to.is_some() } else { h.commit.is_some() && to.is_some() && (h.commit != to || outdated) };
    Offer { can: !h.local && h.mode != "mesh" && live && worth, release, to }
}

/// `first` and the others that can be updated with it.
pub fn cluster<'a>(first: &'a Host, all: &'a [Host], local: Option<&Host>, target: Option<&str>) -> Vec<&'a Host> {
    std::iter::once(first).chain(all.iter().filter(|h| h.id != first.id && offer(h, local, target).can)).collect()
}

pub fn short(commit: &str) -> String {
    commit.chars().take(7).collect()
}

pub fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

fn decoded(part: &str) -> String {
    let mut out = Vec::with_capacity(part.len());
    let mut bytes = part.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let digits = [bytes.next(), bytes.next()].map(|b| b.and_then(|b| char::from(b).to_digit(16)));
        let [Some(high), Some(low)] = digits else { return part.to_owned() };
        out.push((high * 16 + low) as u8);
    }
    String::from_utf8(out).unwrap_or_else(|_| part.to_owned())
}

/// What a synced setting is called.
pub fn sync_label(name: &str) -> String {
    let parts: Vec<&str> = name.split('/').collect();
    let words = parts.last().map_or_else(String::new, |p| p.replace('_', " "));
    match parts[..] {
        ["profile", of, "exists"] => format!("{}: on this board", decoded(of)),
        ["profile", of, _] => format!("{}: {words}", decoded(of)),
        ["config", of, _] => format!("{} config: {words}", decoded(of)),
        ["skill", of] => format!("Skill {}", decoded(of)),
        ["mcp_server", of] => format!("MCP server {}", decoded(of)),
        ["skill_source", of] => format!("Skill source {}", decoded(of).split('|').next().unwrap_or_default()),
        _ => {
            let mut letters = words.chars();
            letters.next().map_or_else(String::new, |first| format!("{}{}", first.to_uppercase(), letters.as_str()))
        }
    }
}

/// What one is set to, short.
pub fn sync_value(v: &Value) -> String {
    let said = match v {
        Value::Null => return "not set".into(),
        Value::Bool(on) => return if *on { "on" } else { "off" }.into(),
        Value::String(s) if s.is_empty() => return "not set".into(),
        Value::String(s) => s.clone(),
        Value::Array(all) if all.is_empty() => return "none".into(),
        Value::Array(all) if all.iter().all(Value::is_string) => all.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        _ => v.to_string(),
    };
    if said.chars().count() > 80 { format!("{}…", said.chars().take(77).collect::<String>()) } else { said }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn versions_follow_each_other() {
        let sorted = ["0.9.9", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-rc.2", "1.0.0-rc.10", "v1.0.0", "1.0.1", "1.10.0"];
        for pair in sorted.windows(2) {
            assert!(is_newer(pair[1], pair[0]), "{pair:?}");
            assert!(!is_newer(pair[0], pair[1]), "{pair:?}");
        }
        assert_eq!(compare_versions("1.2.3+linux", "v1.2.3"), Some(Ordering::Equal));
        for not in ["", "1.2", "1.2.3.4", "one.two.three"] {
            assert_eq!(compare_versions(not, "1.0.0"), None);
        }
    }

    fn host(id: &str, more: Value) -> Host {
        let mut v =
            json!({ "id": id, "connected": true, "status": "connected", "mode": "ssh", "version": "1.0.0", "commit": "old", "updates_from": "checkout" });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_host_is_offered_what_it_hasnt_got() {
        let local = host("here", json!({ "local": true, "mode": "local", "version": "1.1.0", "commit": "new" }));
        let of = |h: &Host| offer(h, Some(&local), Some("new"));
        let behind = host("a", json!({}));
        assert_eq!(of(&behind), Offer { can: true, release: false, to: Some("new".into()) });
        assert!(!of(&host("b", json!({ "commit": "new" }))).can);
        // The same code, but it speaks another protocol: it hasn't restarted onto it.
        assert!(of(&host("b", json!({ "commit": "new", "connected": false, "status": "needs_update" }))).can);
        assert!(!of(&host("b", json!({ "connected": false, "status": "offline" }))).can);
        assert!(!of(&host("b", json!({ "mode": "mesh" }))).can);
        assert!(!of(&local).can);
        let packaged = host("c", json!({ "updates_from": "releases" }));
        assert_eq!(of(&packaged), Offer { can: true, release: true, to: Some("1.1.0".into()) });
        assert!(!of(&host("c", json!({ "updates_from": "releases", "version": "1.2.0" }))).can);
        assert!(of(&packaged).is_on(&host("c", json!({ "version": "1.1.0" }))));
        assert!(!of(&packaged).is_on(&packaged));
        let all = [local.clone(), behind.clone(), packaged];
        let ids = |of: &Host| cluster(of, &all, Some(&local), Some("new")).iter().map(|h| h.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&behind), ["a", "c"]);
    }

    #[test]
    fn a_host_says_how_it_is() {
        assert_eq!(standing(&host("a", json!({}))), ("Connected", Standing::Well));
        assert_eq!(standing(&host("a", json!({ "status": "refused", "connected": false }))), ("Refused", Standing::Bad));
        assert_eq!(standing(&host("a", json!({ "status": "", "connected": false }))), ("Connecting…", Standing::Waiting));
        assert_eq!(standing(&host("a", json!({ "local": true, "connected": false }))).0, "Reconnecting…");
        assert!(is_access(&host("a", json!({ "role": "access" }))));
        assert!(!is_access(&host("a", json!({ "role": "access", "settings": { "role": "projects" } }))));
    }

    #[test]
    fn synced_settings_have_names_and_values() {
        for (name, said) in [
            ("default_model", "Default model"),
            ("profile/My%20work/exists", "My work: on this board"),
            ("profile/work/default_model", "work: default model"),
            ("config/work/max_turns", "work config: max turns"),
            ("skill/deploy", "Skill deploy"),
            ("mcp_server/gh", "MCP server gh"),
            ("skill_source/https%3A%2F%2Fx.org%7Cmain", "Skill source https://x.org"),
            ("skill/100%", "Skill 100%"),
        ] {
            assert_eq!(sync_label(name), said);
        }
        let values = [
            (json!(null), "not set"),
            (json!(""), "not set"),
            (json!(true), "on"),
            (json!([]), "none"),
            (json!(["a", "b"]), "a, b"),
            (json!({ "a": 1 }), "{\"a\":1}"),
        ];
        for (v, said) in values {
            assert_eq!(sync_value(&v), said);
        }
        assert_eq!(sync_value(&json!("é".repeat(90))).chars().count(), 78);
    }
}
