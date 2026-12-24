//! What a project or an assistant does by itself, on a schedule or a webhook, and how that is said. Ported from
//! packages/contracts/src/automation.ts and apps/web/src/components/settings/automations/text.ts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::board::epoch_ms;
use super::time::Zone;

pub const DAYS: [(&str, &str); 7] = [("mon", "Mon"), ("tue", "Tue"), ("wed", "Wed"), ("thu", "Thu"), ("fri", "Fri"), ("sat", "Sat"), ("sun", "Sun")];
/// The conditions of a webhook's deliveries, and how each is said.
pub const OPS: [(&str, &str); 8] = [
    ("equals", "is"),
    ("not_equals", "isn't"),
    ("starts_with", "starts with"),
    ("contains", "contains"),
    ("in", "is one of"),
    ("not_in", "isn't any of"),
    ("exists", "is set"),
    ("not_exists", "isn't set"),
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub path: String,
    pub op: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trigger {
    Interval {
        every_minutes: i64,
    },
    /// `time` is one time or more, between commas; no day is every day.
    Daily {
        time: String,
        weekdays: Vec<String>,
    },
    Cron {
        expr: String,
    },
    At {
        at: String,
    },
    Webhook {
        filters: Vec<Filter>,
        coalesce_seconds: i64,
        coalesce_key: String,
    },
    /// One that a newer board has.
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Does {
    CreateTask {
        title: String,
        description: String,
        task_type: Option<String>,
        #[serde(default)]
        labels: Vec<String>,
        claude_config_id: Option<String>,
        model: Option<String>,
        effort: Option<String>,
        status: String,
        start: bool,
    },
    SendToTask {
        task_id: String,
        message: String,
    },
    /// `mode` is `fresh` for a thread of its own, or `thread` for the assistant's.
    MessageAssistant {
        message: String,
        mode: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hours {
    pub start: String,
    pub end: String,
    pub weekdays: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Automation {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub action: Does,
    pub active_hours: Option<Hours>,
    pub precheck: Option<String>,
    pub budget_usd: Option<f64>,
    pub next_run_at: Option<String>,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub cost_today_usd: f64,
    /// Where a webhook's deliveries go, after the host's address.
    pub hook_path: Option<String>,
    #[serde(default)]
    pub has_secret: bool,
    pub last_run: Option<Run>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Run {
    pub id: String,
    /// `schedule`, `webhook` or `manual`.
    pub source: String,
    pub status: String,
    pub detail: Option<String>,
    pub outcome: Option<String>,
    pub cost_usd: Option<f64>,
    pub task_id: Option<String>,
    pub event: Option<String>,
    pub count: u64,
    pub created_at: String,
    /// The task it made or wrote to, while it is there.
    pub task: Option<RunTask>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RunTask {
    pub key: String,
    pub title: String,
    pub running: bool,
}

/// The host's own time zone, which its schedules go by.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct HostZone {
    pub name: Option<String>,
    pub offset: String,
}

/// The answer of `automations.list`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Automations {
    pub automations: Vec<Automation>,
    pub time_zone: HostZone,
}

/// The answer of `automations.runs`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Runs {
    pub runs: Vec<Run>,
    pub latest_delivery: Option<Delivery>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Delivery {
    pub body: Value,
    pub event: Option<String>,
}

/// How well a run went, for its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Working,
    Good,
    Waits,
    Bad,
    Quiet,
}

impl Run {
    pub fn said(&self) -> (&'static str, Mood) {
        let going = self.task.as_ref().is_some_and(|t| t.running);
        match (self.status.as_str(), self.outcome.as_deref()) {
            ("ok", Some("quiet")) => ("Quiet", Mood::Quiet),
            ("ok", Some("reported")) => ("Reported", Mood::Good),
            ("ok", Some("asked")) => ("Waiting for you", Mood::Waits),
            ("ok", Some("stopped")) => ("Stopped", Mood::Quiet),
            ("ok", Some("failed")) | ("failed", _) => ("Failed", Mood::Bad),
            ("ok", _) if going => ("Working", Mood::Working),
            ("ok", _) => ("Ran", Mood::Good),
            ("rejected", _) => ("Rejected", Mood::Bad),
            ("running", _) => ("Running", Mood::Working),
            ("pending", _) => ("Waiting to coalesce", Mood::Working),
            ("coalesced", _) => ("Coalesced", Mood::Quiet),
            ("skipped", _) => ("Skipped", Mood::Waits),
            ("filtered", _) => ("Filtered out", Mood::Quiet),
            ("duplicate", _) => ("Duplicate", Mood::Quiet),
            _ => ("Unknown", Mood::Quiet),
        }
    }

    pub fn source(&self) -> &'static str {
        match self.source.as_str() {
            "schedule" => "Schedule",
            "webhook" => "Webhook",
            _ => "Run now",
        }
    }
}

impl Automation {
    pub fn is_webhook(&self) -> bool {
        matches!(self.trigger, Trigger::Webhook { .. })
    }
}

impl HostZone {
    /// ` (Pacific/Auckland, UTC+13)`, or nothing.
    pub fn note(&self) -> String {
        let all: Vec<&str> = self.name.as_deref().into_iter().chain([self.offset.as_str()]).filter(|s| !s.is_empty()).collect();
        if all.is_empty() { String::new() } else { format!(" ({})", all.join(", ")) }
    }

    fn named(&self) -> String {
        self.name.as_ref().filter(|n| !n.is_empty()).map_or_else(String::new, |n| format!(" ({n})"))
    }
}

fn every(minutes: i64) -> String {
    let (n, unit) = match minutes {
        m if m % 1440 == 0 => (m / 1440, "day"),
        m if m % 60 == 0 => (m / 60, "hour"),
        m => (m, "minute"),
    };
    match (n, unit) {
        (1, "day" | "hour") => format!("Every {unit}"),
        (1, _) => "Every 1 minute".into(),
        _ => format!("Every {n} {unit}s"),
    }
}

fn days(of: &[String]) -> String {
    if of.is_empty() || of.len() == 7 {
        return "every day".into();
    }
    match of.join(",").as_str() {
        "mon,tue,wed,thu,fri" => "weekdays".into(),
        "sat,sun" => "weekends".into(),
        _ => of.iter().map(|d| DAYS.iter().find(|(id, _)| id == d).map_or(d.as_str(), |(_, label)| label)).collect::<Vec<_>>().join(", "),
    }
}

/// A condition's value as a field has it: a list between commas.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(said) => said.clone(),
        Value::Array(all) => all.iter().map(value_text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn condition(f: &Filter) -> String {
    let op = OPS.iter().find(|(id, _)| *id == f.op).map_or(f.op.as_str(), |(_, said)| said);
    if matches!(f.op.as_str(), "exists" | "not_exists") { format!("{} {op}", f.path) } else { format!("{} {op} {}", f.path, value_text(&f.value)) }
}

/// When it runs: `At 07:30 on weekdays (Pacific/Auckland)`.
pub fn when(t: &Trigger, host: &HostZone, here: &Zone) -> String {
    match t {
        Trigger::Interval { every_minutes } => every(*every_minutes),
        Trigger::Daily { time, weekdays } => format!("At {time} on {}{}", days(weekdays), host.named()),
        Trigger::Cron { expr } => format!("Cron {expr}{}", host.named()),
        Trigger::At { at } => format!("Once, {}", here.day_time(at)),
        Trigger::Webhook { filters, coalesce_seconds, .. } => {
            let mut all = vec!["Webhook".to_owned()];
            if !filters.is_empty() {
                all.push(format!("when {}", filters.iter().map(condition).collect::<Vec<_>>().join(" and ")));
            }
            if *coalesce_seconds > 0 {
                all.push(format!("coalescing {coalesce_seconds}s"));
            }
            all.join(", ")
        }
        Trigger::Other => "In a way this app doesn't know".into(),
    }
}

/// `08:00–22:00 on weekdays`
pub fn active(h: &Hours) -> String {
    let on = if h.weekdays.is_empty() { String::new() } else { format!(" on {}", days(&h.weekdays)) };
    format!("{}–{}{on}", h.start, h.end)
}

/// Dollars, to a tenth of a cent when there are few.
pub fn usd(n: f64) -> String {
    if n > 0.0 && n < 1.0 {
        let said = format!("{n:.3}");
        return format!("${}", said.strip_suffix('0').unwrap_or(&said));
    }
    format!("${n:.2}")
}

/// `in 5m`, `in 3h` or `in 4d`.
pub fn until(iso: &str, now: i64) -> String {
    let Some(at) = epoch_ms(iso) else { return String::new() };
    let s = (at - now).max(0) as f64 / 1000.0;
    match s {
        s if s < 60.0 => "in under a minute".into(),
        s if s < 3600.0 => format!("in {}m", (s / 60.0).round()),
        s if s < 172_800.0 => format!("in {}h", (s / 3600.0).round()),
        s => format!("in {}d", (s / 86_400.0).round()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said(trigger: Value) -> String {
        let host = HostZone { name: Some("Pacific/Auckland".into()), offset: "UTC+13".into() };
        when(&serde_json::from_value(trigger).unwrap(), &host, &Zone::default())
    }

    #[test]
    fn a_trigger_says_when_it_runs() {
        let every = |n: i64| said(json!({ "kind": "interval", "every_minutes": n }));
        assert_eq!(
            [every(1440), every(4320), every(60), every(120), every(90)],
            ["Every day", "Every 3 days", "Every hour", "Every 2 hours", "Every 90 minutes"]
        );
        let daily = |days: Value| said(json!({ "kind": "daily", "time": "07:30", "weekdays": days }));
        assert_eq!(daily(json!([])), "At 07:30 on every day (Pacific/Auckland)");
        assert_eq!(daily(json!(["mon", "tue", "wed", "thu", "fri"])), "At 07:30 on weekdays (Pacific/Auckland)");
        assert_eq!(daily(json!(["mon", "sat"])), "At 07:30 on Mon, Sat (Pacific/Auckland)");
        assert_eq!(said(json!({ "kind": "at", "at": "2026-12-24T02:11:00.000Z" })), "Once, Thu 24 Dec, 02:11");
        let filters = json!([{ "path": "event", "op": "in", "value": ["issues", "push"] }, { "path": "body.a", "op": "exists", "value": null }]);
        assert_eq!(
            said(json!({ "kind": "webhook", "filters": filters, "coalesce_seconds": 30, "coalesce_key": "" })),
            "Webhook, when event is one of issues, push and body.a is set, coalescing 30s"
        );
        assert_eq!(said(json!({ "kind": "moon", "phase": 1 })), "In a way this app doesn't know");
    }

    #[test]
    fn what_a_run_came_to_is_said() {
        let run = |status: &str, outcome: Option<&str>, running: bool| {
            let task = Some(RunTask { running, ..RunTask::default() });
            Run { status: status.into(), outcome: outcome.map(str::to_owned), task, ..Run::default() }.said()
        };
        assert_eq!(run("ok", Some("asked"), false), ("Waiting for you", Mood::Waits));
        assert_eq!((run("ok", None, true), run("ok", None, false)), (("Working", Mood::Working), ("Ran", Mood::Good)));
        assert_eq!(run("skipped", None, false).0, "Skipped");
    }

    #[test]
    fn money_and_time_are_short() {
        assert_eq!([usd(0.0), usd(0.0412), usd(0.5), usd(12.345)], ["$0.00", "$0.041", "$0.50", "$12.35"].map(str::to_owned));
        let at = |s: i64| until(&super::super::board::iso(1_000_000 + s * 1000), 1_000_000);
        assert_eq!([at(-5), at(300), at(7200), at(400_000)], ["in under a minute", "in 5m", "in 2h", "in 5d"]);
        assert_eq!(active(&Hours { start: "08:00".into(), end: "22:00".into(), weekdays: vec!["sat".into(), "sun".into()] }), "08:00–22:00 on weekends");
    }
}
