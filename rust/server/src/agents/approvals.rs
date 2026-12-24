//! Each profile's approval rules, and the log of what they were asked about and stopped.

use rusqlite::{Connection, params};
use serde::Deserialize;

use super::access::BOARD_SERVER;
use super::rules::{self, CREATE_TASK_TOOLS, EXPIRY_MINUTES, GOOGLE_SERVER, Rules};
use crate::app::Inner;
use crate::contract::types::*;
use crate::error::Res;
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows, json as to_json};
use crate::platform::text::uuid;
use crate::platform::time;
use crate::profiles;
use crate::tasks::repo as tasks;
use crate::telemetry;

/// How many of a profile's actions are kept.
const KEEP: i64 = 5000;
const LISTED: i64 = 200;
const MAX_LISTED: i64 = 500;
const COLUMNS: &str = "id, task_id, request_id, tool_name, summary, rule, decision, outcome, answered_by, created_at, decided_at";

pub fn saved(c: &Connection, profile: &str) -> Res<Option<Rules>> {
    #[derive(Deserialize)]
    struct Saved {
        rules: Vec<ApprovalRule>,
        expiry_minutes: Option<i64>,
    }
    let text: Option<Option<String>> = c.one("SELECT approval_rules FROM profiles WHERE id = ?", [profile])?;
    let found = text.flatten().and_then(|t| serde_json::from_str::<Saved>(&t).ok());
    Ok(found.map(|s| Rules { rules: s.rules, expiry_minutes: s.expiry_minutes.unwrap_or(EXPIRY_MINUTES) }).filter(|r| r.expiry_minutes >= 0))
}
pub fn view(saved: Option<Rules>) -> ApprovalRulesView {
    let is_default = saved.is_none();
    let Rules { rules, expiry_minutes } = saved.unwrap_or_else(rules::defaults);
    ApprovalRulesView {
        rules,
        expiry_minutes,
        is_default,
        defaults: rules::defaults(),
        board_server: BOARD_SERVER.into(),
        google_server: GOOGLE_SERVER.into(),
        create_task_tools: CREATE_TASK_TOOLS.map(str::to_owned).to_vec(),
    }
}

pub fn get(app: &Inner, profile: &str) -> Res<ApprovalRulesView> {
    app.read(|t| {
        profiles::need(t, profile)?;
        Ok(view(saved(t, profile)?))
    })
}

pub fn set(app: &Inner, profile: &str, update: &ApprovalRulesUpdate) -> Res<ApprovalRulesView> {
    app.tx(|t| {
        profiles::need(t, profile)?;
        let now = if update.reset == Some(true) {
            None
        } else {
            let current = of_profile(t, profile)?;
            Some(rules::check(update.rules.as_ref().unwrap_or(&current.rules), update.expiry_minutes.unwrap_or(current.expiry_minutes))?)
        };
        t.run("UPDATE profiles SET approval_rules = ? WHERE id = ?", params![now.as_ref().and_then(to_json), profile])?;
        let rules = view(now);
        t.emit(serde_json::json!({"type": "approval_rules", "profile_id": profile, "rules": rules}));
        Ok(rules)
    })
}

pub fn of_profile(c: &Connection, profile: &str) -> Res<Rules> {
    Ok(saved(c, profile)?.unwrap_or_else(rules::defaults))
}
fn is_assistant(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant)
}
/// The rules a thread is held to: only the assistant and what it started are.
pub fn for_task(c: &Connection, task: &Task) -> Res<Option<Rules>> {
    if !is_assistant(task) {
        let parent = task.parent_id.as_deref().map(|id| tasks::get(c, id)).transpose()?.flatten();
        if !parent.is_some_and(|p| is_assistant(&p)) {
            return Ok(None);
        }
    }
    of_profile(c, &task.profile_id).map(Some)
}

/// What came of an action a rule is about.
pub enum Came {
    /// The user is asked, with this request.
    Asked(String),
    Settled(ActionOutcome, AnsweredBy),
}

pub fn record(t: &Tx<'_>, task: &Task, tool: &str, input: &serde_json::Value, rule: &ApprovalRule, came: Came) -> Res<()> {
    let now = time::now();
    let (request_id, outcome, answered_by) = match came {
        Came::Asked(id) => (Some(id), ActionOutcome::Pending, None),
        Came::Settled(outcome, by) => (None, outcome, Some(by)),
    };
    let action = ApprovalAction {
        id: uuid(),
        task_id: task.id.clone(),
        decided_at: request_id.is_none().then(|| now.clone()),
        request_id,
        tool_name: tool.into(),
        summary: rules::summarize(input),
        rule: rule.tool.clone(),
        decision: if rule.decision == RuleDecision::Never { ApprovalActionDecision::Never } else { ApprovalActionDecision::Ask },
        outcome,
        answered_by,
        created_at: now,
    };
    let cols = Cols::new()
        .set("id", &action.id)
        .set("profile_id", &task.profile_id)
        .set("task_id", &action.task_id)
        .set("request_id", &action.request_id)
        .set("tool_name", &action.tool_name)
        .set("summary", &action.summary)
        .set("rule", &action.rule)
        .set("decision", action.decision.as_str())
        .set("outcome", action.outcome.as_str())
        .set("answered_by", action.answered_by.map(AnsweredBy::as_str))
        .set("created_at", &action.created_at)
        .set("decided_at", &action.decided_at);
    t.insert("approval_log", &cols)?;
    let old = "DELETE FROM approval_log WHERE profile_id = ?1 AND id NOT IN (SELECT id FROM approval_log WHERE profile_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2)";
    t.run(old, params![task.profile_id, KEEP])?;
    if action.decided_at.is_some() {
        of(t, &action, None);
    }
    told(t, &task.profile_id, &action);
    Ok(())
}
/// Tells telemetry what came of an action, and how long the user was waited for.
fn of(t: &Tx<'_>, a: &ApprovalAction, waited: Option<i64>) {
    let attrs = serde_json::json!({"rule": a.rule, "by": a.answered_by});
    let mut row = serde_json::json!({"event": "permission", "tool": a.tool_name, "status": a.decision, "outcome": a.outcome, "attrs": attrs});
    if let Some(ms) = waited {
        row["wait_ms"] = ms.into();
    }
    telemetry::of_task(t, &a.task_id, row);
}
fn told(t: &Tx<'_>, profile: &str, action: &ApprovalAction) {
    t.emit(serde_json::json!({"type": "approval_log", "profile_id": profile, "task_id": action.task_id, "action": action}));
}

/// Logs a call that a CLI's hook refused by a rule.
pub fn blocked(t: &Tx<'_>, task: &Task, tool: &str, input: &serde_json::Value) -> Res<()> {
    let Some(held) = for_task(t, task)?.filter(|_| !rules::is_board_tool(tool)) else { return Ok(()) };
    match rules::decide(&held.rules, tool).filter(|r| r.decision == RuleDecision::Never) {
        Some(rule) => record(t, task, tool, input, rule, Came::Settled(ActionOutcome::Blocked, AnsweredBy::Rule)),
        None => Ok(()),
    }
}

/// Logs the answer to what the user was asked, with what they changed it to.
pub fn settle(t: &Tx<'_>, request: &str, outcome: ActionOutcome, by: AnsweredBy, edited: Option<&serde_json::Value>) -> Res<()> {
    #[derive(Deserialize)]
    struct Row {
        profile_id: String,
        #[serde(flatten)]
        action: ApprovalAction,
    }
    let sql =
        "UPDATE approval_log SET outcome = ?, answered_by = ?, decided_at = ?, summary = COALESCE(?, summary) WHERE request_id = ? AND outcome = 'pending'";
    if t.run(sql, params![outcome.as_str(), by.as_str(), time::now(), edited.map(rules::summarize), request])? == 0 {
        return Ok(());
    }
    if let Some(row) = t.row::<Row>(&format!("SELECT {COLUMNS}, profile_id FROM approval_log WHERE request_id = ?"), [request])? {
        let (asked, decided) = (&row.action.created_at, row.action.decided_at.as_deref().unwrap_or_default());
        of(t, &row.action, Some(telemetry::since(asked, decided)));
        told(t, &row.profile_id, &row.action);
    }
    Ok(())
}

pub fn log(app: &Inner, profile: &str, limit: Option<i64>) -> Res<Vec<ApprovalAction>> {
    app.read(|t| {
        profiles::need(t, profile)?;
        let sql = format!("SELECT {COLUMNS} FROM approval_log WHERE profile_id = ? ORDER BY created_at DESC, rowid DESC LIMIT ?");
        t.rows(&sql, params![profile, limit.unwrap_or(LISTED).clamp(1, MAX_LISTED)])
    })
}
