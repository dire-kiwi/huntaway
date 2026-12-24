//! The morning brief in words: the routine that writes it, its items, and how the user rated them, as lines in memory.

use serde_json::Value;

use crate::contract::types::*;
use crate::platform::json;
use crate::platform::text::head;

pub const LABEL: &str = "brief";
pub const ITEMS_LABEL: &str = "brief_items";
const MAX_ITEMS: usize = 60;
const MAX_TITLE: usize = 200;
const HEADING: &str = "## Morning brief preferences";
const MAX_LINES: usize = 30;
const MAX_TOPIC: usize = 120;
const DEFAULT_TIME: &str = "07:30";
pub const WORKDAYS: [Weekday; 5] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri];

pub(super) fn daily(name: &str, time: String, weekdays: Option<&[Weekday]>, message: String, precheck: Option<String>) -> NewAutomation {
    let days = weekdays.filter(|w| !w.is_empty()).unwrap_or(&WORKDAYS);
    NewAutomation {
        name: name.into(),
        trigger: TriggerInput::Daily { time, weekdays: Some(days.iter().map(|d| d.as_str().into()).collect()) },
        action: ActionInput::MessageAssistant { message, mode: Some(AssistantMode::Fresh) },
        precheck,
        ..NewAutomation::default()
    }
}
/// The routine that writes the brief.
pub fn routine(time: Option<&str>, weekdays: Option<&[Weekday]>) -> NewAutomation {
    let time = time.map(str::trim).filter(|t| !t.is_empty()).unwrap_or(DEFAULT_TIME);
    daily("Morning brief", time.into(), weekdays, include_str!("texts/brief.md").into(), None)
}

fn cut(s: &str, max: usize) -> String {
    let kept = head(s, max);
    if kept.len() == s.len() { s.into() } else { format!("{}…", kept.trim_end()) }
}
fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}
/// An item's topic as a line in memory has it, without what could be read as anything but words.
pub fn clean_topic(s: &str) -> String {
    let plain: String = s.chars().filter(|c| !"<>`*_[]#|\\".contains(*c)).collect();
    cut(one_line(&plain).trim_matches(['"', '\'', '“', '”', '‘', '’']).trim(), MAX_TOPIC)
}

/// The items that a brief lists for the user to rate.
pub fn items(text: &str) -> Vec<BriefItem> {
    let all: Value = json::from_str(text).unwrap_or_default();
    let mut out: Vec<BriefItem> = vec![];
    for i in all.as_array().or_else(|| all["items"].as_array()).into_iter().flatten() {
        let of = |key: &str| i[key].as_str().unwrap_or_default();
        let kind = kind_of(Some(of("kind")));
        let (topic, title) = (clean_topic(of("topic")), clean_topic(of("title")));
        let topic = if topic.is_empty() { title.clone() } else { topic };
        let title = if title.is_empty() { topic.clone() } else { cut(&one_line(of("title")), MAX_TITLE) };
        if !topic.is_empty() && !out.iter().any(|o| o.kind == kind && o.topic.eq_ignore_ascii_case(&topic) && o.title == title) {
            out.push(BriefItem { kind, topic, title });
        }
    }
    out.truncate(MAX_ITEMS);
    out
}
pub fn kind_of(given: Option<&str>) -> BriefKind {
    given.and_then(|k| BriefKind::read(&k.trim().to_lowercase())).unwrap_or(BriefKind::Other)
}

pub fn line(rating: BriefRating, kind: BriefKind, topic: &str, date: &str) -> String {
    let how = if rating == BriefRating::Up { "More" } else { "Less" };
    format!("- {how} like this — {kind}: {topic} (rated {date})")
}
/// What a line rates, in lower case.
fn rated(line: &str) -> Option<String> {
    let (_, about) = line.strip_prefix("- ")?.split_once(" — ")?;
    Some(about.rsplit_once(" (rated ").map_or(about, |(a, _)| a).trim().to_lowercase())
}

const COMMENT: &str = "<!-- Your ratings of the morning brief's items, from its Brief tab. The brief reads them to show more of what you liked and less of \
what you didn't. Edit or delete them freely. -->";

fn without_blank_end<'a, 'b>(lines: &'a [&'b str]) -> &'a [&'b str] {
    &lines[..lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1)]
}
/// The memory with a rating in its section, in place of an earlier one of the same.
pub fn apply(memory: &str, rating: BriefRating, kind: BriefKind, topic: &str, date: &str) -> String {
    let lines: Vec<&str> = memory.lines().collect();
    let start = lines.iter().position(|l| l.trim_end() == HEADING);
    let (before, section, after) = match start {
        None => (&lines[..], &[][..], &[][..]),
        Some(i) => {
            let rest = &lines[i + 1..];
            let end = rest.iter().position(|l| l.starts_with("# ") || l.starts_with("## ")).unwrap_or(rest.len());
            (&lines[..i], &rest[..end], &rest[end..])
        }
    };
    let key = format!("{kind}: {topic}").to_lowercase();
    let kept = section.iter().filter(|l| rated(l).as_ref() != Some(&key));
    let (mut ratings, others): (Vec<&str>, Vec<&str>) = kept.partition(|l| rated(l).is_some());
    let new = line(rating, kind, topic, date);
    if rating != BriefRating::Clear {
        ratings.push(&new);
    }
    let others = without_blank_end(&others);

    let mut out = without_blank_end(before).to_vec();
    if !out.is_empty() {
        out.push("");
    }
    out.push(HEADING);
    out.extend(if others.is_empty() { &["", COMMENT][..] } else { others });
    for part in [&ratings[ratings.len().saturating_sub(MAX_LINES)..], after] {
        if !part.is_empty() {
            out.push("");
            out.extend(part);
        }
    }
    out.join("\n") + "\n"
}
