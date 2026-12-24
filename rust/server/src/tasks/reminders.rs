//! When to remind the user of a task, as an agent says it: a delay (`2h`, `in 3 days`), or a time.

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;

use super::checks::rfc3339_utc;
use crate::platform::time;

const MINUTE: i64 = 60_000;

pub const BAD: &str = "remind_at must be a delay like 30m, 2h, 3d or 1w, a time like 2026-05-01T09:00:00Z (or 2026-05-01 09:00 in the host's time zone), or an empty string to clear the reminder";

fn delay(text: &str) -> Option<i64> {
    let text = text.strip_prefix("in ").unwrap_or(text).to_lowercase();
    let mut rest: &str = &text.chars().filter(|c| !c.is_whitespace() && *c != ',').collect::<String>();
    let mut total = None;
    while !rest.is_empty() {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (n, after) = rest.split_at(digits);
        let letters = after.len() - after.trim_start_matches(|c: char| c.is_ascii_lowercase()).len();
        let (unit, after) = after.split_at(letters);
        let unit = match unit {
            "m" | "min" | "mins" | "minute" | "minutes" => MINUTE,
            "h" | "hr" | "hrs" | "hour" | "hours" => 60 * MINUTE,
            "d" | "day" | "days" => 24 * 60 * MINUTE,
            "w" | "wk" | "week" | "weeks" => 7 * 24 * 60 * MINUTE,
            _ => return None,
        };
        total = Some(total.unwrap_or(0) + n.parse::<i64>().ok().filter(|n| *n <= 10_000)? * unit);
        rest = after;
    }
    total
}

/// The time, `""` for none, or `None` when it can't be read.
pub fn time_of(given: &str, now: i64, zone: &TimeZone) -> Option<String> {
    let text = given.trim();
    if text.is_empty() || rfc3339_utc(text).is_some() {
        return Some(text.to_owned());
    }
    let day = text.get(..10).and_then(|d| d.parse::<Date>().ok());
    if let Some(day) = day {
        let at = match text[10..].strip_prefix([' ', 'T']) {
            None if text.len() == 10 => Time::constant(9, 0, 0, 0),
            Some(at) if at.len() == 5 || at.len() == 8 => at.parse().ok()?,
            _ => return None,
        };
        let at = zone.to_zoned(day.to_datetime(at)).ok()?;
        return (at.date() == day).then(|| time::iso(at.timestamp().as_millisecond()));
    }
    delay(text).map(|ms| time::iso(now + ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_and_times() {
        let zone = TimeZone::fixed(jiff::tz::offset(12));
        let of = |text: &str| time_of(text, 0, &zone);
        assert_eq!(of("in 1 hour, 30m").as_deref(), Some("1970-01-01T01:30:00.000Z"));
        assert_eq!(of("1w").as_deref(), Some("1970-01-08T00:00:00.000Z"));
        assert_eq!(of("2026-05-01").as_deref(), Some("2026-04-30T21:00:00.000Z"));
        assert_eq!(of("2026-05-01 14:30").as_deref(), Some("2026-05-01T02:30:00.000Z"));
        assert_eq!(of("2026-05-01T09:00:00Z").as_deref(), Some("2026-05-01T09:00:00Z"));
        assert_eq!(of(" ").as_deref(), Some(""));
        for bad in ["soon", "2026-13-01", "5", "3 moons", "2026-05-01 25:00"] {
            assert_eq!(of(bad), None, "{bad}");
        }
    }
}
