//! Approval rules (apps/server/src/agents/ApprovalRules.ts, the server half of agents/rules.ts; docs/plan/inventory/
//! 02-agent-support.md 2.6): for each tool or MCP server, a profile's assistant and the threads under it may use it,
//! ask the user first, or never do, whatever their mode. A Claude run holds them with `approval-hook` (the launch's
//! half is `huntaway_agents::rules`), the board's prompt with [`ApprovalRules::decide`], the board's tools with
//! [`ApprovalRules::decide_board_tool`]; the calls they ask about or refuse go in the profile's action log. Matching a
//! rule is `huntaway_shared::approval_rules`'.
//!
//! Telemetry's `permission` event (R7.11) is sent as an entry is decided: after its transaction commits.

use std::sync::Arc;

use huntaway_agents::rules::{DEFAULT_EXPIRY_MINUTES, GOOGLE_SERVER, default_rule_set};
use huntaway_board::Fail;
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::{
    ApprovalAction, ApprovalRule, ApprovalRuleSet, ApprovalRulesUpdate, ApprovalRulesView,
    PermissionMode, RuleDecision, TaskKind, TaskType,
};
use huntaway_protocol::errors::RpcError;
use huntaway_shared::approval_rules::{
    BLOCKED, BOARD_SERVER_NAMES, Decision, Rule, Rules, decide, field, for_mode, is_board_tool,
    rank,
};
use huntaway_store::rows::approval_log::{self as log_rows, ActionRow};
use huntaway_store::rows::task as task_rows;
use rusqlite::Connection;
use serde_json::{Value, json};

use super::js::stringify;

/// The longest a prompt from a routine run can be set to wait: a week, in minutes.
pub const MAX_EXPIRY_MINUTES: i64 = 7 * 24 * 60;
/// The most rules a profile keeps.
pub const MAX_RULES: usize = 200;
/// The longest a pattern may be, in bytes.
const MAX_PATTERN_BYTES: usize = 200;
/// Most entries `log` lists at once, and how many unless asked.
pub const MAX_LISTED: i64 = 500;
pub const DEFAULT_LISTED: i64 = 200;

/// The board's MCP server's name.
pub const BOARD_SERVER: &str = "huntaway";

/// The board tools that create tasks, which an optional rule asks about.
pub const CREATE_TASK_TOOLS: &[&str] = &["create_task"];

/// The board's tools that ask the user to approve what they do whatever the thread's mode: an ask rule doesn't ask about
/// them again (a never rule still refuses them).
pub const ASKS_ITSELF: &[&str] = &[
    "delete_task",
    "create_project",
    "create_automation",
    "update_automation",
    "delete_automation",
];

/// What the rules need of a thread (`RuledTask`).
#[derive(Debug, Clone, Copy)]
pub struct Ruled<'a> {
    pub id: &'a str,
    pub profile_id: &'a str,
    /// The profile's assistant (`kind: task`, `task_type: assistant`).
    pub assistant: bool,
    pub parent_id: Option<&'a str>,
}

impl<'a> From<&'a huntaway_protocol::contracts::Task> for Ruled<'a> {
    fn from(t: &'a huntaway_protocol::contracts::Task) -> Ruled<'a> {
        Ruled {
            id: &t.id,
            profile_id: &t.profile_id,
            assistant: t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant),
            parent_id: t.parent_id.as_deref(),
        }
    }
}

impl<'a> From<&'a task_rows::TaskRow> for Ruled<'a> {
    fn from(t: &'a task_rows::TaskRow) -> Ruled<'a> {
        use huntaway_store::rows::json::{TaskKind as K, TaskType as T};
        Ruled {
            id: &t.id,
            profile_id: &t.profile_id,
            assistant: t.kind == K::Task && t.task_type == Some(T::Assistant),
            parent_id: t.parent_id.as_deref(),
        }
    }
}

/// What a call came to without a prompt, or the prompt it raised (`ActionEntry.result`).
#[derive(Debug, Clone)]
pub enum Recorded {
    /// An ask that raised prompt `request`, pending until [`ApprovalRules::settle`].
    Asked { request: String },
    /// A never rule's `blocked` (`by` "rule"), or an ask that Don't ask `denied` (`by` "mode").
    Decided {
        outcome: &'static str,
        by: &'static str,
    },
}

/// A call checked against a rule that asks or refuses, for the action log.
#[derive(Debug, Clone)]
pub struct Entry<'a> {
    pub task: Ruled<'a>,
    /// The tool as the agent named it (a board tool as `mcp__huntaway__<tool>`).
    pub tool: &'a str,
    pub input: &'a Value,
    /// The rule's pattern, and `ask` or `never`.
    pub rule: &'a str,
    pub decision: Decision,
    pub result: Recorded,
}

/// The rule that decides the board's tool `tool`, named by the server's current name or an older one, and the name
/// it matched: the strongest, if several do (the last of equals).
pub fn board_rule(rules: &Rules, tool: &str) -> Option<(String, Rule)> {
    let mut best: Option<(String, Rule)> = None;
    for n in BOARD_SERVER_NAMES {
        let name = format!("mcp__{n}__{tool}");
        if let Some(r) = decide(rules, &name)
            && best
                .as_ref()
                .is_none_or(|(_, b)| rank(r.decision) >= rank(b.decision))
        {
            best = Some((name, r.clone()));
        }
    }
    best
}

fn wire_decision(d: Decision) -> RuleDecision {
    match d {
        Decision::Allow => RuleDecision::Allow,
        Decision::Ask => RuleDecision::Ask,
        Decision::Never => RuleDecision::Never,
    }
}

fn shared_decision(d: RuleDecision) -> Decision {
    match d {
        RuleDecision::Allow => Decision::Allow,
        RuleDecision::Ask => Decision::Ask,
        RuleDecision::Never => Decision::Never,
    }
}

fn wire_rules(rules: &[Rule]) -> Vec<ApprovalRule> {
    rules
        .iter()
        .map(|r| ApprovalRule {
            tool: r.tool.clone(),
            decision: wire_decision(r.decision),
        })
        .collect()
}

/// JavaScript's `\s` or a control character (`/[\s\p{Cc}]/u`).
fn spacy(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200A}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202F}'
                    | '\u{205F}'
                    | '\u{3000}'
                    | '\u{FEFF}'
        )
}

/// Checked and tidied for saving: patterns trimmed and empty ones dropped; a pattern given twice (whatever its case)
/// is refused, as which of two would hold isn't for the board to guess.
pub fn check_rules(rules: &[ApprovalRule], expiry_minutes: i64) -> Result<Rules, RpcError> {
    let list: Vec<Rule> = rules
        .iter()
        .map(|r| Rule {
            tool: r.tool.trim_matches(spacy_trim).to_owned(),
            decision: shared_decision(r.decision),
        })
        .filter(|r| !r.tool.is_empty())
        .collect();
    let mut seen = std::collections::HashSet::new();
    if let Some(twice) = list.iter().find(|r| !seen.insert(js_lower(&r.tool))) {
        return Err(RpcError::invalid(
            "rules",
            format!(
                "\"{}\" has more than one rule: keep one for each tool or pattern",
                twice.tool
            ),
        ));
    }
    if list.len() > MAX_RULES {
        return Err(RpcError::invalid(
            "rules",
            format!("at most {MAX_RULES} rules"),
        ));
    }
    if let Some(bad) = list
        .iter()
        .find(|r| r.tool.len() > MAX_PATTERN_BYTES || r.tool.chars().any(spacy))
    {
        return Err(RpcError::invalid(
            "rules",
            format!(
                "\"{}\" isn't a tool name or pattern: no spaces, and at most {MAX_PATTERN_BYTES} characters",
                bad.tool
            ),
        ));
    }
    if !(0..=MAX_EXPIRY_MINUTES).contains(&expiry_minutes) {
        return Err(RpcError::invalid(
            "expiry_minutes",
            format!("expiry_minutes is from 0 to {MAX_EXPIRY_MINUTES} (a week)"),
        ));
    }
    Ok(Rules {
        rules: list,
        expiry_minutes: expiry_minutes as u64,
    })
}

/// What `String.prototype.trim` takes off: JavaScript's whitespace and line terminators.
fn spacy_trim(c: char) -> bool {
    matches!(c, '\t'..='\r') || (spacy(c) && !c.is_control())
}

/// `toLowerCase`, near enough for a duplicate's check.
fn js_lower(s: &str) -> String {
    s.to_lowercase()
}

// ---------- the action log ----------

/// A run of characters cut to `n`, whitespace and all on one line.
fn cut(s: &str, n: usize) -> String {
    let one = s
        .split(|c: char| spacy_trim(c) || matches!(c, '\u{0B}' | '\u{0C}'))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let chars: Vec<char> = one.chars().collect();
    if chars.len() > n {
        format!("{}…", chars[..n].iter().collect::<String>())
    } else {
        one
    }
}

/// A tool input in a line, for the action log: its fields and values in key order, each cut short. Codex's prompts
/// for an MCP tool give the tool's arguments beside its question, and only those are shown.
pub fn summarize(input: &Value) -> String {
    if let (Some(o), Some(args)) = (input.as_object(), field(input, "arguments"))
        && args.is_object()
        && o.contains_key("message")
    {
        return summarize(args);
    }
    match input {
        Value::Null => String::new(),
        Value::Object(o) => {
            let mut entries: Vec<(&String, &Value)> = o.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            let parts: Vec<String> = entries
                .into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| {
                    let text = match v {
                        Value::String(s) => s.clone(),
                        other => stringify(other),
                    };
                    format!("{k}: {}", cut(&text, 80))
                })
                .collect();
            cut(&parts.join(", "), 300)
        }
        other => cut(&stringify(other), 300),
    }
}

/// The tool calls a Claude message with tool results (a `user` line of the run's output) says the approval hook
/// blocked: the ids of its error results that carry the BLOCKED text.
pub fn blocked_tool_uses(message: &Value) -> Vec<String> {
    let Some(content) = field(message, "message")
        .and_then(|m| field(m, "content"))
        .and_then(Value::as_array)
    else {
        return vec![];
    };
    let mut ids = vec![];
    for block in content {
        if field(block, "type").and_then(Value::as_str) != Some("tool_result")
            || field(block, "is_error") != Some(&Value::Bool(true))
        {
            continue;
        }
        let text = match field(block, "content") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Array(parts)) => Some(
                parts
                    .iter()
                    .filter_map(|p| field(p, "text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => None,
        };
        if let (Some(text), Some(id)) = (text, field(block, "tool_use_id").and_then(Value::as_str))
            && text.contains(BLOCKED)
        {
            ids.push(id.to_owned());
        }
    }
    ids
}

/// The rules as Settings shows them, given the ones a profile saved (None: the defaults hold).
pub fn view(saved: Option<&Rules>) -> ApprovalRulesView {
    let defaults = default_rule_set();
    let rules = saved.unwrap_or(&defaults);
    ApprovalRulesView {
        rules: wire_rules(&rules.rules),
        expiry_minutes: rules.expiry_minutes as i64,
        is_default: saved.is_none(),
        defaults: ApprovalRuleSet {
            rules: wire_rules(&defaults.rules),
            expiry_minutes: defaults.expiry_minutes as i64,
        },
        board_server: BOARD_SERVER.to_owned(),
        google_server: GOOGLE_SERVER.to_owned(),
        create_task_tools: CREATE_TASK_TOOLS.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// The rules a profile saved, read leniently: text that doesn't parse, rules of the wrong shape, or a negative expiry
/// read as none (the defaults); a missing expiry is the default.
fn saved_in(c: &Connection, profile: &str) -> Result<Option<Rules>, Fail> {
    let Some(Some(text)) = log_rows::saved_rules(c, profile)? else {
        return Ok(None);
    };
    let Ok(v) = huntaway_store::json_text::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let Some(list) = field(&v, "rules").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut rules = vec![];
    for r in list {
        let (Some(tool), Some(decision)) = (
            field(r, "tool").and_then(Value::as_str),
            field(r, "decision")
                .and_then(Value::as_str)
                .and_then(Decision::parse),
        ) else {
            return Ok(None);
        };
        rules.push(Rule {
            tool: tool.to_owned(),
            decision,
        });
    }
    let expiry = match field(&v, "expiry_minutes") {
        None => DEFAULT_EXPIRY_MINUTES as i64,
        Some(n) => match n.as_i64().or_else(|| {
            n.as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() < 9.007e15)
                .map(|f| f as i64)
        }) {
            Some(n) => n,
            None => return Ok(None),
        },
    };
    if expiry < 0 {
        return Ok(None);
    }
    Ok(Some(Rules {
        rules,
        expiry_minutes: expiry as u64,
    }))
}

fn profile_exists(c: &Connection, profile: &str) -> Result<(), Fail> {
    if huntaway_store::rows::profile::get(c, profile)?.is_some() {
        Ok(())
    } else {
        Err(Fail::Error(RpcError::not_found("profile", profile)))
    }
}

fn action_json(a: &ActionRow) -> Value {
    json!({
        "id": a.id,
        "task_id": a.task_id,
        "request_id": a.request_id,
        "tool_name": a.tool_name,
        "summary": a.summary,
        "rule": a.rule,
        "decision": a.decision,
        "outcome": a.outcome,
        "answered_by": a.answered_by,
        "created_at": a.created_at,
        "decided_at": a.decided_at,
    })
}

/// An entry of the log as the wire has it.
pub fn action(a: &ActionRow) -> Result<ApprovalAction, Fail> {
    serde_json::from_value(action_json(a)).map_err(|e| Fail::Defect(format!("an action: {e}")))
}

fn emit_action(tx: &mut Tx<'_>, profile: &str, a: &ActionRow) {
    tx.emit(
        "approval_log",
        [
            ("profile_id".to_owned(), json!(profile)),
            ("task_id".to_owned(), json!(a.task_id)),
            ("action".to_owned(), action_json(a)),
        ],
    );
}

/// A clock: now as the board writes times.
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;

/// The approval rules' service (`ApprovalRules`).
pub struct ApprovalRules {
    db: Arc<Db>,
    clock: Clock,
}

impl ApprovalRules {
    pub fn new(db: Arc<Db>) -> ApprovalRules {
        ApprovalRules {
            db,
            clock: Arc::new(huntaway_store::columns::now_timestamp),
        }
    }

    /// With another clock (a test's).
    pub fn with_clock(mut self, clock: Clock) -> ApprovalRules {
        self.clock = clock;
        self
    }

    /// A profile's rules as Settings shows them: saved, else the defaults, with the defaults beside them.
    pub fn get(&self, profile: &str) -> Result<ApprovalRulesView, Fail> {
        self.db.read(|c| {
            profile_exists(c, profile)?;
            Ok(view(saved_in(c, profile)?.as_ref()))
        })
    }

    /// Saves the rules, the expiry or both (what is left out stays as it is), checked and tidied, or with `reset` goes
    /// back to the defaults. Emits `approval_rules`.
    pub fn set(
        &self,
        profile: &str,
        update: &ApprovalRulesUpdate,
    ) -> Result<ApprovalRulesView, Fail> {
        self.db.tx(|tx| {
            profile_exists(tx, profile)?;
            if update.reset == Some(true) {
                log_rows::save_rules(tx, profile, None)?;
            } else {
                let current = saved_in(tx, profile)?.unwrap_or_else(default_rule_set);
                let rules = update
                    .rules
                    .clone()
                    .unwrap_or_else(|| wire_rules(&current.rules));
                let expiry = update
                    .expiry_minutes
                    .unwrap_or(current.expiry_minutes as i64);
                let checked = check_rules(&rules, expiry)?;
                let text = stringify(&json!({
                    "rules": checked.rules.iter().map(|r| json!({ "tool": r.tool, "decision": r.decision.as_str() })).collect::<Vec<_>>(),
                    "expiry_minutes": checked.expiry_minutes,
                }));
                log_rows::save_rules(tx, profile, Some(&text))?;
            }
            let saved = view(saved_in(tx, profile)?.as_ref());
            let value =
                serde_json::to_value(&saved).map_err(|e| Fail::Defect(e.to_string()))?;
            tx.emit(
                "approval_rules",
                [
                    ("profile_id".to_owned(), json!(profile)),
                    ("rules".to_owned(), value),
                ],
            );
            Ok(saved)
        })
    }

    /// A profile's rules: the ones saved, or else the defaults.
    pub fn rules_in(&self, c: &Connection, profile: &str) -> Result<Rules, Fail> {
        Ok(saved_in(c, profile)?.unwrap_or_else(default_rule_set))
    }

    /// The rules for a thread's runs, if they hold for it: its profile's assistant, and threads whose parent is it.
    pub fn for_task_in(&self, c: &Connection, task: Ruled<'_>) -> Result<Option<Rules>, Fail> {
        if !task.assistant {
            let Some(parent) = task.parent_id else {
                return Ok(None);
            };
            let Some(p) = task_rows::get(c, parent)? else {
                return Ok(None);
            };
            if !Ruled::from(&p).assistant {
                return Ok(None);
            }
        }
        Ok(Some(self.rules_in(c, task.profile_id)?))
    }

    pub fn for_task(&self, task: Ruled<'_>) -> Result<Option<Rules>, Fail> {
        self.db.read(|c| self.for_task_in(c, task))
    }

    /// For `Permissions`, first: the rule that decides a call of `tool` in the thread in `mode` (plan mode takes no
    /// allow rules), or none when none does, the rules don't hold for the thread, or the tool is a question or a plan.
    pub fn decide(
        &self,
        task: Ruled<'_>,
        tool: &str,
        mode: PermissionMode,
    ) -> Result<Option<Rule>, Fail> {
        Ok(self
            .for_task(task)?
            .and_then(|held| decide(&for_mode(&held, mode.as_str()), tool).cloned()))
    }

    /// For the board's own tools, which the board decides as it runs them: the rule that decides `tool` under any name
    /// the board's server has gone by, and the name it matched.
    pub fn decide_board_tool(
        &self,
        task: Ruled<'_>,
        tool: &str,
    ) -> Result<Option<(String, Rule)>, Fail> {
        Ok(self
            .for_task(task)?
            .and_then(|held| board_rule(&held, tool)))
    }

    /// Logs a call a rule asked about or refused in the caller's transaction. Emits `approval_log`.
    pub fn record_in(&self, tx: &mut Tx<'_>, e: &Entry<'_>) -> Result<ActionRow, Fail> {
        let now = (self.clock)();
        let (request_id, outcome, by) = match &e.result {
            Recorded::Asked { request } => (Some(request.clone()), "pending", None),
            Recorded::Decided { outcome, by } => (None, *outcome, Some((*by).to_owned())),
        };
        let pending = request_id.is_some();
        let a = ActionRow {
            id: uuid::Uuid::new_v4().to_string(),
            task_id: e.task.id.to_owned(),
            request_id,
            tool_name: e.tool.to_owned(),
            summary: summarize(e.input),
            rule: e.rule.to_owned(),
            decision: e.decision.as_str().to_owned(),
            outcome: outcome.to_owned(),
            answered_by: by,
            created_at: now.clone(),
            decided_at: (!pending).then_some(now),
        };
        log_rows::insert(tx, e.task.profile_id, &a)?;
        emit_action(tx, e.task.profile_id, &a);
        // 6.9: telemetry's `permission`, once it is decided (a prompt's when it is answered: `settle`).
        if !pending && let Some(t) = self.db.telemetry().cloned() {
            let row = huntaway_platform::telemetry::row(json!({
                "ts": a.created_at, "event": "permission", "tool": a.tool_name, "status": a.decision,
                "outcome": a.outcome, "attrs": {"rule": a.rule, "by": a.answered_by.clone().unwrap_or_default()},
            }));
            let task = a.task_id.clone();
            tx.after_commit(move || t.task_event(&task, row));
        }
        Ok(a)
    }

    /// [`ApprovalRules::record_in`] in a transaction of its own.
    pub fn record(&self, e: &Entry<'_>) -> Result<ActionRow, Fail> {
        self.db.tx(|tx| self.record_in(tx, e))
    }

    /// The approval hook blocked a call of `tool` in a Claude run of the thread's: logged if a never rule decides it
    /// for the hook (not another tool's output that quotes the reason, nor a board tool, which the board logs itself).
    pub fn blocked(&self, task: Ruled<'_>, tool: &str, input: &Value) -> Result<(), Fail> {
        let Some(held) = self.for_task(task)? else {
            return Ok(());
        };
        if is_board_tool(tool) {
            return Ok(());
        }
        let Some(rule) = decide(&held, tool).filter(|r| r.decision == Decision::Never) else {
            return Ok(());
        };
        self.record(&Entry {
            task,
            tool,
            input,
            rule: &rule.tool,
            decision: Decision::Never,
            result: Recorded::Decided {
                outcome: "blocked",
                by: "rule",
            },
        })?;
        Ok(())
    }

    /// Prompt `request` was answered, expired, or its run ended first: its entry says so, and with `edited` what the
    /// call was allowed with instead. Emits `approval_log` if it had one.
    pub fn settle(
        &self,
        request: &str,
        outcome: &str,
        by: &str,
        edited: Option<&Value>,
    ) -> Result<(), Fail> {
        let now = (self.clock)();
        let summary = edited.map(summarize);
        let settled = self.db.tx(|tx| {
            let found = log_rows::settle(tx, request, outcome, by, &now, summary.as_deref())?;
            if let Some((profile, a)) = &found {
                emit_action(tx, profile, a);
            }
            Ok::<_, Fail>(found.map(|(_, a)| a))
        })?;
        // 6.9: telemetry's `permission`, with how long it waited.
        if let (Some(a), Some(t)) = (settled, self.db.telemetry()) {
            t.task_event(
                &a.task_id,
                huntaway_platform::telemetry::row(json!({
                    "event": "permission", "tool": a.tool_name, "status": a.decision, "outcome": outcome,
                    "wait_ms": huntaway_platform::telemetry::elapsed_ms(&a.created_at, &now),
                    "attrs": {"rule": a.rule, "by": by},
                })),
            );
        }
        Ok(())
    }

    /// A profile's action log, newest first: `limit` entries (200 unless given, 1 to 500).
    pub fn log(&self, profile: &str, limit: Option<i64>) -> Result<Vec<ApprovalAction>, Fail> {
        let limit = limit.unwrap_or(DEFAULT_LISTED).clamp(1, MAX_LISTED);
        self.db.read(|c| {
            profile_exists(c, profile)?;
            log_rows::list(c, profile, limit)?
                .iter()
                .map(action)
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_in_a_line_for_the_log() {
        assert_eq!(
            summarize(
                &json!({"to": "kim@example.org", "subject": "Invoice", "body": "Paid  on\nMonday.", "n": 3.0, "x": null})
            ),
            "body: Paid on Monday., n: 3, subject: Invoice, to: kim@example.org"
        );
        assert_eq!(
            summarize(&json!({"message": "Send?", "arguments": {"to": "a@b.c"}})),
            "to: a@b.c"
        );
        assert_eq!(summarize(&Value::Null), "");
        assert_eq!(summarize(&json!([1, 2])), "[1,2]");
        let long = "x".repeat(100);
        assert_eq!(
            summarize(&json!({ "a": long })),
            format!("a: {}…", "x".repeat(80))
        );
    }

    #[test]
    fn the_calls_the_hook_blocked() {
        let line = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "a", "is_error": true, "content": format!("{BLOCKED} (never: x)")},
            {"type": "tool_result", "tool_use_id": "b", "is_error": true, "content": [{"type": "text", "text": BLOCKED}]},
            {"type": "tool_result", "tool_use_id": "c", "is_error": false, "content": BLOCKED},
            {"type": "tool_result", "tool_use_id": "d", "is_error": true, "content": "other"},
        ]}});
        assert_eq!(blocked_tool_uses(&line), vec!["a", "b"]);
    }

    #[test]
    fn rules_are_checked_before_saving() {
        let r = |t: &str| ApprovalRule {
            tool: t.into(),
            decision: RuleDecision::Ask,
        };
        assert_eq!(
            check_rules(&[r(" Bash "), r("")], 30).unwrap().rules,
            vec![Rule {
                tool: "Bash".into(),
                decision: Decision::Ask
            }]
        );
        assert!(check_rules(&[r("Bash"), r("bash")], 30).is_err());
        assert!(check_rules(&[r("a b")], 30).is_err());
        assert!(check_rules(&[r("a")], MAX_EXPIRY_MINUTES + 1).is_err());
        assert!(check_rules(&[r("a")], -1).is_err());
    }
}
