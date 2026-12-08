//! The plain part of a config's usage (apps/server/src/profiles/usage/limits.ts): reading the usage endpoint's answer, a
//! pool's limits from its accounts', merging a run's limits in, what a `rate_limit_event` says, and the times as the
//! old board wrote them. [`super::Usage`] keeps the state.

use huntaway_protocol::contracts::usage::{UsageAccount, UsageLimit};
use serde_json::Value;

/// `v[key]`, if `v` is an object that has it.
pub fn field<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v?.as_object()?.get(key)
}

fn str_of(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

fn num_of(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// A JSON number that is an integer, as `Number.isInteger` has it.
fn int_of(v: Option<&Value>) -> Option<i64> {
    let n = num_of(v)?;
    (n.fract() == 0. && n.is_finite()).then_some(n as i64)
}

/// An RFC 3339 time, as ms since the epoch, or None if it isn't one (`parseTime`: the regular expression, then what
/// V8's `Date` makes of it).
pub fn parse_time(t: &str) -> Option<i64> {
    let b = t.as_bytes();
    let d = |from: usize, n: usize| -> Option<i64> {
        let part = b.get(from..from + n)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |v, c| v * 10 + i64::from(c - b'0')))
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let (year, month, day) = (d(0, 4)?, d(5, 2)?, d(8, 2)?);
    let (hour, minute, second) = (d(11, 2)?, d(14, 2)?, d(17, 2)?);
    let mut i = 19;
    let mut millis = 0;
    if b[i] == b'.' {
        let start = i + 1;
        let mut end = start;
        while end < b.len() && b[end].is_ascii_digit() {
            end += 1;
        }
        if end == start {
            return None;
        }
        for k in 0..3 {
            let digit = if start + k < end {
                i64::from(b[start + k] - b'0')
            } else {
                0
            };
            millis = millis * 10 + digit;
        }
        i = end;
    }
    let offset = match &b[i..] {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (h, m) = (d(i + 1, 2)?, d(i + 4, 2)?);
            if h > 23 || m > 59 {
                return None;
            }
            (h * 60 + m) * if *sign == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    // V8 reads a lower-case `z` and a space in place of `T` only as its fallback parser does; the ISO parser's checks
    // are these.
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || minute > 59 || second > 59 {
        return None;
    }
    if hour > 24 || (hour == 24 && (minute != 0 || second != 0 || millis != 0)) {
        return None;
    }
    let days = days_from_civil(year, month) + day - 1;
    Some(((days * 24 + hour) * 60 + minute - offset) * 60_000 + second * 1000 + millis)
}

/// Days since 1970-01-01 of the first of a month (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `DateTime.formatIso` of a time in ms: `2026-10-01T08:00:00.000Z`.
pub(crate) fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

/// A Unix time (seconds) as chrono's `to_rfc3339()` writes it (`+00:00`, no fraction for whole seconds).
pub fn rfc3339(secs: i64) -> String {
    iso(secs * 1000).replace(".000Z", "+00:00")
}

/// A Unix time (seconds), as the board writes times that are compared as text (`limit_reset_at`, `out_until`).
pub fn timestamp(secs: i64) -> String {
    iso(secs * 1000).replace(".000Z", "Z")
}

fn limit(
    id: impl Into<String>,
    label: impl Into<String>,
    percent: f64,
    resets: Option<&Value>,
) -> UsageLimit {
    UsageLimit {
        group: None,
        id: id.into(),
        label: label.into(),
        percent,
        resets_at: str_of(resets).map(str::to_owned),
    }
}

/// Limits from the usage endpoint: its `limits` list, or the older per-window fields.
pub fn parse_limits(v: &Value) -> Vec<UsageLimit> {
    let v = Some(v);
    if let Some(Value::Array(list)) = field(v, "limits") {
        let mut out = Vec::new();
        for l in list {
            let l = Some(l);
            let (Some(percent), Some(kind)) =
                (num_of(field(l, "percent")), str_of(field(l, "kind")))
            else {
                continue;
            };
            let model = str_of(field(field(field(l, "scope"), "model"), "display_name"));
            let (id, label) = if kind == "session" {
                ("session".to_owned(), "Session".to_owned())
            } else if kind == "weekly_all" {
                ("weekly".to_owned(), "Weekly".to_owned())
            } else if let (Some(m), Some("weekly")) = (model, str_of(field(l, "group"))) {
                (
                    format!("weekly:{}", m.to_lowercase()),
                    format!("Weekly · {m}"),
                )
            } else {
                (kind.to_owned(), kind.replace('_', " "))
            };
            out.push(limit(id, label, percent, field(l, "resets_at")));
        }
        return out;
    }
    const WINDOWS: [(&str, &str, &str); 4] = [
        ("five_hour", "session", "Session"),
        ("seven_day", "weekly", "Weekly"),
        ("seven_day_opus", "weekly:opus", "Weekly · Opus"),
        ("seven_day_sonnet", "weekly:sonnet", "Weekly · Sonnet"),
    ];
    let mut out = Vec::new();
    for (key, id, label) in WINDOWS {
        let w = field(v, key);
        let Some(utilization) = num_of(field(w, "utilization")) else {
            continue;
        };
        out.push(limit(id, label, utilization, field(w, "resets_at")));
    }
    out
}

/// The order limits are shown in: the session's, then the weekly one, then the rest by id.
fn order(a: &UsageLimit, b: &UsageLimit) -> std::cmp::Ordering {
    let key = |l: &UsageLimit| (l.id != "session", l.id != "weekly");
    key(a).cmp(&key(b)).then_with(|| a.id.cmp(&b.id))
}

/// `limits` with `fresh` replacing or adding limits by id, keeping the ones `fresh` doesn't mention, in order.
pub fn merge_limits(limits: &[UsageLimit], fresh: &[UsageLimit]) -> Vec<UsageLimit> {
    let mut out = limits.to_vec();
    for l in fresh {
        match out.iter().position(|x| x.id == l.id) {
            Some(i) => out[i] = l.clone(),
            None => out.push(l.clone()),
        }
    }
    out.sort_by(order);
    out
}

/// Used ones first, then by when they reset (none last).
fn pool_key(l: &UsageLimit) -> (u8, f64) {
    let at = l.resets_at.as_deref().and_then(parse_time);
    (
        u8::from(l.percent <= 0.),
        at.map_or(f64::INFINITY, |t| t as f64),
    )
}

/// A pool's limits from its accounts': each limit is the one of the account whose window ends first (the usage that's
/// lost soonest if it isn't spent), leaving out accounts that have used none of it (0%), whose window hasn't really
/// begun. A limit with no reset time comes after those with one, and when every account is at 0% it's the first to
/// reset of those. Accounts without numbers are left out.
pub fn pool_limits(accounts: &[UsageAccount]) -> Vec<UsageLimit> {
    let mut out: Vec<UsageLimit> = Vec::new();
    for l in accounts.iter().flat_map(|a| &a.limits) {
        match out.iter().position(|x| x.id == l.id) {
            None => out.push(l.clone()),
            Some(i) => {
                let (a, b) = (pool_key(l), pool_key(&out[i]));
                if a.0 < b.0 || (a.0 == b.0 && a.1 < b.1) {
                    out[i] = l.clone();
                }
            }
        }
    }
    out
}

/// What a `rate_limit_event` says: whether its config is out (until when; None when not known), or allowed again.
#[derive(Debug, Clone, PartialEq)]
pub enum OutNews {
    Out(Option<String>),
    Allowed,
    Unsaid,
}

/// What a Claude Code `rate_limit_event` (the whole line) says of its config's usage.
pub fn read_rate_limit(v: &Value) -> (OutNews, Vec<UsageLimit>) {
    let info = field(Some(v), "rate_limit_info");
    let status = str_of(field(info, "status"));
    // A plan with extra usage reports its used-up limit as rejected while its turns go on, on the extra usage (as
    // Claude Code works out `isUsingOverage`).
    let overage_status = str_of(field(info, "overageStatus"));
    let overage = field(info, "isUsingOverage") == Some(&Value::Bool(true))
        || matches!(overage_status, Some("allowed" | "allowed_warning"));
    let out = match status {
        None => OutNews::Unsaid,
        Some("rejected") if !overage => {
            OutNews::Out(int_of(field(info, "resetsAt")).map(timestamp))
        }
        // Allowed again (or on extra usage), whatever said it was out before.
        Some(_) => OutNews::Allowed,
    };
    let windows = field(info, "unifiedWindows");
    let mut limits = Vec::new();
    for (key, id, label) in [
        ("five_hour", "session", "Session"),
        ("seven_day", "weekly", "Weekly"),
    ] {
        let w = field(windows, key);
        let Some(util) = num_of(field(w, "utilization")) else {
            continue;
        };
        limits.push(UsageLimit {
            group: None,
            id: id.into(),
            label: label.into(),
            percent: js_round(util * 1000.) / 10.,
            resets_at: int_of(field(w, "resetsAt")).map(rfc3339),
        });
    }
    (out, limits)
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Codex refused a turn (`usageLimitExceeded`) without saying which limit: out until the latest reset of the limits it
/// last reported as used up, or None when none is known.
pub fn codex_out_until(limits: &[UsageLimit]) -> Option<String> {
    let until = limits
        .iter()
        .filter(|l| l.percent >= 100.)
        .filter_map(|l| l.resets_at.as_deref().and_then(parse_time))
        .max()?;
    Some(timestamp(until.div_euclid(1000)))
}
