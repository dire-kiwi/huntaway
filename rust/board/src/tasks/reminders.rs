//! When `create_task`, `update_task` and a suggestions card's Remind me (HE-61) remind the user of a task
//! (apps/server/src/tasks/reminders.ts): what an agent writes, made a time the task can keep.

use chrono::{DateTime, Duration, NaiveDate, Offset, TimeZone, Utc};

use super::checks::rfc3339_utc;

const MINUTE: i64 = 60_000;

const UNITS: &[(&[&str], i64)] = &[
    (&["m", "min", "mins", "minute", "minutes"], MINUTE),
    (&["h", "hr", "hrs", "hour", "hours"], 60 * MINUTE),
    (&["d", "day", "days"], 24 * 60 * MINUTE),
    (&["w", "wk", "week", "weeks"], 7 * 24 * 60 * MINUTE),
];

/// A delay like `1h30m`, `in 2 days` or `1d 12h`, in milliseconds; None if it isn't one. Each number is at most
/// 10 000.
fn delay(v: &str) -> Option<i64> {
    let rest: Vec<char> = v
        .strip_prefix("in ")
        .unwrap_or(v)
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',')
        .collect();
    let mut total: i64 = 0;
    let mut any = false;
    let mut i = 0;
    while i < rest.len() {
        let digits: String = rest[i..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if digits.is_empty() {
            return None;
        }
        let unit: String = rest[i + digits.len()..]
            .iter()
            .take_while(|c| c.is_ascii_lowercase())
            .collect();
        let num: f64 = digits.parse().ok()?;
        if num > 10_000.0 {
            return None;
        }
        let ms = UNITS
            .iter()
            .find(|(names, _)| names.contains(&unit.as_str()))?
            .1;
        total = total.checked_add(num as i64 * ms)?;
        any = true;
        i += digits.len() + unit.len();
    }
    any.then_some(total)
}

fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A reminder's time, from what an agent passes: a delay from `now` (`30m`, `2h`, `1d 12h`, `in 3 days`, `1w`), an
/// RFC 3339 time (kept as given), or a date and time (or a date alone, at 9:00) in the host's time zone `zone`
/// (`chrono::Local` on a host). Blank is `""`, which clears the reminder. None if it's none of those.
pub fn reminder_time<Tz: TimeZone>(given: &str, now: DateTime<Utc>, zone: &Tz) -> Option<String> {
    static LOCAL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"^([0-9]{4})-([0-9]{2})-([0-9]{2})(?:[T ]([0-9]{2}):([0-9]{2})(?::([0-9]{2}))?)?$",
        )
        .expect("a regex")
    });
    let v = given.trim();
    if v.is_empty() {
        return Some(String::new());
    }
    if rfc3339_utc(v).is_some() {
        return Some(v.to_owned());
    }
    if let Some(m) = LOCAL.captures(v) {
        let n = |i: usize| m.get(i).map(|x| x.as_str().parse::<u32>().unwrap_or(0));
        let (year, month, day) = (n(1)? as i32, n(2)?, n(3)?);
        let (hours, minutes, seconds) = match n(4) {
            None => (9, 0, 0),
            Some(h) => (h, n(5).unwrap_or(0), n(6).unwrap_or(0)),
        };
        if hours > 23 || minutes > 59 || seconds > 59 {
            return None;
        }
        // A date that doesn't exist (2026-02-30) isn't one.
        let local =
            NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hours, minutes, seconds)?;
        // A time a clock change skips is taken at the offset in force just before it.
        let at = match zone.from_local_datetime(&local).earliest() {
            Some(at) => at.with_timezone(&Utc),
            None => {
                let offset = zone
                    .offset_from_utc_datetime(&(local - Duration::hours(3)))
                    .fix();
                let utc = local - Duration::seconds(i64::from(offset.local_minus_utc()));
                Utc.from_utc_datetime(&utc)
            }
        };
        return Some(iso(at));
    }
    let ms = delay(v)?;
    now.checked_add_signed(Duration::milliseconds(ms)).map(iso)
}

/// What an agent is told when `remind_at` is none of those.
pub const BAD_REMIND_AT: &str = "remind_at must be a delay like 30m, 2h, 3d or 1w, a time like 2026-05-01T09:00:00Z (or 2026-05-01 09:00 in the host's time zone), or an empty string to clear the reminder";

#[cfg(test)]
mod tests {
    //! The reminder cases of apps/server/src/mcp/tools/tasks.test.ts ("reads reminder times").

    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn reads_reminder_times() {
        let now = DateTime::parse_from_rfc3339("2026-10-26T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let zone = FixedOffset::east_opt(0).unwrap();
        let when = |v: &str| reminder_time(v, now, &zone);
        assert_eq!(when("30m").as_deref(), Some("2026-10-26T10:30:00.000Z"));
        assert_eq!(
            when("in 2 hours").as_deref(),
            Some("2026-10-26T12:00:00.000Z")
        );
        assert_eq!(when("1d 12h").as_deref(), Some("2026-10-27T22:00:00.000Z"));
        assert_eq!(when("1w").as_deref(), Some("2026-11-02T10:00:00.000Z"));
        assert_eq!(
            when("2026-12-01T09:00:00Z").as_deref(),
            Some("2026-12-01T09:00:00Z")
        );
        assert_eq!(when(" ").as_deref(), Some(""));
        assert_eq!(
            when("2026-12-01 09:30").as_deref(),
            Some("2026-12-01T09:30:00.000Z")
        );
        assert_eq!(
            when("2026-12-01T09:00").as_deref(),
            Some("2026-12-01T09:00:00.000Z")
        );
        assert_eq!(
            when("2026-12-01").as_deref(),
            Some("2026-12-01T09:00:00.000Z")
        );
        let thirteen = FixedOffset::east_opt(13 * 3600).unwrap();
        assert_eq!(
            reminder_time("2026-12-01", now, &thirteen).as_deref(),
            Some("2026-11-30T20:00:00.000Z")
        );
        for v in [
            "soon",
            "2",
            "h",
            "3 fortnights",
            "99999d",
            "tomorrow",
            "2026-02-30",
            "2026-12-01 25:00",
        ] {
            assert_eq!(when(v), None, "{v}");
        }
        assert!(BAD_REMIND_AT.starts_with("remind_at must be a delay"));
    }
}
