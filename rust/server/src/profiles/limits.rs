//! What a login has left of its plan's limits, as each place that says so has it.

use serde_json::Value;

use crate::contract::types::{UsageAccount, UsageLimit};
use crate::platform::time;

/// A second of the clock, as the limits' times are written.
pub fn at(secs: i64) -> String {
    let iso = time::iso(secs.saturating_mul(1000));
    iso.split_once('.').map_or(iso.clone(), |(whole, _)| format!("{whole}Z"))
}
fn with_zone(secs: i64) -> String {
    at(secs).replace('Z', "+00:00")
}

pub const RESET_GRACE_MS: i64 = 60_000;
/// Whether a limit has reset, a little after it says it does.
pub fn is_reset_due(limit_reset_at: &str, now: i64) -> bool {
    time::parse(limit_reset_at).is_none_or(|t| t + RESET_GRACE_MS <= now)
}

fn limit(id: &str, label: &str, percent: f64, resets_at: Option<String>) -> UsageLimit {
    UsageLimit { id: id.to_owned(), label: label.to_owned(), group: None, percent, resets_at }
}

/// Anthropic's answer.
pub fn parse(v: &Value) -> Vec<UsageLimit> {
    let resets = |v: &Value| v["resets_at"].as_str().map(str::to_owned);
    if let Some(list) = v["limits"].as_array() {
        let one = |l: &Value| {
            let (percent, kind) = (l["percent"].as_f64()?, l["kind"].as_str()?);
            let model = l["scope"]["model"]["display_name"].as_str().filter(|_| l["group"] == "weekly");
            Some(match (kind, model) {
                ("session", _) => limit("session", "Session", percent, resets(l)),
                ("weekly_all", _) => limit("weekly", "Weekly", percent, resets(l)),
                (_, Some(model)) => limit(&format!("weekly:{}", model.to_lowercase()), &format!("Weekly · {model}"), percent, resets(l)),
                _ => limit(kind, &kind.replace('_', " "), percent, resets(l)),
            })
        };
        return list.iter().filter_map(one).collect();
    }
    let known = [
        ("five_hour", "session", "Session"),
        ("seven_day", "weekly", "Weekly"),
        ("seven_day_opus", "weekly:opus", "Weekly · Opus"),
        ("seven_day_sonnet", "weekly:sonnet", "Weekly · Sonnet"),
    ];
    known.iter().filter_map(|(key, id, label)| Some(limit(id, label, v[key]["utilization"].as_f64()?, resets(&v[key])))).collect()
}

/// The limits with these in their places: the session's first, then the week's.
pub fn merge(limits: &[UsageLimit], fresh: &[UsageLimit]) -> Vec<UsageLimit> {
    let mut out = limits.to_vec();
    for l in fresh {
        match out.iter_mut().find(|x| x.id == l.id) {
            Some(slot) => *slot = l.clone(),
            None => out.push(l.clone()),
        }
    }
    out.sort_by(|a, b| (a.id != "session", a.id != "weekly", &a.id).cmp(&(b.id != "session", b.id != "weekly", &b.id)));
    out
}

/// Several accounts' limits as one login's: of each, the one that is used and resets first.
pub fn pool(accounts: &[UsageAccount]) -> Vec<UsageLimit> {
    let key = |l: &UsageLimit| (l.percent <= 0.0, l.resets_at.as_deref().and_then(time::parse).unwrap_or(i64::MAX));
    let mut out: Vec<UsageLimit> = vec![];
    for l in accounts.iter().flat_map(|a| &a.limits) {
        match out.iter_mut().find(|x| x.id == l.id) {
            Some(have) if key(l) < key(have) => *have = l.clone(),
            Some(_) => {}
            None => out.push(l.clone()),
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// Out of usage, and until when.
    Out(Option<String>),
    Allowed,
    Unsaid,
}
/// What Claude Code says of the limits while it works.
pub fn rate_limit(info: &Value) -> (News, Vec<UsageLimit>) {
    let overage = info["isUsingOverage"] == true || matches!(info["overageStatus"].as_str(), Some("allowed" | "allowed_warning"));
    let news = match info["status"].as_str() {
        None => News::Unsaid,
        Some("rejected") if !overage => News::Out(info["resetsAt"].as_i64().map(at)),
        Some(_) => News::Allowed,
    };
    let windows = &info["unifiedWindows"];
    let known = [("five_hour", "session", "Session"), ("seven_day", "weekly", "Weekly")];
    let one = |(key, id, label): &(&str, &str, &str)| {
        let percent = (windows[key]["utilization"].as_f64()? * 1000.0).round() / 10.0;
        Some(limit(id, label, percent, windows[key]["resetsAt"].as_i64().map(with_zone)))
    };
    (news, known.iter().filter_map(one).collect())
}
/// Whether the plan has a window of five hours, when that is said.
pub fn shows_five_hour(info: &Value) -> Option<bool> {
    let (windows, kind) = (&info["unifiedWindows"], info["rateLimitType"].as_str());
    (windows.is_object() || kind.is_some()).then(|| windows["five_hour"].is_object() || kind == Some("five_hour"))
}

/// When the limits that are used up have all reset.
pub fn out_until(limits: &[UsageLimit]) -> Option<String> {
    let full = limits.iter().filter(|l| l.percent >= 100.0).filter_map(|l| time::parse(l.resets_at.as_deref()?));
    full.max().map(|ms| at(ms.div_euclid(1000)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_of_anthropics_answers() {
        let v = json!({"limits": [{"kind": "weekly_scoped", "group": "weekly", "percent": 3, "scope": {"model": {"display_name": "Opus"}}}, {"kind": "session", "percent": 5, "resets_at": "x"}, {"kind": "odd"}]});
        let ids = |l: &[UsageLimit]| l.iter().map(|l| l.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&merge(&[], &parse(&v))), ["session", "weekly:opus"]);
        assert_eq!(ids(&parse(&json!({"seven_day": {"utilization": 1}, "five_hour": {"utilization": 2}}))), ["session", "weekly"]);
    }

    #[test]
    fn out_of_usage() {
        let info =
            json!({"status": "rejected", "resetsAt": 1_700_000_000, "unifiedWindows": {"five_hour": {"utilization": 0.123_44, "resetsAt": 1_700_000_000}}});
        let (news, limits) = rate_limit(&info);
        assert_eq!(news, News::Out(Some("2023-11-14T22:13:20Z".into())));
        assert_eq!(limits, [limit("session", "Session", 12.3, Some("2023-11-14T22:13:20+00:00".into()))]);
        assert_eq!(rate_limit(&json!({"status": "rejected", "isUsingOverage": true})).0, News::Allowed);
        assert!(is_reset_due("2023-11-14T22:13:20Z", 1_700_000_060_000) && !is_reset_due("2023-11-14T22:13:20Z", 1_700_000_059_999));
        assert_eq!((shows_five_hour(&info), shows_five_hour(&json!({}))), (Some(true), None));
        let full = [limit("a", "", 100.0, Some("2023-11-14T22:13:20.900Z".into())), limit("b", "", 99.0, Some("2024-11-14T22:13:20Z".into()))];
        assert_eq!(out_until(&full).as_deref(), Some("2023-11-14T22:13:20Z"));
    }

    #[test]
    fn accounts_pooled() {
        let account = |percent, resets: &str| UsageAccount { name: "a".into(), limits: vec![limit("session", "S", percent, Some(resets.into()))], error: None };
        let pooled = pool(&[account(0.0, "2023-11-14T20:00:00Z"), account(40.0, "2023-11-14T23:00:00Z"), account(90.0, "2023-11-14T22:00:00Z")]);
        assert_eq!(pooled[0].percent, 90.0);
    }
}
