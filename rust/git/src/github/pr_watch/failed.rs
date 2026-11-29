//! Failed checks (apps/server/src/github/prWatch/failed.ts): how they stand for the board ([`board_checks`]), the ends
//! of their logs ([`log_tail`]), and what Fix broken checks counts as told ([`told_failures`]). Plain functions.

use huntaway_protocol::contracts::{FailedCheck, PrChecks, PrChecksOutcome};

use super::pr::{Check, CheckState, Pr, Seen, compare, outcome};
use super::seen::{Pending, WatchRow};

/// The most failed checks a task keeps.
pub const FAILED_MAX: usize = 20;

/// The most failed jobs whose logs a message gives, and how much of the end of each.
pub const LOGS_MAX: usize = 5;
pub const LOG_LINES: usize = 80;
pub const LOG_LINE_CHARS: usize = 400;
pub const LOG_CHARS: usize = 6000;

fn outcome_of(checks: &[Check]) -> PrChecksOutcome {
    match outcome(checks) {
        "failed" => PrChecksOutcome::Failed,
        "passed" => PrChecksOutcome::Passed,
        "pending" => PrChecksOutcome::Pending,
        _ => PrChecksOutcome::None,
    }
}

/// How `checks` (of the pull request at `url`'s head commit `head`) stand, for the board, as of `now`.
pub fn board_checks(url: &str, head: &str, checks: &[Check], now: &str) -> PrChecks {
    let failed: Vec<&Check> = checks
        .iter()
        .filter(|c| c.state == CheckState::Failed)
        .collect();
    PrChecks {
        url: url.to_owned(),
        head: head.to_owned(),
        outcome: outcome_of(checks),
        failed: failed
            .iter()
            .take(FAILED_MAX)
            .map(|c| FailedCheck {
                name: c.name.clone(),
                conclusion: c.conclusion.clone(),
                url: c.url.clone(),
            })
            .collect(),
        more_failed: failed.len().saturating_sub(FAILED_MAX) as i64,
        pending: checks
            .iter()
            .filter(|c| c.state == CheckState::Pending)
            .count() as i64,
        passed: checks
            .iter()
            .filter(|c| c.state == CheckState::Passed)
            .count() as i64,
        since: now.to_owned(),
    }
}

/// Whether two reads found the checks the same (`since` aside).
pub fn same_checks(a: Option<&PrChecks>, b: Option<&PrChecks>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.url == b.url
                && a.head == b.head
                && a.outcome == b.outcome
                && a.failed == b.failed
                && a.more_failed == b.more_failed
                && a.pending == b.pending
                && a.passed == b.passed
        }
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// `s` without terminal colours and other escape sequences.
fn no_ansi(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\u{1b}' {
            out.push(c);
            i += 1;
            continue;
        }
        // CSI (`ESC [ … final byte`); other escapes are two characters.
        i += 1;
        if chars.get(i) == Some(&'[') {
            i += 1;
            while i < chars.len() {
                let f = chars[i];
                if ('@'..='~').contains(&f) {
                    break;
                }
                i += 1;
            }
        }
        i += 1;
    }
    out
}

/// The end of a job's log from `gh run view --log-failed` (`job<TAB>step<TAB>time line`), for the agent: its last
/// `LOG_LINES` lines (`LOG_CHARS` at most), each under a heading for its step, without times, colours or GitHub's
/// grouping markers.
pub fn log_tail(raw: &str) -> String {
    let mut lines: Vec<(String, String)> = Vec::new();
    let mut raw_lines: Vec<&str> = raw.split('\n').collect();
    if raw_lines.last() == Some(&"") {
        raw_lines.pop();
    }
    for line in raw_lines {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let parts: Vec<&str> = line.split('\t').collect();
        let step = if parts.len() >= 3 { parts[1] } else { "" };
        let mut text = if parts.len() >= 3 {
            parts[2..].join("\t")
        } else {
            line.to_owned()
        };
        // `2026-11-01T01:02:03.4567890Z ` before each line.
        if let Some(sp) = text.find(' ') {
            let time = &text[..sp];
            if time.len() >= 20
                && time.ends_with('Z')
                && time.as_bytes().get(4) == Some(&b'-')
                && time.contains('T')
            {
                text = text[sp + 1..].to_owned();
            }
        }
        let mut text =
            super::super::js::trim_end(&no_ansi(text.trim_start_matches('\u{feff}'))).to_owned();
        if text == "##[endgroup]" {
            continue;
        }
        if let Some(rest) = text.strip_prefix("##[group]") {
            text = rest.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        if chars.len() > LOG_LINE_CHARS {
            text = format!("{}…", chars[..LOG_LINE_CHARS].iter().collect::<String>());
        }
        lines.push((step.to_owned(), text));
    }
    while lines.last().is_some_and(|(_, t)| t.is_empty()) {
        lines.pop();
    }
    let mut start = lines.len().saturating_sub(LOG_LINES);
    let mut size: usize = lines[start..].iter().map(|(_, t)| t.len() + 1).sum();
    while size > LOG_CHARS && start + 1 < lines.len() {
        size -= lines[start].1.len() + 1;
        start += 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push_str(&format!("[{start} earlier lines left out]\n"));
    }
    let mut step: Option<&str> = None;
    for (s, text) in &lines[start..] {
        if step != Some(s.as_str()) && !s.is_empty() {
            out.push_str(&format!("--- {s} ---\n"));
        }
        step = Some(s);
        out.push_str(text);
        out.push('\n');
    }
    super::super::js::trim_end(&out).to_owned()
}

/// `pr`'s failed checks have been sent to the agent by hand: they're not news to it any more (`row`, None for a pull
/// request it has none of). News found before but not told yet keeps them told too, and an in-review wake that's still
/// fetching logs isn't sent with them again.
pub fn told_failures(row: Option<&WatchRow>, pr: &Pr) -> WatchRow {
    let failed = ["checks_failed"];
    let told = |seen: Option<&Seen>| -> Seen {
        let c = compare(seen, pr, &failed, false);
        match c.news {
            None => c.quiet,
            Some(f) => f.told,
        }
    };
    let base = row.cloned().unwrap_or_default();
    let pending = base.pending.as_ref().map(|p| Pending {
        call_id: p.call_id.clone(),
        told: told(Some(&p.told)),
        superseded: if p.call_id.starts_with("in_review:") {
            Some(true)
        } else {
            p.superseded
        },
    });
    WatchRow {
        seen: told(row.map(|r| &r.seen)),
        pending,
        ..base
    }
}
