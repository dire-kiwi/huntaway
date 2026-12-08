//! What an automation's row and editor say (settings/automations/text.ts): its trigger as words, its active hours, a
//! cost, and its times in this page's time zone.

use chrono::{DateTime, Local, TimeZone};
use huntaway_protocol::contracts::{ActiveHours, Filter, FilterOp, HostTimeZone, Trigger, Weekday};
use serde_json::Value;

/// A weekday's short name (`DAY_LABELS`).
pub fn day_label(d: Weekday) -> &'static str {
    match d {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    }
}

/// A filter's condition in words (`OP_LABELS`).
pub fn op_label(op: FilterOp) -> &'static str {
    match op {
        FilterOp::Equals => "is",
        FilterOp::NotEquals => "isn't",
        FilterOp::StartsWith => "starts with",
        FilterOp::Contains => "contains",
        FilterOp::In => "is one of",
        FilterOp::NotIn => "isn't any of",
        FilterOp::Exists => "is set",
        FilterOp::NotExists => "isn't set",
    }
}

/// The filters the form has fields of their own for: the event, action and labels being one of a list.
pub const SIMPLE_FILTERS: [&str; 3] = ["event", "action", "labels"];

fn plural(n: i64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn every_text(minutes: i64) -> String {
    if minutes % 1440 == 0 {
        if minutes == 1440 {
            "Every day".into()
        } else {
            format!("Every {}", plural(minutes / 1440, "day"))
        }
    } else if minutes % 60 == 0 {
        if minutes == 60 {
            "Every hour".into()
        } else {
            format!("Every {}", plural(minutes / 60, "hour"))
        }
    } else {
        format!("Every {}", plural(minutes, "minute"))
    }
}

fn days_text(days: &[Weekday]) -> String {
    if days.is_empty() || days.len() == 7 {
        return "every day".into();
    }
    let key: Vec<&str> = days.iter().map(|d| d.as_str()).collect();
    match key.join(",").as_str() {
        "mon,tue,wed,thu,fri" => "weekdays".into(),
        "sat,sun" => "weekends".into(),
        _ => days
            .iter()
            .map(|d| day_label(*d))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A filter's value as text: a list joined with commas, a string as it is, anything else as its JSON (`valueText`).
pub fn value_text(v: &Value) -> String {
    match v {
        Value::Array(items) => items
            .iter()
            .map(|x| match x {
                Value::String(s) => s.clone(),
                Value::Null => "null".into(),
                x => x.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

pub fn filter_text(f: &Filter) -> String {
    match f.op {
        FilterOp::Exists | FilterOp::NotExists => format!("{} {}", f.path, op_label(f.op)),
        _ => format!("{} {} {}", f.path, op_label(f.op), value_text(&f.value)),
    }
}

/// What starts an automation, e.g. "Every hour" or "At 09:00 on weekdays (Pacific/Auckland)" (`triggerText`).
pub fn trigger_text(t: &Trigger, tz: Option<&HostTimeZone>) -> String {
    let zone = tz
        .and_then(|z| z.name.as_deref())
        .filter(|n| !n.is_empty())
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    match t {
        Trigger::Interval { every_minutes } => every_text(*every_minutes),
        Trigger::Daily { time, weekdays } => format!("At {time} on {}{zone}", days_text(weekdays)),
        Trigger::Cron { expr } => format!("Cron {expr}{zone}"),
        Trigger::At { at } => format!("Once, {}", local_time(at)),
        Trigger::Webhook {
            filters,
            coalesce_seconds,
            ..
        } => {
            let mut parts = vec!["Webhook".to_string()];
            if !filters.is_empty() {
                parts.push(format!(
                    "when {}",
                    filters
                        .iter()
                        .map(filter_text)
                        .collect::<Vec<_>>()
                        .join(" and ")
                ));
            }
            if *coalesce_seconds != 0 {
                parts.push(format!("coalescing {coalesce_seconds}s"));
            }
            parts.join(", ")
        }
    }
}

/// The hours a run may start in, e.g. "08:00–22:00 on weekdays" (`activeText`).
pub fn active_text(h: &ActiveHours) -> String {
    let days = if h.weekdays.is_empty() {
        String::new()
    } else {
        format!(" on {}", days_text(&h.weekdays))
    };
    format!("{}–{}{days}", h.start, h.end)
}

/// Dollars, to the cent (or a tenth of one, under a dollar) (`usd`).
pub fn usd(n: f64) -> String {
    if n > 0. && n < 1. {
        let s = format!("{n:.3}");
        format!("${}", s.strip_suffix('0').unwrap_or(&s))
    } else {
        format!("${n:.2}")
    }
}

/// Milliseconds since the epoch of an ISO time.
pub fn millis_of(iso: &str) -> Option<i64> {
    crate::model::parse_time(iso)
}

/// "in 5m", "in 3h": how long until a time, from `now` (ms) (`timeUntil`).
pub fn time_until(iso: &str, now: i64) -> String {
    let s = ((millis_of(iso).unwrap_or(now) - now) as f64 / 1000.).max(0.);
    // JavaScript's Math.round: halves up.
    let round = |x: f64| (x + 0.5).floor() as i64;
    if s < 60. {
        "in under a minute".into()
    } else if s < 3600. {
        format!("in {}m", round(s / 60.))
    } else if s < 86400. * 2. {
        format!("in {}h", round(s / 3600.))
    } else {
        format!("in {}d", round(s / 86400.))
    }
}

fn local(iso: &str) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(millis_of(iso)?).single()
}

/// "Tue, Dec 1, 09:00 AM": a time in this page's zone, as en-US says it with a short weekday and month and two-digit
/// hours and minutes (`localTime`).
pub fn local_time(iso: &str) -> String {
    local(iso).map_or_else(String::new, |t| {
        t.format("%a, %b %-d, %I:%M %p").to_string()
    })
}

/// "3:26 AM" (`localeTimeString` with a numeric hour and two-digit minutes, en-US).
pub fn clock_time(iso: &str) -> String {
    local(iso).map_or_else(String::new, |t| t.format("%-I:%M %p").to_string())
}

/// "12/1/2026, 3:26:00 AM" (`localeString` with no options, en-US).
pub fn locale_string(iso: &str) -> String {
    local(iso).map_or_else(String::new, |t| {
        t.format("%-m/%-d/%Y, %-I:%M:%S %p").to_string()
    })
}

/// "Tue, Dec 1, 9:05 AM" (usageConfigs.ts' `resetTime`).
pub fn reset_time(iso: &str) -> String {
    local(iso).map_or_else(String::new, |t| {
        t.format("%a, %b %-d, %-I:%M %p").to_string()
    })
}

/// "Dec 1, 2026, 3:26 AM" (`localeString` with a medium date and a short time).
pub fn medium_time(iso: &str) -> String {
    local(iso).map_or_else(String::new, |t| {
        t.format("%b %-d, %Y, %-I:%M %p").to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tz() -> HostTimeZone {
        HostTimeZone {
            name: Some("Pacific/Auckland".into()),
            offset: "+13:00".into(),
        }
    }

    #[test]
    fn triggers_read_as_the_react_rows_say_them() {
        let t = |v: Value| serde_json::from_value::<Trigger>(v).unwrap();
        assert_eq!(
            trigger_text(&t(json!({"kind": "interval", "every_minutes": 1440})), None),
            "Every day"
        );
        assert_eq!(
            trigger_text(&t(json!({"kind": "interval", "every_minutes": 120})), None),
            "Every 2 hours"
        );
        assert_eq!(
            trigger_text(&t(json!({"kind": "interval", "every_minutes": 1})), None),
            "Every 1 minute"
        );
        assert_eq!(
            trigger_text(
                &t(
                    json!({"kind": "daily", "time": "09:00, 16:30", "weekdays": ["mon", "tue", "wed", "thu", "fri"]})
                ),
                Some(&tz())
            ),
            "At 09:00, 16:30 on weekdays (Pacific/Auckland)"
        );
        assert_eq!(
            trigger_text(
                &t(json!({"kind": "daily", "time": "09:00", "weekdays": ["mon", "sat"]})),
                None
            ),
            "At 09:00 on Mon, Sat"
        );
        assert_eq!(
            trigger_text(
                &t(json!({"kind": "cron", "expr": "0 8 * * mon-fri"})),
                Some(&tz())
            ),
            "Cron 0 8 * * mon-fri (Pacific/Auckland)"
        );
        assert_eq!(
            trigger_text(
                &t(json!({"kind": "webhook", "filters": [
                    {"path": "event", "op": "in", "value": ["issues"]},
                    {"path": "body.x", "op": "exists", "value": null}
                ], "coalesce_seconds": 30, "coalesce_key": ""})),
                None
            ),
            "Webhook, when event is one of issues and body.x is set, coalescing 30s"
        );
    }

    #[test]
    fn costs_and_times_until() {
        assert_eq!(usd(2.5), "$2.50");
        assert_eq!(usd(0.25), "$0.25");
        assert_eq!(usd(0.125), "$0.125");
        assert_eq!(usd(0.), "$0.00");
        let now = millis_of("2026-01-01T00:00:00Z").unwrap();
        assert_eq!(time_until("2026-01-01T00:00:30Z", now), "in under a minute");
        assert_eq!(time_until("2026-01-01T00:05:00Z", now), "in 5m");
        assert_eq!(time_until("2026-01-02T00:00:00Z", now), "in 24h");
        assert_eq!(time_until("2026-01-04T00:00:00Z", now), "in 3d");
        assert_eq!(
            active_text(&ActiveHours {
                start: "08:00".into(),
                end: "22:00".into(),
                weekdays: vec![Weekday::Sat, Weekday::Sun]
            }),
            "08:00–22:00 on weekends"
        );
    }
}
