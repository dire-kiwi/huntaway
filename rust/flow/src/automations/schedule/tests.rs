//! schedule.test.ts's cases: times of day, cron expressions and active hours in a time zone with daylight saving.
//! New Zealand's rules: +12, +13 from 2:00 on 2026-09-27 until 3:00 on 2027-04-04.

use huntaway_protocol::contracts::{ActiveHours, Trigger, Weekday};

use super::*;

fn nz_zone() -> Zone {
    TimeZone::get("Pacific/Auckland").expect("Pacific/Auckland")
}

fn utc(s: &str) -> i64 {
    parse_time(s).unwrap_or_else(|| panic!("not a time: {s}"))
}

/// A local time in New Zealand, `YYYY-MM-DD HH:MM`.
fn nz(s: &str) -> i64 {
    let (d, t) = s.split_once(' ').unwrap();
    let d: Vec<i64> = d.split('-').map(|x| x.parse().unwrap()).collect();
    let t: Vec<u32> = t.split(':').map(|x| x.parse().unwrap()).collect();
    let local = naive(d[0], d[1] as u32, d[2] as u32, t[0], t[1], 0).unwrap();
    from_local(&nz_zone(), local).unwrap_or_else(|| panic!("not a time in New Zealand: {s}"))
}

fn daily(time: &str, weekdays: &[Weekday]) -> Trigger {
    Trigger::Daily {
        time: time.into(),
        weekdays: weekdays.to_vec(),
    }
}

fn cron(e: &str) -> Trigger {
    Trigger::Cron { expr: e.into() }
}

fn next(t: &Trigger, after: i64) -> i64 {
    next_after(t, after, &nz_zone()).expect("it never runs")
}

fn c(e: &str, after: i64) -> i64 {
    next(&cron(e), after)
}

fn hours(start: &str, end: &str, weekdays: &[Weekday]) -> ActiveHours {
    ActiveHours {
        start: start.into(),
        end: end.into(),
        weekdays: weekdays.to_vec(),
    }
}

use Weekday::*;

#[test]
fn times_of_day_follow_weekdays_and_daylight_saving() {
    let z = nz_zone();
    let weekdays = daily("09:00", &[Mon, Tue, Wed, Thu, Fri]);
    assert_eq!(
        next(&weekdays, nz("2026-09-25 08:59")),
        nz("2026-09-25 09:00")
    );
    assert_eq!(
        next(&weekdays, nz("2026-09-25 09:00")),
        nz("2026-09-28 09:00")
    );
    assert_eq!(
        nz("2026-09-28 09:00") - nz("2026-09-25 09:00"),
        (3 * 24 - 1) * HOUR
    );
    let early = daily("02:30", &[]);
    assert_eq!(next(&early, nz("2026-09-26 03:00")), nz("2026-09-27 03:00"));
    assert_eq!(nz("2026-09-27 03:00"), utc("2026-09-26T14:00:00Z"));
    assert_eq!(next(&early, nz("2026-09-27 03:00")), nz("2026-09-28 02:30"));
    let first = next(&early, nz("2027-04-04 01:00"));
    assert_eq!(first, utc("2027-04-03T13:30:00Z"));
    let second = first + HOUR;
    assert_eq!(&format_local(&z, second)[11..], "02:30");
    assert_eq!(next(&early, first), utc("2027-04-04T14:30:00Z"));
    assert!(next(&early, first) > second);
    assert_eq!(
        next(&daily("10:00", &[Sun]), nz("2026-09-27 10:00")),
        nz("2026-10-04 10:00")
    );
    let twice = daily("11:00, 16:30", &[Mon, Tue, Wed, Thu, Fri]);
    assert_eq!(next(&twice, nz("2026-09-25 08:00")), nz("2026-09-25 11:00"));
    assert_eq!(next(&twice, nz("2026-09-25 11:00")), nz("2026-09-25 16:30"));
    assert_eq!(next(&twice, nz("2026-09-25 16:30")), nz("2026-09-28 11:00"));
}

#[test]
fn cron_expressions_follow_their_fields_and_daylight_saving() {
    assert_eq!(
        c("0 8 * * mon-fri", nz("2026-09-25 08:00")),
        nz("2026-09-28 08:00")
    );
    assert_eq!(
        c("*/15 9-17 * * *", nz("2026-09-25 17:50")),
        nz("2026-09-26 09:00")
    );
    assert_eq!(
        c("*/15 9-17 * * *", nz("2026-09-25 10:01")),
        nz("2026-09-25 10:15")
    );
    assert_eq!(
        c("30 7 1 * *", nz("2026-09-25 00:00")),
        nz("2026-10-01 07:30")
    );
    assert_eq!(
        c("0 12 * jan,jul *", nz("2026-09-25 00:00")),
        nz("2027-01-01 12:00")
    );
    assert_eq!(
        c("0 9 13 * fri", nz("2026-09-25 10:00")),
        nz("2026-10-02 09:00")
    );
    assert_eq!(
        c("0 9 1 * fri", nz("2026-09-26 10:00")),
        nz("2026-10-01 09:00")
    );
    assert_eq!(
        c("0 10 * * 7", nz("2026-09-25 00:00")),
        c("0 10 * * sun", nz("2026-09-25 00:00"))
    );
    assert_eq!(c("@daily", nz("2026-09-25 13:00")), nz("2026-09-26 00:00"));
    assert_eq!(c("@HOURLY", nz("2026-09-25 13:10")), nz("2026-09-25 14:00"));
    assert_eq!(
        c("30 2 * * *", nz("2026-09-26 03:00")),
        nz("2026-09-27 03:00")
    );
    assert_eq!(
        c("30 2 * * *", nz("2026-09-27 03:00")),
        nz("2026-09-28 02:30")
    );
    let first = c("30 2 * * *", nz("2027-04-04 01:00"));
    assert_eq!(first, utc("2027-04-03T13:30:00Z"));
    assert_eq!(c("30 2 * * *", first), utc("2027-04-04T14:30:00Z"));
    assert_eq!(
        c("0 0 29 2 *", nz("2026-09-25 00:00")),
        nz("2028-02-29 00:00")
    );
    assert_eq!(
        next_after(&cron("0 0 30 2 *"), nz("2026-09-25 00:00"), &nz_zone()),
        None
    );
}

#[test]
fn a_day_field_that_starts_with_a_star_keeps_its_steps_and_must_match_too() {
    assert_eq!(
        c("0 9 */2 * *", nz("2026-09-25 10:00")),
        nz("2026-09-27 09:00")
    );
    assert_eq!(
        c("0 9 */2 * *", nz("2026-09-29 10:00")),
        nz("2026-10-01 09:00")
    );
    assert_eq!(
        c("0 9 * * */2", nz("2026-09-27 10:00")),
        nz("2026-09-29 09:00")
    );
    assert_eq!(
        c("0 9 */2 * mon", nz("2026-09-25 10:00")),
        nz("2026-10-05 09:00")
    );
    assert_eq!(
        c("0 9 1 * */2", nz("2026-09-25 10:00")),
        nz("2026-10-01 09:00")
    );
    assert_eq!(
        c("0 9 1 * wed", nz("2026-09-25 10:00")),
        nz("2026-09-30 09:00")
    );
    assert_eq!(
        c("0 9 */31 * wed", nz("2026-09-25 10:00")),
        nz("2027-09-01 09:00")
    );
}

#[test]
fn active_hours_hold_back_a_schedule_until_they_start() {
    let z = nz_zone();
    let night = hours("22:00", "06:00", &[]);
    assert!(active_contains(&night, nz("2026-09-25 23:30"), &z));
    assert!(active_contains(&night, nz("2026-09-26 05:59"), &z));
    assert!(!active_contains(&night, nz("2026-09-26 06:00"), &z));
    assert!(!active_contains(&night, nz("2026-09-25 12:00"), &z));
    let friday_night = hours("22:00", "02:00", &[Fri]);
    assert!(active_contains(&friday_night, nz("2026-09-26 01:00"), &z));
    assert!(!active_contains(&friday_night, nz("2026-09-27 01:00"), &z));

    let day = hours("08:00", "18:00", &[Mon, Tue, Wed, Thu, Fri]);
    let every = Trigger::Interval { every_minutes: 30 };
    assert_eq!(
        next_run(&every, Some(&day), nz("2026-09-25 17:45"), &z),
        Some(nz("2026-09-28 08:00"))
    );
    assert_eq!(
        next_run(&every, Some(&day), nz("2026-09-25 10:00"), &z),
        Some(nz("2026-09-25 10:30"))
    );
    assert_eq!(
        next_run(&cron("15 * * * *"), Some(&day), nz("2026-09-25 17:20"), &z),
        Some(nz("2026-09-28 08:15"))
    );
    let at = Trigger::At {
        at: iso_of(nz("2026-09-26 03:00")),
    };
    assert_eq!(
        next_run(&at, Some(&day), nz("2026-09-25 17:20"), &z),
        Some(nz("2026-09-26 03:00"))
    );
}

#[test]
fn an_at_is_a_utc_time_or_a_local_one() {
    let z = nz_zone();
    assert_eq!(
        parse_at("2026-11-04T20:30:00Z", &z),
        Some(utc("2026-11-04T20:30:00Z"))
    );
    assert_eq!(
        parse_at(" 2026-11-05 09:30 ", &z),
        Some(nz("2026-11-05 09:30"))
    );
    assert_eq!(
        parse_at("2026-11-05T09:30:15", &z),
        Some(nz("2026-11-05 09:30") + 15_000)
    );
    assert_eq!(parse_at("2026-02-30 09:00", &z), None);
    assert_eq!(parse_at("tomorrow", &z), None);
    assert_eq!(parse_at("2026-09-27 02:30", &z), None);
}

#[test]
fn times_as_rows_keep_them_and_as_templates_say_them() {
    let z = nz_zone();
    let t = utc("2026-11-04T20:30:05.123Z");
    assert_eq!(iso_of(t), "2026-11-04T20:30:05.123Z");
    assert_eq!(parse_time("2026-11-05T09:30:05.123+13:00"), Some(t));
    assert_eq!(now_text(&z, t), "2026-11-05T09:30:05+13:00");
    assert_eq!(when_text(&z, t), "Thu 5 Nov 09:30");
    assert_eq!(day_time_text(&z, t), "Thu 09:30");
    assert_eq!(time_zone_of(&z, t).offset, "+13:00");
    assert_eq!(
        time_zone_of(&z, t).name.as_deref(),
        Some("Pacific/Auckland")
    );
    assert_eq!(day_start(&z, t), nz("2026-11-05 00:00"));
}

#[test]
fn cron_errors_say_what_effects_do() {
    use super::super::cron::parse_cron;
    assert_eq!(
        parse_cron("0 8 * *").unwrap_err(),
        "a cron expression has five fields: minute hour day-of-month month day-of-week (e.g. 0 8 * * mon-fri)"
    );
    assert_eq!(
        parse_cron("61 8 * * *").unwrap_err(),
        "the cron expression 61 8 * * * can't be read: Expected a value between 0 and 59"
    );
    assert_eq!(
        parse_cron("0 8 * * funday").unwrap_err(),
        "the cron expression 0 8 * * funday can't be read: Expected a positive integer"
    );
    assert_eq!(
        parse_cron("*/0 8 * * *").unwrap_err(),
        "the cron expression */0 8 * * * can't be read: Expected step value to be greater than 0"
    );
    assert_eq!(
        parse_cron("0 9-5 * * *").unwrap_err(),
        "the cron expression 0 9-5 * * * can't be read: Invalid value range"
    );
}

/// The TypeScript host's next runs (effect's `Cron` under schedule.ts), recorded by `scripts/cron-fixture.mjs`: the
/// same for every zone, trigger and start, twelve runs in a row, across daylight saving's changes.
#[test]
fn next_runs_are_the_typescript_hosts() {
    #[derive(serde::Deserialize)]
    struct Case {
        zone: String,
        trigger: Trigger,
        start: String,
        runs: Vec<Option<i64>>,
    }
    let cases: Vec<Case> = serde_json::from_str(include_str!("../fixtures/next-runs.json"))
        .expect("the fixture reads");
    let mut wrong = vec![];
    for c in &cases {
        let zone = TimeZone::get(&c.zone).unwrap();
        let mut t = parse_time(&c.start);
        let mut got = vec![];
        for _ in 0..c.runs.len() {
            t = t.and_then(|t| next_after(&c.trigger, t, &zone));
            got.push(t);
        }
        if got != c.runs {
            wrong.push(format!(
                "{} {:?} from {}: {:?}, the TypeScript host's {:?}",
                c.zone,
                c.trigger,
                c.start,
                got.iter().map(|t| t.map(iso_of)).collect::<Vec<_>>(),
                c.runs.iter().map(|t| t.map(iso_of)).collect::<Vec<_>>()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong[..wrong.len().min(5)].join("\n")
    );
}
