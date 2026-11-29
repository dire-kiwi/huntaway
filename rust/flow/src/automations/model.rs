//! What an automation is and how what a request gives is checked and tidied (apps/server/src/automations/model.ts and
//! stored.ts): plain functions, with the old texts as the reasons of `Invalid`. What needs the database (a message's
//! task, the agent config) is the service's. A row's trigger and action are read leniently: left-out fields take their
//! defaults, a create_task's `task_type` that is a label (from before labels) is a label.

use huntaway_prompts::js;
use huntaway_protocol::contracts::{
    Action, ActionCreateTaskStatus, ActionInput, ActiveHours, ActiveHoursInput, AssistantMode,
    DocumentLabel, Effort, Filter, Trigger, TriggerInput, Weekday, lit,
};
use huntaway_protocol::errors::RpcError;
use serde_json::Value;

use super::cron;
use super::delivery::{MAX_TEXT_CHARS, valid_path, wanted};
use super::schedule::{self, Zone};

/// The shortest and longest intervals a schedule can have.
pub const MIN_INTERVAL_MINUTES: i64 = 5;
pub const MAX_INTERVAL_MINUTES: i64 = 60 * 24 * 31;
/// A time-of-day run this late (the server was down or asleep) is skipped rather than run.
pub const LATE_GRACE: i64 = 10 * 60_000;
/// How often the scheduler looks for runs that are due, in milliseconds.
pub const TICK_MS: u64 = 5_000;
/// The largest webhook body taken (a bigger one gets a 413).
pub const MAX_BODY: usize = 1 << 20;
/// Deliveries an automation takes a minute; more get a 429.
pub const RATE_PER_MINUTE: usize = 60;
/// Coalesced runs an automation can have waiting at once.
pub const MAX_PENDING: i64 = 20;
pub const MAX_COALESCE_SECONDS: i64 = 3600;
/// How long a delivery's id is kept, so the same delivery sent again is dropped.
pub const DEDUPE_DAYS: i64 = 7;
pub const MAX_FILTERS: usize = 16;
/// The most times of day a daily trigger has.
pub const MAX_DAILY_TIMES: usize = 24;
/// Runs kept per automation: up to `KEEP_RUNS`, of those older than `DEDUPE_DAYS` only `KEEP_RECENT`; payloads for
/// `KEEP_PAYLOADS`.
pub const KEEP_RUNS: i64 = 1000;
pub const KEEP_RECENT: i64 = 50;
pub const KEEP_PAYLOADS: i64 = 5;

fn bad<A>(field: &str, reason: impl Into<String>) -> Result<A, RpcError> {
    Err(RpcError::invalid(field, reason))
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

fn hm(m: u32) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// Rust's `{:?}` of a list of strings.
fn debug_list(l: &[&str]) -> String {
    format!(
        "[{}]",
        l.iter()
            .map(|x| format!("\"{x}\""))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

const WEEKDAY_NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Weekdays in order, each once; all seven is none (every day).
pub fn check_weekdays(field: &str, weekdays: &[String]) -> Result<Vec<Weekday>, RpcError> {
    let mut days: Vec<u32> = Vec::new();
    for d in weekdays {
        let Some(w) = schedule::weekday_index(d) else {
            return bad(
                field,
                format!("weekdays must be from {}", debug_list(&WEEKDAY_NAMES)),
            );
        };
        if !days.contains(&w) {
            days.push(w);
        }
    }
    days.sort_unstable();
    Ok(if days.len() == 7 {
        vec![]
    } else {
        days.iter().map(|d| Weekday::ALL[*d as usize]).collect()
    })
}

fn split_ws(s: &str) -> Vec<&str> {
    s.split(char::is_whitespace)
        .filter(|x| !x.is_empty())
        .collect()
}

/// A trigger as it's stored: checked, and tidied (weekdays in order, a cron's spaces, an `at` in UTC).
pub fn check_trigger(t: &TriggerInput, now: i64, zone: &Zone) -> Result<Trigger, RpcError> {
    match t {
        TriggerInput::Interval { every_minutes } => {
            if !(MIN_INTERVAL_MINUTES..=MAX_INTERVAL_MINUTES).contains(every_minutes) {
                return bad(
                    "trigger",
                    format!(
                        "every_minutes must be from {MIN_INTERVAL_MINUTES} to {MAX_INTERVAL_MINUTES} (31 days)"
                    ),
                );
            }
            Ok(Trigger::Interval {
                every_minutes: *every_minutes,
            })
        }
        TriggerInput::Daily { time, weekdays } => {
            let Some(times) = schedule::parse_daily_times(time) else {
                return bad(
                    "trigger",
                    "time must be a time of day like 09:30, or several like 11:00, 16:30",
                );
            };
            if times.len() > MAX_DAILY_TIMES {
                return bad(
                    "trigger",
                    format!("a routine can run at most {MAX_DAILY_TIMES} times a day"),
                );
            }
            Ok(Trigger::Daily {
                time: times.iter().map(|m| hm(*m)).collect::<Vec<_>>().join(", "),
                weekdays: check_weekdays("trigger", weekdays.as_deref().unwrap_or(&[]))?,
            })
        }
        TriggerInput::Cron { expr } => {
            let expr = split_ws(expr).join(" ");
            let c = cron::parse_cron(&expr).or_else(|e| bad("trigger", e))?;
            if cron::next(&c, zone, now).is_none() {
                return bad(
                    "trigger",
                    format!("the cron expression {expr} never matches"),
                );
            }
            Ok(Trigger::Cron { expr })
        }
        TriggerInput::At { at } => match schedule::parse_at(at, zone) {
            Some(when) => Ok(Trigger::At {
                at: schedule::iso_of(when),
            }),
            None => bad(
                "trigger",
                "at must be a time like 2026-11-05 09:30 (in the host's time zone) or 2026-11-04T20:30:00Z",
            ),
        },
        TriggerInput::Webhook {
            filters,
            coalesce_seconds,
            coalesce_key,
        } => {
            let filters = filters.as_deref().unwrap_or(&[]);
            let coalesce_seconds = coalesce_seconds.unwrap_or(0);
            let coalesce_key = coalesce_key.clone().unwrap_or_default();
            if filters.len() > MAX_FILTERS {
                return bad(
                    "trigger",
                    format!("a webhook can have at most {MAX_FILTERS} filters"),
                );
            }
            let mut out = Vec::new();
            for f in filters {
                let path = js::trim(&f.path).to_owned();
                let value = f.value.clone().unwrap_or(Value::Null);
                if !valid_path(&path) {
                    return bad(
                        "trigger",
                        format!(
                            "filter path \"{}\" must name a value, like event, action, labels or body.issue.title",
                            f.path
                        ),
                    );
                }
                let needs_value = !matches!(
                    f.op,
                    huntaway_protocol::contracts::FilterOp::Exists
                        | huntaway_protocol::contracts::FilterOp::NotExists
                );
                if needs_value && wanted(f.op, &value).is_empty() {
                    return bad("trigger", format!("the filter on {path} needs a value"));
                }
                out.push(Filter {
                    path,
                    op: f.op,
                    value,
                });
            }
            if !(0..=MAX_COALESCE_SECONDS).contains(&coalesce_seconds) {
                return bad(
                    "trigger",
                    format!("coalesce_seconds must be at most {MAX_COALESCE_SECONDS}"),
                );
            }
            if coalesce_key.len() > 500 {
                return bad("trigger", "coalesce_key is too long");
            }
            Ok(Trigger::Webhook {
                filters: out,
                coalesce_seconds,
                coalesce_key: js::trim(&coalesce_key).to_owned(),
            })
        }
    }
}

/// The hours a run may start in, as they're stored (none for any time).
pub fn check_active_hours(v: Option<&ActiveHoursInput>) -> Result<Option<ActiveHours>, RpcError> {
    let Some(v) = v else { return Ok(None) };
    let (Some(start), Some(end)) = (
        schedule::parse_daily_time(&v.start),
        schedule::parse_daily_time(&v.end),
    ) else {
        return bad(
            "active_hours",
            "active_hours' start and end must be times of day like 08:00",
        );
    };
    if start == end {
        return bad(
            "active_hours",
            "active_hours' start and end can't be the same (leave active_hours out for any time)",
        );
    }
    Ok(Some(ActiveHours {
        start: hm(start),
        end: hm(end),
        weekdays: check_weekdays("active_hours", v.weekdays.as_deref().unwrap_or(&[]))?,
    }))
}

/// A precheck command as it's stored (none for blank).
pub fn check_precheck(v: Option<&str>) -> Result<Option<String>, RpcError> {
    match v {
        None => Ok(None),
        Some(v) if js::trim(v).is_empty() => Ok(None),
        Some(v) if chars(v) <= 4000 => Ok(Some(js::trim(v).to_owned())),
        Some(_) => bad(
            "precheck",
            "precheck must be a command of up to 4000 characters",
        ),
    }
}

/// A budget a day as it's stored (none for no limit).
pub fn check_budget(v: Option<f64>) -> Result<Option<f64>, RpcError> {
    match v {
        None => Ok(None),
        Some(v) if v == 0.0 => Ok(None),
        Some(v) if v.is_finite() && v > 0.0 && v <= 10_000.0 => Ok(Some(v)),
        Some(_) => bad(
            "budget_usd",
            "budget_usd must be a number of dollars from 0 (no limit) to 10000",
        ),
    }
}

/// A name: 1 to 100 characters, trimmed.
pub fn check_name(v: Option<&str>) -> Result<String, RpcError> {
    let n = js::trim(v.unwrap_or(""));
    if !n.is_empty() && chars(n) <= 100 {
        Ok(n.to_owned())
    } else {
        bad("name", "name must be 1 to 100 characters")
    }
}

/// A webhook's signing secret as it's stored: none for blank; as given otherwise.
pub fn check_secret(v: Option<&str>) -> Result<Option<String>, RpcError> {
    match v {
        None | Some("") => Ok(None),
        Some(v) if js::trim(v) != v => bad(
            "secret",
            "secret can't start or end with spaces or line breaks",
        ),
        Some(v) if v.len() <= 200 => Ok(Some(v.to_owned())),
        Some(_) => bad("secret", "secret must be a string of up to 200 characters"),
    }
}

/// What an automation belongs to: a project, or (a routine) a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerKind {
    Project,
    Routine,
}

fn blank(v: Option<&str>) -> Option<String> {
    let t = js::trim(v.unwrap_or(""));
    (!t.is_empty()).then(|| t.to_owned())
}

/// An action as it's stored, but for what needs the database (a message's task, a task's agent config): a routine can
/// only message the assistant, and a project's automation can't.
pub fn check_action(owner: OwnerKind, a: &ActionInput) -> Result<Action, RpcError> {
    if owner == OwnerKind::Routine {
        let ActionInput::MessageAssistant { message, mode } = a else {
            return bad(
                "action",
                "a routine (a profile's automation) can only message the assistant (message_assistant)",
            );
        };
        if js::trim(message).is_empty() {
            return bad("action", "the message can't be blank");
        }
        if chars(message) > MAX_TEXT_CHARS {
            return bad("action", "the message is too long");
        }
        return Ok(Action::MessageAssistant {
            message: message.clone(),
            mode: mode.unwrap_or(AssistantMode::Fresh),
        });
    }
    match a {
        ActionInput::MessageAssistant { .. } => bad(
            "action",
            "message_assistant is for a profile's routines, not a project's automations",
        ),
        ActionInput::SendToTask { task_id, message } => {
            if js::trim(message).is_empty() {
                return bad("action", "the message can't be blank");
            }
            if chars(message) > MAX_TEXT_CHARS {
                return bad("action", "the message is too long");
            }
            Ok(Action::SendToTask {
                task_id: js::trim(task_id).to_owned(),
                message: message.clone(),
            })
        }
        ActionInput::CreateTask {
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
            let description = description.clone().unwrap_or_default();
            if js::trim(title).is_empty() {
                return bad("action", "the task's title can't be blank");
            }
            if chars(title) > 500 || chars(&description) > MAX_TEXT_CHARS {
                return bad("action", "the task's title or description is too long");
            }
            let mut task_type = blank(task_type.as_ref().and_then(|t| t.as_deref()));
            let mut given: Vec<String> = labels
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(|l| js::trim(l).to_owned())
                .collect();
            if let Some(t) = &task_type
                && DocumentLabel::parse(t).is_some()
            {
                given.push(t.clone());
                task_type = None;
            }
            let names: Vec<&str> = DocumentLabel::ALL.iter().map(|l| l.as_str()).collect();
            if let Some(unknown) = given.iter().find(|l| DocumentLabel::parse(l).is_none()) {
                return bad(
                    "action",
                    format!(
                        "unknown label \"{unknown}\": labels are some of {}",
                        debug_list(&names)
                    ),
                );
            }
            let labels: Vec<DocumentLabel> = DocumentLabel::ALL
                .into_iter()
                .filter(|l| given.iter().any(|g| g == l.as_str()))
                .collect();
            if task_type.as_deref().is_some_and(|t| t != "scratch") {
                return bad(
                    "action",
                    format!("task_type must be one of {}", debug_list(&["scratch"])),
                );
            }
            let effort = blank(effort.as_ref().and_then(|e| e.as_deref()));
            if let Some(e) = &effort
                && Effort::parse(e).is_none()
            {
                let all: Vec<&str> = Effort::ALL.iter().map(|e| e.as_str()).collect();
                return bad(
                    "action",
                    format!("effort must be one of {}", debug_list(&all)),
                );
            }
            let status = match status.as_deref().unwrap_or("todo") {
                "todo" => ActionCreateTaskStatus::Todo,
                "backlog" => ActionCreateTaskStatus::Backlog,
                _ => {
                    return bad(
                        "action",
                        "status must be todo or backlog (a task that's started moves to in_progress)",
                    );
                }
            };
            Ok(Action::CreateTask {
                title: js::trim(title).to_owned(),
                description,
                task_type: task_type.map(|_| lit::Scratch),
                labels: (!labels.is_empty()).then_some(labels),
                claude_config_id: blank(claude_config_id.as_ref().and_then(|c| c.as_deref())),
                model: blank(model.as_ref().and_then(|m| m.as_deref())),
                effort,
                status,
                start: start.unwrap_or(false),
            })
        }
    }
}

/// Where deliveries go, on this host.
pub fn hook_path(id: &str, token: &str) -> String {
    format!("/api/hooks/{id}/{token}")
}

// ---- rows, read leniently ----

/// A row's trigger: left-out fields take their defaults; weekdays in any case, unknown ones dropped.
pub fn stored_trigger(t: TriggerInput) -> Trigger {
    match t {
        TriggerInput::Daily { time, weekdays } => Trigger::Daily {
            time,
            weekdays: weekdays
                .unwrap_or_default()
                .iter()
                .filter_map(|d| Weekday::parse(&d.to_lowercase()))
                .collect(),
        },
        TriggerInput::Webhook {
            filters,
            coalesce_seconds,
            coalesce_key,
        } => Trigger::Webhook {
            filters: filters
                .unwrap_or_default()
                .into_iter()
                .map(|f| Filter {
                    path: f.path,
                    op: f.op,
                    value: f.value.unwrap_or(Value::Null),
                })
                .collect(),
            coalesce_seconds: coalesce_seconds.unwrap_or(0),
            coalesce_key: coalesce_key.unwrap_or_default(),
        },
        TriggerInput::Interval { every_minutes } => Trigger::Interval { every_minutes },
        TriggerInput::Cron { expr } => Trigger::Cron { expr },
        TriggerInput::At { at } => Trigger::At { at },
    }
}

/// A row's action: left-out fields take their defaults, and a `task_type` that is a label is a label.
pub fn stored_action(a: ActionInput) -> Action {
    match a {
        ActionInput::CreateTask {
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
            let task_type = task_type.flatten();
            let given = labels.unwrap_or_default();
            let labels: Vec<DocumentLabel> = DocumentLabel::ALL
                .into_iter()
                .filter(|l| {
                    task_type.as_deref() == Some(l.as_str())
                        || given.iter().any(|g| g == l.as_str())
                })
                .collect();
            Action::CreateTask {
                title,
                description: description.unwrap_or_default(),
                task_type: (task_type.as_deref() == Some("scratch")).then_some(lit::Scratch),
                labels: (!labels.is_empty()).then_some(labels),
                claude_config_id: claude_config_id.flatten(),
                model: model.flatten(),
                effort: effort.flatten(),
                status: if status.as_deref() == Some("backlog") {
                    ActionCreateTaskStatus::Backlog
                } else {
                    ActionCreateTaskStatus::Todo
                },
                start: start.unwrap_or(false),
            }
        }
        ActionInput::SendToTask { task_id, message } => Action::SendToTask { task_id, message },
        ActionInput::MessageAssistant { message, mode } => Action::MessageAssistant {
            message,
            mode: mode.unwrap_or(AssistantMode::Fresh),
        },
    }
}
