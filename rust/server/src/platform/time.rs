//! Time as the board writes it: UTC, in milliseconds, as JavaScript's `toISOString` has it.

use jiff::Timestamp;

pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

pub fn now() -> String {
    iso(now_ms())
}

pub fn iso(ms: i64) -> String {
    let t = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    t.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string()
}

/// A time some program wrote, in milliseconds.
pub fn parse(text: &str) -> Option<i64> {
    text.trim().parse::<Timestamp>().ok().map(|t| t.as_millisecond())
}

/// As the board writes it, whatever zone or precision it came with.
pub fn normal(text: &str) -> Option<String> {
    parse(text).map(iso)
}

/// Whether a time some program wrote is still to come.
pub fn is_ahead(at: Option<&str>, now: &str) -> bool {
    at.and_then(parse).zip(parse(now)).is_some_and(|(at, now)| at > now)
}
