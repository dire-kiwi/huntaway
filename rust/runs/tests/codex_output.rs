//! A Codex run's output (runs/codex/output.ts's cases, apps/server/src/runs/codex/output.test.ts): the lines an adapter
//! wrote, handed to the follower's line handler (`AgentOutput`, which sends a run whose folder has `codex.json` to
//! `CodexOutput`) as the follower does, on the board's services: the session and turn written to the task and run, the
//! turn's end closing the input, a line read again adding nothing, Codex's approvals and questions asked as the
//! thread's prompts and answered on the run's input as Codex takes them (and not when Codex stops waiting), and a tool
//! of another namespace answered at once; and the context meter: the thread's token usage (not a child thread's) is the
//! task's context, and a turn's end records it; and the wait its agent is in (`RunWaits`): ended by its own thread's
//! work and its turn's end, a subagent's end recorded on it. Left out with its area: the task documents' edits (HE-122,
//! 6.2).

mod common;

use std::sync::Arc;

use common::{AT, BOOT, TestRuns};
use huntaway_agents::acp::spec::{AcpSpec, spec_from_json};
use huntaway_agents::claude::lines::ControlRequestLine;
use huntaway_agents::context_meter::ContextMeter;
use huntaway_agents::prompts::Prompts;
use huntaway_board::Fail;
use huntaway_protocol::contracts::{PermissionAnswer, Task};
use huntaway_protocol::thread::Item;
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::codex::{AgentOutput, CodexOutput};
use huntaway_runs::hooks::{NoBackground, TurnHooks};
use huntaway_runs::input::RunInput;
use huntaway_runs::output::{BoxFuture, RunOutput};
use huntaway_runs::permissions::codex::{CodexPrompts, codex_answer};
use huntaway_runs::permissions::rules::ApprovalRules;
use huntaway_runs::permissions::{Decision, Permissions, RunLink};
use huntaway_runs::requests::{AgentRequestHandler, AgentRequests, CodexKind};
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::{NewRun, Run, RunKind, RunPhase};
use huntaway_store::datadir::DataDir;
use huntaway_threads::NoTaskEvents;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::{Value, json};

/// What permissions write on a run's input, as the runs area's link does: Codex's answers through `AgentRequests`.
struct Link {
    requests: Arc<AgentRequests>,
    dir: Arc<huntaway_runs::dir::RunDir>,
    /// How many of Codex's answers are written.
    answered: tokio::sync::watch::Sender<usize>,
}

impl RunLink for Link {
    fn respond<'a>(&'a self, run: &'a Run, response: Value) -> BoxFuture<'a, bool> {
        Box::pin(async move { self.requests.respond(&run.id, &response) })
    }

    fn respond_codex<'a>(
        &'a self,
        run: &'a Run,
        ask: &'a Value,
        decision: &'a Decision,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let (id, answer) = codex_answer(ask, decision);
            let written = self.requests.respond_codex(&run.id, &id, &answer);
            self.answered.send_modify(|n| *n += 1);
            written
        })
    }

    fn is_acp(&self, run: &Run) -> bool {
        self.dir.folder(&run.id).is_acp()
    }

    fn acp_spec(&self, run: &Run) -> Option<AcpSpec> {
        spec_from_json(&self.dir.folder(&run.id).acp()?)
    }

    fn send<'a>(&'a self, _: &'a str, _: &'a str, _: bool) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async { Err(Fail::Defect("no messages here".into())) })
    }
}

/// The permissions area as the runs area hands it requests' cancellations (`AgentRequests.cancel`, which Codex's
/// `serverRequest/resolved` is): its prompt expires.
struct Cancels {
    permissions: Arc<Permissions>,
}

impl AgentRequestHandler for Cancels {
    fn handle(
        &self,
        _run: Run,
        _request: ControlRequestLine,
    ) -> huntaway_runs::requests::BoxFuture {
        Box::pin(async {})
    }

    fn cancel(&self, run: Run, request_id: String) -> huntaway_runs::requests::BoxFuture {
        self.permissions.on_cancel(&run, &request_id).unwrap();
        Box::pin(async {})
    }
}

struct Board {
    t: TestRuns,
    threads: Arc<Threads>,
    permissions: Arc<Permissions>,
    output: AgentOutput,
    answered: tokio::sync::watch::Receiver<usize>,
}

impl Board {
    fn new() -> Board {
        let t = TestRuns::new();
        let db = t.db.clone();
        let threads = Arc::new(Threads::new(db.clone(), BOOT, Arc::new(NoTaskEvents)));
        let prompts = Arc::new(Prompts::new(db.clone(), t.tmp.path(), t.tmp.path(), None));
        let background: Arc<dyn huntaway_runs::hooks::Background> = Arc::new(NoBackground);
        let input = RunInput::new(
            db.clone(),
            t.dir.clone(),
            t.shim.clone(),
            threads.clone(),
            prompts,
            background.clone(),
            t.changes.clone(),
        );
        let requests = Arc::new(AgentRequests::new(t.dir.clone()));
        let data = DataDir::at(t.tmp.path().join("data"));
        std::fs::create_dir_all(&data.root).unwrap();
        let permissions = Arc::new(Permissions::new(
            db.clone(),
            threads.clone(),
            t.changes.clone(),
            Arc::new(ApprovalRules::new(db.clone())),
            data,
        ));
        let (answers, answered) = tokio::sync::watch::channel(0);
        permissions.register(Arc::new(Link {
            requests: requests.clone(),
            dir: t.dir.clone(),
            answered: answers,
        }));
        requests.set_permissions(Arc::new(Cancels {
            permissions: permissions.clone(),
        }));
        requests.register_codex(
            CodexKind::Prompt,
            Arc::new(CodexPrompts {
                permissions: permissions.clone(),
            }),
        );
        let hooks = Arc::new(RunHooks {
            input,
            requests,
            turn_hooks: Arc::new(TurnHooks::default()),
            checkpoints: None,
            usage: None,
            meter: Some(ContextMeter::new(
                db.clone(),
                Arc::new(ThreadReaders::new(db.clone())),
            )),
            background,
            db: db.clone(),
            dir: t.dir.clone(),
        });
        let claude = Arc::new(ClaudeOutput::new(
            db.clone(),
            t.dir.clone(),
            threads.clone(),
            Arc::new(NoTaskEvents),
            hooks.clone(),
        ));
        let codex = Arc::new(CodexOutput::new(
            db,
            threads.clone(),
            Arc::new(NoTaskEvents),
            hooks,
            None,
        ));
        let output = AgentOutput::new(claude, codex, t.dir.clone());
        Board {
            t,
            threads,
            permissions,
            output,
            answered,
        }
    }

    /// A fake Codex run: its folder says it's Codex's, it takes input, and its task has no session yet.
    fn codex_agent(&self) -> Run {
        let task = self.t.fake_task();
        let run = self
            .t
            .repo
            .insert(&NewRun {
                id: uuid::Uuid::new_v4().to_string(),
                task_id: task,
                kind: RunKind::Prompt,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.t.repo.set_phase(&run.id, RunPhase::Running).unwrap();
        let folder = self.t.dir.folder(&run.id);
        folder.make().unwrap();
        self.t.dir.write_header(&run.id).unwrap();
        folder.write_prompt("").unwrap();
        std::fs::write(folder.file("out.jsonl"), "").unwrap();
        std::fs::write(
            folder.file("codex.json"),
            r#"{"cwd":"/","approval_policy":"untrusted","approvals_reviewer":"user","sandbox":"read-only"}"#,
        )
        .unwrap();
        folder.create_input().unwrap();
        self.row(&run.id)
    }

    fn row(&self, id: &str) -> Run {
        self.t.repo.get(id).unwrap().unwrap()
    }

    /// The agent writes `lines`, and the handler takes each in turn, as the follower does.
    async fn feed(&self, run: &Run, lines: &[Value]) {
        let texts: Vec<String> = lines.iter().map(Value::to_string).collect();
        self.feed_text(run, &texts).await;
    }

    /// [`Board::feed`], the lines as text.
    async fn feed_text(&self, run: &Run, lines: &[String]) {
        let out = self.t.dir.folder(&run.id).file("out.jsonl");
        for text in lines {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&out).unwrap();
            writeln!(f, "{text}").unwrap();
            let end = std::fs::metadata(&out).unwrap().len();
            self.output
                .handle(&self.row(&run.id), text, end)
                .await
                .unwrap();
        }
    }

    fn input(&self, run: &Run) -> Vec<Value> {
        std::fs::read_to_string(self.t.dir.folder(&run.id).file("input.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn items(&self, task: &str) -> Vec<Item> {
        self.threads
            .stored(task)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.item)
            .collect()
    }

    async fn answer(&self, id: &str, a: Value) {
        let a: PermissionAnswer = serde_json::from_value(a).unwrap();
        self.permissions.answer(id, &a, "user").await.unwrap();
    }
}

fn started() -> Value {
    json!({ "method": "thread/started", "params": { "thread": { "id": "th1" } } })
}

fn turn(lines: Vec<Value>, status: &str) -> Vec<Value> {
    let mut all = vec![
        json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "turn1" } } }),
    ];
    all.extend(lines);
    all.push(json!({ "method": "turn/completed", "params": { "threadId": "th1", "turn": { "id": "turn1", "status": status } } }));
    all
}

fn said(id: &str, text: &str) -> Value {
    json!({ "method": "item/completed", "params": { "threadId": "th1", "item": { "type": "agentMessage", "id": id, "text": text } } })
}

#[tokio::test]
async fn its_session_and_turn_go_on_the_task_and_run_its_items_in_the_thread_and_its_turns_end_closes_the_input()
 {
    let b = Board::new();
    let run = b.codex_agent();
    let mut lines = vec![started()];
    lines.extend(turn(vec![said("m1", "Built.")], "completed"));
    b.feed(&run, &lines).await;
    let task =
        b.t.db
            .read(|c| huntaway_store::rows::task::get(c, &run.task_id))
            .unwrap()
            .unwrap();
    let row = b.row(&run.id);
    assert_eq!(
        (
            task.session_id.as_deref(),
            row.session_id.as_deref(),
            row.agent_at.as_deref(),
            row.saw_result,
            row.between_turns,
            row.result_error.clone()
        ),
        (Some("th1"), Some("th1"), Some("turn1"), true, true, None)
    );
    let kinds: Vec<&str> = b
        .items(&run.task_id)
        .iter()
        .map(|i| match i {
            Item::AssistantMessage(_) => "assistant_message",
            Item::TurnResult(_) => "turn_result",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["assistant_message", "turn_result"]);
    // What the readers say it said last (the old restart case's).
    let readers = ThreadReaders::new(b.t.db.clone());
    assert_eq!(
        readers
            .last_assistant_text(&run.task_id)
            .unwrap()
            .as_deref(),
        Some("Built.")
    );
    assert!(b.t.dir.folder(&run.id).file("input.closed").exists());
}

#[tokio::test]
async fn lines_with_a_cut_emoji_read_as_json_parse_reads_them() {
    // Half an emoji (a lone surrogate escape, which serde_json refuses) in a message, a command's approval and the
    // turn's end: each is taken in, the half read as U+FFFD.
    let b = Board::new();
    let run = b.codex_agent();
    let cut = |v: Value| v.to_string().replace("CUT", r"\ud83d");
    let lines = [
        cut(started()),
        cut(
            json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "turn1" } } }),
        ),
        cut(said("m1", "Built CUT")),
        cut(
            json!({ "method": "item/started", "params": { "threadId": "th1", "item": { "type": "commandExecution", "id": "c1", "command": "/bin/bash -lc 'echo CUT'" } } }),
        ),
        cut(
            json!({ "id": 10, "method": "item/commandExecution/requestApproval", "params": { "threadId": "th1", "itemId": "c1", "command": "/bin/bash -lc 'echo CUT'", "cwd": "/w" } }),
        ),
    ];
    assert!(serde_json::from_str::<Value>(&lines[2]).is_err());
    b.feed_text(&run, &lines).await;
    let call = format!("stdio:{}:codex:10", run.id);
    let id = b.permissions.asking(&call).await;
    let [p] = b
        .permissions
        .pending(Some(&run.task_id), None)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(p.input, json!({ "command": "echo \u{FFFD}", "cwd": "/w" }));
    b.answer(&id, json!({ "decision": "allow" })).await;
    b.permissions.settled(&call).await;
    b.feed_text(
        &run,
        &[cut(
            json!({ "method": "turn/completed", "params": { "threadId": "th1", "turn": { "id": "turn1", "status": "completed", "error": { "message": "CUT" } } } }),
        )],
    )
    .await;
    let row = b.row(&run.id);
    assert!(row.saw_result && row.between_turns);
    let readers = ThreadReaders::new(b.t.db.clone());
    assert_eq!(
        readers
            .last_assistant_text(&run.task_id)
            .unwrap()
            .as_deref(),
        Some("Built \u{FFFD}")
    );
}

#[tokio::test]
async fn a_tool_call_a_thousand_objects_deep_is_recorded_without_overflowing() {
    // An MCP tool call whose arguments nest 1,000 objects, started and completed: decoded, translated and written on
    // this test's 2 MiB stack, a tokio worker's size (a debug build's conversion of a line that deep overflowed it).
    let b = Board::new();
    let run = b.codex_agent();
    let levels = 1000;
    let deep = format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels));
    let call = |method: &str, status: &str| {
        format!(
            r#"{{"method":"{method}","params":{{"threadId":"th1","item":{{"type":"mcpToolCall","id":"t1","server":"docs","tool":"find","arguments":{deep},"status":"{status}"}}}}}}"#
        )
    };
    let lines = [
        started().to_string(),
        json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "turn1" } } })
            .to_string(),
        call("item/started", "inProgress"),
        call("item/completed", "completed"),
    ];
    b.feed_text(&run, &lines).await;
    let data: String =
        b.t.db
            .read(|c| {
                c.query_row(
                    "SELECT data FROM thread_items WHERE task_id = ?1 AND type = 'tool_call'",
                    [&run.task_id],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert!(data.contains(&deep), "the arguments aren't stored whole");
    assert!(data.contains(r#""status":"completed""#), "{}", &data[..300]);
}

#[tokio::test]
async fn a_line_read_again_its_offset_not_saved_adds_nothing_more() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(&run, &[started(), said("m1", "Once.")]).await;
    b.feed(&run, &[said("m1", "Once.")]).await;
    let ids: Vec<String> = b
        .items(&run.task_id)
        .iter()
        .map(|i| i.id().to_owned())
        .collect();
    assert_eq!(ids, ["m1"]);
}

#[tokio::test]
async fn an_approval_on_the_output_is_a_prompt_answered_on_the_input_as_codex_takes_it() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "turn1" } } }),
            json!({ "method": "item/started", "params": { "threadId": "th1", "item": { "type": "commandExecution", "id": "c1", "command": "/bin/bash -lc 'make'" } } }),
            json!({ "id": 10, "method": "item/commandExecution/requestApproval", "params": { "threadId": "th1", "itemId": "c1", "command": "/bin/bash -lc 'make'", "cwd": "/w" } }),
        ],
    )
    .await;
    let call = format!("stdio:{}:codex:10", run.id);
    let id = b.permissions.asking(&call).await;
    let pending = b.permissions.pending(Some(&run.task_id), None).unwrap();
    let asked: Vec<Value> = pending
        .iter()
        .map(|p| json!([p.tool_name, p.input]))
        .collect();
    assert_eq!(asked, [json!(["Bash", { "command": "make", "cwd": "/w" }])]);
    b.answer(&id, json!({ "decision": "allow" })).await;
    b.permissions.settled(&call).await;
    assert_eq!(
        b.input(&run),
        [json!({ "type": "codex_response", "id": 10, "result": { "decision": "accept" } })]
    );
    // The thread's request is for the command's call.
    let stored = b.threads.stored(&run.task_id).unwrap();
    let requests: Vec<Value> = stored
        .requests
        .iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .map(|r| json!([r["type"], r["tool_call_id"], r["resolution"]["outcome"]]))
        .collect();
    assert_eq!(requests, [json!(["permission", "c1", "allow"])]);
}

#[tokio::test]
async fn codexs_questions_are_the_request_user_input_prompt_answered_by_question_id() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "id": "q", "method": "item/tool/requestUserInput", "params": { "threadId": "th1", "itemId": "i1",
                "questions": [{ "id": "colour", "header": "Colour", "question": "Which colour?", "options": [{ "label": "Red" }, { "label": "Blue" }] }] } }),
        ],
    )
    .await;
    let call = format!("stdio:{}:codex:\"q\"", run.id);
    let id = b.permissions.asking(&call).await;
    b.answer(&id, json!({ "decision": "allow", "answers": [["Blue"]] }))
        .await;
    b.permissions.settled(&call).await;
    assert_eq!(
        b.input(&run),
        [
            json!({ "type": "codex_response", "id": "q", "result": { "answers": { "colour": { "answers": ["Blue"] } } } })
        ]
    );
}

#[tokio::test]
async fn a_request_codex_stops_waiting_for_expires_its_prompt_unanswered() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "id": 11, "method": "item/fileChange/requestApproval", "params": { "threadId": "th1", "itemId": "f1" } }),
        ],
    )
    .await;
    let call = format!("stdio:{}:codex:11", run.id);
    b.permissions.asking(&call).await;
    b.feed(
        &run,
        &[json!({ "method": "serverRequest/resolved", "params": { "threadId": "th1", "requestId": 11 } })],
    )
    .await;
    b.permissions.settled(&call).await;
    assert!(
        b.permissions
            .pending(Some(&run.task_id), None)
            .unwrap()
            .is_empty()
    );
    assert!(b.input(&run).is_empty());
}

#[tokio::test]
async fn a_request_codex_stops_waiting_for_on_the_next_line_is_never_asked() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "id": 11, "method": "item/fileChange/requestApproval", "params": { "threadId": "th1", "itemId": "f1" } }),
            json!({ "method": "serverRequest/resolved", "params": { "threadId": "th1", "requestId": 11 } }),
        ],
    )
    .await;
    // What was put in the background begins when this yields, on the test's one thread.
    tokio::task::yield_now().await;
    let call = format!("stdio:{}:codex:11", run.id);
    tokio::select! {
        biased;
        id = b.permissions.asking(&call) => panic!("it asks the user: {id}"),
        () = b.permissions.settled(&call) => {}
    }
    assert!(
        b.permissions
            .pending(Some(&run.task_id), None)
            .unwrap()
            .is_empty()
    );
    assert!(b.input(&run).is_empty());
}

#[tokio::test]
async fn another_namespaces_tool_is_answered_at_once_there_is_no_such_tool() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "id": 12, "method": "item/tool/call", "params": { "threadId": "th1", "callId": "d0", "namespace": "other", "tool": "x", "arguments": {} } }),
        ],
    )
    .await;
    assert_eq!(
        b.input(&run),
        [
            json!({ "type": "codex_response", "id": 12, "result": { "contentItems": [{ "type": "inputText", "text": "There's no tool other.x." }], "success": false } })
        ]
    );
}

#[tokio::test]
async fn a_board_tool_with_no_dispatch_is_refused_at_once() {
    // The MCP area registers the dynamic-tools transport (huntaway-mcp's `transport::codex`); without it the board says
    // it doesn't handle them, so Codex isn't left waiting.
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "id": 13, "method": "item/tool/call", "params": { "threadId": "th1", "callId": "d1", "namespace": "huntaway", "tool": "get_task", "arguments": {} } }),
        ],
    )
    .await;
    assert_eq!(
        b.input(&run),
        [
            json!({ "type": "codex_response", "id": 13, "error": { "code": -32601, "message": "the board doesn't handle the board's tools yet" } })
        ]
    );
}

#[tokio::test]
async fn the_threads_token_usage_is_the_tasks_context_a_childs_isnt_and_the_turn_is_recorded() {
    let b = Board::new();
    let run = b.codex_agent();
    let usage = |thread: &str, total: i64| {
        let t = json!({ "totalTokens": total, "inputTokens": total, "cachedInputTokens": 0, "outputTokens": 0, "reasoningOutputTokens": 0 });
        json!({ "method": "thread/tokenUsage/updated", "params": { "threadId": thread, "turnId": "turn1", "tokenUsage": { "total": t, "last": t, "modelContextWindow": 200000 } } })
    };
    let mut lines = vec![started()];
    lines.extend(turn(
        vec![usage("th1", 1200), usage("child", 99)],
        "completed",
    ));
    b.feed(&run, &lines).await;
    let task =
        b.t.db
            .read(|c| huntaway_board::tasks::repo::get(c, &run.task_id))
            .unwrap()
            .unwrap();
    let context = serde_json::to_value(&task.context).unwrap();
    assert_eq!(
        (context["tokens"].clone(), context["max_tokens"].clone()),
        (json!(1200), json!(200000))
    );
    let turns: i64 =
        b.t.db
            .read(|c| c.query_row("SELECT count(*) FROM context_stats", [], |r| r.get(0)))
            .unwrap();
    assert_eq!(turns, 1);
}

impl Board {
    /// The task of `run` is in a wait (call `w1`) of that run.
    fn set_wait(&self, run: &Run) {
        let wait = json!({ "reason": null, "since": AT, "until": AT, "tasks": [], "call_id": "w1", "run_id": run.id });
        self.t
            .db
            .tx(|tx| {
                tx.execute(
                    "UPDATE tasks SET agent_wait = ?1 WHERE id = ?2",
                    [wait.to_string(), run.task_id.clone()],
                )
            })
            .unwrap();
    }

    fn wait_of(&self, run: &Run) -> Option<huntaway_protocol::contracts::AgentWait> {
        self.t
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &run.task_id))
            .unwrap()
            .unwrap()
            .agent_wait
    }
}

#[tokio::test]
async fn a_subagent_that_ends_ends_the_wait_for_it() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "method": "thread/started", "params": { "thread": { "id": "child", "parentThreadId": "th1", "preview": "Look into it" } } }),
        ],
    )
    .await;
    b.set_wait(&run);
    b.feed(
        &run,
        &[json!({ "method": "turn/completed", "params": { "threadId": "child", "turn": { "id": "ct", "status": "failed", "error": { "message": "It broke" } } } })],
    )
    .await;
    assert_eq!(
        b.wait_of(&run).unwrap().subagent_finished,
        Some(
            json!({ "status": "failed", "summary": "It broke", "task_id": null, "tool_use_id": "codex-agent-child" })
        )
    );
}

#[tokio::test]
async fn its_own_threads_work_and_its_turns_end_end_its_wait() {
    let b = Board::new();
    let run = b.codex_agent();
    b.feed(
        &run,
        &[
            started(),
            json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "turn1" } } }),
        ],
    )
    .await;
    b.set_wait(&run);
    // A command of its own thread: it's working again.
    b.feed(
        &run,
        &[json!({ "method": "item/started", "params": { "threadId": "th1", "turnId": "turn1", "item": { "type": "commandExecution", "id": "c1", "command": "ls", "cwd": "/", "status": "inProgress" } } })],
    )
    .await;
    assert_eq!(b.wait_of(&run), None);
    b.set_wait(&run);
    b.feed(
        &run,
        &[json!({ "method": "turn/completed", "params": { "threadId": "th1", "turn": { "id": "turn1", "status": "completed" } } })],
    )
    .await;
    assert_eq!(b.wait_of(&run), None);
}

/// HE-147: an ACP run whose launch pre-approved some MCP tools (`acp.json`'s `approved_mcp`).
fn acp_agent(b: &Board, approved: Value) -> Run {
    let run = b.codex_agent();
    let folder = b.t.dir.folder(&run.id);
    std::fs::remove_file(folder.file("codex.json")).unwrap();
    let spec = json!({
        "cwd": "/", "program": "agy", "args": ["acp"], "session_id": null, "model": null, "effort": null, "mode": "auto",
        "system_prompt": "", "input": true, "requests_on_output": true, "mcp_servers": [], "approved_mcp": approved,
    });
    std::fs::write(folder.file("acp.json"), spec.to_string()).unwrap();
    run
}

/// `acp/requestPermission` number `id` for `server`'s `tool`, which the agent named itself or not.
fn acp_ask(id: i64, server: &str, tool: &str, named: Value) -> Value {
    json!({ "id": id, "method": "acp/requestPermission", "params": {
        "threadId": "th1", "turnId": "turn1", "itemId": format!("tc{id}"), "tool": format!("mcp__{server}__{tool}"),
        "title": format!("Run mcp_{server}_{tool}"), "input": {}, "server": server, "server_tool": tool, "server_named": named,
    } })
}

#[tokio::test]
async fn an_acp_runs_pre_approved_mcp_tools_run_unasked_and_the_others_and_unnamed_ones_still_ask()
{
    let b = Board::new();
    let run = acp_agent(
        &b,
        json!({ "docs": ["list_documents"], "gh": ["pr_view"], "sentry": "all" }),
    );
    let call = |n: i64| format!("stdio:{}:codex:{n}", run.id);
    b.feed(
        &run,
        &[
            started(),
            json!({ "method": "turn/started", "params": { "threadId": "th1", "turn": { "id": "turn1" } } }),
            acp_ask(1, "docs", "list_documents", json!(true)),
            acp_ask(2, "gh", "pr_view", json!(true)),
            acp_ask(3, "sentry", "anything", json!(true)),
        ],
    )
    .await;
    b.answered.clone().wait_for(|n| *n == 3).await.unwrap();
    let mut answered = b.input(&run);
    answered.sort_by_key(|a| a["id"].as_i64());
    let accept =
        |n: i64| json!({ "type": "codex_response", "id": n, "result": { "decision": "accept" } });
    assert_eq!(answered, [accept(1), accept(2), accept(3)]);
    // A tool that isn't pre-approved, a server the agent didn't name itself, one that isn't listed or only looks alike,
    // and another kind of request all ask the user.
    let mut command = acp_ask(9, "gh", "pr_view", json!(true));
    command["method"] = json!("item/commandExecution/requestApproval");
    b.feed(
        &run,
        &[
            acp_ask(4, "gh", "pr_create", json!(true)),
            acp_ask(5, "gh", "pr_view", json!(false)),
            acp_ask(6, "gh", "pr_view", json!("true")),
            acp_ask(7, "docs-admin", "list_documents", json!(true)),
            acp_ask(8, "GH", "pr_view", json!(true)),
            command,
        ],
    )
    .await;
    for n in 4..=9 {
        let id = b.permissions.asking(&call(n)).await;
        b.answer(&id, json!({ "decision": "deny" })).await;
        b.permissions.settled(&call(n)).await;
    }
    let refused: Vec<Value> = b.input(&run)[3..]
        .iter()
        .map(|a| json!([a["id"], a["result"]["decision"]]))
        .collect();
    let decline: Vec<Value> = (4..=9).map(|n| json!([n, "decline"])).collect();
    assert_eq!(refused, decline);
}

#[tokio::test]
async fn a_codex_run_and_an_acp_run_without_a_list_have_no_pre_approved_mcp_tools() {
    let b = Board::new();
    let codex = b.codex_agent();
    let unreadable = acp_agent(&b, json!({ "gh": "some" }));
    let before = acp_agent(&b, json!({}));
    for run in [codex, unreadable, before] {
        b.feed(&run, &[started(), acp_ask(1, "gh", "pr_view", json!(true))])
            .await;
        let call = format!("stdio:{}:codex:1", run.id);
        let id = b.permissions.asking(&call).await;
        b.answer(&id, json!({ "decision": "deny" })).await;
        b.permissions.settled(&call).await;
        assert_eq!(b.input(&run)[0]["result"]["decision"], "decline");
    }
}
