//! Cron expressions as Effect's `Cron` reads and matches them (effect 4.1.4 `Cron.parse`, `Cron.match`), with
//! schedule.ts's `parseCron` and `cronNext` on top: five fields (`minute hour day-of-month month day-of-week`) or an
//! `@daily`-style alias, names for months and weekdays, Sunday as 0 or 7, Vixie cron's rule for the two day fields, and
//! Effect's parse errors word for word. `next` is the first matching minute after a time in the zone, a wall time in a
//! daylight-saving gap running as the gap ends and one that happens twice running at the first, once (what
//! schedule.ts's `cronNext` makes of `Cron.next`), looking up to four years ahead.

use super::schedule::{self, DAY, HOUR, MINUTE, Zone};

/// A parsed expression: each field's values, sorted (empty for any), and whether a day must match both day fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    pub minutes: Vec<u32>,
    pub hours: Vec<u32>,
    pub days: Vec<u32>,
    pub months: Vec<u32>,
    /// 0 is Sunday.
    pub weekdays: Vec<u32>,
    pub and: bool,
}

fn sorted(values: &[u32]) -> Vec<u32> {
    let mut v = values.to_vec();
    v.sort_unstable();
    v.dedup();
    v
}

impl Cron {
    /// `Cron.make` (seconds `[0]`, `and` false): weekdays 7 is 0.
    pub fn make(
        minutes: &[u32],
        hours: &[u32],
        days: &[u32],
        months: &[u32],
        weekdays: &[u32],
    ) -> Cron {
        Cron {
            minutes: sorted(minutes),
            hours: sorted(hours),
            days: sorted(days),
            months: sorted(months),
            weekdays: sorted(
                &weekdays
                    .iter()
                    .map(|w| if *w == 7 { 0 } else { *w })
                    .collect::<Vec<_>>(),
            ),
            and: false,
        }
    }

    /// Whether a day (1-based day of the month, month, weekday with 0 Sunday) is one of its days.
    fn day_matches(&self, day: u32, month: u32, week_day: u32) -> bool {
        if !self.months.is_empty() && !self.months.contains(&month) {
            return false;
        }
        if self.days.is_empty() && self.weekdays.is_empty() {
            return true;
        }
        if self.and {
            return (self.days.is_empty() || self.days.contains(&day))
                && (self.weekdays.is_empty() || self.weekdays.contains(&week_day));
        }
        if self.weekdays.is_empty() {
            return self.days.contains(&day);
        }
        if self.days.is_empty() {
            return self.weekdays.contains(&week_day);
        }
        self.days.contains(&day) || self.weekdays.contains(&week_day)
    }

    /// `Cron.match`: whether `t` (at a whole minute) is one of its times in `zone`.
    pub fn matches(&self, zone: &Zone, t: i64) -> bool {
        let p = schedule::local_parts(zone, t);
        p.second == 0
            && t.rem_euclid(1000) == 0
            && (self.minutes.is_empty() || self.minutes.contains(&p.minute))
            && (self.hours.is_empty() || self.hours.contains(&p.hour))
            && self.day_matches(p.day, p.month, p.week_day)
    }
}

struct Segment {
    min: u32,
    max: u32,
    aliases: &'static [(&'static str, u32)],
    weekday: bool,
}

const MONTHS: &[(&str, u32)] = &[
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];
const WEEKDAYS: &[(&str, u32)] = &[
    ("sun", 0),
    ("mon", 1),
    ("tue", 2),
    ("wed", 3),
    ("thu", 4),
    ("fri", 5),
    ("sat", 6),
];

fn decimal(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse::<u64>().ok())
        .flatten()
}

/// A field's number: an alias, or decimal digits; None is JavaScript's NaN (and a number too big for an integer).
fn alias_or_value(field: &str, aliases: &[(&str, u32)]) -> Option<u64> {
    let lower = field.to_lowercase();
    aliases
        .iter()
        .find(|(a, _)| *a == lower)
        .map(|(_, v)| *v as u64)
        .or_else(|| decimal(field))
}

/// `splitStep`: the part before `/` and its step (Some(None) for a step that isn't digits).
fn split_step(input: &str) -> (&str, Option<Option<u64>>) {
    match input.find('/') {
        Some(i) => (&input[..i], Some(decimal(&input[i + 1..]))),
        None => (input, None),
    }
}

/// `parseSegment`: its values (empty for any) and whether it starts with `*`.
fn parse_segment(input: &str, o: &Segment) -> Result<(Vec<u32>, bool), String> {
    let mut values: Vec<u32> = Vec::new();
    let fields: Vec<&str> = input.split(',').collect();
    let first = split_step(fields[0]);
    let wildcard = first.0 == "*";
    let keep = !(wildcard && matches!(first.1, None | Some(Some(1))));
    let norm = |v: u32| if o.weekday && v == 7 { 0 } else { v };
    for (index, field) in fields.iter().enumerate() {
        let (raw, step) = if index == 0 { first } else { split_step(field) };
        let step = match step {
            None => None,
            Some(None) => return Err("Expected step value to be a positive integer".into()),
            Some(Some(0)) => return Err("Expected step value to be greater than 0".into()),
            Some(Some(s)) if s > o.max as u64 => {
                return Err(format!(
                    "Expected step value to be less than or equal to {}",
                    o.max
                ));
            }
            Some(Some(s)) => Some(s as u32),
        };
        let mut add = |from: u32, to: u32, by: u32| {
            if keep {
                let mut i = from;
                while i <= to {
                    values.push(norm(i));
                    i += by;
                }
            }
        };
        if raw == "*" {
            if index == 0 && matches!(step, None | Some(1)) {
                continue;
            }
            add(o.min, o.max, step.unwrap_or(1));
            continue;
        }
        let (left, right) = match raw.find('-') {
            Some(i) => (
                alias_or_value(&raw[..i], o.aliases),
                Some(alias_or_value(&raw[i + 1..], o.aliases)),
            ),
            None => (alias_or_value(raw, o.aliases), None),
        };
        let Some(left) = left else {
            return Err("Expected a positive integer".into());
        };
        let between = format!("Expected a value between {} and {}", o.min, o.max);
        if left < o.min as u64 || left > o.max as u64 {
            return Err(between);
        }
        let left = left as u32;
        match right {
            None => add(
                left,
                if step.is_none() { left } else { o.max },
                step.unwrap_or(1),
            ),
            Some(None) => return Err("Expected a positive integer".into()),
            Some(Some(right)) => {
                if right < o.min as u64 || right > o.max as u64 {
                    return Err(between);
                }
                let right = right as u32;
                if left > right {
                    return Err("Invalid value range".into());
                }
                add(left, right, step.unwrap_or(1));
            }
        }
    }
    Ok((sorted(&values), wildcard))
}

const ALIASES: &[(&str, &str)] = &[
    ("@hourly", "0 * * * *"),
    ("@daily", "0 0 * * *"),
    ("@midnight", "0 0 * * *"),
    ("@weekly", "0 0 * * 0"),
    ("@monthly", "0 0 1 * *"),
    ("@yearly", "0 0 1 1 *"),
    ("@annually", "0 0 1 1 *"),
];

fn js_split_ws(s: &str) -> Vec<&str> {
    s.split(char::is_whitespace)
        .filter(|x| !x.is_empty())
        .collect()
}

/// schedule.ts's `parseCron`: five fields or an alias, in any case. Why it can't be read, as a sentence.
pub fn parse_cron(expr: &str) -> Result<Cron, String> {
    let trimmed = huntaway_prompts::js::trim(expr);
    let e = trimmed.to_lowercase();
    let text = ALIASES
        .iter()
        .find(|(a, _)| *a == e)
        .map(|(_, v)| (*v).to_owned())
        .unwrap_or(e);
    let fields = js_split_ws(&text);
    if fields.len() != 5 {
        return Err("a cron expression has five fields: minute hour day-of-month month day-of-week (e.g. 0 8 * * mon-fri)".into());
    }
    let read = |i: usize, o: Segment| {
        parse_segment(fields[i], &o)
            .map_err(|m| format!("the cron expression {trimmed} can't be read: {m}"))
    };
    let seg = |min, max| Segment {
        min,
        max,
        aliases: &[],
        weekday: false,
    };
    let (minutes, _) = read(0, seg(0, 59))?;
    let (hours, _) = read(1, seg(0, 23))?;
    let (days, days_wild) = read(2, seg(1, 31))?;
    let (months, _) = read(
        3,
        Segment {
            min: 1,
            max: 12,
            aliases: MONTHS,
            weekday: false,
        },
    )?;
    let (weekdays, weekdays_wild) = read(
        4,
        Segment {
            min: 0,
            max: 7,
            aliases: WEEKDAYS,
            weekday: true,
        },
    )?;
    let and = (days_wild || weekdays_wild) && !days.is_empty() && !weekdays.is_empty();
    Ok(Cron {
        minutes,
        hours,
        days,
        months,
        weekdays,
        and,
    })
}

/// When wall time `local` runs: itself; or in a daylight-saving gap, as `Cron.next` moves it (on by the gap's length)
/// if that's one of its times too, else the gap's end (schedule.ts's `cronNext`).
fn resolve(cron: &Cron, zone: &Zone, local: i64) -> Option<i64> {
    if let Some(t) = schedule::from_local(zone, local) {
        return Some(t);
    }
    let gap = schedule::offset_at(zone, local + DAY) - schedule::offset_at(zone, local - DAY);
    if let Some(moved) = schedule::from_local(zone, local + gap)
        && cron.matches(zone, moved)
    {
        return Some(moved);
    }
    schedule::resolve_local(zone, local)
}

/// How many days ahead `next` looks: four years and a day or two.
const LOOK_DAYS: i64 = 4 * 366 + 2;

/// The first time after `after` that `cron` matches in `zone`, or None if it doesn't in four years. A wall time in a
/// gap runs as the gap ends; one that happens twice, at the first.
pub fn next(cron: &Cron, zone: &Zone, after: i64) -> Option<i64> {
    let local_after = schedule::to_local(zone, after);
    let first_day = local_after.div_euclid(DAY) - 1;
    let all_hours: Vec<u32> = (0..24).collect();
    let all_minutes: Vec<u32> = (0..60).collect();
    let hours = if cron.hours.is_empty() {
        &all_hours
    } else {
        &cron.hours
    };
    let minutes = if cron.minutes.is_empty() {
        &all_minutes
    } else {
        &cron.minutes
    };
    for d in first_day..first_day + LOOK_DAYS {
        let (_, month, day) = schedule::civil_from_days(d);
        let week_day = (d + 4).rem_euclid(7) as u32;
        if !cron.day_matches(day, month, week_day) {
            continue;
        }
        for h in hours {
            // Whole hours long before `after` can't be it, whatever the zone's offsets do.
            let hour_start = d * DAY + *h as i64 * HOUR;
            if hour_start + HOUR < local_after - 3 * HOUR {
                continue;
            }
            for m in minutes {
                let local = hour_start + *m as i64 * MINUTE;
                if local < local_after - 3 * HOUR {
                    continue;
                }
                let Some(t) = resolve(cron, zone, local) else {
                    continue;
                };
                if t > after {
                    return Some(t);
                }
            }
        }
    }
    None
}
