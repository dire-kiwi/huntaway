//! Permission prompts on the board's services (apps/server/src/permissions/Permissions.test.ts, ported case for case),
//! with a task whose run is its live one and a [`RunLink`] that keeps what is written on the run's input and the
//! messages sent. `asking` stands in for the old loop that polled for the row.
//!
//! As the TypeScript's run, a `can_use_tool` line reaches `Permissions` through the runs area's `AgentRequests`
//! (R3.4); here the tests hand it the line ([`Permissions::on_control`]) and its assistant line goes through
//! `ClaudeOutput`, as the follower would. The TypeScript's `TestClock` is a clock the test sets, and the sweeper's pass
//! is `sweep` at that time.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use common::{AT, TestRuns};
use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{PermissionAnswer, PermissionDecision, PermissionMode, Task};
use huntaway_protocol::thread::Item;
use huntaway_runs::Run;
use huntaway_runs::output::BoxFuture;
use huntaway_runs::permissions::questions::Questions;
use huntaway_runs::permissions::rules::ApprovalRules;
use huntaway_runs::permissions::user_messages::UserMessages;
use huntaway_runs::permissions::{
    AnswerError, Asker, DONT_ASK_DENIAL, Decision, EXPIRED, EXPIRED_UNANSWERED, ExpireScope,
    Permissions, PromptKind, RunLink, SKIPPED, ToolUse, prompt_call_id,
};
use huntaway_runs::{NewRun, RunColumns, RunKind, RunPhase};
use huntaway_shared::approval_rules::blocked_reason;
use huntaway_store::datadir::DataDir;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::{Threads, UserMessageMeta};
use serde_json::{Value, json};
use tokio::sync::Notify;

/// The runs area as these tests have it: what is written on each run's input, and the messages sent.
#[derive(Default)]
struct FakeRuns {
    inputs: Mutex<HashMap<String, Vec<Value>>>,
    written: Notify,
    threads: Mutex<Option<Arc<Threads>>>,
    db: Mutex<Option<Arc<Db>>>,
}

impl FakeRuns {
    fn responses(&self, run: &str) -> Vec<Value> {
        self.inputs
            .lock()
            .unwrap()
            .get(run)
            .cloned()
            .unwrap_or_default()
    }
}

impl RunLink for FakeRuns {
    fn respond<'a>(&'a self, run: &'a Run, response: Value) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            self.inputs
                .lock()
                .unwrap()
                .entry(run.id.clone())
                .or_default()
                .push(response);
            self.written.notify_waiters();
            true
        })
    }

    fn send<'a>(
        &'a self,
        task: &'a str,
        text: &'a str,
        _queue: bool,
    ) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async move {
            let threads = self.threads.lock().unwrap().clone().unwrap();
            threads
                .user_message(task, text, &UserMessageMeta::default())
                .map_err(|e| Fail::Defect(e.to_string()))?;
            let db = self.db.lock().unwrap().clone().unwrap();
            db.read(|c| huntaway_board::tasks::repo::load(c, task))
        })
    }
}

struct T {
    runs: TestRuns,
    db: Arc<Db>,
    threads: Arc<Threads>,
    rules: Arc<ApprovalRules>,
    permissions: Arc<Permissions>,
    link: Arc<FakeRuns>,
    data: DataDir,
    now: Arc<Mutex<DateTime<Utc>>>,
    /// Done once, when the permissions next look at the clock: as a prompt is raised, once it was found that it can be.
    meanwhile: Arc<Mutex<Option<Meanwhile>>>,
    tasks: Mutex<usize>,
}

type Meanwhile = Box<dyn FnOnce() + Send>;

impl T {
    fn new() -> T {
        let runs = TestRuns::new();
        let db = runs.db.clone();
        let threads = Arc::new(Threads::new(db.clone(), "boot", Arc::new(NoTaskEvents)));
        let rules = Arc::new(ApprovalRules::new(db.clone()));
        let data = DataDir::at(runs.tmp.path().join("data"));
        std::fs::create_dir_all(&data.root).unwrap();
        let data = DataDir::at(std::fs::canonicalize(&data.root).unwrap());
        // The test clock starts at 0.
        let now = Arc::new(Mutex::new(DateTime::<Utc>::UNIX_EPOCH));
        let clock = now.clone();
        let meanwhile: Arc<Mutex<Option<Meanwhile>>> = Arc::default();
        let then = meanwhile.clone();
        let permissions = Arc::new(
            Permissions::new(
                db.clone(),
                threads.clone(),
                runs.changes.clone(),
                rules.clone(),
                data.clone(),
            )
            .with_clock(Arc::new(move || {
                let first = then.lock().unwrap().take();
                if let Some(f) = first {
                    f();
                }
                *clock.lock().unwrap()
            })),
        );
        let link = Arc::new(FakeRuns::default());
        *link.threads.lock().unwrap() = Some(threads.clone());
        *link.db.lock().unwrap() = Some(db.clone());
        permissions.register(link.clone());
        T {
            runs,
            db,
            threads,
            rules,
            permissions,
            link,
            data,
            now,
            meanwhile,
            tasks: Mutex::new(0),
        }
    }

    fn exec(&self, sql: &str, params: &[&dyn rusqlite::ToSql]) {
        self.db
            .tx(|tx| tx.execute(sql, params).map(|_| ()))
            .unwrap();
    }

    /// A running task of profile "p" (its own mode as given), and its live run.
    fn running_task(&self, mode: Option<&str>, task_type: Option<&str>) -> (String, Run) {
        let n = {
            let mut n = self.tasks.lock().unwrap();
            *n += 1;
            *n
        };
        let id = format!("t-{n}");
        self.exec(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
            &[&AT],
        );
        self.exec(
            "INSERT INTO tasks (id, profile_id, number, title, status, running, permission_mode, task_type, last_activity_at, created_at, updated_at)
               VALUES (?1, 'p', ?2, 'A task', 'in_progress', 1, ?3, ?4, ?5, ?5, ?5)",
            &[&id, &(n as i64), &mode, &task_type, &AT],
        );
        (id.clone(), self.live_run(&id))
    }

    fn live_run(&self, task: &str) -> Run {
        let run = self.runs.new_run(task, RunKind::Prompt);
        self.runs
            .repo
            .set_phase(&run.id, RunPhase::Running)
            .unwrap();
        self.runs.repo.get(&run.id).unwrap().unwrap()
    }

    fn set_mode(&self, task: &str, mode: Option<&str>) {
        self.exec(
            "UPDATE tasks SET permission_mode = ?2 WHERE id = ?1",
            &[&task, &mode],
        );
    }

    fn task(&self, id: &str) -> Task {
        self.db
            .read(|c| huntaway_board::tasks::repo::load(c, id))
            .unwrap()
    }

    fn row(&self, id: &str) -> huntaway_runs::permissions::PromptRow {
        self.db
            .read(|c| huntaway_store::rows::permission::get(c, id))
            .unwrap()
            .unwrap()
    }

    /// The card data the thread's request carries.
    fn card(&self, task: &str, id: &str) -> serde_json::Map<String, Value> {
        let r = self
            .db
            .read(|c| huntaway_threads::store::request(c, task, id))
            .unwrap()
            .unwrap();
        let v = serde_json::to_value(&r.request).unwrap();
        v["metadata"].as_object().cloned().unwrap_or_default()
    }

    fn request(&self, task: &str, id: &str) -> Value {
        let r = self
            .db
            .read(|c| huntaway_threads::store::request(c, task, id))
            .unwrap()
            .unwrap();
        serde_json::to_value(&r.request).unwrap()
    }

    fn said(&self, task: &str) -> Vec<String> {
        self.threads
            .stored(task)
            .unwrap()
            .entries
            .into_iter()
            .filter_map(|e| match e.item {
                Item::UserMessage(u) => Some(u.text),
                _ => None,
            })
            .collect()
    }

    /// Asks about `tool` as call `call` of the run, and waits until it is waiting on the user.
    async fn asked(&self, run: &Run, call: &str, tool: &str, input: Value) -> Asked {
        let permissions = self.permissions.clone();
        let asker = Asker::new(run.clone(), call);
        let u = ToolUse::new(tool, input);
        let mut told = tokio::spawn(async move { permissions.ask(&asker, &u).await.unwrap() });
        // (A prompt decided before it waits ends the test with what it decided.)
        let id = tokio::select! {
            id = self.permissions.asking(call) => id,
            d = &mut told => panic!("decided without asking {call}: {d:?}"),
        };
        Asked { id, told }
    }

    /// What a prompt asked straight away (decided without the user).
    async fn decided(&self, run: &Run, call: &str, tool: &str, input: Value) -> Decision {
        self.permissions
            .ask(&Asker::new(run.clone(), call), &ToolUse::new(tool, input))
            .await
            .unwrap()
    }

    async fn answer(&self, id: &str, a: Value) -> Result<&'static str, AnswerError> {
        let a: PermissionAnswer = serde_json::from_value(a).unwrap();
        self.permissions.answer(id, &a, "user").await
    }

    async fn tag(&self, id: &str, a: Value) -> &'static str {
        self.answer(id, a).await.unwrap_err().tag()
    }

    /// The task's assistant with `rules` (where the rules hold).
    fn assistant(&self, rules: &[(&str, &str)], mode: &str) -> (String, Run) {
        let made = self.running_task(Some(mode), Some("assistant"));
        let update = json!({
            "rules": rules.iter().map(|(t, d)| json!({"tool": t, "decision": d})).collect::<Vec<_>>(),
            "expiry_minutes": 30,
        });
        self.rules
            .set("p", &serde_json::from_value(update).unwrap())
            .unwrap();
        made
    }

    fn log(&self) -> Vec<(String, String, String, Option<String>)> {
        let mut out: Vec<_> = self
            .rules
            .log("p", None)
            .unwrap()
            .into_iter()
            .map(|a| {
                let v = serde_json::to_value(&a).unwrap();
                (
                    a.tool_name,
                    v["decision"].as_str().unwrap().to_owned(),
                    v["outcome"].as_str().unwrap().to_owned(),
                    v["answered_by"].as_str().map(str::to_owned),
                )
            })
            .collect();
        out.reverse();
        out
    }

    /// The run's turn was started by an automation (`routine`) or by the user.
    fn turn_by(&self, task: &str, run: &Run, routine: bool) -> Run {
        let n = self
            .threads
            .user_message(
                task,
                "check the mail",
                &UserMessageMeta {
                    routine,
                    ..Default::default()
                },
            )
            .unwrap();
        self.runs
            .repo
            .update(
                &run.id,
                &RunColumns {
                    write_no: Some(Some(n)),
                    ..Default::default()
                },
            )
            .unwrap();
        self.runs.repo.get(&run.id).unwrap().unwrap()
    }

    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }

    fn sweep(&self) -> usize {
        let at = huntaway_store::columns::timestamp(*self.now.lock().unwrap());
        self.permissions.sweep(&at).unwrap()
    }

    /// The control responses on the run's input.
    fn responses(&self, run: &Run) -> Vec<Value> {
        self.link.responses(&run.id)
    }

    async fn output(&self, run: &Run, line: Value) {
        self.permissions.spawn_control(run.clone(), line);
    }

    async fn waiting_on(&self, run: &Run, request: &str) -> String {
        self.permissions
            .asking(&prompt_call_id(&run.id, request))
            .await
    }

    async fn answered_on(&self, run: &Run, request: &str) {
        self.permissions
            .settled(&prompt_call_id(&run.id, request))
            .await
    }

    /// The request on the run's output is done with, without the user having been asked. (What was put in the
    /// background begins when this yields, on the test's one thread.)
    async fn done_unasked(&self, run: &Run, request: &str) {
        tokio::task::yield_now().await;
        tokio::select! {
            biased;
            id = self.waiting_on(run, request) => panic!("{request} asks the user: {id}"),
            () = self.answered_on(run, request) => {}
        }
    }

    fn meanwhile(&self, f: impl FnOnce() + Send + 'static) {
        *self.meanwhile.lock().unwrap() = Some(Box::new(f));
    }

    /// No prompt was raised, and the task is as it was.
    fn unasked(&self, task: &str) {
        let rows: i64 = self
            .db
            .read(|c| c.query_row("SELECT COUNT(*) FROM permission_requests", [], |r| r.get(0)))
            .unwrap();
        assert_eq!(rows, 0);
        assert!(self.threads.stored(task).unwrap().requests.is_empty());
        let row = self.task(task);
        assert_eq!(
            (status(&row), row.attention_reason),
            ("in_progress".into(), None)
        );
    }

    fn pending(&self) -> usize {
        self.permissions.pending(None, None).unwrap().len()
    }
}

struct Asked {
    id: String,
    told: tokio::task::JoinHandle<Decision>,
}

fn deny(m: &str) -> Decision {
    Decision::Deny { message: m.into() }
}

fn allow(v: Value) -> Decision {
    Decision::Allow {
        updated_input: v,
        updated_permissions: None,
    }
}

fn can_use_tool(request: &str, tool: &str, input: Value, tool_use_id: Option<&str>) -> Value {
    let id = tool_use_id.map_or_else(|| format!("toolu_{request}"), str::to_owned);
    json!({
        "type": "control_request",
        "request_id": request,
        "request": { "subtype": "can_use_tool", "tool_name": tool, "input": input, "tool_use_id": id },
    })
}

fn two_questions() -> Value {
    json!({
        "questions": [
            { "question": "Which season?", "header": "Season", "multiSelect": false, "options": [{ "label": "Summer", "description": "Warm" }, { "label": "Winter" }] },
            { "question": "Which pets?", "header": "Pets", "multiSelect": true, "options": [{ "label": "Cats" }, { "label": "Dogs" }, { "label": "Birds" }] },
        ],
    })
}

fn status(t: &Task) -> String {
    serde_json::to_value(t.status)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

// ---------- Permissions ----------

#[tokio::test]
async fn answers_to_claudes_questions_go_back_as_its_tool_takes_them() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let p = t
        .asked(&run, "c1", "AskUserQuestion", two_questions())
        .await;
    // The task says what it's waiting for: a question, not a permission.
    let row = t.task(&task);
    assert_eq!(
        (status(&row), row.attention_reason.as_deref()),
        (
            "needs_attention".into(),
            Some("Which season? (and 1 more question)")
        )
    );
    // Answers are checked against the questions.
    assert_eq!(
        t.tag(&p.id, json!({"decision": "allow", "answers": [["Summer"]]}))
            .await,
        "Invalid"
    );
    assert_eq!(
        t.tag(
            &p.id,
            json!({"decision": "allow", "answers": [["Summer", "Winter"], []]})
        )
        .await,
        "Invalid"
    );
    assert_eq!(
        t.answer(
            &p.id,
            json!({"decision": "allow", "answers": [[" Summer "], ["Cats", "Birds", "a lizard"]]})
        )
        .await
        .unwrap(),
        "allowed"
    );
    let mut updated = two_questions();
    updated["answers"] =
        json!({ "Which season?": "Summer", "Which pets?": "Cats, Birds, a lizard" });
    assert_eq!(p.told.await.unwrap(), allow(updated));
    let shown = t.card(&task, &p.id);
    assert_eq!(
        (shown["status"].clone(), shown["answers"].clone()),
        (
            json!("allowed"),
            json!([["Summer"], ["Cats", "Birds", "a lizard"]])
        )
    );
    let row = t.task(&task);
    assert_eq!(
        (status(&row), row.attention_reason),
        ("in_progress".into(), None)
    );
    // Not as an always-allowed tool.
    assert!(row.auto_allow.is_empty());
}

#[tokio::test]
async fn questions_are_asked_whatever_the_threads_mode_unless_it_asks_nothing() {
    let t = T::new();
    let (task, run) = t.running_task(Some("bypassPermissions"), None);
    // Bypass allows a tool call, but a question is still the user's to answer.
    assert!(
        t.decided(&run, "b", "Bash", json!({"command": "ls"}))
            .await
            .is_allow()
    );
    let question = t.asked(&run, "q", "AskUserQuestion", two_questions()).await;
    t.set_mode(&task, Some("default"));
    let bash = t.asked(&run, "b2", "Bash", json!({})).await;
    // Switching to Bypass settles the tool call, not the question.
    t.set_mode(&task, Some("bypassPermissions"));
    t.permissions.apply_mode(&task).await.unwrap();
    assert!(bash.told.await.unwrap().is_allow());
    assert_eq!(
        (
            t.row(&bash.id).status.as_str(),
            t.row(&question.id).status.as_str()
        ),
        ("allowed", "pending")
    );
    // Don't ask denies it, as it does every prompt.
    t.set_mode(&task, Some("dontAsk"));
    t.permissions.apply_mode(&task).await.unwrap();
    assert_eq!(question.told.await.unwrap(), deny(DONT_ASK_DENIAL));
    assert!(
        !t.decided(&run, "q2", "AskUserQuestion", two_questions())
            .await
            .is_allow()
    );
}

#[tokio::test]
async fn only_the_first_answer_counts_two_at_once_one_wins() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let p = t
        .asked(&run, "c1", "AskUserQuestion", two_questions())
        .await;
    let (a, b) = tokio::join!(
        t.answer(
            &p.id,
            json!({"decision": "allow", "answers": [["Summer"], []]})
        ),
        t.answer(
            &p.id,
            json!({"decision": "allow", "answers": [["Winter"], []]})
        ),
    );
    assert_eq!([&a, &b].iter().filter(|r| r.is_ok()).count(), 1);
    let loser = if a.is_err() { a } else { b };
    assert_eq!(loser.unwrap_err().tag(), "PromptNotPending");
    let Decision::Allow { updated_input, .. } = p.told.await.unwrap() else {
        panic!("denied")
    };
    let season = updated_input["answers"]["Which season?"].clone();
    assert_eq!(t.card(&task, &p.id)["answers"], json!([[season], []]));
    // Nor can it be denied after.
    assert_eq!(
        t.tag(&p.id, json!({"decision": "deny"})).await,
        "PromptNotPending"
    );
}

#[tokio::test]
async fn an_answer_that_comes_as_the_waiter_registers_is_taken() {
    let t = T::new();
    let (_task, run) = t.running_task(None, None);
    let permissions = t.permissions.clone();
    let asker = Asker::new(run.clone(), "c1");
    let told = tokio::spawn(async move {
        permissions
            .ask(&asker, &ToolUse::new("Bash", json!({"command": "ls"})))
            .await
            .unwrap()
    });
    // Answered the moment it is waited on.
    let id = t.permissions.asking("c1").await;
    t.answer(&id, json!({"decision": "allow"})).await.unwrap();
    assert_eq!(told.await.unwrap(), allow(json!({"command": "ls"})));
    // Delivered again (a restart), the call finds the same prompt and its answer at once.
    assert_eq!(
        t.decided(&run, "c1", "Bash", json!({"command": "ls"}))
            .await,
        allow(json!({"command": "ls"}))
    );
}

#[tokio::test]
async fn an_approved_plan_carries_on_in_the_mode_picked() {
    let t = T::new();
    let (task, run) = t.running_task(Some("plan"), None);
    let plan = json!({ "plan": "# Plan: add a cache\n\n1. Do it", "planFilePath": "/p.md" });
    let p = t.asked(&run, "p1", "ExitPlanMode", plan.clone()).await;
    assert_eq!(
        t.task(&task).attention_reason.as_deref(),
        Some("Plan ready for approval: add a cache")
    );
    // Sent back with feedback.
    assert_eq!(
        t.answer(
            &p.id,
            json!({"decision": "deny", "feedback": " Add tests too. "})
        )
        .await
        .unwrap(),
        "denied"
    );
    let Decision::Deny { message } = p.told.await.unwrap() else {
        panic!("allowed")
    };
    assert!(message.ends_with("Their feedback:\n\nAdd tests too."));
    assert_eq!(t.card(&task, &p.id)["feedback"], "Add tests too.");
    assert_eq!(t.task(&task).permission_mode, Some(PermissionMode::Plan));

    // Approved, into Accept edits: the agent's Claude Code switches to it too.
    let p = t.asked(&run, "p2", "ExitPlanMode", plan.clone()).await;
    assert_eq!(
        t.tag(&p.id, json!({"decision": "allow", "mode": "plan"}))
            .await,
        "Invalid"
    );
    t.answer(&p.id, json!({"decision": "allow", "mode": "acceptEdits"}))
        .await
        .unwrap();
    assert_eq!(
        p.told.await.unwrap().json(),
        json!({
            "behavior": "allow",
            "updatedInput": plan,
            "updatedPermissions": [{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }],
        })
    );
    assert_eq!(
        t.task(&task).permission_mode,
        Some(PermissionMode::AcceptEdits)
    );
    assert_eq!(t.card(&task, &p.id)["mode"], "acceptEdits");

    // Into the thread's default (Ask): its own mode is cleared, and Claude Code goes to Ask by itself.
    t.set_mode(&task, Some("plan"));
    let p = t.asked(&run, "p3", "ExitPlanMode", plan.clone()).await;
    t.answer(&p.id, json!({"decision": "allow", "mode": "default"}))
        .await
        .unwrap();
    assert_eq!(p.told.await.unwrap(), allow(plan.clone()));
    assert_eq!(t.task(&task).permission_mode, None);

    // Without a pick: out of Plan, as before.
    t.set_mode(&task, Some("plan"));
    let p = t.asked(&run, "p4", "ExitPlanMode", plan.clone()).await;
    t.answer(&p.id, json!({"decision": "allow"})).await.unwrap();
    assert!(p.told.await.unwrap().is_allow());
    assert_eq!(t.task(&task).permission_mode, None);
}

#[tokio::test]
async fn approving_a_plan_in_the_threads_own_mode_keeps_it() {
    let t = T::new();
    // Its own mode is Accept edits (the host's default is Ask), and the agent went into plan mode by itself.
    let (task, run) = t.running_task(Some("acceptEdits"), None);
    let plan = json!({ "plan": "Do it" });
    let p = t.asked(&run, "p1", "ExitPlanMode", plan.clone()).await;
    t.answer(&p.id, json!({"decision": "allow", "mode": "acceptEdits"}))
        .await
        .unwrap();
    assert_eq!(
        p.told.await.unwrap().json()["updatedPermissions"],
        json!([{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }])
    );
    assert_eq!(
        t.task(&task).permission_mode,
        Some(PermissionMode::AcceptEdits)
    );
    let p = t.asked(&run, "p2", "ExitPlanMode", plan.clone()).await;
    t.answer(&p.id, json!({"decision": "allow"})).await.unwrap();
    assert_eq!(
        t.task(&task).permission_mode,
        Some(PermissionMode::AcceptEdits)
    );
    // Picking the default is a change back to it.
    let p = t.asked(&run, "p3", "ExitPlanMode", plan.clone()).await;
    t.answer(&p.id, json!({"decision": "allow", "mode": "default"}))
        .await
        .unwrap();
    assert_eq!(t.task(&task).permission_mode, None);
    // A thread set to Ask itself stays so.
    t.set_mode(&task, Some("default"));
    let p = t.asked(&run, "p4", "ExitPlanMode", plan.clone()).await;
    t.answer(&p.id, json!({"decision": "allow", "mode": "default"}))
        .await
        .unwrap();
    assert_eq!(t.task(&task).permission_mode, Some(PermissionMode::Default));
}

/// The run has ended, and the task's agent with it.
fn ended(t: &T, task: &str, run: &Run) {
    t.runs.repo.end(&run.id, AT).unwrap();
    t.exec("UPDATE tasks SET running = 0 WHERE id = ?1", &[&task]);
}

#[tokio::test]
async fn a_question_or_plan_whose_run_ended_is_answered_by_message_a_tool_call_isnt() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let question = t
        .asked(&run, "c1", "AskUserQuestion", two_questions())
        .await;
    let bash = t.asked(&run, "c2", "Bash", json!({"command": "ls"})).await;
    let plan = t
        .asked(&run, "c3", "ExitPlanMode", json!({"plan": "Do it"}))
        .await;
    // Its run ended.
    ended(&t, &task, &run);
    t.permissions
        .expire_for(&ExpireScope::Task(task.clone()))
        .unwrap();
    assert_eq!(question.told.await.unwrap(), deny(EXPIRED));
    assert_eq!(
        t.tag(&bash.id, json!({"decision": "allow"})).await,
        "PromptNotPending"
    );

    assert_eq!(
        t.answer(
            &question.id,
            json!({"decision": "allow", "answers": [["Winter"], ["Dogs"]]})
        )
        .await
        .unwrap(),
        "allowed"
    );
    assert_eq!(
        t.said(&task),
        [
            "My answers to the questions you asked:\n\n- Which season?\n  Winter\n- Which pets?\n  Dogs"
        ]
    );
    let shown = t.card(&task, &question.id);
    assert_eq!(
        (
            shown["status"].clone(),
            shown["late"].clone(),
            shown["answers"].clone()
        ),
        (json!("allowed"), json!(true), json!([["Winter"], ["Dogs"]]))
    );
    assert_eq!(
        t.tag(
            &question.id,
            json!({"decision": "allow", "answers": [["Summer"], []]})
        )
        .await,
        "PromptNotPending"
    );
    // The plan, after the message the answers sent: the conversation has moved on.
    assert_eq!(
        t.tag(
            &plan.id,
            json!({"decision": "allow", "mode": "acceptEdits"})
        )
        .await,
        "PromptMovedOn"
    );
    assert_eq!(t.row(&plan.id).status.as_str(), "expired");
    drop(bash.told);
    drop(plan.told);
}

#[tokio::test]
async fn a_late_plans_approval_leaves_plan_mode_before_its_message_is_sent() {
    let t = T::new();
    let (task, run) = t.running_task(Some("plan"), None);
    let plan = t
        .asked(&run, "p1", "ExitPlanMode", json!({"plan": "Do it"}))
        .await;
    ended(&t, &task, &run);
    t.permissions
        .expire_for(&ExpireScope::Task(task.clone()))
        .unwrap();
    t.answer(
        &plan.id,
        json!({"decision": "allow", "mode": "acceptEdits"}),
    )
    .await
    .unwrap();
    assert_eq!(
        t.task(&task).permission_mode,
        Some(PermissionMode::AcceptEdits)
    );
    assert_eq!(
        t.said(&task),
        ["Your plan is approved: go ahead and implement it."]
    );
    assert_eq!(t.card(&task, &plan.id)["status"], "allowed");
}

#[tokio::test]
async fn a_late_answer_that_cant_be_sent_is_answerable_again() {
    let t = T::new();
    let (task, run) = t.running_task(Some("plan"), None);
    let plan = t
        .asked(&run, "p1", "ExitPlanMode", json!({"plan": "Do it"}))
        .await;
    ended(&t, &task, &run);
    t.permissions
        .expire_for(&ExpireScope::Task(task.clone()))
        .unwrap();
    // No runs area: the message can't be sent.
    t.permissions
        .register(Arc::new(huntaway_runs::permissions::NoRuns));
    assert_eq!(
        t.tag(
            &plan.id,
            json!({"decision": "allow", "mode": "acceptEdits"})
        )
        .await,
        "Fail"
    );
    assert_eq!(t.row(&plan.id).status.as_str(), "expired");
    assert_eq!(t.task(&task).permission_mode, Some(PermissionMode::Plan));
}

#[tokio::test]
async fn lists_pending_prompts_all_or_a_tasks() {
    let t = T::new();
    let (a, a_run) = t.running_task(None, None);
    let (_b, b_run) = t.running_task(None, None);
    let first = t
        .asked(&a_run, "r1", "Bash", json!({"command": "ls"}))
        .await;
    let second = t.asked(&b_run, "r2", "Bash", json!({})).await;
    let third = t.asked(&a_run, "r3", "Bash", json!({})).await;
    t.answer(&third.id, json!({"decision": "allow"}))
        .await
        .unwrap();
    let all: Vec<String> = t
        .permissions
        .pending(None, None)
        .unwrap()
        .into_iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(all, [first.id.clone(), second.id.clone()]);
    let only_a: Vec<(String, String, Value)> = t
        .permissions
        .pending(Some(&a), None)
        .unwrap()
        .into_iter()
        .map(|p| (p.id, p.task_id, p.input))
        .collect();
    assert_eq!(only_a, [(first.id, a, json!({"command": "ls"}))]);
    assert_eq!(t.permissions.pending(None, Some("p")).unwrap().len(), 2);
}

#[tokio::test]
async fn always_allows_the_tool_from_then_on() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let p = t
        .asked(&run, "c1", "Bash", json!({"command": "make"}))
        .await;
    t.answer(&p.id, json!({"decision": "allow_always"}))
        .await
        .unwrap();
    assert!(p.told.await.unwrap().is_allow());
    assert_eq!(t.task(&task).auto_allow, ["Bash"]);
    assert_eq!(
        t.decided(&run, "c2", "Bash", json!({"command": "ls"}))
            .await,
        allow(json!({"command": "ls"}))
    );
}

// ---------- the thread's own folder ----------

#[tokio::test]
async fn a_labelled_tasks_agent_writes_its_own_folder_without_asking_but_not_through_a_link_out_of_it()
 {
    let t = T::new();
    // In a mode that asks before edits, which would otherwise allow them all.
    let (task, run) = t.running_task(Some("default"), None);
    // A group's task (projectless with neither, it would be a scratch task, which owns its folder).
    t.exec(
        "UPDATE tasks SET labels = '[\"plan\"]', group_name = 'Shop' WHERE id = ?1",
        &[&task],
    );
    let d = t.data.documents(&task).display().to_string();
    let root = t.data.root.display().to_string();
    let allowed = async |n: &str, tool: &str, file: String| {
        t.decided(&run, n, tool, json!({ "file_path": file }))
            .await
            .is_allow()
    };
    assert!(allowed("c1", "Write", format!("{d}/plan.html")).await);
    assert!(allowed("c2", "Edit", format!("{d}/notes/a.md")).await);
    // Not own: these ask the user.
    t.asked(
        &run,
        "c3",
        "Bash",
        json!({ "file_path": format!("{d}/plan.html") }),
    )
    .await;
    t.asked(
        &run,
        "c4",
        "Write",
        json!({ "file_path": format!("{d}/../other/plan.html") }),
    )
    .await;
    t.asked(
        &run,
        "c5",
        "Write",
        json!({ "file_path": format!("{root}/x.html") }),
    )
    .await;
    t.asked(&run, "c6", "Write", json!({ "file_path": "plan.html" }))
        .await;
    // Not through a link out of the folder, nor through one to a file that doesn't exist yet.
    std::fs::create_dir_all(&d).unwrap();
    let outside = format!("{root}/elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, format!("{d}/out")).unwrap();
    t.asked(
        &run,
        "c7",
        "Write",
        json!({ "file_path": format!("{d}/out/x.html") }),
    )
    .await;
    std::os::unix::fs::symlink(format!("{outside}/missing.html"), format!("{d}/link.html"))
        .unwrap();
    t.asked(
        &run,
        "c8",
        "Write",
        json!({ "file_path": format!("{d}/link.html") }),
    )
    .await;
    std::os::unix::fs::symlink(format!("{outside}/gone/x"), format!("{d}/deep")).unwrap();
    t.asked(
        &run,
        "c9",
        "Write",
        json!({ "file_path": format!("{d}/deep/y.html") }),
    )
    .await;
    assert!(!std::path::Path::new(&format!("{outside}/missing.html")).exists());
    assert!(allowed("c10", "Write", format!("{d}/new/dir/x.html")).await);
    // A task with no labels (nor a folder of its own) asks.
    let (code, code_run) = t.running_task(Some("default"), None);
    t.exec(
        "UPDATE tasks SET group_name = 'Shop' WHERE id = ?1",
        &[&code],
    );
    let theirs = t.data.documents(&code).display().to_string();
    t.asked(
        &code_run,
        "c11",
        "Write",
        json!({ "file_path": format!("{theirs}/a") }),
    )
    .await;
}

#[tokio::test]
async fn a_learning_subjects_thread_writes_its_own_folder_and_asks_before_writing_the_projects_repository()
 {
    let t = T::new();
    let (task, run) = t.running_task(Some("default"), Some("learning"));
    let root = t.data.root.display().to_string();
    let repo = format!("{root}/repo");
    t.exec(
        "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
           VALUES ('pr', 'p', 'Roadbook', 'RB', ?1, ?2, ?3, ?4)",
        &[&repo, &format!("{repo}/s"), &format!("{repo}/w"), &AT],
    );
    t.exec(
        "UPDATE tasks SET project_id = 'pr', learning_subject_id = 's-1' WHERE id = ?1",
        &[&task],
    );
    let d = t.data.documents(&task).display().to_string();
    assert!(
        t.decided(
            &run,
            "c1",
            "Write",
            json!({ "file_path": format!("{d}/quiz/q1.md") })
        )
        .await
        .is_allow()
    );
    assert!(
        t.decided(
            &run,
            "c2",
            "Edit",
            json!({ "file_path": format!("{d}/notes.md") })
        )
        .await
        .is_allow()
    );
    // The project's repository isn't its own.
    t.asked(
        &run,
        "c3",
        "Write",
        json!({ "file_path": format!("{repo}/src/main.ts") }),
    )
    .await;
}

#[tokio::test]
async fn the_assistant_writes_its_workspace_without_asking_and_only_it() {
    let t = T::new();
    let (task, run) = t.running_task(Some("default"), Some("assistant"));
    t.exec(
        "UPDATE tasks SET work_dir = ?2 WHERE id = ?1",
        &[&task, &format!("assistants/{task}")],
    );
    let root = t.data.root.display().to_string();
    let ws = format!("{root}/assistants/{task}");
    std::fs::create_dir_all(&ws).unwrap();
    assert!(
        t.decided(
            &run,
            "c1",
            "Write",
            json!({ "file_path": format!("{ws}/MEMORY.md") })
        )
        .await
        .is_allow()
    );
    assert!(
        t.decided(
            &run,
            "c2",
            "Write",
            json!({ "file_path": format!("{ws}/memory/2026-11-04.md") })
        )
        .await
        .is_allow()
    );
    // Not another assistant's, nor the folder of all of them.
    t.asked(
        &run,
        "c3",
        "Write",
        json!({ "file_path": format!("{root}/assistants/other/MEMORY.md") }),
    )
    .await;
    t.asked(
        &run,
        "c4",
        "Write",
        json!({ "file_path": format!("{ws}/../x.md") }),
    )
    .await;
}

// ---------- the board's own approvals ----------

#[tokio::test]
async fn the_boards_own_approvals_are_asked_whatever_the_mode_listed_and_give_the_input_approved() {
    let t = T::new();
    let (task, run) = t.running_task(Some("bypassPermissions"), None);
    let input = json!({
        "project": null,
        "task": { "id": task, "key": null, "title": "A task" },
        "delete": { "id": "t-9", "key": "S-9", "title": "Old", "status": "todo", "branch": null, "running": false },
        "delete_branch": false,
        "reason": "It's done elsewhere",
    });
    let permissions = t.permissions.clone();
    let (asker, given) = (Asker::new(run.clone(), "d1"), input.clone());
    let approved = tokio::spawn(async move {
        permissions
            .approve(&asker, PromptKind::DeleteTask, "delete_task", &given)
            .await
            .unwrap()
    });
    let id = t.permissions.asking("d1").await;
    assert_eq!(
        t.task(&task).attention_reason.as_deref(),
        Some("Delete a task?")
    );
    let listed: Vec<Value> = t
        .permissions
        .approvals()
        .unwrap()
        .iter()
        .map(|a| {
            let v = serde_json::to_value(a).unwrap();
            json!([v["request_id"], v["kind"], v["tool_name"], v["status"]])
        })
        .collect();
    assert_eq!(
        listed,
        [json!([id, "delete_task", "delete_task", "pending"])]
    );
    // A retried call finds what it asked.
    assert_eq!(t.permissions.asked("d1").unwrap(), Some(input.clone()));
    // Each is approved on its own: "always" is not kept.
    t.answer(&id, json!({"decision": "allow_always"}))
        .await
        .unwrap();
    assert_eq!(approved.await.unwrap(), Ok(input));
    assert!(t.task(&task).auto_allow.is_empty());
    assert!(t.permissions.approvals().unwrap().is_empty());
    let shown = t.card(&task, &id);
    assert_eq!(
        (shown["kind"].clone(), shown["status"].clone()),
        (json!("delete_task"), json!("allowed"))
    );
}

// ---------- approval rules and expiry ----------

#[tokio::test]
async fn an_ask_rule_asks_the_user_even_in_bypass_and_each_time() {
    let t = T::new();
    let (task, run) = t.assistant(
        &[("mcp__g__send*", "ask"), ("mcp__g__get*", "allow")],
        "bypassPermissions",
    );
    assert!(t.decided(&run, "a", "Bash", json!({})).await.is_allow());
    assert!(
        t.decided(&run, "b", "mcp__g__get_mail", json!({}))
            .await
            .is_allow()
    );
    let input = json!({ "to": "bob@example.com", "subject": "Hi" });
    let p = t.asked(&run, "c", "mcp__g__send_mail", input.clone()).await;
    let shown = t.card(&task, &p.id);
    assert_eq!(
        shown["rule"],
        json!({ "tool": "mcp__g__send*", "decision": "ask" })
    );
    assert_eq!(shown.get("expires_at"), None, "the user started this run");
    // Switching to Bypass (again) doesn't answer it for the user.
    t.permissions.apply_mode(&task).await.unwrap();
    assert_eq!(t.row(&p.id).status.as_str(), "pending");
    let row = |a: &str, b: &str, c: &str, d: Option<&str>| {
        (
            a.to_owned(),
            b.to_owned(),
            c.to_owned(),
            d.map(str::to_owned),
        )
    };
    assert_eq!(t.log(), [row("mcp__g__send_mail", "ask", "pending", None)]);
    // "Always allow" allows it this once: the rule asks next time too.
    t.answer(&p.id, json!({"decision": "allow_always"}))
        .await
        .unwrap();
    assert_eq!(p.told.await.unwrap(), allow(input));
    assert!(t.task(&task).auto_allow.is_empty());
    assert_eq!(
        t.log(),
        [row("mcp__g__send_mail", "ask", "allowed", Some("user"))]
    );
    let again = t
        .asked(
            &run,
            "d",
            "mcp__g__send_mail",
            json!({ "to": "eve@example.com" }),
        )
        .await;
    let a: PermissionAnswer = serde_json::from_value(json!({"decision": "deny"})).unwrap();
    t.permissions.answer(&again.id, &a, "push").await.unwrap();
    assert!(!again.told.await.unwrap().is_allow());
    let latest = serde_json::to_value(&t.rules.log("p", None).unwrap()[0]).unwrap();
    assert_eq!(
        json!([
            latest["outcome"],
            latest["answered_by"],
            latest["summary"],
            latest["request_id"]
        ]),
        json!(["denied", "push", "to: eve@example.com", again.id])
    );
}

#[tokio::test]
async fn a_mail_sent_as_the_user_edited_it() {
    let t = T::new();
    let (task, run) = t.assistant(&[("mcp__google__send*", "ask")], "default");
    let input = json!({ "to": "kim@example.com", "subject": "Invoice", "body": "Paid.", "body_format": "plain" });
    let p = t
        .asked(&run, "c", "mcp__google__send_gmail_message", input.clone())
        .await;
    let mut edited = input.clone();
    edited["to"] = json!("kim@example.org");
    edited["body"] = json!("Paid on Monday.");
    // Only as an allow.
    assert_eq!(
        t.tag(&p.id, json!({"decision": "deny", "input": edited}))
            .await,
        "Invalid"
    );
    t.answer(&p.id, json!({"decision": "allow", "input": edited}))
        .await
        .unwrap();
    assert_eq!(p.told.await.unwrap(), allow(edited.clone()));
    let shown = t.card(&task, &p.id);
    assert_eq!(
        (shown["status"].clone(), shown["edited"].clone()),
        (json!("allowed"), json!(true))
    );
    assert_eq!(t.request(&task, &p.id)["input"], edited);
    let latest = serde_json::to_value(&t.rules.log("p", None).unwrap()[0]).unwrap();
    assert_eq!(
        json!([latest["outcome"], latest["summary"]]),
        json!([
            "allowed",
            "body: Paid on Monday., body_format: plain, subject: Invoice, to: kim@example.org"
        ])
    );
    // The same input as asked isn't an edit.
    let again = t
        .asked(&run, "d", "mcp__google__send_gmail_message", input.clone())
        .await;
    t.answer(&again.id, json!({"decision": "allow", "input": input}))
        .await
        .unwrap();
    assert_eq!(again.told.await.unwrap(), allow(input));
    assert_eq!(t.card(&task, &again.id).get("edited"), None);
}

#[tokio::test]
async fn an_edited_input_is_refused_for_a_question_and_for_a_codex_runs_prompt() {
    let t = T::new();
    let (_task, run) = t.running_task(None, None);
    let q = t.asked(&run, "q", "AskUserQuestion", two_questions()).await;
    assert_eq!(
        t.tag(
            &q.id,
            json!({"decision": "allow", "input": {"questions": []}})
        )
        .await,
        "Invalid"
    );
    let permissions = t.permissions.clone();
    let asker = Asker::new(run.clone(), "x");
    let told = tokio::spawn(async move {
        let u = ToolUse {
            codex: Some(json!({ "id": 7, "method": "mcpServer/elicitation/request" })),
            ..ToolUse::new(
                "mcp__google__send_gmail_message",
                json!({ "message": "Send?", "arguments": { "to": "a@b.c" } }),
            )
        };
        permissions.ask(&asker, &u).await.unwrap()
    });
    let id = t.permissions.asking("x").await;
    assert_eq!(
        t.tag(&id, json!({"decision": "allow", "input": { "message": "Send?", "arguments": { "to": "d@e.f" } }})).await,
        "Invalid"
    );
    t.answer(&id, json!({"decision": "allow"})).await.unwrap();
    assert!(told.await.unwrap().is_allow());
}

#[tokio::test]
async fn never_rules_block_and_dont_ask_denies_what_a_rule_asks() {
    let t = T::new();
    let (task, run) = t.assistant(
        &[("mcp__g__send*", "ask"), ("mcp__g__*delete*", "never")],
        "default",
    );
    assert_eq!(
        t.decided(&run, "a", "mcp__g__delete_mail", json!({ "id": "m1" }))
            .await,
        deny(&blocked_reason("mcp__g__*delete*"))
    );
    t.set_mode(&task, Some("dontAsk"));
    assert_eq!(
        t.decided(&run, "b", "mcp__g__send_mail", json!({})).await,
        deny(DONT_ASK_DENIAL)
    );
    // Neither was asked.
    assert_eq!(t.pending(), 0);
    let row = |a: &str, b: &str, c: &str, d: &str| {
        (a.to_owned(), b.to_owned(), c.to_owned(), Some(d.to_owned()))
    };
    assert_eq!(
        t.log(),
        [
            row("mcp__g__delete_mail", "never", "blocked", "rule"),
            row("mcp__g__send_mail", "ask", "denied", "mode"),
        ]
    );
    // Another thread of the profile isn't the assistant's: its mode decides.
    let (_other, other_run) = t.running_task(Some("bypassPermissions"), None);
    assert!(
        t.decided(&other_run, "c", "mcp__g__delete_mail", json!({}))
            .await
            .is_allow()
    );
}

#[tokio::test]
async fn prompts_from_routine_runs_are_denied_once_they_expire() {
    let t = T::new();
    let (task, run) = t.assistant(&[("mcp__g__send*", "ask")], "default");
    let routine = t.turn_by(&task, &run, true);
    let p = t
        .asked(
            &routine,
            "r1",
            "mcp__g__send_mail",
            json!({ "to": "bob@example.com" }),
        )
        .await;
    // Thirty minutes from when it was asked (the test clock starts at 0).
    let at = t.row(&p.id).expires_at;
    assert_eq!(at.as_deref(), Some("1970-01-01T00:30:00.000Z"));
    assert_eq!(t.card(&task, &p.id)["expires_at"], json!(at));
    // A tool no rule asks about expires too: background work never hangs on a card.
    let bash = t
        .asked(&routine, "r2", "Bash", json!({ "command": "make" }))
        .await;
    assert_eq!(status(&t.task(&task)), "needs_attention");
    // Not before its time; the sweeper denies it once it's past.
    t.advance(Duration::minutes(29));
    assert_eq!(t.sweep(), 0);
    assert_eq!(t.row(&p.id).status.as_str(), "pending");
    t.advance(Duration::minutes(1));
    assert_eq!(t.sweep(), 2);
    assert_eq!(p.told.await.unwrap(), deny(EXPIRED_UNANSWERED));
    assert_eq!(bash.told.await.unwrap(), deny(EXPIRED_UNANSWERED));
    for id in [&p.id, &bash.id] {
        let shown = t.card(&task, id);
        assert_eq!(
            (shown["status"].clone(), shown["note"].clone()),
            (json!("expired"), json!(EXPIRED_UNANSWERED))
        );
    }
    // Back to work, and the log says nobody answered.
    assert_eq!(status(&t.task(&task)), "in_progress");
    assert_eq!(
        t.log(),
        [(
            "mcp__g__send_mail".into(),
            "ask".into(),
            "expired".into(),
            Some("expiry".into())
        )]
    );
    // An answer after that is too late.
    assert_eq!(
        t.tag(&p.id, json!({"decision": "allow"})).await,
        "PromptNotPending"
    );
}

#[tokio::test]
async fn only_routine_runs_prompts_expire_only_if_the_profile_says_so_and_only_in_the_assistants_threads()
 {
    let t = T::new();
    let (task, run) = t.assistant(&[], "default");
    // The user's own turn: it waits for them.
    let mine = t
        .asked(&t.turn_by(&task, &run, false), "u", "Bash", json!({}))
        .await;
    // No expiry set.
    t.rules
        .set(
            "p",
            &serde_json::from_value(json!({ "expiry_minutes": 0 })).unwrap(),
        )
        .unwrap();
    let routine = t
        .asked(&t.turn_by(&task, &run, true), "r", "Bash", json!({}))
        .await;
    // A project task an automation started: the rules, and expiry, are the assistant's.
    let (other, other_run) = t.running_task(None, None);
    let theirs = t
        .asked(&t.turn_by(&other, &other_run, true), "o", "Bash", json!({}))
        .await;
    for p in [&mine, &routine, &theirs] {
        assert_eq!(t.row(&p.id).expires_at, None);
    }
    t.advance(Duration::hours(2));
    t.sweep();
    assert_eq!(t.pending(), 3);
}

#[tokio::test]
async fn a_prompt_a_rule_asked_whose_run_ends_is_logged_as_expired() {
    let t = T::new();
    let (task, run) = t.assistant(&[("mcp__g__send*", "ask")], "default");
    let p = t.asked(&run, "c", "mcp__g__send_mail", json!({})).await;
    t.permissions.expire_for(&ExpireScope::Task(task)).unwrap();
    assert_eq!(p.told.await.unwrap(), deny(EXPIRED));
    assert_eq!(
        t.log(),
        [(
            "mcp__g__send_mail".into(),
            "ask".into(),
            "expired".into(),
            Some("ended".into())
        )]
    );
}

#[tokio::test]
async fn a_prompt_that_expired_while_the_board_was_down_is_denied_when_its_call_comes_again() {
    let t = T::new();
    let (task, run) = t.assistant(&[("mcp__g__send*", "ask")], "default");
    let routine = t.turn_by(&task, &run, true);
    let p = t.asked(&routine, "r", "mcp__g__send_mail", json!({})).await;
    // The board stops: nobody waits on the prompt any more.
    p.told.abort();
    let _ = p.told.await;
    t.advance(Duration::minutes(35));
    // The sweeper's first pass, as the board starts.
    t.sweep();
    assert_eq!(
        t.decided(&routine, "r", "mcp__g__send_mail", json!({}))
            .await,
        deny(EXPIRED_UNANSWERED)
    );
    assert_eq!(
        t.log(),
        [(
            "mcp__g__send_mail".into(),
            "ask".into(),
            "expired".into(),
            Some("expiry".into())
        )]
    );
}

// ---------- Claude's can_use_tool, on the run's output ----------

#[tokio::test]
async fn a_prompt_on_the_output_is_asked_linked_to_its_call_and_answered_on_the_input() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    // The call, as the follower writes it to the thread.
    let output = huntaway_runs::claude::ClaudeOutput::new(
        t.db.clone(),
        t.runs.dir.clone(),
        t.threads.clone(),
        Arc::new(NoTaskEvents),
        Arc::new(huntaway_runs::claude::NoHooks),
    );
    let call = json!({
        "type": "assistant",
        "message": { "id": "m1", "role": "assistant", "content": [{ "type": "tool_use", "id": "toolu_r1", "name": "Bash", "input": { "command": "ls" } }] },
    });
    std::fs::create_dir_all(t.runs.dir.folder(&run.id).path).unwrap();
    use huntaway_runs::output::RunOutput;
    output.handle(&run, &call.to_string(), 10).await.unwrap();
    t.output(
        &run,
        can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
    )
    .await;
    let id = t.waiting_on(&run, "r1").await;
    let request = t.request(&task, &id);
    assert_eq!(
        (request["type"].clone(), request["tool_call_id"].clone()),
        (json!("permission"), json!("toolu_r1"))
    );
    t.answer(&id, json!({"decision": "allow"})).await.unwrap();
    t.answered_on(&run, "r1").await;
    assert_eq!(
        t.responses(&run),
        [
            json!({ "subtype": "success", "request_id": "r1", "response": { "behavior": "allow", "updatedInput": { "command": "ls" } } })
        ]
    );
    // Read again (the offset wasn't saved): asked and answered once.
    t.permissions
        .on_control(
            &run,
            &can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
        )
        .await
        .unwrap();
    assert_eq!(t.responses(&run).len(), 1);
}

#[tokio::test]
async fn a_prompt_whose_input_has_a_cut_emoji_is_asked() {
    // Claude Code's line as it writes it, half an emoji in its input (a lone surrogate escape, which serde_json refuses
    // and `JSON.parse` reads): decoded as the follower decodes it, and handed on as the runs area does.
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let raw = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo \ud83d"},"tool_use_id":"toolu_r1"}}"#;
    assert!(serde_json::from_str::<Value>(raw).is_err());
    let Ok(huntaway_agents::claude::ClaudeLine::ControlRequest(line)) =
        huntaway_agents::claude::decode_line(raw)
    else {
        panic!("not a control request");
    };
    t.output(&run, serde_json::to_value(&line).unwrap()).await;
    let id = t.waiting_on(&run, "r1").await;
    let request = t.request(&task, &id);
    assert_eq!(
        (request["type"].clone(), request["tool_call_id"].clone()),
        (json!("permission"), json!("toolu_r1"))
    );
    let [p] = t
        .permissions
        .pending(Some(&task), None)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(p.input, json!({ "command": "echo \u{FFFD}" }));
}

#[tokio::test]
async fn the_threads_mode_now_decides_what_it_asks_and_a_plan_approved_into_a_mode_switches_claude_to_it()
 {
    let t = T::new();
    let (task, run) = t.running_task(Some("bypassPermissions"), None);
    t.permissions
        .on_control(
            &run,
            &can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
        )
        .await
        .unwrap();
    t.set_mode(&task, Some("plan"));
    t.output(
        &run,
        can_use_tool("r2", "ExitPlanMode", json!({ "plan": "Do it" }), None),
    )
    .await;
    let id = t.waiting_on(&run, "r2").await;
    t.answer(&id, json!({"decision": "allow", "mode": "auto"}))
        .await
        .unwrap();
    t.answered_on(&run, "r2").await;
    assert_eq!(
        t.responses(&run),
        [
            json!({ "subtype": "success", "request_id": "r1", "response": { "behavior": "allow", "updatedInput": { "command": "ls" } } }),
            json!({
                "subtype": "success",
                "request_id": "r2",
                "response": { "behavior": "allow", "updatedInput": { "plan": "Do it" }, "updatedPermissions": [{ "type": "setMode", "mode": "auto", "destination": "session" }] },
            }),
        ]
    );
}

#[tokio::test]
async fn a_prompt_claude_cancels_expires_unanswered() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    t.output(
        &run,
        can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
    )
    .await;
    let id = t.waiting_on(&run, "r1").await;
    t.permissions.on_cancel(&run, "r1").unwrap();
    t.answered_on(&run, "r1").await;
    assert_eq!(t.row(&id).status.as_str(), "expired");
    assert!(t.responses(&run).is_empty());
    // Back to work.
    let row = t.task(&task);
    assert_eq!(
        (status(&row), row.attention_reason),
        ("in_progress".into(), None)
    );
}

#[tokio::test]
async fn a_prompt_claude_cancels_before_it_is_raised_is_never_asked() {
    for (tool, input) in [
        ("Bash", json!({ "command": "ls" })),
        ("AskUserQuestion", two_questions()),
        ("ExitPlanMode", json!({ "plan": "Do it" })),
    ] {
        let t = T::new();
        let (task, run) = t.running_task(None, None);
        // Cancelled on the next line, before the request in the background has begun.
        t.output(&run, can_use_tool("r1", tool, input.clone(), None))
            .await;
        t.permissions.on_cancel(&run, "r1").unwrap();
        t.done_unasked(&run, "r1").await;
        t.unasked(&task);
        // And as its prompt is made.
        let (permissions, of) = (t.permissions.clone(), run.clone());
        t.meanwhile(move || permissions.on_cancel(&of, "r2").unwrap());
        t.output(&run, can_use_tool("r2", tool, input.clone(), None))
            .await;
        t.done_unasked(&run, "r2").await;
        t.unasked(&task);
        assert!(t.responses(&run).is_empty());
        // Nothing of either is left: the same request is asked when it comes again.
        t.output(&run, can_use_tool("r2", tool, input, None)).await;
        let id = t.waiting_on(&run, "r2").await;
        assert_eq!(t.row(&id).status.as_str(), "pending");
    }
}

#[tokio::test]
async fn a_prompt_whose_run_ends_as_it_is_raised_is_never_asked() {
    // Its thread idle, or with a later run.
    for later in [false, true] {
        let t = T::new();
        let (task, run) = t.running_task(None, None);
        let (permissions, db, of) = (t.permissions.clone(), t.db.clone(), run.clone());
        let next = later.then(|| NewRun {
            id: "later".into(),
            task_id: task.clone(),
            kind: RunKind::Prompt,
            hops: 0,
            created_at: AT.into(),
        });
        let repo = t.runs.repo.clone();
        t.meanwhile(move || {
            db.tx(|tx| tx.execute("UPDATE runs SET status = 'exited' WHERE id = ?1", [&of.id]))
                .unwrap();
            if let Some(n) = next {
                repo.insert(&n).unwrap();
            }
            permissions.ended(&of, !later).unwrap();
        });
        t.output(
            &run,
            can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
        )
        .await;
        t.done_unasked(&run, "r1").await;
        t.unasked(&task);
        // Told so, on an input still open (an ended run's takes nothing).
        assert_eq!(
            t.responses(&run)[0]["response"],
            deny("this call's run has ended on the board").json()
        );
    }
}

#[tokio::test]
async fn a_board_call_given_up_on_asks_nothing_more_until_it_is_over() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let input = json!({ "project": null, "task": { "id": task, "key": null, "title": "A task" }, "delete": { "id": "t-9" }, "delete_branch": false, "reason": "Done" });
    let asker = Asker::new(run.clone(), "d");
    let approve = async || {
        tokio::select! {
            biased;
            told = t.permissions.approve(&asker, PromptKind::DeleteTask, "delete_task", &input) => told.unwrap(),
            id = t.permissions.asking("d") => panic!("it asks the user: {id}"),
        }
    };
    // As its approval, or an approval rule's question, is made.
    let permissions = t.permissions.clone();
    t.meanwhile(move || permissions.give_up("d").unwrap());
    assert_eq!(approve().await, Err(EXPIRED.to_owned()));
    t.unasked(&task);
    // Before it.
    assert_eq!(approve().await, Err(EXPIRED.to_owned()));
    assert_eq!(
        t.permissions
            .ask_rule(&asker, "mcp__huntaway__delete_task", &input, None)
            .await
            .unwrap(),
        deny(EXPIRED)
    );
    t.unasked(&task);
    t.permissions.call_ended("d");
    // After it: its prompt expires.
    let (permissions, given) = (t.permissions.clone(), asker.clone());
    let asked = input.clone();
    let told = tokio::spawn(async move {
        permissions
            .approve(&given, PromptKind::DeleteTask, "delete_task", &asked)
            .await
            .unwrap()
    });
    let id = t.permissions.asking("d").await;
    t.permissions.give_up("d").unwrap();
    assert_eq!(told.await.unwrap(), Err(EXPIRED.to_owned()));
    assert_eq!(t.row(&id).status.as_str(), "expired");
    assert_eq!(t.pending(), 0);
}

#[tokio::test]
async fn a_runs_end_expires_what_it_asked_its_own_or_its_threads_when_no_later_run_started() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    t.output(
        &run,
        can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
    )
    .await;
    let first = t.waiting_on(&run, "r1").await;
    // A later run of the thread asks too; the first run's end lets only its own prompt go.
    let later = t.live_run(&task);
    t.output(
        &later,
        can_use_tool("r2", "AskUserQuestion", two_questions(), None),
    )
    .await;
    let second = t.waiting_on(&later, "r2").await;
    t.permissions.ended(&run, false).unwrap();
    assert_eq!(
        (
            t.row(&first).status.as_str(),
            t.row(&second).status.as_str()
        ),
        ("expired", "pending")
    );
    t.permissions.ended(&later, true).unwrap();
    assert_eq!(t.row(&second).status.as_str(), "expired");
    // What it asked is told it expired, on an input still open (an ended run's takes nothing): never allowed.
    t.answered_on(&run, "r1").await;
    assert_eq!(
        t.responses(&run),
        [json!({ "subtype": "success", "request_id": "r1", "response": deny(EXPIRED).json() })]
    );
}

#[tokio::test]
async fn after_a_restart_an_open_prompt_is_found_again_and_answered() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    // What a server that stopped left: a prompt on the run's output, answered, whose answer wasn't written.
    t.exec(
        "INSERT INTO permission_requests (id, task_id, write_no, tool_name, input, status, call_id, created_at, run_id, control_id)
           VALUES ('old', ?1, 0, 'Bash', '{\"command\":\"ls\"}', 'allowed', ?2, ?3, ?4, 'r1')",
        &[&task, &prompt_call_id(&run.id, "r1"), &AT, &run.id],
    );
    t.permissions.resume(&run).unwrap();
    // Taken up in the background: waited on until it has answered.
    loop {
        let written = t.link.written.notified();
        if !t.responses(&run).is_empty() {
            break;
        }
        written.await;
    }
    t.answered_on(&run, "r1").await;
    assert_eq!(
        t.responses(&run),
        [
            json!({ "subtype": "success", "request_id": "r1", "response": { "behavior": "allow", "updatedInput": { "command": "ls" } } })
        ]
    );
    assert!(t.row("old").answered);
    // A prompt of a run that has ended expires.
    let (_other, other_run) = t.running_task(None, None);
    t.output(&other_run, can_use_tool("r2", "Bash", json!({}), None))
        .await;
    let stale = t.waiting_on(&other_run, "r2").await;
    t.exec(
        "UPDATE runs SET status = 'exited' WHERE id = ?1",
        &[&other_run.id],
    );
    t.permissions.expire_orphans().unwrap();
    assert_eq!(t.row(&stale).status.as_str(), "expired");
}

// ---------- a message from the user skips what is open ----------

#[tokio::test]
async fn tool_calls_what_a_rule_asked_and_the_boards_approvals_are_skipped_questions_and_plans_wait()
 {
    let t = T::new();
    let (task, run) = t.assistant(&[("mcp__g__send*", "ask")], "default");
    let bash = t
        .asked(&run, "b", "Bash", json!({ "command": "rm -rf build" }))
        .await;
    let ruled = t
        .asked(
            &run,
            "r",
            "mcp__g__send_mail",
            json!({ "to": "bob@example.com" }),
        )
        .await;
    let question = t.asked(&run, "q", "AskUserQuestion", two_questions()).await;
    let plan = t
        .asked(&run, "p", "ExitPlanMode", json!({ "plan": "Do it" }))
        .await;
    let input = json!({ "project": null, "task": { "id": task, "key": null, "title": "A task" }, "delete": { "id": "t-9" }, "delete_branch": false, "reason": "Done" });
    let permissions = t.permissions.clone();
    let asker = Asker::new(run.clone(), "d");
    let approval = tokio::spawn(async move {
        permissions
            .approve(&asker, PromptKind::DeleteTask, "delete_task", &input)
            .await
            .unwrap()
    });
    let deletion = t.permissions.asking("d").await;

    assert_eq!(t.permissions.skip_for(&task).unwrap(), 3);
    // The agent is told it wasn't approved, and to read the message.
    assert_eq!(bash.told.await.unwrap(), deny(SKIPPED));
    assert_eq!(ruled.told.await.unwrap(), deny(SKIPPED));
    assert_eq!(approval.await.unwrap(), Err(SKIPPED.to_owned()));
    for id in [&bash.id, &ruled.id, &deletion] {
        assert_eq!(t.row(id).status.as_str(), "skipped");
        assert_eq!(t.card(&task, id)["status"], "skipped");
        assert_eq!(
            t.request(&task, id)["resolution"],
            json!({ "outcome": "deny", "message": SKIPPED })
        );
    }
    assert!(t.permissions.approvals().unwrap().is_empty());
    // A question and a plan are the user's to answer still.
    assert_eq!(
        (
            t.row(&question.id).status.as_str(),
            t.row(&plan.id).status.as_str()
        ),
        ("pending", "pending")
    );
    // The action log says it was skipped, by the user's message.
    assert_eq!(
        t.log(),
        [(
            "mcp__g__send_mail".into(),
            "ask".into(),
            "skipped".into(),
            Some("message".into())
        )]
    );
    // An answer from another tab comes too late; a second message skips nothing more.
    assert_eq!(
        t.tag(&bash.id, json!({"decision": "allow"})).await,
        "PromptNotPending"
    );
    assert_eq!(t.permissions.skip_for(&task).unwrap(), 0);
    // Still waiting on the question and the plan.
    assert_eq!(status(&t.task(&task)), "needs_attention");
}

#[tokio::test]
async fn an_output_style_alone_skips_nothing_one_with_a_message_after_it_does() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let p = t.asked(&run, "b", "Bash", json!({ "command": "ls" })).await;
    let messages = UserMessages {
        link: t.link.clone(),
        questions: Arc::new(Questions::new(t.db.clone(), t.threads.clone())),
        permissions: t.permissions.clone(),
    };
    messages
        .send(&task, "/output-style Explanatory", false)
        .await
        .unwrap();
    messages.send(&task, "/output-style", false).await.unwrap();
    assert_eq!(t.row(&p.id).status.as_str(), "pending");
    messages
        .send(
            &task,
            "/output-style Explanatory\n\nAttached files:\n- a.png",
            false,
        )
        .await
        .unwrap();
    assert_eq!(p.told.await.unwrap(), deny(SKIPPED));
    assert_eq!(t.row(&p.id).status.as_str(), "skipped");
}

#[tokio::test]
async fn an_answer_and_a_message_at_the_same_moment_only_the_first_settles_it() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let p = t.asked(&run, "b", "Bash", json!({ "command": "ls" })).await;
    let (answered, skipped) = tokio::join!(t.answer(&p.id, json!({"decision": "allow"})), async {
        t.permissions.skip_for(&task).unwrap()
    });
    let state = t.row(&p.id).status;
    let decision = p.told.await.unwrap();
    match answered {
        Ok(_) => assert_eq!(
            (skipped, state.as_str(), decision.is_allow()),
            (0, "allowed", true)
        ),
        Err(e) => {
            assert_eq!(
                (skipped, state.as_str(), decision),
                (1, "skipped", deny(SKIPPED))
            );
            assert_eq!(e.tag(), "PromptNotPending");
        }
    }
    // Back to work either way.
    let row = t.task(&task);
    assert_eq!(
        (status(&row), row.attention_reason),
        ("in_progress".into(), None)
    );
}

#[tokio::test]
async fn a_can_use_tool_prompt_a_subagents_too_is_denied_on_the_runs_input() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    t.output(
        &run,
        can_use_tool("r1", "Bash", json!({ "command": "ls" }), None),
    )
    .await;
    t.output(
        &run,
        can_use_tool(
            "r2",
            "Edit",
            json!({ "file_path": "/x" }),
            Some("toolu_sub"),
        ),
    )
    .await;
    t.waiting_on(&run, "r1").await;
    t.waiting_on(&run, "r2").await;
    assert_eq!(t.permissions.skip_for(&task).unwrap(), 2);
    t.answered_on(&run, "r1").await;
    t.answered_on(&run, "r2").await;
    let mut sent: Vec<(String, Value)> = t
        .responses(&run)
        .into_iter()
        .map(|r| {
            (
                r["request_id"].as_str().unwrap().to_owned(),
                r["response"].clone(),
            )
        })
        .collect();
    sent.sort_by(|a, b| a.0.cmp(&b.0));
    let denied = deny(SKIPPED).json();
    assert_eq!(
        sent,
        [("r1".to_owned(), denied.clone()), ("r2".to_owned(), denied)]
    );
}

#[tokio::test]
async fn a_deleted_tasks_waiters_are_told_it_expired() {
    let t = T::new();
    let (task, run) = t.running_task(None, None);
    let p = t.asked(&run, "c", "Bash", json!({})).await;
    t.exec("DELETE FROM tasks WHERE id = ?1", &[&task]);
    t.permissions.expire_for(&ExpireScope::Task(task)).unwrap();
    assert_eq!(p.told.await.unwrap(), deny(EXPIRED));
    let _ = PermissionDecision::Allow;
}

#[tokio::test]
async fn a_deleted_projects_approvals_expire_and_the_agent_that_asked_is_told() {
    let t = T::new();
    let _watching = t.permissions.spawn_projects_deleted(t.db.events());
    let (_, run) = t.running_task(None, None);
    let mut asked = vec![];
    for (call, project) in [("c1", "gone"), ("c2", "kept")] {
        let (permissions, asker) = (t.permissions.clone(), Asker::new(run.clone(), call));
        let input =
            json!({"project": {"id": project}, "changes": [], "apply": {"setup_script": "make"}});
        asked.push(tokio::spawn(async move {
            permissions
                .approve(&asker, PromptKind::Project, "update_project", &input)
                .await
                .unwrap()
        }));
        t.permissions.asking(call).await;
    }
    // Deleted, from another project's thread than the one that asks.
    t.db.events()
        .emit("project_deleted", [("id".into(), json!("gone"))]);
    // A limit, so that an approval nobody answers fails the test rather than hang it.
    let told = tokio::time::timeout(std::time::Duration::from_secs(20), asked.remove(0));
    let told = told.await.expect("the agent is answered").unwrap();
    assert_eq!(told, Err(EXPIRED.to_owned()));
    assert_eq!(t.pending(), 1, "the other project's still waits");
    asked.remove(0).abort();
}
