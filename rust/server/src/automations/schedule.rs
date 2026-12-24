//! When automations run: intervals, times of day and cron expressions in the host's time zone, across daylight saving.

use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::{AmbiguousOffset, TimeZone};
use regex::Regex;

use std::sync::LazyLock;

use crate::contract::types::{ActiveHours, HostTimeZone, Trigger, Weekday};
use crate::platform::time::parse;

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

fn stamp(t: i64) -> Timestamp {
    Timestamp::from_millisecond(t).unwrap_or(Timestamp::UNIX_EPOCH)
}
pub fn local(zone: &TimeZone, t: i64) -> DateTime {
    zone.to_datetime(stamp(t))
}

/// When a local time is, unless clocks skip it: the first time, when they show it twice.
pub fn from_local(zone: &TimeZone, at: DateTime) -> Option<i64> {
    match zone.to_ambiguous_timestamp(at).offset() {
        AmbiguousOffset::Gap { .. } => None,
        AmbiguousOffset::Unambiguous { offset } | AmbiguousOffset::Fold { before: offset, .. } => Some(offset.to_timestamp(at).ok()?.as_millisecond()),
    }
}
/// When a local time is, or when clocks have skipped past it.
fn resolve(zone: &TimeZone, at: DateTime) -> Option<i64> {
    match zone.to_ambiguous_timestamp(at).offset() {
        AmbiguousOffset::Gap { after, .. } => {
            let before = after.to_timestamp(at).ok()?;
            Some(zone.following(before).next()?.timestamp().as_millisecond())
        }
        _ => from_local(zone, at),
    }
}

/// `2026-11-05 09:30`.
pub fn format_local(zone: &TimeZone, t: i64) -> String {
    local(zone, t).strftime("%Y-%m-%d %H:%M").to_string()
}
/// `2026-11-05T09:30:00+13:00`.
pub fn now_text(zone: &TimeZone, t: i64) -> String {
    stamp(t).to_zoned(zone.clone()).strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}
/// `Thu 5 Nov 09:30`.
pub fn when_text(zone: &TimeZone, t: i64) -> String {
    local(zone, t).strftime("%a %-d %b %H:%M").to_string()
}
/// `Thu 09:30`.
pub fn day_time_text(zone: &TimeZone, t: i64) -> String {
    local(zone, t).strftime("%a %H:%M").to_string()
}
pub fn time_zone(zone: &TimeZone, t: i64) -> HostTimeZone {
    HostTimeZone { name: zone.iana_name().map(str::to_owned), offset: stamp(t).to_zoned(zone.clone()).strftime("%:z").to_string() }
}
pub fn day_start(zone: &TimeZone, t: i64) -> i64 {
    resolve(zone, local(zone, t).date().to_datetime(Time::midnight())).unwrap_or(t)
}

/// A time given as one in UTC or with an offset, or as a local one.
pub fn parse_at(at: &str, zone: &TimeZone) -> Option<i64> {
    static WHOLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$").expect("a pattern"));
    static LOCAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{1,2})-(\d{1,2})[ T](\d{1,2}):(\d{1,2})(?::(\d{1,2}))?$").expect("a pattern"));
    let at = at.trim();
    if WHOLE.is_match(at) {
        return parse(at);
    }
    let m = LOCAL.captures(at)?;
    let n = |i: usize| m.get(i).map_or(Some(0), |t| t.as_str().parse::<i8>().ok());
    let day = Date::new(m[1].parse().ok()?, n(2)?, n(3)?).ok()?;
    from_local(zone, day.to_datetime(Time::new(n(4)?, n(5)?, n(6)?, 0).ok()?))
}

/// Minutes into the day.
pub fn daily_time(t: &str) -> Option<i64> {
    let (h, m) = t.trim().split_once(':')?;
    let n = |s: &str| if (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<i64>().ok() } else { None };
    let (h, m) = (n(h)?, n(m)?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}
pub fn daily_times(t: &str) -> Option<Vec<i64>> {
    let mut all = t.split(',').map(daily_time).collect::<Option<Vec<_>>>()?;
    all.sort_unstable();
    all.dedup();
    Some(all)
}

/// A field of a cron expression: what it matches, which is anything when nothing is listed.
#[derive(Clone, Debug, Default, PartialEq)]
struct Field {
    values: Vec<i64>,
    star: bool,
}
impl Field {
    fn read(text: &str, (min, max): (i64, i64), names: &[&str], first: i64) -> Result<Self, String> {
        let number = |s: &str| {
            let named = names.iter().position(|n| *n == s).and_then(|i| i64::try_from(i).ok()).map(|i| i + first);
            named.or_else(|| if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) { s.parse().ok() } else { None })
        };
        let value = |s: &str| {
            let n = number(s).ok_or("Expected a positive integer")?;
            if (min..=max).contains(&n) { Ok(n) } else { Err(format!("Expected a value between {min} and {max}")) }
        };
        let parts: Vec<(&str, Option<&str>)> = text.split(',').map(|p| p.split_once('/').map_or((p, None), |(l, s)| (l, Some(s)))).collect();
        let star = parts[0].0 == "*";
        let (mut any, mut values) = (false, vec![]);
        for (i, (range, step)) in parts.into_iter().enumerate() {
            let by = match step {
                None => 1,
                Some(s) => match number(s).filter(|_| s.bytes().all(|b| b.is_ascii_digit())) {
                    None => return Err("Expected step value to be a positive integer".into()),
                    Some(n) if n < 1 => return Err("Expected step value to be greater than 0".into()),
                    Some(n) if n > max => return Err(format!("Expected step value to be less than or equal to {max}")),
                    Some(n) => n,
                },
            };
            let (from, to) = match range.split_once('-') {
                _ if range == "*" => {
                    any |= i == 0 && by == 1;
                    (min, max)
                }
                None => {
                    let n = value(range)?;
                    (n, if step.is_some() { max } else { n })
                }
                Some((l, r)) => (value(l)?, value(r)?),
            };
            if from > to {
                return Err("Invalid value range".into());
            }
            values.extend((from..=to).step_by(usize::try_from(by).unwrap_or(1)));
        }
        if any {
            values.clear();
        }
        values.sort_unstable();
        values.dedup();
        Ok(Self { values, star })
    }
    fn takes(&self, n: i64) -> bool {
        self.values.is_empty() || self.values.contains(&n)
    }
    fn all(&self, max: i64) -> Vec<i64> {
        if self.values.is_empty() { (0..=max).collect() } else { self.values.clone() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cron {
    minutes: Field,
    hours: Field,
    days: Field,
    months: Field,
    /// From Sunday, 0.
    weekdays: Field,
}
const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const FROM_SUNDAY: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl Cron {
    pub fn read(expr: &str) -> Result<Self, String> {
        let text = expr.trim().to_lowercase();
        let text = match text.as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let [minutes, hours, days, months, weekdays] = text.split_whitespace().collect::<Vec<_>>()[..] else {
            return Err("a cron expression has five fields: minute hour day-of-month month day-of-week (e.g. 0 8 * * mon-fri)".into());
        };
        let read = || {
            let mut on = Field::read(weekdays, (0, 7), &FROM_SUNDAY, 0)?;
            on.values.iter_mut().for_each(|d| *d %= 7);
            Ok(Self {
                minutes: Field::read(minutes, (0, 59), &[], 0)?,
                hours: Field::read(hours, (0, 23), &[], 0)?,
                days: Field::read(days, (1, 31), &[], 0)?,
                months: Field::read(months, (1, 12), &MONTHS, 1)?,
                weekdays: on,
            })
        };
        read().map_err(|why: String| format!("the cron expression {} can't be read: {why}", expr.trim()))
    }
    /// At a minute of the day, on these weekdays (from Monday), or every day.
    fn daily(at: i64, days: &[i64]) -> Self {
        let only = |values: Vec<i64>| Field { values, star: false };
        let on = days.iter().map(|d| (d + 1) % 7).collect();
        Self { minutes: only(vec![at % 60]), hours: only(vec![at / 60]), weekdays: only(on), ..Self::default() }
    }

    /// Both day fields have to match when one is a star, with a step or not. Otherwise either will do.
    fn on(&self, day: Date) -> bool {
        if !self.months.takes(day.month().into()) {
            return false;
        }
        let (date, weekday) = (i64::from(day.day()), i64::from(day.weekday().to_sunday_zero_offset()));
        let both = self.days.star || self.weekdays.star || self.days.values.is_empty() || self.weekdays.values.is_empty();
        let (d, w) = (self.days.takes(date), self.weekdays.takes(weekday));
        if both { d && w } else { d || w }
    }

    /// The first time after this one.
    pub fn next(&self, zone: &TimeZone, after: i64) -> Option<i64> {
        let (hours, minutes) = (self.hours.all(23), self.minutes.all(59));
        let start = local(zone, after);
        let small = |n: i64| i8::try_from(n).unwrap_or_default();
        // Leap days are at most eight years apart.
        for day in start.date().series(jiff::Span::new().days(1)).take(366 * 9).filter(|d| self.on(*d)) {
            for hour in &hours {
                // Clocks go back by an hour or so: what came long before is over.
                if day == start.date() && *hour + 3 < i64::from(start.hour()) {
                    continue;
                }
                for minute in &minutes {
                    let at = resolve(zone, day.to_datetime(Time::constant(small(*hour), small(*minute), 0, 0)));
                    if let Some(at) = at.filter(|at| *at > after) {
                        return Some(at);
                    }
                }
            }
        }
        None
    }
}

/// From Monday, 0.
fn from_monday(days: &[Weekday]) -> Vec<i64> {
    days.iter().filter_map(|d| Weekday::ALL.iter().position(|w| w == d)).filter_map(|i| i64::try_from(i).ok()).collect()
}

fn after(trigger: &Trigger, now: i64, zone: &TimeZone) -> Option<i64> {
    match trigger {
        Trigger::Interval { every_minutes } => Some(now + every_minutes * MINUTE),
        Trigger::Daily { time, weekdays } => {
            let days = from_monday(weekdays);
            daily_times(time)?.into_iter().filter_map(|at| Cron::daily(at, &days).next(zone, now)).min()
        }
        Trigger::Cron { expr } => Cron::read(expr).ok()?.next(zone, now),
        Trigger::At { at } => parse(at).filter(|t| *t > now),
        Trigger::Webhook { .. } => None,
    }
}

pub fn active_contains(h: &ActiveHours, t: i64, zone: &TimeZone) -> bool {
    let (Some(start), Some(end)) = (daily_time(&h.start), daily_time(&h.end)) else { return true };
    let days = from_monday(&h.weekdays);
    let now = local(zone, t);
    let time = i64::from(now.hour()) * 60 + i64::from(now.minute());
    let today = i64::from(now.weekday().to_monday_zero_offset());
    let on = |d: i64| days.is_empty() || days.contains(&d.rem_euclid(7));
    if start < end { on(today) && time >= start && time < end } else { (time >= start && on(today)) || (time < end && on(today - 1)) }
}
pub fn active_text(h: &ActiveHours) -> String {
    let days = h.weekdays.iter().map(|d| d.as_str()).collect::<Vec<_>>().join(", ");
    format!("{}–{}{}", h.start, h.end, if days.is_empty() { String::new() } else { format!(" on {days}") })
}

/// A scheduled time, held back until the active hours start.
pub fn align(trigger: &Trigger, active: Option<&ActiveHours>, when: i64, zone: &TimeZone) -> Option<i64> {
    let Some(active) = active.filter(|_| !matches!(trigger, Trigger::At { .. } | Trigger::Webhook { .. })) else { return Some(when) };
    let mut t = when;
    for _ in 0..800 {
        if active_contains(active, t, zone) {
            return Some(t);
        }
        let start = Cron::daily(daily_time(&active.start)?, &from_monday(&active.weekdays)).next(zone, t)?;
        t = if matches!(trigger, Trigger::Interval { .. }) { start } else { after(trigger, start - 1000, zone)? };
    }
    None
}
pub fn next_run(trigger: &Trigger, active: Option<&ActiveHours>, now: i64, zone: &TimeZone) -> Option<i64> {
    align(trigger, active, after(trigger, now, zone)?, zone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nz() -> TimeZone {
        TimeZone::get("Pacific/Auckland").unwrap()
    }
    fn at(s: &str) -> i64 {
        parse_at(s, &nz()).unwrap()
    }
    fn days(list: &str) -> Vec<Weekday> {
        list.split_whitespace().map(|d| Weekday::read(d).unwrap()).collect()
    }
    fn daily(time: &str, on: &str) -> Trigger {
        Trigger::Daily { time: time.into(), weekdays: days(on) }
    }
    fn cron(expr: &str) -> Trigger {
        Trigger::Cron { expr: expr.into() }
    }
    fn hours(start: &str, end: &str, on: &str) -> ActiveHours {
        ActiveHours { start: start.into(), end: end.into(), weekdays: days(on) }
    }
    fn next(t: &Trigger, from: i64) -> i64 {
        after(t, from, &nz()).unwrap_or_else(|| panic!("{t:?} never runs"))
    }
    const WEEK: &str = "mon tue wed thu fri";

    #[test]
    fn times_of_day_follow_weekdays_and_daylight_saving() {
        for (time, on, from, want) in [
            ("09:00", WEEK, "2026-09-25 08:59", "2026-09-25 09:00"),
            ("09:00", WEEK, "2026-09-25 09:00", "2026-09-28 09:00"),
            ("02:30", "", "2026-09-26 03:00", "2026-09-27 03:00"),
            ("02:30", "", "2026-09-27 03:00", "2026-09-28 02:30"),
            ("10:00", "sun", "2026-09-27 10:00", "2026-10-04 10:00"),
            ("11:00, 16:30", WEEK, "2026-09-25 08:00", "2026-09-25 11:00"),
            ("11:00, 16:30", WEEK, "2026-09-25 11:00", "2026-09-25 16:30"),
            ("11:00, 16:30", WEEK, "2026-09-25 16:30", "2026-09-28 11:00"),
        ] {
            assert_eq!(next(&daily(time, on), at(from)), at(want), "{time} after {from}");
        }
        let early = daily("02:30", "");
        let first = next(&early, at("2027-04-04 01:00"));
        assert_eq!(at("2026-09-27 03:00"), parse("2026-09-26T14:00:00Z").unwrap());
        assert_eq!(first, parse("2027-04-03T13:30:00Z").unwrap());
        assert_eq!(&format_local(&nz(), first + HOUR)[11..], "02:30");
        assert_eq!(next(&early, first), parse("2027-04-04T14:30:00Z").unwrap());
        assert_eq!(now_text(&nz(), first), "2027-04-04T02:30:00+13:00");
        assert_eq!((when_text(&nz(), first), day_time_text(&nz(), first)), ("Sun 4 Apr 02:30".into(), "Sun 02:30".into()));
        assert_eq!(day_start(&nz(), first), at("2027-04-04 00:00"));
    }

    #[test]
    fn cron_expressions_follow_their_fields() {
        for (expr, from, want) in [
            ("0 8 * * mon-fri", "2026-09-25 08:00", "2026-09-28 08:00"),
            ("*/15 9-17 * * *", "2026-09-25 17:50", "2026-09-26 09:00"),
            ("*/15 9-17 * * *", "2026-09-25 10:01", "2026-09-25 10:15"),
            ("30 7 1 * *", "2026-09-25 00:00", "2026-10-01 07:30"),
            ("0 12 * jan,jul *", "2026-09-25 00:00", "2027-01-01 12:00"),
            ("0 9 13 * fri", "2026-09-25 10:00", "2026-10-02 09:00"),
            ("0 9 1 * fri", "2026-09-26 10:00", "2026-10-01 09:00"),
            ("@daily", "2026-09-25 13:00", "2026-09-26 00:00"),
            ("@HOURLY", "2026-09-25 13:10", "2026-09-25 14:00"),
            ("30 2 * * *", "2026-09-26 03:00", "2026-09-27 03:00"),
            ("30 2 * * *", "2026-09-27 03:00", "2026-09-28 02:30"),
            ("0 0 29 2 *", "2026-09-25 00:00", "2028-02-29 00:00"),
            ("0 10 * * 7", "2026-09-25 00:00", "2026-09-27 10:00"),
            // A day field that starts with a star keeps its steps, and has to match too.
            ("0 9 */2 * *", "2026-09-25 10:00", "2026-09-27 09:00"),
            ("0 9 */2 * *", "2026-09-29 10:00", "2026-10-01 09:00"),
            ("0 9 * * */2", "2026-09-27 10:00", "2026-09-29 09:00"),
            ("0 9 */2 * mon", "2026-09-25 10:00", "2026-10-05 09:00"),
            ("0 9 1 * */2", "2026-09-25 10:00", "2026-10-01 09:00"),
            ("0 9 1 * wed", "2026-09-25 10:00", "2026-09-30 09:00"),
            ("0 9 */31 * wed", "2026-09-25 10:00", "2027-09-01 09:00"),
        ] {
            assert_eq!(format_local(&nz(), next(&cron(expr), at(from))), want, "{expr}");
        }
        let first = next(&cron("30 2 * * *"), at("2027-04-04 01:00"));
        assert_eq!(first, parse("2027-04-03T13:30:00Z").unwrap());
        assert_eq!(next(&cron("30 2 * * *"), first), parse("2027-04-04T14:30:00Z").unwrap());
        assert_eq!(after(&cron("0 0 30 2 *"), at("2026-09-25 00:00"), &nz()), None);
        for bad in ["", "* * * *", "60 * * * *", "* 24 * * *", "0 0 0 * *", "0 0 * 13 *", "0 0 * * 8", "5-1 * * * *", "*/0 * * * *", "0 0 * * someday"] {
            assert!(Cron::read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn active_hours_hold_back_a_schedule_until_they_start() {
        let (night, friday, day) = (hours("22:00", "06:00", ""), hours("22:00", "02:00", "fri"), hours("08:00", "18:00", WEEK));
        for (h, t, want) in [
            (&night, "2026-09-25 23:30", true),
            (&night, "2026-09-26 05:59", true),
            (&night, "2026-09-26 06:00", false),
            (&night, "2026-09-25 12:00", false),
            (&friday, "2026-09-26 01:00", true),
            (&friday, "2026-09-27 01:00", false),
        ] {
            assert_eq!(active_contains(h, at(t), &nz()), want, "{t}");
        }
        assert_eq!(active_text(&friday), "22:00–02:00 on fri");
        let every = Trigger::Interval { every_minutes: 30 };
        let once = Trigger::At { at: crate::platform::time::iso(at("2026-09-26 03:00")) };
        for (t, from, want) in [
            (&every, "2026-09-25 17:45", "2026-09-28 08:00"),
            (&every, "2026-09-25 10:00", "2026-09-25 10:30"),
            (&cron("15 * * * *"), "2026-09-25 17:20", "2026-09-28 08:15"),
            (&once, "2026-09-25 17:20", "2026-09-26 03:00"),
        ] {
            assert_eq!(next_run(t, Some(&day), at(from), &nz()), Some(at(want)), "{t:?}");
        }
        assert_eq!(next_run(&daily("09:00", "sat sun"), Some(&day), at("2026-09-25 00:00"), &nz()), None);
    }

    #[test]
    fn an_at_is_a_utc_time_or_a_local_one() {
        for (given, want) in [
            ("2026-11-04T20:30:00Z", parse("2026-11-04T20:30:00Z")),
            (" 2026-11-05 09:30 ", parse("2026-11-04T20:30:00Z")),
            ("2026-11-05T09:30:15", parse("2026-11-04T20:30:15Z")),
            ("2026-02-30 09:00", None),
            ("tomorrow", None),
            ("2026-09-27 02:30", None),
        ] {
            assert_eq!(parse_at(given, &nz()), want, "{given}");
        }
    }
}
