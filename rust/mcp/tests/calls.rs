//! The dispatcher (docs/plan/07-agents.md, Dispatch) with the test tools: mcp/ToolCalls.test.ts's cases for at most
//! once, a call cut short, a call that can't be recorded, the argument check and the gates (reviewers, plan mode, an
//! ended run, the user's rules), and the pruning of calls.

mod common;

use std::sync::{Arc, Mutex};

use common::{HOST_NAME, TestMcp, err, ok};
use futures_util::future::BoxFuture;
use huntaway_mcp::Run;
use huntaway_mcp::calls::{CallInput, PRUNE_BATCH, run_ended};
use huntaway_mcp::hooks::{McpHooks, NoRules, Rules};
use huntaway_mcp::tool::{Caller, ToolError};
use huntaway_shared::approval_rules::{BLOCKED, Decision, Rule};
use huntaway_store::rows::task::TaskRow;
use serde_json::{Value, json};

const HINT: &str =
    "If you haven't loaded this tool's schema (e.g. with ToolSearch), load it first.";

#[tokio::test]
async fn a_call_runs_once_is_recorded_done_and_a_later_delivery_gets_that_result() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    assert_eq!(
        ok(t.call(&agent, "c1", "test_touch", json!({"label": "once"}))
            .await),
        json!({"count": 1})
    );
    let row = t.call_row("c1").unwrap();
    assert_eq!(
        row,
        (
            "done".into(),
            Some(r#"{"count":1}"#.into()),
            None,
            agent.task_id.clone()
        )
    );
    assert_eq!(
        ok(t.call(&agent, "c1", "test_touch", json!({"label": "once"}))
            .await),
        json!({"count": 1})
    );
    assert_eq!(t.tools.touched(), ["once"]);
    // An error is recorded as one too, and given again.
    assert!(
        err(t.call(&agent, "c2", "test_touch", json!({})).await).contains("test_touch needs label")
    );
    assert!(
        err(t
            .call(&agent, "c2", "test_touch", json!({"label": "now right"}))
            .await)
        .contains("test_touch needs label")
    );
    assert_eq!(t.tools.touched(), ["once"]);
}

#[tokio::test]
async fn two_deliveries_of_a_call_racing_run_it_once_and_both_get_its_result() {
    let t = Arc::new(TestMcp::new());
    let agent = t.fake_agent();
    let (t1, a1) = (t.clone(), agent.clone());
    let first =
        tokio::spawn(async move { t1.call(&a1, "c1", "test_block", json!({"key": "k"})).await });
    t.tools.blocked("k").await;
    let (t2, a2) = (t.clone(), agent.clone());
    let second =
        tokio::spawn(async move { t2.call(&a2, "c1", "test_block", json!({"key": "k"})).await });
    assert!(t.calls.is_running("c1"));
    assert_eq!(t.call_row("c1").unwrap().0, "executing");
    t.tools.release("k");
    assert_eq!(ok(first.await.unwrap()), json!({"key": "k"}));
    assert_eq!(ok(second.await.unwrap()), json!({"key": "k"}));
    assert_eq!(t.tools.touched(), ["block:k"]);
    assert!(!t.calls.is_running("c1"));
}

#[tokio::test]
async fn a_client_that_goes_away_doesnt_stop_its_call() {
    let t = Arc::new(TestMcp::new());
    let agent = t.fake_agent();
    let (t1, a1) = (t.clone(), agent.clone());
    let gone =
        tokio::spawn(async move { t1.call(&a1, "c1", "test_block", json!({"key": "k"})).await });
    t.tools.blocked("k").await;
    gone.abort();
    let (t2, a2) = (t.clone(), agent.clone());
    let again =
        tokio::spawn(async move { t2.call(&a2, "c1", "test_block", json!({"key": "k"})).await });
    t.tools.release("k");
    assert_eq!(ok(again.await.unwrap()), json!({"key": "k"}));
    assert_eq!(t.tools.touched(), ["block:k"]);
}

#[tokio::test]
async fn a_call_cut_short_by_a_restart_doesnt_run_again_unless_it_can_safely() {
    let mut t = TestMcp::new();
    let agent = t.fake_agent();
    // The server goes down after the call did what it does, before it recorded that it had.
    let calls = t.calls.clone();
    for (id, tool, key) in [("c1", "test_block", "k"), ("w1", "wait", "w")] {
        let (calls, run) = (calls.clone(), agent.id.clone());
        tokio::spawn(async move {
            calls
                .call(CallInput {
                    call_id: id.into(),
                    run,
                    server: "huntaway".into(),
                    tool: tool.into(),
                    args: json!({"key": key}),
                    answer: None,
                })
                .await
        });
    }
    t.tools.blocked("k").await;
    t.tools.blocked("w").await;
    t.restart();
    assert_eq!(
        (t.call_row("c1").unwrap().0, t.call_row("w1").unwrap().0),
        ("executing".into(), "executing".into())
    );
    // The agent retries the calls with their ids once the server is back.
    let e = err(t
        .call(&agent, "c1", "test_block", json!({"key": "k"}))
        .await);
    assert!(
        e.starts_with("This test_block call was interrupted (the board's server restarted while it ran), so it isn't run again"),
        "{e}"
    );
    assert!(e.contains("may or may not have taken effect"));
    assert_eq!(t.tools.touched(), ["block:k"]);
    assert_eq!(t.call_row("c1").unwrap().0, "done");
    // `wait` picks up where it was.
    t.tools.release("w");
    assert_eq!(
        ok(t.call(&agent, "w1", "wait", json!({"key": "w"})).await),
        json!({"key": "w"})
    );
}

#[tokio::test]
async fn a_call_cut_short_while_an_approval_rules_prompt_was_pending_runs_again() {
    let mut t = TestMcp::new();
    let agent = t.fake_agent();
    let (calls, run) = (t.calls.clone(), agent.id.clone());
    tokio::spawn(async move {
        calls
            .call(CallInput {
                call_id: "c1".into(),
                run,
                server: "huntaway".into(),
                tool: "test_block".into(),
                args: json!({"key": "k"}),
                answer: None,
            })
            .await
    });
    t.tools.blocked("k").await;
    t.restart();
    t.exec(
        "INSERT INTO permission_requests (id, task_id, write_no, tool_name, input, status, kind, call_id, rule, created_at)
         VALUES ('r1', ?1, 0, 'mcp__huntaway__test_block', '{}', 'pending', 'tool', 'c1', 'mcp__huntaway', '2026-11-12T00:00:00.000Z')",
        &[&agent.task_id],
    );
    t.tools.release("k");
    assert_eq!(
        ok(t.call(&agent, "c1", "test_block", json!({"key": "k"}))
            .await),
        json!({"key": "k"})
    );
}

#[tokio::test]
async fn a_call_the_board_cant_record_isnt_run() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    // Recording it fails (a full disk, say), twice.
    t.try_exec("CREATE TRIGGER no_calls BEFORE INSERT ON mcp_calls BEGIN SELECT RAISE(ABORT, 'disk full'); END").unwrap();
    for _ in 0..2 {
        let e = err(t
            .call(&agent, "c1", "test_touch", json!({"label": "child"}))
            .await);
        assert!(
            e.starts_with(
                "The board couldn't record this test_touch call, so it wasn't run (call it again)"
            ) && e.contains("disk full"),
            "{e}"
        );
    }
    assert!(t.tools.touched().is_empty());
    // So does finding out whether it ran.
    t.try_exec("DROP TRIGGER no_calls").unwrap();
    t.try_exec("ALTER TABLE mcp_calls RENAME TO calls").unwrap();
    assert!(
        err(t
            .call(&agent, "c1", "test_touch", json!({"label": "child"}))
            .await)
        .contains("couldn't record")
    );
    assert!(t.tools.touched().is_empty());
    t.try_exec("ALTER TABLE calls RENAME TO mcp_calls").unwrap();
    ok(
        t.call(&agent, "c1", "test_touch", json!({"label": "child"}))
            .await,
    );
    assert_eq!(t.tools.touched(), ["child"]);
}

#[tokio::test]
async fn a_guessed_argument_name_says_what_the_tool_takes() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    let e = |r| err(r);
    assert_eq!(
        e(t.call(&agent, "c1", "test_echo", json!({"txt": "a"})).await),
        format!("test_echo has no argument \"txt\"; its arguments are n, text. {HINT}")
    );
    assert_eq!(
        e(t.call(&agent, "c2", "test_echo", json!({})).await),
        format!("test_echo needs text (its arguments are n, text). {HINT}")
    );
    assert_eq!(
        e(t.call(&agent, "c3", "test_echo", json!({"text": ""})).await),
        format!("test_echo needs text (its arguments are n, text). {HINT}")
    );
    assert_eq!(
        e(t.call(&agent, "c4", "test_echo", Value::Null).await),
        format!("test_echo needs text (its arguments are n, text). {HINT}")
    );
    assert_eq!(
        e(t.call(&agent, "c5", "test_echo", json!(["a"])).await),
        "test_echo's arguments must be an object"
    );
    assert_eq!(
        e(t.call(&agent, "c6", "test_echo", json!({"text": 5})).await),
        "test_echo's arguments don't fit its schema: Expected string\n  at [\"text\"]"
    );
    // `host` picks a linked host, whatever the tool: this host's own name is here, and one it doesn't link is refused.
    assert_eq!(
        ok(t.call(
            &agent,
            "c7",
            "test_echo",
            json!({"text": "a", "host": HOST_NAME.to_uppercase()})
        )
        .await),
        json!({"text": "a", "task": agent.task_id, "profile": "p", "mode": "default"})
    );
    assert_eq!(
        e(t.call(
            &agent,
            "c7b",
            "test_echo",
            json!({"text": "a", "host": "elsewhere"})
        )
        .await),
        "no linked host named elsewhere"
    );
    assert_eq!(
        e(t.call(&agent, "c8", "no_such_tool", json!({})).await),
        "unknown tool no_such_tool"
    );
    // A tool that dies is an error for the agent, recorded as the call's answer.
    assert!(
        e(t.call(&agent, "c9", "test_echo", json!({"text": "die"}))
            .await)
        .contains("The board failed running test_echo")
    );
    assert_eq!(t.call_row("c9").unwrap().0, "done");
}

#[tokio::test]
async fn a_run_the_board_has_ended_gets_nothing_done_nor_does_one_it_never_had() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    // Its shim vanished and the board ended it, but its agent still calls.
    t.runs.end(&agent.id, "2026-11-12T01:00:00.000Z").unwrap();
    for (id, tool, args) in [
        ("c1", "test_touch", json!({"label": "x"})),
        ("c2", "test_echo", json!({"text": "x"})),
        ("c3", "no_such_tool", json!({})),
    ] {
        assert_eq!(err(t.call(&agent, id, tool, args).await), run_ended(tool));
    }
    assert!(t.tools.touched().is_empty());
    let unknown = t
        .calls
        .call(CallInput {
            call_id: "c4".into(),
            run: "no-such-run".into(),
            server: "huntaway".into(),
            tool: "test_echo".into(),
            args: json!({"text": "x"}),
            answer: None,
        })
        .await;
    assert_eq!(err(unknown), "unknown run");
}

#[tokio::test]
async fn a_reviewer_can_only_call_the_reviewers_tools_whatever_its_tool_list_offers() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    t.exec(
        "UPDATE tasks SET kind = 'review' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert_eq!(
        err(t
            .call(&agent, "c1", "test_touch", json!({"label": "x"}))
            .await),
        "test_touch isn't available to reviewers: they can only read the board and submit_review"
    );
    assert!(t.tools.touched().is_empty());
    assert_eq!(
        ok(t.call(&agent, "c2", "test_echo", json!({"text": "read"}))
            .await)["text"],
        "read"
    );
    ok(t.call(&agent, "c3", "submit_test_review", json!({})).await);
    // A task's own agent keeps them all, but not the reviewers' own.
    let own = t.fake_agent();
    ok(t.call(&own, "c4", "test_touch", json!({"label": "own"}))
        .await);
    assert_eq!(t.tools.touched(), ["own"]);
}

#[tokio::test]
async fn a_thread_in_plan_mode_only_calls_the_planning_tools_by_its_mode_at_the_call() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    let refused = "test_touch isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only read the board, wait and request_user_input";
    t.exec(
        "UPDATE tasks SET permission_mode = 'plan' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert_eq!(
        err(t
            .call(&agent, "c1", "test_touch", json!({"label": "x"}))
            .await),
        refused
    );
    assert_eq!(
        ok(t.call(&agent, "c2", "test_echo", json!({"text": "read"}))
            .await)["mode"],
        "plan"
    );
    // Its plan approved, it carries on in another mode with them all.
    t.exec(
        "UPDATE tasks SET permission_mode = NULL WHERE id = ?1",
        &[&agent.task_id],
    );
    ok(
        t.call(&agent, "c3", "test_touch", json!({"label": "after"}))
            .await,
    );
    // As does a thread that inherits plan mode from its project, or from the host's default.
    t.exec(
        "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, permission_mode, created_at)
         VALUES ('proj', 'p', 'Proj', 'PRO', '/tmp/x', '/tmp/s', '/tmp/w', 'plan', '2026-11-12T00:00:00.000Z')",
        &[],
    );
    t.exec(
        "UPDATE tasks SET project_id = 'proj' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert_eq!(
        err(t
            .call(&agent, "c4", "test_touch", json!({"label": "x"}))
            .await),
        refused
    );
    t.exec("UPDATE projects SET permission_mode = NULL", &[]);
    t.exec(
        "INSERT INTO settings (key, value) VALUES ('default_permission_mode', 'plan')",
        &[],
    );
    assert_eq!(
        err(t
            .call(&agent, "c5", "test_touch", json!({"label": "x"}))
            .await),
        refused
    );
    assert_eq!(t.tools.touched(), ["after"]);
}

/// Hooks that record what they are asked: the calls that ended a wait, the asks (allowed unless `deny`), the
/// cancelled calls.
pub struct Recording {
    pub seen: Mutex<Vec<String>>,
    pub deny: bool,
}

impl McpHooks for Recording {
    fn call_made<'a>(&'a self, caller: &'a Caller) -> BoxFuture<'a, ()> {
        self.seen
            .lock()
            .unwrap()
            .push(format!("made:{}", caller.call_id));
        Box::pin(async {})
    }

    fn ask_rule<'a>(
        &'a self,
        caller: &'a Caller,
        name: &'a str,
        input: &'a Value,
        _rule: Option<&'a Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        self.seen
            .lock()
            .unwrap()
            .push(format!("ask:{}:{name}", caller.call_id));
        let deny = self.deny;
        Box::pin(async move {
            if deny {
                Err(ToolError::other("The user denied this action."))
            } else {
                Ok(input.clone())
            }
        })
    }

    fn cancelled<'a>(&'a self, _run: &'a Run, call: &'a str) -> BoxFuture<'a, ()> {
        self.seen.lock().unwrap().push(format!("cancelled:{call}"));
        Box::pin(async {})
    }
}

#[tokio::test]
async fn any_call_but_wait_ends_the_runs_wait() {
    let hooks = Arc::new(Recording {
        seen: Mutex::new(vec![]),
        deny: false,
    });
    let t = TestMcp::with(hooks.clone(), Arc::new(NoRules));
    let agent = t.fake_agent();
    ok(t.call(&agent, "c1", "test_echo", json!({"text": "x"}))
        .await);
    t.tools.release("w");
    ok(t.call(&agent, "w1", "wait", json!({"key": "w"})).await);
    // Nor a call refused before it got that far.
    err(t.call(&agent, "c2", "test_echo", json!({})).await);
    assert_eq!(*hooks.seen.lock().unwrap(), ["made:c1"]);
}

/// Rules for the assistant's threads, by tool name: what `decideBoardTool` gives once R4.5 reads a profile's rules.
struct AssistantRules(Vec<(&'static str, Decision)>, Mutex<Vec<String>>);

impl Rules for AssistantRules {
    fn decide_board_tool(
        &self,
        task: &TaskRow,
        tool: &str,
    ) -> Result<Option<(String, Rule)>, ToolError> {
        if task.task_type.map(|t| t.as_str()) != Some("assistant") {
            return Ok(None);
        }
        let name = format!("mcp__huntaway__{tool}");
        Ok(self.0.iter().find(|(t, _)| *t == tool).map(|(_, d)| {
            (
                name.clone(),
                Rule {
                    tool: name.clone(),
                    decision: *d,
                },
            )
        }))
    }

    fn record_blocked(&self, _task: &TaskRow, name: &str, _input: &Value, _rule: &Rule) {
        self.1.lock().unwrap().push(name.to_owned());
    }
}

#[tokio::test]
async fn the_assistants_rules_can_refuse_a_board_tool_or_make_it_ask_first_whatever_its_mode() {
    let hooks = Arc::new(Recording {
        seen: Mutex::new(vec![]),
        deny: false,
    });
    let rules = Arc::new(AssistantRules(
        vec![("test_touch", Decision::Never), ("wait", Decision::Ask)],
        Mutex::new(vec![]),
    ));
    let t = TestMcp::with(hooks.clone(), rules.clone());
    let agent = t.fake_agent();
    t.exec("UPDATE tasks SET task_type = 'assistant', permission_mode = 'bypassPermissions' WHERE id = ?1", &[&agent.task_id]);
    // Never: refused without asking, and logged.
    let e = err(t
        .call(&agent, "c1", "test_touch", json!({"label": "x"}))
        .await);
    assert!(e.starts_with(BLOCKED), "{e}");
    assert!(t.tools.touched().is_empty());
    assert_eq!(*rules.1.lock().unwrap(), ["mcp__huntaway__test_touch"]);
    // Ask: the user is asked (here, allowed), `wait` included.
    t.tools.release("w");
    ok(t.call(&agent, "w1", "wait", json!({"key": "w"})).await);
    let asks: Vec<String> = hooks
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.starts_with("ask:"))
        .cloned()
        .collect();
    assert_eq!(asks, ["ask:w1:mcp__huntaway__wait"]);
    // Other tools are as they were; rules hold for the assistant only.
    ok(t.call(&agent, "c2", "test_echo", json!({"text": "x"}))
        .await);
    let other = t.fake_agent();
    ok(t.call(&other, "c4", "test_touch", json!({"label": "x"}))
        .await);
}

#[tokio::test]
async fn an_ask_no_one_can_answer_yet_refuses_the_call() {
    let rules = Arc::new(AssistantRules(
        vec![("test_touch", Decision::Ask)],
        Mutex::new(vec![]),
    ));
    let t = TestMcp::with(Arc::new(huntaway_mcp::hooks::NoHooks), rules);
    let agent = t.fake_agent();
    t.exec(
        "UPDATE tasks SET task_type = 'assistant' WHERE id = ?1",
        &[&agent.task_id],
    );
    assert!(
        err(t
            .call(&agent, "c1", "test_touch", json!({"label": "x"}))
            .await)
        .contains("can't ask the user yet")
    );
    assert!(t.tools.touched().is_empty());
}

#[tokio::test]
async fn the_assistants_board_calls_are_held_to_its_profiles_rules() {
    let t = TestMcp::new();
    let rules = huntaway_mcp::hooks::ApprovalRulesOf {
        rules: Arc::new(huntaway_runs::permissions::rules::ApprovalRules::new(
            t.db.clone(),
        )),
    };
    let agent = t.fake_agent();
    t.exec(
        "UPDATE tasks SET task_type = 'assistant' WHERE id = ?1",
        &[&agent.task_id],
    );
    let task =
        t.db.read(|c| huntaway_store::rows::task::get(c, &agent.task_id))
            .unwrap()
            .unwrap();
    // The defaults are for the Google server: the board's tools are free.
    assert_eq!(rules.decide_board_tool(&task, "list_tasks").unwrap(), None);
    t.exec(
        "UPDATE profiles SET approval_rules = '{\"rules\":[{\"tool\":\"mcp__issue_agent__list_*\",\"decision\":\"never\"}],\"expiry_minutes\":30}' WHERE id = ?1",
        &[&task.profile_id],
    );
    let (name, rule) = rules
        .decide_board_tool(&task, "list_tasks")
        .unwrap()
        .unwrap();
    assert_eq!(
        (name.as_str(), rule.tool.as_str()),
        ("mcp__issue_agent__list_tasks", "mcp__issue_agent__list_*")
    );
    // Another thread of the profile isn't the assistant's: no rules hold for it.
    let other = t.fake_agent();
    let task =
        t.db.read(|c| huntaway_store::rows::task::get(c, &other.task_id))
            .unwrap()
            .unwrap();
    assert_eq!(rules.decide_board_tool(&task, "list_tasks").unwrap(), None);
}

#[tokio::test]
async fn calls_are_pruned_an_hour_after_their_run_ended_a_batch_at_a_time() {
    let t = TestMcp::new();
    let agent = t.fake_agent();
    let ended = t.fake_agent();
    let old = "2020-01-01T00:00:00.000Z";
    t.runs.end(&ended.id, old).unwrap();
    let insert = |id: &str, run: &str| {
        t.exec(
            "INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at) VALUES (?1, ?2, '', 'test_echo', '{}', 'done', ?3)",
            &[&id, &run, &old],
        )
    };
    insert("live", &agent.id);
    insert("ended", &ended.id);
    for i in 0..=PRUNE_BATCH {
        insert(&format!("gone-{i}"), "no-such-run");
    }
    assert_eq!(t.calls.prune() as i64, PRUNE_BATCH + 2);
    let left: Vec<String> =
        t.db.read(|c| -> rusqlite::Result<_> {
            let mut s = c.prepare("SELECT id FROM mcp_calls")?;
            let rows = s.query_map([], |r| r.get(0))?;
            rows.collect()
        })
        .unwrap();
    assert_eq!(left, ["live"]);
}
