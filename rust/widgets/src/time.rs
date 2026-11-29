//! time.tsx's formats: how long ago something was, and how long something took.

/// How long ago `then_ms` was at `now_ms` (both in ms since the epoch): "just now", "5m ago", "3h ago", "2d ago"
/// (`timeAgo`).
pub fn time_ago(then_ms: i64, now_ms: i64) -> String {
    let s = ((now_ms - then_ms) as f64 / 1000.).max(0.);
    if s < 60. {
        "just now".into()
    } else if s < 3600. {
        format!("{}m ago", (s / 60.).floor())
    } else if s < 86400. {
        format!("{}h ago", (s / 3600.).floor())
    } else {
        format!("{}d ago", (s / 86400.).floor())
    }
}

/// How long `ms` is: "45s", "3m 12s", "1h 04m", "2d 3h" (`duration`).
pub fn duration(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else if s < 86400 {
        format!("{}h {:02}m", s / 3600, (s / 60) % 60)
    } else {
        format!("{}d {}h", s / 86400, (s / 3600) % 24)
    }
}

/// The time now, in ms since the epoch.
pub fn now_ms() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago() {
        let now = 1_000_000_000_000;
        assert_eq!(time_ago(now, now), "just now");
        assert_eq!(time_ago(now + 5_000, now), "just now");
        assert_eq!(time_ago(now - 59_999, now), "just now");
        assert_eq!(time_ago(now - 60_000, now), "1m ago");
        assert_eq!(time_ago(now - 3_599_000, now), "59m ago");
        assert_eq!(time_ago(now - 3_600_000, now), "1h ago");
        assert_eq!(time_ago(now - 86_399_000, now), "23h ago");
        assert_eq!(time_ago(now - 2 * 86_400_000, now), "2d ago");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(-5), "0s");
        assert_eq!(duration(45_900), "45s");
        assert_eq!(duration(192_000), "3m 12s");
        assert_eq!(duration(3_840_000), "1h 04m");
        assert_eq!(duration(183_600_000), "2d 3h");
    }
}
