//! An automation as its editor's form holds it, and what saving it sends (settings/automations/draft.ts).

use chrono::{Local, NaiveDate, TimeZone};
use huntaway_protocol::contracts::{Action, Automation, FilterOp, Trigger, Weekday};
use serde_json::{Map, Value, json};

use super::text::{SIMPLE_FILTERS, value_text};

/// The document labels a task can be made with (`DocumentLabel.literals`).
pub const LABELS: [&str; 3] = ["plan", "artifact", "diagram"];

/// An interval's unit and its minutes (`UNIT_MINUTES`).
pub const UNITS: [(&str, i64); 3] = [("minutes", 1), ("hours", 60), ("days", 1440)];

fn unit_minutes(unit: &str) -> i64 {
    UNITS.iter().find(|u| u.0 == unit).map_or(1, |u| u.1)
}

/// A filter as the form edits it.
#[derive(Clone, Debug, PartialEq)]
pub struct DraftFilter {
    /// The form's own key for it (its inputs are kept under it).
    pub key: usize,
    pub path: String,
    pub op: FilterOp,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub name: String,
    pub enabled: bool,
    /// The trigger's kind: daily, interval, cron, at or webhook.
    pub when: &'static str,
    pub cron: String,
    /// A `datetime-local` value, in this page's time zone.
    pub at: String,
    pub every: f64,
    pub unit: &'static str,
    pub time: String,
    pub weekdays: Vec<Weekday>,
    /// Comma-separated lists for the simple filters: event, action, labels.
    pub simple: [String; 3],
    /// Any other filters.
    pub filters: Vec<DraftFilter>,
    pub coalesce: i64,
    pub coalesce_key: String,
    /// A new signing secret ("" leaves it as it is).
    pub secret: String,
    pub remove_secret: bool,
    /// The action's kind: create_task, send_to_task or message_assistant.
    pub does: &'static str,
    pub title: String,
    pub description: String,
    pub scratch: bool,
    pub labels: Vec<&'static str>,
    pub config: String,
    pub model: String,
    pub effort: String,
    pub status: &'static str,
    pub start: bool,
    pub task_id: String,
    pub message: String,
    pub mode: &'static str,
    pub active: bool,
    pub active_start: String,
    pub active_end: String,
    pub active_days: Vec<Weekday>,
    pub precheck: String,
    /// Dollars a day, or "" for no limit.
    pub budget: String,
}

fn pad(n: u32) -> String {
    format!("{n:02}")
}

/// A `datetime-local` value for a time (ms), in this page's time zone.
pub fn local_input_ms(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(String::new, |t| t.format("%Y-%m-%dT%H:%M").to_string())
}

/// A `datetime-local` value for an ISO time, in this page's time zone (`localInput`).
pub fn local_input(iso: &str) -> String {
    super::text::millis_of(iso).map_or_else(String::new, local_input_ms)
}

/// The time a `datetime-local` value names, in this page's time zone, in ms; None when it names none (`inputMillis`).
pub fn input_millis(value: &str) -> Option<i64> {
    let (date, time) = value.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day) = (
        d.next()?.parse::<i32>().ok()?,
        d.next()?.parse::<u32>().ok()?,
        d.next()?.parse::<u32>().ok()?,
    );
    let mut t = time.split(':');
    let (h, min) = (
        t.next()?.parse::<u32>().ok()?,
        t.next()?.parse::<u32>().ok()?,
    );
    let s = t
        .next()
        .and_then(|s| s.get(..2))
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let naive = NaiveDate::from_ymd_opt(y, m, day)?.and_hms_opt(h, min, s)?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.timestamp_millis())
}

/// An ISO time (UTC, with milliseconds) of ms since the epoch (`isoOf`).
pub fn iso_of(ms: i64) -> String {
    chrono::Utc
        .timestamp_millis_opt(ms)
        .single()
        .map_or_else(String::new, |t| {
            t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
        })
}

/// A comma-separated list's items, trimmed, the blank ones left out (`splitList`).
pub fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

fn label_of(s: &str) -> Option<&'static str> {
    LABELS.iter().copied().find(|l| *l == s)
}

/// The form for an automation, or a new one's (`draftOf`); `now` in ms, for a new one's time to run once.
pub fn draft_of(a: Option<&Automation>, now: i64) -> Draft {
    let mut d = Draft {
        name: String::new(),
        enabled: true,
        when: "daily",
        cron: "0 8 * * mon-fri".into(),
        at: local_input_ms(now + 3_600_000),
        every: 1.,
        unit: "days",
        time: "09:00".into(),
        weekdays: vec![
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ],
        simple: Default::default(),
        filters: vec![],
        coalesce: 0,
        coalesce_key: String::new(),
        secret: String::new(),
        remove_secret: false,
        does: "create_task",
        title: String::new(),
        description: String::new(),
        scratch: false,
        labels: vec![],
        config: String::new(),
        model: String::new(),
        effort: String::new(),
        status: "todo",
        start: false,
        task_id: String::new(),
        message: String::new(),
        mode: "fresh",
        active: false,
        active_start: "08:00".into(),
        active_end: "22:00".into(),
        active_days: vec![],
        precheck: String::new(),
        budget: String::new(),
    };
    let Some(a) = a else { return d };
    d.name = a.name.clone();
    d.enabled = a.enabled;
    match &a.trigger {
        Trigger::Interval { every_minutes } => {
            d.when = "interval";
            d.unit = if every_minutes % 1440 == 0 {
                "days"
            } else if every_minutes % 60 == 0 {
                "hours"
            } else {
                "minutes"
            };
            d.every = (every_minutes / unit_minutes(d.unit)) as f64;
        }
        Trigger::Daily { time, weekdays } => {
            d.when = "daily";
            d.time = time.clone();
            d.weekdays = if weekdays.is_empty() {
                Weekday::ALL.to_vec()
            } else {
                weekdays.clone()
            };
        }
        Trigger::Cron { expr } => {
            d.when = "cron";
            d.cron = expr.clone();
        }
        Trigger::At { at } => {
            d.when = "at";
            d.at = local_input(at);
        }
        Trigger::Webhook {
            filters,
            coalesce_seconds,
            coalesce_key,
        } => {
            d.when = "webhook";
            for f in filters {
                let simple = SIMPLE_FILTERS.iter().position(|p| *p == f.path);
                match simple {
                    Some(i) if f.op == FilterOp::In && d.simple[i].is_empty() => {
                        d.simple[i] = value_text(&f.value)
                    }
                    _ => d.filters.push(DraftFilter {
                        key: d.filters.len(),
                        path: f.path.clone(),
                        op: f.op,
                        value: f.value.clone(),
                    }),
                }
            }
            d.coalesce = *coalesce_seconds;
            d.coalesce_key = coalesce_key.clone();
        }
    }
    match &a.action {
        Action::CreateTask {
            title,
            description,
            task_type,
            labels,
            claude_config_id,
            model,
            effort,
            status,
            start,
        } => {
            d.does = "create_task";
            d.title = title.clone();
            d.description = description.clone();
            d.scratch = task_type.is_some();
            d.labels = labels
                .iter()
                .flatten()
                .filter_map(|l| label_of(l.as_str()))
                .collect();
            d.config = claude_config_id.clone().unwrap_or_default();
            d.model = model.clone().unwrap_or_default();
            d.effort = effort.clone().unwrap_or_default();
            d.status = if status.as_str() == "backlog" {
                "backlog"
            } else {
                "todo"
            };
            d.start = *start;
        }
        Action::SendToTask { task_id, message } => {
            d.does = "send_to_task";
            d.task_id = task_id.clone();
            d.message = message.clone();
        }
        Action::MessageAssistant { message, mode } => {
            d.does = "message_assistant";
            d.message = message.clone();
            d.mode = if mode.as_str() == "thread" {
                "thread"
            } else {
                "fresh"
            };
        }
    }
    if let Some(h) = &a.active_hours {
        d.active = true;
        d.active_start = h.start.clone();
        d.active_end = h.end.clone();
        d.active_days = h.weekdays.clone();
    }
    d.precheck = a.precheck.clone().unwrap_or_default();
    d.budget = a
        .budget_usd
        .filter(|b| *b != 0.)
        .map(js_number)
        .unwrap_or_default();
    d
}

/// A number as JavaScript's `String` writes it: no ".0" on a whole one.
pub fn js_number(n: f64) -> String {
    if n.fract() == 0. && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// The whole number typed, within `lo` and `hi`; `lo` for no number.
pub fn whole(text: &str, lo: i64, hi: i64) -> i64 {
    let n = text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    n.map_or(lo, |n| (n.floor() as i64).clamp(lo, hi))
}

/// The weekdays picked, in the week's order; none for all seven.
fn days(picked: &[Weekday]) -> Value {
    if picked.len() == 7 {
        return json!([]);
    }
    Weekday::ALL
        .iter()
        .filter(|w| picked.contains(w))
        .map(|w| w.as_str())
        .collect::<Vec<_>>()
        .into()
}

/// What saving the form sends (`inputOf`): a `NewAutomation`, or a patch with all of it. `existing` is the automation
/// as saved, if it is.
pub fn input_of(d: &Draft, existing: Option<&Automation>) -> Map<String, Value> {
    let trigger = match d.when {
        "interval" => {
            let minutes = d.every * unit_minutes(d.unit) as f64;
            // A part of a minute goes as it is, for the host to refuse.
            let minutes = match minutes.fract() {
                0. => json!(minutes as i64),
                _ => json!(minutes),
            };
            json!({"kind": "interval", "every_minutes": minutes})
        }
        "daily" => json!({"kind": "daily", "time": d.time, "weekdays": days(&d.weekdays)}),
        "cron" => json!({"kind": "cron", "expr": d.cron.trim()}),
        // As it was if it's unchanged, to the second, so the server doesn't take it for a new time.
        "at" => {
            let at = match existing.map(|a| &a.trigger) {
                Some(Trigger::At { at }) if local_input(at) == d.at => at.clone(),
                _ => input_millis(&d.at).map(iso_of).unwrap_or_default(),
            };
            json!({"kind": "at", "at": at})
        }
        _ => {
            let mut filters: Vec<Value> = SIMPLE_FILTERS
                .iter()
                .zip(&d.simple)
                .filter(|(_, v)| !split_list(v).is_empty())
                .map(|(p, v)| json!({"path": p, "op": "in", "value": split_list(v)}))
                .collect();
            filters.extend(
                d.filters
                    .iter()
                    .filter(|f| !f.path.trim().is_empty())
                    .map(|f| json!({"path": f.path, "op": f.op.as_str(), "value": f.value})),
            );
            json!({
                "kind": "webhook",
                "filters": filters,
                "coalesce_seconds": d.coalesce.max(0),
                "coalesce_key": d.coalesce_key,
            })
        }
    };
    let blank_null = |s: &str| {
        if s.is_empty() { Value::Null } else { s.into() }
    };
    let action = match d.does {
        "create_task" => json!({
            "kind": "create_task",
            "title": d.title,
            "description": d.description,
            "task_type": if d.scratch { json!("scratch") } else { Value::Null },
            "labels": d.labels,
            "claude_config_id": blank_null(&d.config),
            "model": blank_null(d.model.trim()),
            "effort": blank_null(&d.effort),
            "status": d.status,
            "start": d.start,
        }),
        "send_to_task" => {
            json!({"kind": "send_to_task", "task_id": d.task_id, "message": d.message})
        }
        _ => json!({"kind": "message_assistant", "message": d.message, "mode": d.mode}),
    };
    let budget = d.budget.trim().parse::<f64>().ok().filter(|b| *b > 0.);
    let mut b = Map::new();
    b.insert("name".into(), d.name.clone().into());
    b.insert("enabled".into(), d.enabled.into());
    b.insert("trigger".into(), trigger);
    b.insert("action".into(), action);
    b.insert(
        "active_hours".into(),
        if d.active {
            json!({"start": d.active_start, "end": d.active_end, "weekdays": days(&d.active_days)})
        } else {
            Value::Null
        },
    );
    b.insert("precheck".into(), blank_null(d.precheck.trim()));
    b.insert("budget_usd".into(), budget.map_or(Value::Null, Value::from));
    if d.when == "webhook" {
        // As it's typed: GitHub signs with it as it is (the server refuses one with spaces around it).
        if !d.secret.trim().is_empty() {
            b.insert("secret".into(), d.secret.clone().into());
        } else if d.remove_secret && existing.is_some_and(|a| a.has_secret == Some(true)) {
            b.insert("secret".into(), "".into());
        }
    }
    b
}

/// A daily trigger's `time` as its times (`11:00, 16:30`), and back (`timesOf`, `timeOfTimes`).
pub fn times_of(time: &str) -> Vec<String> {
    time.split(',').map(|t| t.trim().to_string()).collect()
}

pub fn time_of_times(times: &[String]) -> String {
    times.join(", ")
}

/// The time an hour after `last` (`HH:MM`), at most 23 (TimesInput's `add`).
pub fn hour_after(last: Option<&str>) -> String {
    let last = last.unwrap_or("08:00");
    let mut parts = last.split(':').map(|p| p.parse::<u32>().ok());
    let h = parts.next().flatten().unwrap_or(9);
    let m = parts.next().flatten().unwrap_or(0);
    format!("{}:{}", pad((h + 1).min(23)), pad(m))
}

/// A `HH:MM` time as a browser's time input shows it in en-US: `09:00 AM`.
pub fn time_shown(time: &str) -> String {
    let mut parts = time.trim().split(':');
    let (Some(Ok(h)), Some(Ok(m))) = (
        parts.next().map(str::parse::<u32>),
        parts.next().map(str::parse::<u32>),
    ) else {
        return time.to_string();
    };
    let (h12, half) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{} {half}", format_args!("{}:{}", pad(h12), pad(m)))
}

/// What's typed in a time input as `HH:MM`: `9:30`, `09:30 AM`, `4:30pm`, `5 PM`, `16:30`; None when it names no time.
pub fn time_typed(text: &str) -> Option<String> {
    let t = text.trim().to_ascii_lowercase();
    let (t, half) = if let Some(x) = t.strip_suffix("am") {
        (x.trim(), Some(false))
    } else if let Some(x) = t.strip_suffix("pm") {
        (x.trim(), Some(true))
    } else {
        (t.as_str(), None)
    };
    let (h, m) = match half {
        Some(_) => t.split_once(':').unwrap_or((t, "0")),
        None => t.split_once(':')?,
    };
    let (h, m) = (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?);
    if m > 59 {
        return None;
    }
    let h = match half {
        Some(pm) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None if h <= 23 => h,
        None => return None,
    };
    Some(format!("{}:{}", pad(h), pad(m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn automation(v: Value) -> Automation {
        let mut base = json!({
            "id": "a1", "profile_id": "p1", "project_id": "pr1", "name": "Nightly", "enabled": true,
            "trigger": {"kind": "interval", "every_minutes": 120},
            "action": {"kind": "create_task", "title": "T", "description": "D", "task_type": null, "labels": ["plan"],
                "claude_config_id": "c1", "model": null, "effort": "low", "status": "backlog", "start": false},
            "active_hours": null, "precheck": null, "budget_usd": null, "next_run_at": null, "last_run_at": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z",
            "cost_usd": 0, "cost_today_usd": 0, "last_run": null
        });
        for (k, x) in v.as_object().unwrap() {
            base[k] = x.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn a_saved_automation_comes_back_as_it_was() {
        let a = automation(json!({"budget_usd": 2.5, "precheck": " ./x.sh ",
            "active_hours": {"start": "08:00", "end": "22:00", "weekdays": ["sat", "mon"]}}));
        let d = draft_of(Some(&a), 0);
        assert_eq!((d.when, d.every, d.unit), ("interval", 2., "hours"));
        assert_eq!(d.budget, "2.5");
        assert_eq!(d.labels, vec!["plan"]);
        let b = input_of(&d, Some(&a));
        assert_eq!(
            b["trigger"],
            json!({"kind": "interval", "every_minutes": 120})
        );
        assert_eq!(
            b["action"],
            json!({"kind": "create_task", "title": "T", "description": "D", "task_type": null, "labels": ["plan"],
                "claude_config_id": "c1", "model": null, "effort": "low", "status": "backlog", "start": false})
        );
        assert_eq!(b["precheck"], "./x.sh");
        assert_eq!(b["budget_usd"], 2.5);
        // In the week's order.
        assert_eq!(b["active_hours"]["weekdays"], json!(["mon", "sat"]));
        assert!(!b.contains_key("secret"));
    }

    #[test]
    fn a_webhooks_simple_filters_get_fields_of_their_own() {
        let a = automation(json!({"trigger": {"kind": "webhook", "filters": [
            {"path": "event", "op": "in", "value": ["issues"]},
            {"path": "labels", "op": "in", "value": ["bug", "triage"]},
            {"path": "body.issue.user.login", "op": "equals", "value": "sam"}
        ], "coalesce_seconds": 30, "coalesce_key": "k"}, "has_secret": true, "hook_path": "/api/hooks/a1/t"}));
        let mut d = draft_of(Some(&a), 0);
        assert_eq!(
            d.simple,
            ["issues".to_string(), String::new(), "bug, triage".into()]
        );
        assert_eq!(d.filters.len(), 1);
        d.simple[1] = " opened , ".into();
        d.remove_secret = true;
        let b = input_of(&d, Some(&a));
        assert_eq!(
            b["trigger"]["filters"],
            json!([
                {"path": "event", "op": "in", "value": ["issues"]},
                {"path": "action", "op": "in", "value": ["opened"]},
                {"path": "labels", "op": "in", "value": ["bug", "triage"]},
                {"path": "body.issue.user.login", "op": "equals", "value": "sam"}
            ])
        );
        assert_eq!(b["secret"], "");
        d.secret = "s3cret".into();
        assert_eq!(input_of(&d, Some(&a))["secret"], "s3cret");
    }

    #[test]
    fn a_daily_trigger_with_every_day_sends_none() {
        let a = automation(
            json!({"trigger": {"kind": "daily", "time": "09:00, 16:30", "weekdays": []}}),
        );
        let d = draft_of(Some(&a), 0);
        assert_eq!(d.weekdays.len(), 7);
        assert_eq!(times_of(&d.time), vec!["09:00", "16:30"]);
        assert_eq!(
            input_of(&d, None)["trigger"],
            json!({"kind": "daily", "time": "09:00, 16:30", "weekdays": []})
        );
    }

    #[test]
    fn part_of_a_unit_is_its_minutes() {
        let mut d = draft_of(None, 0);
        (d.when, d.unit) = ("interval", "hours");
        for (every, minutes) in [(1.5, json!(90)), (2., json!(120))] {
            d.every = every;
            assert_eq!(input_of(&d, None)["trigger"]["every_minutes"], minutes);
        }
        assert_eq!(
            (whole("2.9", 0, 9), whole("", 1, 9), whole("50", 0, 9)),
            (2, 1, 9)
        );
    }

    #[test]
    fn a_time_once_is_sent_as_it_was_while_unchanged() {
        let a = automation(json!({"trigger": {"kind": "at", "at": "2026-03-01T10:00:30.000Z"}}));
        let mut d = draft_of(Some(&a), 0);
        assert_eq!(
            input_of(&d, Some(&a))["trigger"]["at"],
            "2026-03-01T10:00:30.000Z"
        );
        d.at = local_input("2026-03-01T11:00:00.000Z");
        assert_eq!(
            input_of(&d, Some(&a))["trigger"]["at"],
            "2026-03-01T11:00:00.000Z"
        );
    }

    #[test]
    fn times_read_and_show_as_a_time_input_does() {
        assert_eq!(time_shown("09:00"), "09:00 AM");
        assert_eq!(time_shown("16:30"), "04:30 PM");
        assert_eq!(time_shown("00:15"), "12:15 AM");
        assert_eq!(time_typed("4:30 pm").as_deref(), Some("16:30"));
        assert_eq!(time_typed("12:05 AM").as_deref(), Some("00:05"));
        assert_eq!(time_typed("21:10").as_deref(), Some("21:10"));
        assert_eq!(time_typed("5 PM").as_deref(), Some("17:00"));
        assert_eq!(time_typed("12am").as_deref(), Some("00:00"));
        for t in ["25:00", "5", "13 PM", "PM", "", "5:", "soon"] {
            assert_eq!(time_typed(t), None, "{t}");
        }
        assert_eq!(hour_after(Some("16:30")), "17:30");
        assert_eq!(hour_after(Some("23:00")), "23:00");
        assert_eq!(hour_after(None), "09:00");
    }
}
