//! Failed checks: how they stand for the board, and the ends of their logs.

use super::pr::{Check, CheckState, outcome};
use crate::contract::types::{PrChecks, PrChecksFailedItem};
use crate::platform::text::head;

/// The most failed checks a task keeps.
const FAILED_MAX: usize = 20;
/// How much of a log's end is given: lines, letters of each, and bytes of them all.
const LINES: usize = 80;
const LINE_CHARS: usize = 400;
const BYTES: usize = 6000;

fn count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub fn board_checks(url: &str, head: &str, checks: &[Check], now: &str) -> PrChecks {
    let of = |state| checks.iter().filter(move |c| c.is(state));
    let item = |c: &Check| PrChecksFailedItem { name: c.name.clone(), conclusion: c.conclusion.clone(), url: c.url.clone() };
    PrChecks {
        url: url.to_owned(),
        head: head.to_owned(),
        outcome: outcome(checks),
        failed: of(CheckState::Failed).take(FAILED_MAX).map(item).collect(),
        more_failed: count(of(CheckState::Failed).count().saturating_sub(FAILED_MAX)),
        pending: count(of(CheckState::Pending).count()),
        passed: count(of(CheckState::Passed).count()),
        since: now.to_owned(),
    }
}
/// Whether two reads found the same, whenever that was.
pub fn same_checks(a: &PrChecks, b: &PrChecks) -> bool {
    *a == PrChecks { since: a.since.clone(), ..b.clone() }
}

/// A line without terminal colours and other escape sequences.
fn plain(line: &str) -> String {
    let (mut out, mut chars) = (String::new(), line.chars());
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(|f| ('@'..='~').contains(f));
        }
    }
    out
}

/// The end of a job's log as `gh run view --log-failed` prints it (`job`, `step` and `time line`, with tabs between):
/// its last lines, each step's under a heading, without times, colours or GitHub's grouping marks.
pub fn log_tail(raw: &str) -> String {
    let line = |l: &str| {
        let mut parts = l.splitn(3, '\t');
        let (step, said) = match (parts.next(), parts.next(), parts.next()) {
            (Some(_), Some(step), Some(said)) => (step, said),
            _ => ("", l),
        };
        let said = said.trim_start_matches('\u{feff}');
        let is_time = |t: &str| t.len() >= 20 && t.ends_with('Z') && t.as_bytes()[4] == b'-' && t.contains('T');
        let said = said.split_once(' ').filter(|(time, _)| is_time(time)).map_or(said, |(_, rest)| rest);
        let said = plain(said);
        let said = said.trim_end();
        let said = said.strip_prefix("##[group]").unwrap_or(said);
        (step.to_owned(), if said.chars().count() > LINE_CHARS { format!("{}…", head(said, LINE_CHARS)) } else { said.to_owned() })
    };
    let mut lines: Vec<(String, String)> = raw.lines().map(line).filter(|(_, said)| said != "##[endgroup]").collect();
    while lines.last().is_some_and(|(_, said)| said.is_empty()) {
        lines.pop();
    }
    let mut start = lines.len().saturating_sub(LINES);
    let mut size: usize = lines[start..].iter().map(|(_, said)| said.len() + 1).sum();
    while size > BYTES && start + 1 < lines.len() {
        size -= lines[start].1.len() + 1;
        start += 1;
    }
    let mut out = if start > 0 { vec![format!("[{start} earlier lines left out]")] } else { vec![] };
    let mut at = None;
    for (step, said) in &lines[start..] {
        if at != Some(step) && !step.is_empty() {
            out.push(format!("--- {step} ---"));
        }
        at = Some(step);
        out.push(said.clone());
    }
    out.join("\n").trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logs_end_is_given_by_step() {
        let raw = "job\tBuild\t\u{feff}2026-11-01T01:02:03.4567890Z ##[group]Run make\njob\tBuild\t2026-11-01T01:02:04.4567890Z ##[endgroup]\njob\tTest\t2026-11-01T01:02:05.4567890Z \u{1b}[31mred\u{1b}[0m\r\njob\tTest\t2026-11-01T01:02:05.4567890Z \n";
        assert_eq!(log_tail(raw), "--- Build ---\nRun make\n--- Test ---\nred");
        let many: String = (0..200).map(|n| format!("j\ts\tline {n}\n")).collect();
        let tail = log_tail(&many);
        assert!(tail.starts_with("[120 earlier lines left out]\n--- s ---\nline 120\n") && tail.ends_with("line 199"));
        let long: String = (0..30).map(|_| format!("j\ts\t{}\n", "x".repeat(500))).collect();
        let tail = log_tail(&long);
        assert!(tail.len() < 6200 && tail.contains("x…\n"), "{}", tail.len());
        assert_eq!(log_tail(""), "");
    }
}
