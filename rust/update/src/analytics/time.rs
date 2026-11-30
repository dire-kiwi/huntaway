//! An RFC 3339 time as stored times are written (Analytics.ts' `parseTs`): its regular expression, then what V8's
//! `Date` makes of the time (a day past its month's end rolls over, hour 24 is the next midnight), then
//! `DateTime.formatIso` (UTC, milliseconds), so a range's ends compare with the stored times as strings.

/// `^(\d{4}-\d{2}-\d{2})[Tt ](\d{2}:\d{2}:\d{2})(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$`, then V8's checks; null when either
/// refuses it.
pub fn parse_ts(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let digits = |from: usize, n: usize| -> Option<i64> {
        let part = b.get(from..from + n)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(part.iter().fold(0, |v, d| v * 10 + i64::from(d - b'0')))
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    let (hour, minute, second) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
    let mut i = 19;
    // The fraction: its first three digits, as `slice(0, 4).padEnd(4, "0")` keeps them.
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
            millis = millis * 10
                + b.get(start + k)
                    .filter(|_| start + k < end)
                    .map_or(0, |d| i64::from(d - b'0'));
        }
        i = end;
    }
    let offset_minutes = match &b[i..] {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (h, m) = (digits(i + 1, 2)?, digits(i + 4, 2)?);
            if h > 23 || m > 59 {
                return None;
            }
            (h * 60 + m) * if *sign == b'-' { -1 } else { 1 }
        }
        _ => return None,
    };
    // V8's checks of an ISO date.
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || minute > 59 || second > 59 {
        return None;
    }
    if hour > 24 || (hour == 24 && (minute != 0 || second != 0 || millis != 0)) {
        return None;
    }
    let days = days_from_civil(year, month, 1) + day - 1;
    let ms = ((days * 24 + hour) * 60 + minute - offset_minutes) * 60_000 + second * 1000 + millis;
    Some(iso(ms))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `civil_from_days`, its inverse.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

/// `Date.prototype.toISOString`: four digits of year, or six and a sign outside 0 to 9999.
fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    format!(
        "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::parse_ts;

    /// What the TypeScript's `parseTs` gives for each (run under node, effect 4.1.4).
    #[test]
    fn as_the_typescript_parses() {
        let cases: &[(&str, Option<&str>)] = &[
            ("2026-02-30T00:00:00Z", Some("2026-03-02T00:00:00.000Z")),
            ("2026-02-29T00:00:00Z", Some("2026-03-01T00:00:00.000Z")),
            ("2026-13-01T00:00:00Z", None),
            ("2026-01-01T24:00:00Z", Some("2026-01-02T00:00:00.000Z")),
            ("2026-01-01T23:60:00Z", None),
            ("2026-01-01T23:59:60Z", None),
            (
                "2026-01-01 10:00:00.5+13:00",
                Some("2025-12-31T21:00:00.500Z"),
            ),
            (
                "2026-01-01T10:00:00.123456z",
                Some("2026-01-01T10:00:00.123Z"),
            ),
            ("0000-01-01T00:00:00Z", Some("0000-01-01T00:00:00.000Z")),
            ("2026-04-31T00:00:00Z", Some("2026-05-01T00:00:00.000Z")),
            (
                "2026-01-01T10:00:00-00:00",
                Some("2026-01-01T10:00:00.000Z"),
            ),
            ("2026-01-01T10:00:00+24:00", None),
            (
                "2026-01-01T10:00:00+23:59",
                Some("2025-12-31T10:01:00.000Z"),
            ),
            ("2026-00-10T00:00:00Z", None),
            ("2026-01-00T00:00:00Z", None),
            ("2026-01-32T00:00:00Z", None),
            ("2026-01-01T25:00:00Z", None),
            ("2026-01-01T24:00:01Z", None),
            ("2026-01-01T24:00:00.5Z", None),
            ("2026-01-01T00:00:00+25:00", None),
            ("2026-01-01T00:00:00+12:60", None),
            ("2026-11-29T13:09:54.194Z", Some("2026-11-29T13:09:54.194Z")),
            ("2026-11-29T13:09:54", None),
            ("2026-11-29T13:09:54.Z", None),
            ("2026-11-29", None),
            ("", None),
            ("x026-11-29T13:09:54Z", None),
        ];
        for (s, want) in cases {
            assert_eq!(parse_ts(s).as_deref(), *want, "{s}");
        }
    }
}
