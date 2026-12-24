//! What an automation may be: its trigger, its action and its guards, tidied, or why it can't be.

use jiff::tz::TimeZone;
use serde_json::Value;

use super::delivery::{MAX_TEXT_CHARS, valid_path, wanted};
use super::schedule::{Cron, daily_time, daily_times, parse_at};
use crate::contract::types::*;
use crate::error::{Error, Res, invalid};
use crate::platform::text::some;
use crate::platform::time;

pub const MAX_BODY: usize = 1 << 20;
const MAX_COALESCE_SECONDS: i64 = 3600;

/// Whose it is: a project's automation, or a profile's routine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Owner<'a> {
    Project(&'a str),
    Profile(&'a str),
}

fn list(all: impl Iterator<Item = &'static str>) -> String {
    format!("[{}]", all.map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(", "))
}
fn hm(m: i64) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}
fn chars(s: &str) -> usize {
    s.chars().count()
}
fn own(v: Option<&String>) -> Option<String> {
    v.and_then(|v| some(v))
}

/// Each once, in the week's order; none for every day.
fn weekdays(field: &str, given: Option<&Vec<String>>) -> Res<Vec<Weekday>> {
    let read = |d: &String| Weekday::read(&d.trim().to_lowercase());
    let days = given.into_iter().flatten().map(read).collect::<Option<Vec<_>>>();
    let days = days.ok_or_else(|| invalid(field, format!("weekdays must be from {}", list(Weekday::ALL.iter().map(|d| d.as_str())))))?;
    let kept: Vec<Weekday> = Weekday::ALL.iter().copied().filter(|d| days.contains(d)).collect();
    Ok(if kept.len() == 7 { vec![] } else { kept })
}

pub fn trigger(t: &TriggerInput, now: i64, zone: &TimeZone) -> Res<Trigger> {
    let bad = |why: String| Err(invalid("trigger", why));
    Ok(match t {
        TriggerInput::Interval { every_minutes } => {
            if !(5..=60 * 24 * 31).contains(every_minutes) {
                return bad("every_minutes must be from 5 to 44640 (31 days)".into());
            }
            Trigger::Interval { every_minutes: *every_minutes }
        }
        TriggerInput::Daily { time, weekdays: days } => {
            let Some(times) = daily_times(time) else { return bad("time must be a time of day like 09:30, or several like 11:00, 16:30".into()) };
            if times.len() > 24 {
                return bad("a routine can run at most 24 times a day".into());
            }
            let time = times.into_iter().map(hm).collect::<Vec<_>>().join(", ");
            Trigger::Daily { time, weekdays: weekdays("trigger", days.as_ref())? }
        }
        TriggerInput::Cron { expr } => {
            let expr = expr.split_whitespace().collect::<Vec<_>>().join(" ");
            if Cron::read(&expr).map_err(|why| invalid("trigger", why))?.next(zone, now).is_none() {
                return bad(format!("the cron expression {expr} never matches"));
            }
            Trigger::Cron { expr }
        }
        TriggerInput::At { at } => {
            let Some(when) = parse_at(at, zone) else {
                return bad("at must be a time like 2026-11-05 09:30 (in the host's time zone) or 2026-11-04T20:30:00Z".into());
            };
            Trigger::At { at: time::iso(when) }
        }
        TriggerInput::Webhook { filters, coalesce_seconds, coalesce_key } => {
            let filters = filters.as_deref().unwrap_or_default();
            if filters.len() > 16 {
                return bad("a webhook can have at most 16 filters".into());
            }
            let mut kept = vec![];
            for f in filters {
                let (path, value) = (f.path.trim(), f.value.clone().unwrap_or(Value::Null));
                if !valid_path(path) {
                    return bad(format!("filter path \"{}\" must name a value, like event, action, labels or body.issue.title", f.path));
                }
                if !matches!(f.op, FilterOp::Exists | FilterOp::NotExists) && wanted(f.op, &value).is_empty() {
                    return bad(format!("the filter on {path} needs a value"));
                }
                kept.push(Filter { path: path.into(), op: f.op, value });
            }
            let (seconds, key) = (coalesce_seconds.unwrap_or(0), coalesce_key.as_deref().unwrap_or_default());
            if !(0..=MAX_COALESCE_SECONDS).contains(&seconds) {
                return bad(format!("coalesce_seconds must be at most {MAX_COALESCE_SECONDS}"));
            }
            if key.len() > 500 {
                return bad("coalesce_key is too long".into());
            }
            Trigger::Webhook { filters: kept, coalesce_seconds: seconds, coalesce_key: key.trim().into() }
        }
    })
}

pub fn active_hours(v: Option<&ActiveHoursInput>) -> Res<Option<ActiveHours>> {
    let Some(v) = v else { return Ok(None) };
    let bad = |why: &str| Err(invalid("active_hours", why));
    let (Some(start), Some(end)) = (daily_time(&v.start), daily_time(&v.end)) else {
        return bad("active_hours' start and end must be times of day like 08:00");
    };
    if start == end {
        return bad("active_hours' start and end can't be the same (leave active_hours out for any time)");
    }
    Ok(Some(ActiveHours { start: hm(start), end: hm(end), weekdays: weekdays("active_hours", v.weekdays.as_ref())? }))
}
pub fn precheck(v: Option<&String>) -> Res<Option<String>> {
    match own(v) {
        Some(_) if v.is_some_and(|v| chars(v) > 4000) => Err(invalid("precheck", "precheck must be a command of up to 4000 characters")),
        kept => Ok(kept),
    }
}
pub fn budget(v: Option<f64>) -> Res<Option<f64>> {
    match v {
        None => Ok(None),
        Some(0.0) => Ok(None),
        Some(v) if v > 0.0 && v <= 10_000.0 => Ok(Some(v)),
        Some(_) => Err(invalid("budget_usd", "budget_usd must be a number of dollars from 0 (no limit) to 10000")),
    }
}
pub fn name(v: &str) -> Res<String> {
    let v = v.trim();
    if (1..=100).contains(&chars(v)) { Ok(v.into()) } else { Err(invalid("name", "name must be 1 to 100 characters")) }
}
pub fn secret(v: Option<&String>) -> Res<Option<String>> {
    match v.filter(|v| !v.is_empty()) {
        Some(v) if v.trim() != v => Err(invalid("secret", "secret can't start or end with spaces or line breaks")),
        Some(v) if v.len() > 200 => Err(invalid("secret", "secret must be a string of up to 200 characters")),
        kept => Ok(kept.cloned()),
    }
}

fn bad_action(why: impl Into<String>) -> Error {
    invalid("action", why)
}
fn message(text: &str) -> Res<String> {
    if text.trim().is_empty() {
        return Err(bad_action("the message can't be blank"));
    }
    if chars(text) > MAX_TEXT_CHARS { Err(bad_action("the message is too long")) } else { Ok(text.into()) }
}
pub fn action(of: Owner<'_>, a: &ActionInput) -> Res<Action> {
    let routine = matches!(of, Owner::Profile(_));
    match a {
        ActionInput::MessageAssistant { message: text, mode } if routine => {
            Ok(Action::MessageAssistant { message: message(text)?, mode: mode.unwrap_or_default() })
        }
        _ if routine => Err(bad_action("a routine (a profile's automation) can only message the assistant (message_assistant)")),
        ActionInput::MessageAssistant { .. } => Err(bad_action("message_assistant is for a profile's routines, not a project's automations")),
        ActionInput::SendToTask { task_id, message: text } => Ok(Action::SendToTask { task_id: task_id.trim().into(), message: message(text)? }),
        ActionInput::CreateTask { title, description, task_type, labels, claude_config_id, model, effort, status, start } => {
            let description = description.clone().unwrap_or_default();
            if title.trim().is_empty() {
                return Err(bad_action("the task's title can't be blank"));
            }
            if chars(title) > 500 || chars(&description) > MAX_TEXT_CHARS {
                return Err(bad_action("the task's title or description is too long"));
            }
            // A kind of document was a task's type once.
            let mut kind = own(task_type.as_ref());
            let mut given: Vec<String> = labels.iter().flatten().map(|l| l.trim().to_owned()).collect();
            given.extend(kind.take_if(|k| DocumentLabel::read(k).is_some()));
            if let Some(unknown) = given.iter().find(|l| DocumentLabel::read(l).is_none()) {
                let known = list(DocumentLabel::ALL.iter().map(|l| l.as_str()));
                return Err(bad_action(format!("unknown label \"{unknown}\": labels are some of {known}")));
            }
            let labels: Vec<DocumentLabel> = DocumentLabel::ALL.iter().copied().filter(|l| given.iter().any(|g| g == l.as_str())).collect();
            if kind.as_ref().is_some_and(|k| k != "scratch") {
                return Err(bad_action("task_type must be one of [\"scratch\"]"));
            }
            let effort = own(effort.as_ref());
            if effort.as_ref().is_some_and(|e| Effort::read(e).is_none()) {
                return Err(bad_action(format!("effort must be one of {}", list(Effort::ALL.iter().map(|e| e.as_str())))));
            }
            let status = status.as_deref().map_or(Some(ActionStatus::Todo), ActionStatus::read);
            let status = status.ok_or_else(|| bad_action("status must be todo or backlog (a task that's started moves to in_progress)"))?;
            Ok(Action::CreateTask {
                title: title.trim().into(),
                description,
                task_type: kind,
                labels: Some(labels).filter(|l| !l.is_empty()),
                claude_config_id: own(claude_config_id.as_ref()),
                model: own(model.as_ref()),
                effort,
                status,
                start: *start == Some(true),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_are_checked_and_tidied() {
        let zone = TimeZone::get("Pacific/Auckland").unwrap();
        let check = |t: Value| trigger(&serde_json::from_value(t).unwrap(), 1_790_000_000_000, &zone);
        let ok = |t: Value| serde_json::to_value(check(t).unwrap()).unwrap();
        use serde_json::json;
        let daily = |time: &str, days: &[&str]| json!({"kind": "daily", "time": time, "weekdays": days});
        assert_eq!(ok(daily(" 9:05", &["fri", "mon", "Fri"])), daily("09:05", &["mon", "fri"]));
        assert_eq!(ok(daily("09:05", &["mon", "tue", "wed", "thu", "fri", "sat", "sun"])), daily("09:05", &[]));
        assert_eq!(ok(daily("16:30, 9:00,16:30", &[])), daily("09:00, 16:30", &[]));
        assert_eq!(ok(json!({"kind": "cron", "expr": "  0  8 * *   mon-fri "}))["expr"], "0 8 * * mon-fri");
        let hook = |path: &str, op: &str, value: Value| json!({"kind": "webhook", "filters": [{"path": path, "op": op, "value": value}]});
        ok(hook("labels", "exists", Value::Null));
        let many = (0..25).map(|i| format!("{}:{}", i % 24, if i < 24 { "00" } else { "30" })).collect::<Vec<_>>().join(", ");
        for (t, why) in [
            (daily("25:00", &[]), "time of day"),
            (daily("11:00, 25:00", &[]), "time of day"),
            (daily("11:00,", &[]), "time of day"),
            (daily(&many, &[]), "at most 24 times a day"),
            (daily("09:00", &["someday"]), "weekdays must be from"),
            (json!({"kind": "interval", "every_minutes": 1}), "every_minutes"),
            (hook("body.x y", "equals", json!("a")), "must name a value"),
            (hook("event", "in", json!(" ")), "needs a value"),
            (json!({"kind": "cron", "expr": "0 0 30 2 *"}), "never matches"),
            (json!({"kind": "cron", "expr": "* * * *"}), "five fields"),
            (json!({"kind": "at", "at": "tomorrow"}), "at must be"),
        ] {
            assert!(check(t.clone()).unwrap_err().text().contains(why), "{t}");
        }
    }

    #[test]
    fn a_kind_of_document_is_a_label() {
        let read = |a: Value| action(Owner::Project("p"), &serde_json::from_value(a).unwrap());
        use serde_json::json;
        let made = read(json!({"kind": "create_task", "title": " x ", "task_type": "plan", "labels": ["diagram"], "effort": " "})).unwrap();
        let want = json!({"kind": "create_task", "title": "x", "description": "", "task_type": null, "labels": ["plan", "diagram"], "claude_config_id": null,
            "model": null, "effort": null, "status": "todo", "start": false});
        assert_eq!(serde_json::to_value(made).unwrap(), want);
        assert!(read(json!({"kind": "create_task", "title": "x", "labels": ["poem"]})).unwrap_err().text().contains("unknown label \"poem\""));
    }
}
