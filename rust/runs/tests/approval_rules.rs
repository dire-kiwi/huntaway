//! The approval rules' service (apps/server/src/agents/ApprovalRules.test.ts, ported case for case): rules hold for the
//! assistant and threads under it; the calls the hook blocked go in the action log; the view and its events.

use std::sync::Arc;

use huntaway_agents::rules::default_rule_set;
use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::PermissionMode;
use huntaway_runs::permissions::rules::{ApprovalRules, Entry, Recorded, Ruled, blocked_tool_uses};
use huntaway_shared::approval_rules::{Decision, Rule, Rules, blocked_reason};
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};

struct T {
    db: Arc<Db>,
    events: Arc<Events>,
    rules: ApprovalRules,
}

fn rule(tool: &str, decision: Decision) -> Rule {
    Rule {
        tool: tool.into(),
        decision,
    }
}

impl T {
    fn new() -> T {
        let events = Arc::new(Events::new());
        let db = Arc::new(Db::memory(events.clone()));
        T {
            rules: ApprovalRules::new(db.clone()),
            db,
            events,
        }
    }

    fn insert(
        &self,
        profile: &str,
        id: &str,
        task_type: Option<&str>,
        parent: Option<&str>,
        number: i64,
    ) -> TaskRow {
        self.db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO tasks (id, profile_id, title, number, task_type, parent_id, last_activity_at, created_at, updated_at)
                       VALUES (?1, ?2, ?1, ?3, ?4, ?5, '', '', '')",
                    rusqlite::params![id, profile, number, task_type, parent],
                )
                .map(|_| ())
            })
            .unwrap();
        self.db
            .read(|c| huntaway_store::rows::task::get(c, id))
            .unwrap()
            .unwrap()
    }

    /// A profile with its assistant, a thread under it, and a thread of its own.
    fn board(&self, name: &str) -> (String, TaskRow, TaskRow, TaskRow) {
        let profile = format!("{name}-profile");
        self.db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO profiles (id, name, created_at) VALUES (?1, ?2, '')",
                    rusqlite::params![profile, name],
                )
                .map(|_| ())
            })
            .unwrap();
        let assistant = self.insert(
            &profile,
            &format!("{name}-assistant"),
            Some("assistant"),
            None,
            1,
        );
        let child = self.insert(
            &profile,
            &format!("{name}-child"),
            None,
            Some(&assistant.id),
            2,
        );
        let other = self.insert(&profile, &format!("{name}-other"), None, None, 3);
        (profile, assistant, child, other)
    }

    fn set(
        &self,
        profile: &str,
        update: Value,
    ) -> Result<huntaway_protocol::contracts::ApprovalRulesView, Fail> {
        self.rules
            .set(profile, &serde_json::from_value(update).unwrap())
    }

    fn for_task(&self, t: &TaskRow) -> Option<Rules> {
        self.rules.for_task(Ruled::from(t)).unwrap()
    }
}

fn wire(rules: &[Rule]) -> Value {
    json!(
        rules
            .iter()
            .map(|r| json!({ "tool": r.tool, "decision": r.decision.as_str() }))
            .collect::<Vec<_>>()
    )
}

fn tag(f: Fail) -> &'static str {
    match f {
        Fail::Error(e) => match e.tag() {
            "NotFound" => "ProfileNotFound",
            other => other,
        },
        Fail::Defect(_) => "Defect",
    }
}

#[test]
fn rules_hold_for_the_assistant_and_threads_under_it_saved_theyre_the_profiles_reset_the_defaults()
{
    let t = T::new();
    let (profile, assistant, child, other) = t.board("holds");
    assert_eq!(t.for_task(&assistant), Some(default_rule_set()));
    assert_eq!(t.for_task(&child), Some(default_rule_set()));
    assert_eq!(t.for_task(&other), None);
    let mine = Rules {
        rules: vec![rule("mcp__g", Decision::Ask)],
        expiry_minutes: 30,
    };
    t.set(&profile, json!({ "rules": wire(&mine.rules) }))
        .unwrap();
    assert_eq!(t.for_task(&child), Some(mine));
    t.set(&profile, json!({ "reset": true })).unwrap();
    assert_eq!(
        t.db.read(|c| t.rules.rules_in(c, &profile)).unwrap(),
        default_rule_set()
    );
}

#[test]
fn decides_a_call_by_the_rules_in_the_threads_mode_and_the_boards_tools_under_any_of_their_names() {
    let t = T::new();
    let (profile, assistant, _, other) = t.board("decides");
    t.set(
        &profile,
        json!({ "rules": wire(&[
            rule("mcp__g__get*", Decision::Allow),
            rule("mcp__g__send*", Decision::Ask),
            rule("mcp__issue_agent__delete_task", Decision::Never),
        ]) }),
    )
    .unwrap();
    let decide = |task: &TaskRow, tool: &str, mode: PermissionMode| {
        t.rules.decide(Ruled::from(task), tool, mode).unwrap()
    };
    assert_eq!(
        decide(&assistant, "mcp__g__get_mail", PermissionMode::Default),
        Some(rule("mcp__g__get*", Decision::Allow))
    );
    // Plan mode takes no allow rules.
    assert_eq!(
        decide(&assistant, "mcp__g__get_mail", PermissionMode::Plan),
        None
    );
    assert_eq!(
        decide(&assistant, "mcp__g__send_mail", PermissionMode::Plan),
        Some(rule("mcp__g__send*", Decision::Ask))
    );
    // Questions are the user's; and a thread the rules don't hold for has none.
    assert_eq!(
        decide(&assistant, "AskUserQuestion", PermissionMode::Default),
        None
    );
    assert_eq!(
        decide(&other, "mcp__g__send_mail", PermissionMode::Default),
        None
    );
    assert_eq!(
        t.rules
            .decide_board_tool(Ruled::from(&assistant), "delete_task")
            .unwrap(),
        Some((
            "mcp__issue_agent__delete_task".to_owned(),
            rule("mcp__issue_agent__delete_task", Decision::Never)
        ))
    );
    assert_eq!(
        t.rules
            .decide_board_tool(Ruled::from(&other), "delete_task")
            .unwrap(),
        None
    );
}

#[test]
fn a_pattern_twice_isnt_saved_and_saved_rules_read_back_and_decide_as_they_were_sent() {
    let t = T::new();
    let (profile, assistant, _, _) = t.board("twice");
    let refused = t
        .set(
            &profile,
            json!({ "rules": wire(&[rule("Bash", Decision::Allow), rule("bash", Decision::Never)]) }),
        )
        .unwrap_err();
    let Fail::Error(e) = refused else {
        panic!("a defect")
    };
    assert_eq!(e.tag(), "Invalid");
    assert!(format!("{e:?}").contains("more than one rule"));
    assert!(t.rules.get(&profile).unwrap().is_default);
    t.set(
        &profile,
        json!({ "rules": wire(&[rule("Bash", Decision::Never), rule("mcp__g", Decision::Allow)]) }),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(t.rules.get(&profile).unwrap().rules).unwrap(),
        wire(&[
            rule("Bash", Decision::Never),
            rule("mcp__g", Decision::Allow)
        ])
    );
    assert_eq!(
        t.rules
            .decide(Ruled::from(&assistant), "Bash", PermissionMode::Default)
            .unwrap()
            .map(|r| r.decision),
        Some(Decision::Never)
    );
}

#[tokio::test]
async fn the_view_the_defaults_until_saved_the_expiry_alone_a_week_at_most_a_reset_and_an_event_each()
 {
    let t = T::new();
    let (profile, ..) = t.board("view");
    let v = t.rules.get(&profile).unwrap();
    assert_eq!(
        (
            v.is_default,
            v.expiry_minutes,
            v.board_server.as_str(),
            v.google_server.as_str(),
            v.create_task_tools.clone()
        ),
        (
            true,
            30,
            "huntaway",
            "google",
            vec!["create_task".to_owned()]
        )
    );
    assert_eq!(v.rules, v.defaults.rules);
    let mut watch = t.events.watch(None);
    // Only the expiry: the rules stay the defaults' (saved now).
    let v = t.set(&profile, json!({ "expiry_minutes": 0 })).unwrap();
    assert_eq!(
        (v.is_default, v.expiry_minutes, v.rules.len()),
        (false, 0, v.defaults.rules.len())
    );
    assert_eq!(
        tag(t
            .set(&profile, json!({ "expiry_minutes": 7 * 24 * 60 + 1 }))
            .unwrap_err()),
        "Invalid"
    );
    assert_eq!(
        tag(t
            .set(&profile, json!({ "expiry_minutes": -1 }))
            .unwrap_err()),
        "Invalid"
    );
    let v = t.set(&profile, json!({ "reset": true })).unwrap();
    assert!(v.is_default);
    let mut seen = vec![];
    for _ in 0..2 {
        let e = serde_json::to_value(watch.live.recv().await.unwrap()).unwrap();
        seen.push(json!([
            e["type"],
            e["profile_id"],
            e["rules"]["is_default"],
            e["rules"]["expiry_minutes"]
        ]));
    }
    assert_eq!(
        seen,
        [
            json!(["approval_rules", profile, false, 0]),
            json!(["approval_rules", profile, true, 30])
        ]
    );
    // A profile that isn't there.
    assert_eq!(tag(t.rules.get("nope").unwrap_err()), "ProfileNotFound");
    assert_eq!(
        tag(t.set("nope", json!({ "reset": true })).unwrap_err()),
        "ProfileNotFound"
    );
    assert_eq!(
        tag(t.rules.log("nope", None).unwrap_err()),
        "ProfileNotFound"
    );
}

#[test]
fn the_calls_the_hook_blocked_go_in_the_action_log_and_only_those() {
    let t = T::new();
    let (profile, assistant, _, other) = t.board("blocked");
    let reason = blocked_reason("mcp__google__*delete*file*");
    let results = json!({
        "type": "user",
        "message": { "content": [
            { "type": "tool_result", "tool_use_id": "toolu_1", "is_error": true, "content": reason },
            // Another tool's failure isn't a block.
            { "type": "tool_result", "tool_use_id": "toolu_2", "is_error": true, "content": [{ "type": "text", "text": "exit 1" }] },
        ] },
    });
    assert_eq!(blocked_tool_uses(&results), ["toolu_1"]);
    t.rules
        .blocked(
            Ruled::from(&assistant),
            "mcp__google__delete_drive_file",
            &json!({ "file_id": "f1" }),
        )
        .unwrap();
    // Not another tool's output that quotes the reason, nor a board tool's refusal, nor a thread the rules don't hold
    // for.
    let mut rules = default_rule_set().rules;
    rules.push(rule("mcp__huntaway__delete_task", Decision::Never));
    t.set(&profile, json!({ "rules": wire(&rules) })).unwrap();
    t.rules
        .blocked(
            Ruled::from(&assistant),
            "mcp__google__search_gmail_messages",
            &json!({}),
        )
        .unwrap();
    t.rules
        .blocked(
            Ruled::from(&assistant),
            "mcp__huntaway__delete_task",
            &json!({}),
        )
        .unwrap();
    t.rules
        .blocked(
            Ruled::from(&other),
            "mcp__google__delete_drive_file",
            &json!({}),
        )
        .unwrap();
    let log: Vec<Value> = t
        .rules
        .log(&profile, Some(10))
        .unwrap()
        .into_iter()
        .map(|a| {
            let v = serde_json::to_value(a).unwrap();
            json!([
                v["task_id"],
                v["tool_name"],
                v["summary"],
                v["rule"],
                v["decision"],
                v["outcome"],
                v["answered_by"],
                !v["decided_at"].is_null()
            ])
        })
        .collect();
    assert_eq!(
        log,
        [json!([
            assistant.id,
            "mcp__google__delete_drive_file",
            "file_id: f1",
            "mcp__google__*delete*file*",
            "never",
            "blocked",
            "rule",
            true
        ])]
    );
}

#[tokio::test]
async fn an_ask_waits_in_the_log_until_its_prompt_is_answered_the_log_is_the_profiles_own_newest_first()
 {
    let t = T::new();
    let (profile, assistant, ..) = t.board("asked");
    let (someone, ..) = t.board("someone");
    let mut watch = t.events.watch(None);
    let asked = t
        .rules
        .record(&Entry {
            task: Ruled::from(&assistant),
            tool: "mcp__g__send_mail",
            input: &json!({ "to": "bob" }),
            rule: "mcp__g__send*",
            decision: Decision::Ask,
            result: Recorded::Asked {
                request: "req-1".into(),
            },
        })
        .unwrap();
    assert_eq!(
        (
            asked.outcome.as_str(),
            asked.answered_by,
            asked.decided_at,
            asked.request_id.as_deref()
        ),
        ("pending", None, None, Some("req-1"))
    );
    t.rules
        .record(&Entry {
            task: Ruled::from(&assistant),
            tool: "mcp__g__send_other",
            input: &json!({}),
            rule: "mcp__g__send*",
            decision: Decision::Ask,
            result: Recorded::Decided {
                outcome: "denied",
                by: "mode",
            },
        })
        .unwrap();
    t.rules.settle("req-1", "allowed", "user", None).unwrap();
    // Settled once: a second answer finds nothing pending.
    t.rules.settle("req-1", "expired", "expiry", None).unwrap();
    let mut seen = vec![];
    for _ in 0..3 {
        let e = serde_json::to_value(watch.live.recv().await.unwrap()).unwrap();
        seen.push(json!([
            e["type"],
            e["profile_id"],
            e["task_id"],
            e["action"]["tool_name"],
            e["action"]["outcome"]
        ]));
    }
    assert_eq!(
        seen,
        [
            json!([
                "approval_log",
                profile,
                assistant.id,
                "mcp__g__send_mail",
                "pending"
            ]),
            json!([
                "approval_log",
                profile,
                assistant.id,
                "mcp__g__send_other",
                "denied"
            ]),
            json!([
                "approval_log",
                profile,
                assistant.id,
                "mcp__g__send_mail",
                "allowed"
            ]),
        ]
    );
    let log: Vec<Value> = t
        .rules
        .log(&profile, None)
        .unwrap()
        .into_iter()
        .map(|a| {
            let v = serde_json::to_value(a).unwrap();
            json!([v["tool_name"], v["outcome"], v["answered_by"]])
        })
        .collect();
    assert_eq!(
        log,
        [
            json!(["mcp__g__send_other", "denied", "mode"]),
            json!(["mcp__g__send_mail", "allowed", "user"])
        ]
    );
    assert!(t.rules.log(&someone, Some(5)).unwrap().is_empty());
    assert_eq!(t.rules.log(&profile, Some(1)).unwrap().len(), 1);
}

#[test]
fn saved_rules_read_leniently() {
    let t = T::new();
    let (profile, assistant, ..) = t.board("lenient");
    let save = |text: &str| {
        t.db.tx(|tx| {
            tx.execute(
                "UPDATE profiles SET approval_rules = ?2 WHERE id = ?1",
                rusqlite::params![profile, text],
            )
            .map(|_| ())
        })
        .unwrap()
    };
    // An old board's, without an expiry: the default.
    save(r#"{"rules":[{"tool":"Bash","decision":"never"}]}"#);
    assert_eq!(t.for_task(&assistant).unwrap().expiry_minutes, 30);
    // Text that doesn't read, a rule of the wrong shape, a negative expiry: the defaults.
    for bad in [
        "not json",
        r#"{"rules":[{"tool":"Bash"}]}"#,
        r#"{"rules":[],"expiry_minutes":-1}"#,
    ] {
        save(bad);
        assert_eq!(t.for_task(&assistant), Some(default_rule_set()), "{bad}");
    }
}
