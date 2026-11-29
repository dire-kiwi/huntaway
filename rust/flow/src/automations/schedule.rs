//! When an automation's schedule next runs, in the host's time zone (apps/server/src/automations/schedule.ts): times
//! are epoch milliseconds, a zone is a `jiff` [`TimeZone`] (the host's, [`host_zone`]). Plain functions: no clock, no
//! I/O. Cron expressions are [`super::cron`]'s, with Effect's `Cron` rules.
//!
//! Daylight saving: a time of day that doesn't exist that day (the clocks went forward over it) runs at the first time
//! after the gap; one that happens twice (they went back) runs at the first of the two, once.

use huntaway_protocol::contracts::{ActiveHours, HostTimeZone, Trigger};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::cron::{self, Cron};

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

pub type Zone = TimeZone;

/// The host's time zone (`DateTime.zoneMakeLocal()`).
pub fn host_zone() -> Zone {
    TimeZone::system()
}

#[cfg(test)]
mod zone_name_tests {
    #[test]
    fn utc_aliases_read_as_javascript_names_them() {
        assert_eq!(super::js_zone_name("Etc/UTC"), "UTC");
        assert_eq!(super::js_zone_name("Pacific/Auckland"), "Pacific/Auckland");
    }
}

/// A local date and time, with its weekday (0 is Sunday).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub week_day: u32,
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's `days_from_civil`).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of days since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The fields of a naive date and time (milliseconds whose UTC fields are it).
pub fn naive_parts(t: i64) -> Parts {
    let days = t.div_euclid(DAY);
    let ms = t.rem_euclid(DAY);
    let (year, month, day) = civil_from_days(days);
    Parts {
        year,
        month,
        day,
        hour: (ms / HOUR) as u32,
        minute: (ms % HOUR / MINUTE) as u32,
        second: (ms % MINUTE / 1000) as u32,
        week_day: (days + 4).rem_euclid(7) as u32,
    }
}

/// How far ahead of UTC `zone`'s clocks are at `t`, in milliseconds.
pub fn offset_at(zone: &Zone, t: i64) -> i64 {
    match Timestamp::from_millisecond(t) {
        Ok(ts) => zone.to_offset(ts).seconds() as i64 * 1000,
        Err(_) => 0,
    }
}

/// The local date and time of `t` in `zone`, with its weekday.
pub fn local_parts(zone: &Zone, t: i64) -> Parts {
    naive_parts(to_local(zone, t))
}

/// A wall-clock time as milliseconds whose UTC fields are it (a naive date and time); None if it isn't a real one.
pub fn naive(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Option<i64> {
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let (y, m, d) = civil_from_days(days);
    ((y, m, d) == (year, month, day))
        .then(|| days * DAY + hour as i64 * HOUR + minute as i64 * MINUTE + second as i64 * 1000)
}

/// `t`'s local time in `zone` as a naive date and time.
pub fn to_local(zone: &Zone, t: i64) -> i64 {
    t + offset_at(zone, t)
}

/// The earliest moment whose local time in `zone` is `local` (a naive date and time), or None in a gap.
pub fn from_local(zone: &Zone, local: i64) -> Option<i64> {
    let mut best: Option<i64> = None;
    for probe in [local - DAY, local, local + DAY] {
        let t = local - offset_at(zone, probe);
        if to_local(zone, t) == local && best.is_none_or(|b| t < b) {
            best = Some(t);
        }
    }
    best
}

/// The first moment at or after local time `local` in `zone`: itself, or in a gap, the first minute after it.
pub fn resolve_local(zone: &Zone, local: i64) -> Option<i64> {
    (0..=24 * 60).find_map(|m| from_local(zone, local + m * MINUTE))
}

fn pad2(n: u32) -> String {
    format!("{n:02}")
}

fn year4(y: i64) -> String {
    format!("{y:04}")
}

/// `%Y-%m-%d %H:%M` of `t` in `zone`.
pub fn format_local(zone: &Zone, t: i64) -> String {
    let p = local_parts(zone, t);
    format!(
        "{}-{}-{} {}:{}",
        year4(p.year),
        pad2(p.month),
        pad2(p.day),
        pad2(p.hour),
        pad2(p.minute)
    )
}

/// An offset in milliseconds as `%:z` writes it: `+13:00`.
pub fn offset_text(ms: i64) -> String {
    let secs = (ms as f64 / 1000.0).round() as i64;
    let a = secs.abs();
    format!(
        "{}{:02}:{:02}",
        if secs < 0 { "-" } else { "+" },
        a / 3600,
        (a % 3600) / 60
    )
}

/// The local date, time and offset of `t` in `zone` as RFC 3339 (`{{now}}`).
pub fn now_text(zone: &Zone, t: i64) -> String {
    let p = local_parts(zone, t);
    format!(
        "{}-{}-{}T{}:{}:{}{}",
        year4(p.year),
        pad2(p.month),
        pad2(p.day),
        pad2(p.hour),
        pad2(p.minute),
        pad2(p.second),
        offset_text(offset_at(zone, t))
    )
}

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `%a %-d %b %H:%M` of `t` in `zone`, e.g. `Thu 5 Nov 09:30`.
pub fn when_text(zone: &Zone, t: i64) -> String {
    let p = local_parts(zone, t);
    format!(
        "{} {} {} {}:{}",
        DAY_NAMES[p.week_day as usize],
        p.day,
        MONTH_NAMES[p.month as usize - 1],
        pad2(p.hour),
        pad2(p.minute)
    )
}

/// `%a %H:%M` of `t` in `zone`.
pub fn day_time_text(zone: &Zone, t: i64) -> String {
    let p = local_parts(zone, t);
    format!(
        "{} {}:{}",
        DAY_NAMES[p.week_day as usize],
        pad2(p.hour),
        pad2(p.minute)
    )
}

/// The host's time zone as the settings show it: its name, and its offset at `t`.
pub fn time_zone_of(zone: &Zone, t: i64) -> HostTimeZone {
    HostTimeZone {
        name: zone.iana_name().map(js_zone_name),
        offset: offset_text(offset_at(zone, t)),
    }
}

/// A zone's name as JavaScript's `Intl` gives it (`resolvedOptions().timeZone`): ECMA-402 names every UTC alias
/// "UTC" (a host whose /etc/localtime is Etc/UTC, as CI runners are, reads "UTC" on the TS host).
fn js_zone_name(name: &str) -> String {
    match name {
        "Etc/UTC" | "Etc/UCT" | "Etc/GMT" | "Etc/GMT0" | "Etc/GMT+0" | "Etc/GMT-0"
        | "Etc/Greenwich" | "Etc/Universal" | "Etc/Zulu" | "GMT" | "GMT0" | "GMT+0" | "GMT-0"
        | "Greenwich" | "UCT" | "Universal" | "Zulu" => "UTC".to_owned(),
        other => other.to_owned(),
    }
}

/// The start of `t`'s day in `zone` (its first moment, past any gap).
pub fn day_start(zone: &Zone, t: i64) -> i64 {
    let p = local_parts(zone, t);
    naive(p.year, p.month, p.day, 0, 0, 0)
        .and_then(|m| resolve_local(zone, m))
        .unwrap_or(t)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// A UTC RFC 3339 time (`2026-11-04T20:30:00Z`, with or without fractions or an offset), as epoch milliseconds.
pub fn parse_time(s: &str) -> Option<i64> {
    // ^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$
    let b = s.as_bytes();
    if b.len() < 20 || !s.is_ascii() {
        return None;
    }
    let ok = digits(&s[0..4])
        && b[4] == b'-'
        && digits(&s[5..7])
        && b[7] == b'-'
        && digits(&s[8..10])
        && matches!(b[10], b'T' | b't' | b' ')
        && digits(&s[11..13])
        && b[13] == b':'
        && digits(&s[14..16])
        && b[16] == b':'
        && digits(&s[17..19]);
    if !ok {
        return None;
    }
    let mut rest = &s[19..];
    let mut ms = 0i64;
    if let Some(frac) = rest.strip_prefix('.') {
        let n = frac.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        let f = &frac[..n];
        ms = format!("{:0<3}", &f[..n.min(3)]).parse().ok()?;
        rest = &frac[n..];
    }
    let offset = match rest {
        "Z" | "z" => 0,
        o if o.len() == 6
            && matches!(o.as_bytes()[0], b'+' | b'-')
            && digits(&o[1..3])
            && o.as_bytes()[3] == b':'
            && digits(&o[4..6]) =>
        {
            let h: i64 = o[1..3].parse().ok()?;
            let m: i64 = o[4..6].parse().ok()?;
            if h > 23 || m > 59 {
                return None;
            }
            let v = h * HOUR + m * MINUTE;
            if o.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    let num = |r: std::ops::Range<usize>| s[r].parse::<u32>().ok();
    let local = naive(
        s[0..4].parse().ok()?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
        num(17..19)?,
    )?;
    Some(local + ms - offset)
}

/// `t` as rows store it: RFC 3339 UTC with milliseconds, so times sort as strings.
pub fn iso_of(t: i64) -> String {
    let p = naive_parts(t);
    format!(
        "{}-{}-{}T{}:{}:{}.{:03}Z",
        year4(p.year),
        pad2(p.month),
        pad2(p.day),
        pad2(p.hour),
        pad2(p.minute),
        pad2(p.second),
        t.rem_euclid(1000)
    )
}

fn split_num(s: &str, max_digits: usize) -> Option<u32> {
    (digits(s) && s.len() <= max_digits)
        .then(|| s.parse().ok())
        .flatten()
}

/// When an `at` trigger fires: a UTC RFC 3339 time, or a local `YYYY-MM-DD HH:MM` (or with a `T`, or seconds) in `zone`.
pub fn parse_at(at: &str, zone: &Zone) -> Option<i64> {
    let s = huntaway_prompts::js::trim(at);
    if let Some(t) = parse_time(s) {
        return Some(t);
    }
    // ^(\d{4})-(\d{1,2})-(\d{1,2})[ T](\d{1,2}):(\d{1,2})(?::(\d{1,2}))?$
    let (date, time) = s.split_once([' ', 'T'])?;
    let mut d = date.split('-');
    let (y, mo, da) = (d.next()?, d.next()?, d.next()?);
    if d.next().is_some() || !digits(y) || y.len() != 4 {
        return None;
    }
    let mut t = time.split(':');
    let (h, mi, sec) = (t.next()?, t.next()?, t.next());
    if t.next().is_some() {
        return None;
    }
    let sec = match sec {
        Some(x) => split_num(x, 2)?,
        None => 0,
    };
    let local = naive(
        y.parse().ok()?,
        split_num(mo, 2)?,
        split_num(da, 2)?,
        split_num(h, 2)?,
        split_num(mi, 2)?,
        sec,
    )?;
    from_local(zone, local)
}

/// A time of day (`H:MM`), as minutes from midnight.
pub fn parse_daily_time(t: &str) -> Option<u32> {
    let (h, m) = huntaway_prompts::js::trim(t).split_once(':')?;
    let h = split_num(h, 2)?;
    let m = split_num(m, 2)?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// A daily trigger's `time`: one time of day, or several separated by commas (`11:00, 16:30`), as minutes from
/// midnight in order, each once. None if one of them isn't a time.
pub fn parse_daily_times(t: &str) -> Option<Vec<u32>> {
    let mut out: Vec<u32> = Vec::new();
    for part in t.split(',') {
        let at = parse_daily_time(part)?;
        if !out.contains(&at) {
            out.push(at);
        }
    }
    out.sort_unstable();
    Some(out)
}

const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// A weekday's days from Monday.
pub fn weekday_index(d: &str) -> Option<u32> {
    let d = huntaway_prompts::js::trim(d).to_lowercase();
    WEEKDAYS.iter().position(|w| *w == d).map(|i| i as u32)
}

/// Cron's day of the week (0 is Sunday) of days from Monday.
fn cron_weekday(from_monday: u32) -> u32 {
    (from_monday + 1) % 7
}

/// The first time after `after` that's `at` (minutes from midnight) on one of `days` (days from Monday; any if none).
pub fn next_daily(zone: &Zone, at: u32, days: &[u32], after: i64) -> Option<i64> {
    let c = Cron::make(
        &[at % 60],
        &[at / 60],
        &[],
        &[],
        &days.iter().map(|d| cron_weekday(*d)).collect::<Vec<_>>(),
    );
    cron::next(&c, zone, after)
}

fn weekday_indexes(days: &[huntaway_protocol::contracts::Weekday]) -> Vec<u32> {
    days.iter()
        .filter_map(|d| weekday_index(d.as_str()))
        .collect()
}

/// When a schedule next runs after `now`, in `zone`; none for a webhook, a passed `at` or a cron that never matches.
pub fn next_after(trigger: &Trigger, now: i64, zone: &Zone) -> Option<i64> {
    match trigger {
        Trigger::Interval { every_minutes } => Some(now + every_minutes * MINUTE),
        Trigger::Daily { time, weekdays } => {
            let times = parse_daily_times(time)?;
            let days = weekday_indexes(weekdays);
            times
                .iter()
                .filter_map(|at| next_daily(zone, *at, &days, now))
                .min()
        }
        Trigger::Cron { expr } => {
            let c = cron::parse_cron(expr).ok()?;
            cron::next(&c, zone, now)
        }
        Trigger::At { at } => parse_time(at).filter(|t| *t > now),
        Trigger::Webhook { .. } => None,
    }
}

struct Hours {
    start: u32,
    end: u32,
    days: Vec<u32>,
}

fn hours_of(h: &ActiveHours) -> Option<Hours> {
    Some(Hours {
        start: parse_daily_time(&h.start)?,
        end: parse_daily_time(&h.end)?,
        days: weekday_indexes(&h.weekdays),
    })
}

/// Whether `t` is in active hours `h`. Hours past midnight belong to the day they started on.
pub fn active_contains(h: &ActiveHours, t: i64, zone: &Zone) -> bool {
    let Some(times) = hours_of(h) else {
        return true;
    };
    let p = local_parts(zone, t);
    let time = p.hour * 60 + p.minute;
    let today = (p.week_day + 6) % 7;
    let on = |d: i64| times.days.is_empty() || times.days.contains(&(d.rem_euclid(7) as u32));
    if times.start < times.end {
        return on(today as i64) && time >= times.start && time < times.end;
    }
    (time >= times.start && on(today as i64)) || (time < times.end && on(today as i64 - 1))
}

fn active_next_start(h: &ActiveHours, t: i64, zone: &Zone) -> Option<i64> {
    let times = hours_of(h)?;
    next_daily(zone, times.start, &times.days, t)
}

/// Active hours as the deliveries list says them, e.g. `08:00–22:00 on mon, tue`.
pub fn active_text(h: &ActiveHours) -> String {
    let days: Vec<&str> = h.weekdays.iter().map(|d| d.as_str()).collect();
    format!(
        "{}–{}{}",
        h.start,
        h.end,
        if days.is_empty() {
            String::new()
        } else {
            format!(" on {}", days.join(", "))
        }
    )
}

/// `when`, or if it's outside the active hours, the schedule's first time in them: an interval starts again when they
/// do, a time of day or cron expression waits for its next time in them. An `at` keeps its time.
pub fn align(
    trigger: &Trigger,
    active: Option<&ActiveHours>,
    when: i64,
    zone: &Zone,
) -> Option<i64> {
    let Some(active) = active else {
        return Some(when);
    };
    if matches!(trigger, Trigger::At { .. } | Trigger::Webhook { .. }) {
        return Some(when);
    }
    let mut t = when;
    for _ in 0..800 {
        if active_contains(active, t, zone) {
            return Some(t);
        }
        let start = active_next_start(active, t, zone)?;
        t = match trigger {
            Trigger::Interval { .. } => start,
            _ => next_after(trigger, start - 1000, zone)?,
        };
    }
    None
}

/// When a schedule next runs after `now`, in its active hours (if it has them).
pub fn next_run(
    trigger: &Trigger,
    active: Option<&ActiveHours>,
    now: i64,
    zone: &Zone,
) -> Option<i64> {
    align(trigger, active, next_after(trigger, now, zone)?, zone)
}

#[cfg(test)]
mod tests;
