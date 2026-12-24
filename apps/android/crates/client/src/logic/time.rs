//! Dates and times where the person is, and when a reminder is due. Ported from apps/web/src/components/ui
//! (reminders.ts, dates.ts), but for how a date reads: a browser has its own ways for each language, this has one.

use jiff::civil::{Date, DateTime, Weekday, time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime};

use super::board::{epoch_ms, iso};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// Where the person is, as far as clocks go. UTC unless it is asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone(TimeZone);

impl Default for Zone {
    fn default() -> Self {
        Self(TimeZone::UTC)
    }
}

impl Zone {
    /// The computer's own.
    pub fn local() -> Self {
        Self(TimeZone::system())
    }

    fn at(&self, ms: i64) -> Option<ZonedDateTime> {
        Some(Timestamp::from_millisecond(ms).ok()?.to_zoned_datetime(self.0.clone()))
    }

    fn say(&self, iso: &str, how: &str) -> String {
        epoch_ms(iso).and_then(|ms| self.at(ms)).map_or_else(String::new, |at| at.strftime(how).to_string())
    }

    /// `24 Dec 2026, 15:11`; nothing for what isn't a time.
    pub fn date_time(&self, iso: &str) -> String {
        self.say(iso, "%-d %b %Y, %H:%M")
    }

    /// `Thu 24 Dec, 15:11`: for a time that is near.
    pub fn day_time(&self, iso: &str) -> String {
        self.say(iso, "%a %-d %b, %H:%M")
    }

    /// `Thu 24 Dec`
    pub fn day(&self, iso: &str) -> String {
        self.say(iso, "%a %-d %b")
    }

    /// `15:11`
    pub fn time(&self, iso: &str) -> String {
        self.say(iso, "%H:%M")
    }

    /// When a reminder comes: `due`, `in 5m`, `in 3h`, `Mon 09:00` or `4 Jan`.
    pub fn reminder(&self, iso: &str, now: i64) -> String {
        let Some(at) = epoch_ms(iso) else { return String::new() };
        match at - now {
            ms if ms <= 0 => "due".into(),
            ms if (ms + 30_000) / 60_000 < 60 => format!("in {}m", ((ms + 30_000) / 60_000).max(1)),
            ms if ms < 12 * HOUR => format!("in {}h", (ms + HOUR / 2) / HOUR),
            ms if ms < 6 * DAY => self.say(iso, "%a %H:%M"),
            _ => self.say(iso, "%-d %b"),
        }
    }

    /// The times a reminder is mostly set for.
    pub fn presets(&self, now: i64) -> Vec<(&'static str, i64)> {
        let mut all = vec![("In 1 hour", now + HOUR), ("In 3 hours", now + 3 * HOUR)];
        if let Some(here) = self.at(now) {
            let to_monday = match here.weekday() {
                Weekday::Monday => 7,
                day => 7 - i64::from(day.to_monday_zero_offset()),
            };
            for (label, days) in [("Tomorrow at 9:00", 1), ("Next Monday at 9:00", to_monday)] {
                let morning =
                    here.date().checked_add(days.days()).ok().and_then(|day| day.to_datetime(time(9, 0, 0, 0)).to_zoned_datetime(self.0.clone()).ok());
                all.extend(morning.map(|at| (label, at.timestamp().as_millisecond())));
            }
        }
        all
    }

    /// `ms` as a field has it to be changed: `2026-12-24 15:11`.
    pub fn to_field(&self, ms: i64) -> String {
        self.at(ms).map_or_else(String::new, |at| at.strftime("%Y-%m-%d %H:%M").to_string())
    }

    /// What a field says, in milliseconds.
    pub fn of_field(&self, said: &str) -> Option<i64> {
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        let at = ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"].into_iter().find_map(|how| DateTime::strptime(how, &said).ok())?;
        Some(at.to_zoned_datetime(self.0.clone()).ok()?.timestamp().as_millisecond())
    }

    /// [`Zone::of_field`] as the board keeps it.
    pub fn iso_of_field(&self, said: &str) -> Option<String> {
        self.of_field(said).map(iso)
    }
}

/// A day of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Day(Date);

impl Day {
    /// The one written `2026-12-24`.
    pub fn parse(said: &str) -> Option<Self> {
        said.trim().parse().ok().map(Self)
    }

    /// The one so many days later, or earlier; the calendar's last is followed by itself.
    pub fn plus(self, days: i64) -> Self {
        Self(self.0.saturating_add(days.days()))
    }

    /// The first of the month so many months later.
    pub fn plus_months(self, months: i64) -> Self {
        Self(self.0.first_of_month().saturating_add(months.months()))
    }

    /// The Monday it follows, or it itself.
    pub fn monday(self) -> Self {
        self.plus(-i64::from(self.0.weekday().to_monday_zero_offset()))
    }

    pub fn of_month(self) -> i8 {
        self.0.day()
    }

    pub fn same_month(self, other: Self) -> bool {
        self.0.first_of_month() == other.0.first_of_month()
    }

    /// The days from it to `end`, without that.
    pub fn until(self, end: Self) -> impl Iterator<Item = Self> {
        std::iter::successors(Some(self), |day| Some(day.plus(1))).take_while(move |day| *day < end)
    }

    /// As `strftime` says it: `%a %-d %b`.
    pub fn say(self, how: &str) -> String {
        self.0.strftime(how).to_string()
    }
}

impl std::fmt::Display for Day {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Zone {
    /// The day that `ms` is in.
    pub fn day_at(&self, ms: i64) -> Day {
        Day(self.at(ms).map_or(Date::ZERO, |at| at.date()))
    }

    /// When `day` begins.
    pub fn starts(&self, day: Day) -> i64 {
        self.hour(day, 0)
    }

    /// When the hour `h` of `day` begins; 24 is the next day's first.
    pub fn hour(&self, day: Day, h: i8) -> i64 {
        let (day, h) = if h >= 24 { (day.plus(1), 0) } else { (day, h) };
        let at = day.0.to_datetime(time(h.max(0), 0, 0, 0)).to_zoned_datetime(self.0.clone());
        at.map_or(0, |at| at.timestamp().as_millisecond())
    }

    /// `ms` as `strftime` says it.
    pub fn say_ms(&self, ms: i64, how: &str) -> String {
        self.at(ms).map_or_else(String::new, |at| at.strftime(how).to_string())
    }
}

/// `Thu 24 Dec 2026` for a day written `2026-12-24`.
pub fn day_of(day: &str) -> Option<String> {
    Some(day.parse::<jiff::civil::Date>().ok()?.strftime("%a %-d %b %Y").to_string())
}

pub fn is_due(remind_at: Option<&str>, now: i64) -> bool {
    remind_at.and_then(epoch_ms).is_some_and(|at| at <= now)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 24 December 2026, a Thursday, 15:11 in Auckland: 02:11 in UTC.
    const NOW: i64 = 1_798_078_260_000;

    fn auckland() -> Zone {
        Zone(TimeZone::posix("NZST-12NZDT,M9.5.0,M4.1.0/3").unwrap())
    }

    #[test]
    fn times_are_where_the_person_is() {
        let here = auckland();
        assert_eq!(here.date_time(&iso(NOW)), "24 Dec 2026, 15:11");
        assert_eq!(here.day_time(&iso(NOW)), "Thu 24 Dec, 15:11");
        assert_eq!((Zone::default().time(&iso(NOW)), here.time("rubbish")), ("02:11".into(), String::new()));
    }

    #[test]
    fn a_reminder_says_how_far_off_it_is() {
        let here = auckland();
        let said = |after: i64| here.reminder(&iso(NOW + after), NOW);
        assert_eq!((said(0), said(-DAY)), ("due".into(), "due".into()));
        assert_eq!((said(10_000), said(5 * 60_000), said(3 * HOUR)), ("in 1m".into(), "in 5m".into(), "in 3h".into()));
        assert_eq!((said(59 * 60_000 + 40_000), said(2 * DAY), said(11 * DAY)), ("in 1h".into(), "Sat 15:11".into(), "4 Jan".into()));
        assert!(is_due(Some(&iso(NOW)), NOW) && !is_due(Some(&iso(NOW + 1)), NOW) && !is_due(None, NOW));
    }

    #[test]
    fn mornings_are_at_nine_whatever_the_clocks_do() {
        let here = auckland();
        let at = |now: i64| here.presets(now).into_iter().map(|(label, at)| (label, here.day_time(&iso(at)))).collect::<Vec<_>>();
        assert_eq!(at(NOW)[2..], [("Tomorrow at 9:00", "Fri 25 Dec, 09:00".into()), ("Next Monday at 9:00", "Mon 28 Dec, 09:00".into())]);
        // From a Monday it is the one after; and the clocks go back in the night of 3 April 2027.
        assert_eq!(at(NOW + 4 * DAY)[3].1, "Mon 4 Jan, 09:00");
        assert_eq!(at(here.of_field("2027-04-03 12:00").unwrap())[2].1, "Sun 4 Apr, 09:00");
    }

    #[test]
    fn days_are_counted_on_the_calendar() {
        let here = auckland();
        let day = here.day_at(NOW);
        assert_eq!(
            (day.to_string(), day.monday().to_string(), day.plus_months(-1).to_string()),
            ("2026-12-24".into(), "2026-12-21".into(), "2026-11-01".into())
        );
        assert_eq!(day.plus(8).say("%a %-d %b %Y"), "Fri 1 Jan 2027");
        assert_eq!((day.of_month(), day.same_month(day.plus(7)), day.same_month(day.plus(8))), (24, true, false));
        assert_eq!(day.monday().until(day).count(), 3);
        assert_eq!((Day::parse("2026-12-24"), Day::parse("2026-13-01")), (Some(day), None));
        // The day the clocks go back has 25 hours.
        let long = Day::parse("2027-04-04").unwrap();
        assert_eq!(here.starts(long.plus(1)) - here.starts(long), 25 * HOUR);
        assert_eq!((here.hour(day, 24), here.say_ms(here.hour(day, 15), "%H:%M")), (here.starts(day.plus(1)), "15:00".into()));
    }

    #[test]
    fn a_field_is_read_as_it_was_written() {
        let here = auckland();
        assert_eq!(here.to_field(NOW), "2026-12-24 15:11");
        assert_eq!((here.of_field("2026-12-24 15:11"), here.of_field(" 2026-12-24T15:11 ")), (Some(NOW), Some(NOW)));
        assert_eq!((here.of_field("tomorrow"), here.of_field("2026-13-01 00:00")), (None, None));
    }
}
