//! The board's tools as an agent calls them (the cases of apps/server/src/mcp/resolve.test.ts, tools/approvals.test.ts,
//! tools/tasks.test.ts, tools/starting.test.ts, tools/hops.test.ts, tools/pens.test.ts, tools/tracking.test.ts,
//! tools/questions.test.ts, tools/wait.test.ts and Wait.test.ts that need no agent's run): the board's areas on a
//! database in memory and a temp data folder, profiles, projects and runs put in with SQL, and a `Links` whose user
//! answers approvals when the test says. The tools run as the dispatcher runs them once their arguments pass
//! (`RegisteredTool::run`).
//!
//! Left out, with why: what needs `Permissions` itself (an approval's card, its `attention_reason`, a thread's mode
//! changed while it asks: R4.2), the approval rules' cases (R4.5), the cases across hosts (R8.2), learning's and the
//! workflows' (R7.x), a wait on a pull request (R5.3), and a Codex or ACP run's reviewer. A wait's cases that need a
//! run's output (its own thread's calls, a subagent's end, a turn's end) feed its lines to the Claude line handler.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use huntaway_board::{Areas, Fail};
use huntaway_mcp::Run;
use huntaway_mcp::board::links::{ApprovalKind, CommandAnswer, Links, NoLinks, SendFail};
use huntaway_mcp::board::{Board, BoardParts, register};
use huntaway_mcp::servers::McpServers;
use huntaway_mcp::tool::{Caller, CallerProfile, ToolError};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::Task;
use huntaway_runs::dir::RunDir;
use huntaway_store::rows::{run as run_rows, task as task_rows};
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::Threads;
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tokio::sync::{Notify, oneshot};

const AT: &str = "2026-11-12T00:00:00.000Z";
const HOST: &str = "TestHost";

/// The user, and what the tools asked of the runs: approvals answered when the test says, messages sent.
#[derive(Default)]
struct User {
    /// What each approval call asked, kept as `Permissions` keeps it (a retried call is asked the same).
    asked: Mutex<HashMap<String, Value>>,
    waiting: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    changed: Notify,
    sent: Mutex<Vec<(String, String, i64)>>,
    /// The refusal `send` gives, if any.
    refuse: Mutex<Option<(String, String)>>,
    commands: Mutex<Option<CommandAnswer>>,
    cards: Mutex<Vec<(String, String, Value)>>,
}

impl User {
    /// What call `call` asked, once it is asking.
    async fn asking(&self, call: &str) -> Value {
        loop {
            let notified = self.changed.notified();
            if self.waiting.lock().unwrap().contains_key(call) {
                return self.asked.lock().unwrap()[call].clone();
            }
            notified.await;
        }
    }

    /// The user answers call `call`'s approval.
    async fn answer(&self, call: &str, allow: bool) -> Value {
        let shown = self.asking(call).await;
        let tx = self.waiting.lock().unwrap().remove(call).unwrap();
        tx.send(allow).unwrap();
        shown
    }
}

struct TestLinks(Arc<User>);

impl Links for TestLinks {
    fn send<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        text: &'a str,
        hops: i64,
    ) -> BoxFuture<'a, Result<Task, SendFail>> {
        Box::pin(async move {
            if let Some((reason, detail)) = self.0.refuse.lock().unwrap().clone() {
                return Err(SendFail::Refused { reason, detail });
            }
            self.0
                .sent
                .lock()
                .unwrap()
                .push((task.to_owned(), text.to_owned(), hops));
            areas
                .tasks_get_by_id(task)
                .map_err(|e| SendFail::Failed(ToolError::other(format!("{e:?}"))))
        })
    }

    fn is_running(&self, _task: &str) -> bool {
        false
    }

    fn delete_task<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        delete_branch: bool,
        by: &'a Actor,
    ) -> BoxFuture<'a, Result<(), Fail>> {
        NoLinks.delete_task(areas, task, delete_branch, by)
    }

    fn approve<'a>(
        &'a self,
        _run: &'a Run,
        call_id: &'a str,
        _kind: ApprovalKind,
        _tool: &'a str,
        input: &'a Value,
    ) -> BoxFuture<'a, Result<Result<Value, String>, ToolError>> {
        Box::pin(async move {
            let shown = self
                .0
                .asked
                .lock()
                .unwrap()
                .entry(call_id.to_owned())
                .or_insert_with(|| input.clone())
                .clone();
            let (tx, rx) = oneshot::channel();
            self.0
                .waiting
                .lock()
                .unwrap()
                .insert(call_id.to_owned(), tx);
            self.0.changed.notify_waiters();
            Ok(if rx.await.unwrap_or(false) {
                Ok(shown)
            } else {
                Err("Denied by the user".to_owned())
            })
        })
    }

    fn asked(&self, call_id: &str) -> Result<Option<Value>, ToolError> {
        Ok(self.0.asked.lock().unwrap().get(call_id).cloned())
    }

    fn question_card(&self, args: &Value) -> Result<Value, String> {
        Ok(
            json!({ "question": args["question"], "options": args.get("options").cloned().unwrap_or(json!([])) }),
        )
    }

    fn ask_question<'a>(
        &'a self,
        task: &'a str,
        call_id: &'a str,
        card: &'a Value,
    ) -> BoxFuture<'a, Result<(), ToolError>> {
        Box::pin(async move {
            self.0
                .cards
                .lock()
                .unwrap()
                .push((task.to_owned(), call_id.to_owned(), card.clone()));
            Ok(())
        })
    }

    fn bash_ruled(&self, _caller: &Caller) -> bool {
        false
    }

    fn ask_command<'a>(
        &'a self,
        _caller: &'a Caller,
        _input: &'a Value,
    ) -> BoxFuture<'a, CommandAnswer> {
        Box::pin(async move {
            self.0
                .commands
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(CommandAnswer::Denied(Some("no".into())))
        })
    }

    fn submit_review<'a>(
        &'a self,
        task: &'a Task,
        run: &'a Run,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        NoLinks.submit_review(task, run, args)
    }

    fn pull_request<'a>(
        &'a self,
        task: &'a Task,
        call_id: &'a str,
        given: &'a Value,
        events: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        NoLinks.pull_request(task, call_id, given, events)
    }

    fn workflow_runs(&self, _task: &str) -> Vec<Value> {
        vec![]
    }

    fn background_sync(&self, _run: &str) {}

    fn queued_for_turn_end(&self, _run: &Run, _queued: &[String]) -> usize {
        0
    }

    fn task_tmp(&self, _task: &Task) -> Option<String> {
        None
    }

    fn gh_env<'a>(
        &'a self,
        task: &'a Task,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, ToolError>> {
        NoLinks.gh_env(task)
    }
}

struct T {
    areas: Arc<Areas>,
    servers: McpServers,
    board: Arc<Board>,
    user: Arc<User>,
    dir: TempDir,
}

/// An agent: its task's run, and who it is.
#[derive(Clone)]
struct Agent {
    run: Run,
    task: String,
    profile: (String, String),
    hops: i64,
}

fn t() -> T {
    let dir = tempfile::tempdir().unwrap();
    let areas = Arc::new(Areas::test(dir.path().join("data")));
    let user = Arc::new(User::default());
    let threads = Arc::new(Threads::new(
        areas.db.clone(),
        "boot",
        Arc::new(NoTaskEvents),
    ));
    let board = Board::new(BoardParts {
        areas: areas.clone(),
        threads,
        dirs: Arc::new(RunDir::with_boot(
            dir.path().join("data/runs"),
            None,
            "test",
        )),
        host_name: HOST.into(),
        links: Arc::new(TestLinks(user.clone())),
        agent_env: vec![],
    });
    let servers = McpServers::new("test");
    huntaway_mcp::builtin::register(&servers, areas.db.clone());
    register(&servers, &board);
    T {
        areas,
        servers,
        board,
        user,
        dir,
    }
}

impl T {
    fn sql(&self, statement: &str, params: impl rusqlite::Params) {
        self.areas
            .db
            .tx(|tx| tx.execute(statement, params).map(|_| ()))
            .unwrap();
    }

    /// A profile named `name` (its id `p-<name>`) letting in the agents of `access`.
    fn profile(&self, name: &str, access: &[&str]) -> String {
        let id = format!("p-{name}");
        self.sql(
            "INSERT INTO profiles (id, name, created_at, agent_access) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, name, AT, json!(access).to_string()],
        );
        id
    }

    /// A project `name` keyed `key` on profile `profile` (its id `<profile>-<key>`), its folder a fresh one.
    fn project(&self, profile: &str, name: &str, key: &str) -> String {
        let id = format!("{profile}-{key}");
        let repo = self.dir.path().join(format!("repo-{id}"));
        std::fs::create_dir_all(&repo).unwrap();
        self.sql(
            "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, former_keys, base_branch, is_git)
              VALUES (?1, ?2, ?3, ?4, ?5, '/tmp/x/s', '/tmp/x/w', ?6, '[]', 'main', 1)",
            rusqlite::params![id, profile, name, key, repo.to_string_lossy(), AT],
        );
        id
    }

    async fn task(&self, project: &str, title: &str) -> Task {
        self.areas
            .tasks_create(
                &serde_json::from_value(json!({ "project_id": project, "title": title })).unwrap(),
                &Actor::User,
            )
            .await
            .unwrap()
    }

    /// An agent working on `task`: a live run of it.
    fn agent(&self, task: &Task) -> Agent {
        let run = self
            .areas
            .db
            .tx(|tx| {
                run_rows::insert(
                    tx,
                    &run_rows::NewRun {
                        id: format!("run-{}", task.id),
                        task_id: task.id.clone(),
                        kind: run_rows::RunKind::Prompt,
                        hops: 0,
                        created_at: AT.into(),
                    },
                )
            })
            .unwrap();
        let profile = self
            .areas
            .db
            .read(|c| huntaway_store::rows::profile::get(c, &task.profile_id))
            .unwrap()
            .unwrap();
        Agent {
            run,
            task: task.id.clone(),
            profile: (profile.id, profile.name),
            hops: 0,
        }
    }

    fn caller(&self, a: &Agent, call: &str) -> Caller {
        let row = self
            .areas
            .db
            .read(|c| task_rows::get(c, &a.task))
            .unwrap()
            .unwrap();
        Caller {
            call_id: call.into(),
            server: "huntaway".into(),
            run: Some(a.run.clone()),
            task: Some(row),
            profile: CallerProfile {
                id: Some(a.profile.0.clone()),
                name: a.profile.1.clone(),
            },
            mode: "default".into(),
            hops: a.hops,
        }
    }

    /// Call `call` of `tool` by agent `a`: what the tool gave.
    async fn call(
        &self,
        a: &Agent,
        tool: &str,
        args: Value,
        call: &str,
    ) -> Result<Value, ToolError> {
        let found = self.servers.find("huntaway", tool).expect("a board tool");
        let args: Map<String, Value> = args.as_object().cloned().unwrap_or_default();
        found.run(args, self.caller(a, call)).await
    }

    async fn ok(&self, a: &Agent, tool: &str, args: Value) -> Value {
        match self
            .call(a, tool, args.clone(), &uuid::Uuid::new_v4().to_string())
            .await
        {
            Ok(v) => v,
            Err(e) => panic!("{tool} {args}: {}", e.message),
        }
    }

    async fn err(&self, a: &Agent, tool: &str, args: Value) -> String {
        match self
            .call(a, tool, args.clone(), &uuid::Uuid::new_v4().to_string())
            .await
        {
            Ok(v) => panic!("{tool} {args} gave {v}"),
            Err(e) => e.message,
        }
    }

    fn get(&self, id: &str) -> Option<Task> {
        self.areas
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .unwrap()
    }
}

fn keys(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x["key"].as_str().unwrap_or("").to_owned())
        .collect()
}

// ---- resolve.test.ts ------------------------------------------------------------------------------------------------

#[tokio::test]
async fn leaves_archived_projects_out_of_lists() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    t.project(&p, "old", "OLD");
    t.sql(
        "UPDATE projects SET archived_at = ?1 WHERE key = 'OLD'",
        [AT],
    );
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let listed = t.ok(&me, "list_projects", json!({})).await;
    assert_eq!(keys(&listed), ["KIW"]);
    assert_eq!(listed[0]["profile"], json!("personal"));
    assert_eq!(listed[0]["host"], json!(HOST));
}

#[tokio::test]
async fn lists_other_profiles_boards_that_let_it_in() {
    let t = t();
    let p = t.profile("personal", &[]);
    let w = t.profile("work", &["personal"]);
    let shut = t.profile("shut", &[]);
    t.profile("open", &["*"]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    t.project(&w, "server", "SRV");
    t.project(&shut, "secret", "SEC");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let all = t.ok(&me, "list_projects", json!({})).await;
    assert_eq!(keys(&all), ["KIW", "SRV"]);
    let work = t.ok(&me, "list_projects", json!({"profile": "Work"})).await;
    assert_eq!(keys(&work), ["SRV"]);
    assert_eq!(
        t.err(&me, "list_projects", json!({"profile": "shut"}))
            .await,
        "profile shut's board on TestHost doesn't let agents in profile personal use it. Ask the user: they can allow it in Settings → Profiles (edit shut, \"Agents from other profiles\")"
    );
    assert_eq!(
        t.err(&me, "list_projects", json!({"profile": "nobody"}))
            .await,
        "profile nobody"
    );
    // A task on the board that let it in, by key, and a project there by name.
    let srv = t.task(&format!("{w}-SRV"), "Server work").await;
    assert_eq!(
        t.ok(&me, "get_task", json!({"task_id": "SRV-1"})).await["id"],
        json!(srv.id)
    );
    assert_eq!(
        t.ok(&me, "get_project", json!({"project_id": "server"}))
            .await["key"],
        json!("SRV")
    );
    assert_eq!(
        t.err(&me, "get_task", json!({"task_id": "SEC-1"})).await,
        "task SEC-1"
    );
}

#[tokio::test]
async fn keys_used_on_several_boards_need_a_profile() {
    let t = t();
    let p = t.profile("personal", &["work"]);
    let w = t.profile("work", &["personal"]);
    let o = t.profile("other", &["work"]);
    let mine = t.project(&p, "Mine", "ABC");
    let theirs = t.project(&o, "Theirs", "ABC");
    t.project(&w, "Work", "WRK");
    let own = t.task(&mine, "Mine").await;
    let other = t.task(&theirs, "Theirs").await;
    let me = t.agent(&t.task(&format!("{w}-WRK"), "Caller").await);
    // From work: ABC-1 is on two boards it can use, neither its own.
    assert_eq!(
        t.err(&me, "get_task", json!({"task_id": "ABC-1"})).await,
        "task ABC-1 is on more than one profile's board: name one of personal:ABC-1, other:ABC-1 (or pass profile)"
    );
    assert_eq!(
        t.ok(&me, "get_task", json!({"task_id": "other:ABC-1"}))
            .await["id"],
        json!(other.id)
    );
    assert_eq!(
        t.ok(
            &me,
            "get_task",
            json!({"task_id": "ABC-1", "profile": "personal"})
        )
        .await["id"],
        json!(own.id)
    );
    assert_eq!(
        t.err(&me, "get_project", json!({"project_id": "ABC"}))
            .await,
        "project ABC is on more than one profile's board: name one of personal:ABC, other:ABC (or pass profile)"
    );
    // From personal: its own board's first.
    let mine_agent = t.agent(&own);
    assert_eq!(
        t.ok(&mine_agent, "get_task", json!({"task_id": "abc-1"}))
            .await["id"],
        json!(own.id)
    );
}

#[tokio::test]
async fn a_renamed_projects_old_key_still_names_its_tasks() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let first = t.task(&kiw, "First").await;
    t.sql(
        "UPDATE projects SET key = 'KCD', former_keys = '[\"KIW\"]' WHERE id = ?1",
        [&kiw],
    );
    let me = t.agent(&t.task(&kiw, "Caller").await);
    assert_eq!(
        t.ok(&me, "get_task", json!({"task_id": "KIW-1"})).await["id"],
        json!(first.id)
    );
    assert_eq!(
        t.ok(&me, "get_project", json!({"project_id": "kiw"})).await["former_keys"],
        json!(["KIW"])
    );
}

#[tokio::test]
async fn a_project_name_with_a_colon_isnt_read_as_a_profile() {
    let t = t();
    let p = t.profile("personal", &[]);
    t.profile("Ops", &["personal"]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    t.project(&p, "Ops: infra", "INF");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    assert_eq!(
        t.ok(&me, "get_project", json!({"project_id": "Ops: infra"}))
            .await["key"],
        json!("INF")
    );
    assert_eq!(
        t.err(&me, "get_project", json!({"project_id": "Ops:NOPE"}))
            .await,
        "project Ops:NOPE"
    );
}

#[tokio::test]
async fn only_its_own_profiles_agents_reach_the_assistant() {
    let t = t();
    let p = t.profile("personal", &["work"]);
    let w = t.profile("work", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    t.project(&w, "Work", "WRK");
    let assistant = t
        .areas
        .db
        .tx(|tx| {
            tx.execute(
                "INSERT INTO tasks (id, profile_id, kind, task_type, number, title, status, last_activity_at, created_at, updated_at)
                  VALUES ('asst', ?1, 'task', 'assistant', 1, 'Assistant', 'todo', ?2, ?2, ?2)",
                rusqlite::params![p, AT],
            )
            .map(|_| ())
        });
    assistant.unwrap();
    let me = t.agent(&t.task(&kiw, "Caller").await);
    assert_eq!(
        t.ok(&me, "get_task", json!({"task_id": "A-1"})).await["id"],
        json!("asst")
    );
    let them = t.agent(&t.task(&format!("{w}-WRK"), "Theirs").await);
    assert_eq!(
        t.err(&them, "get_task", json!({"task_id": "personal:A-1"}))
            .await,
        "task personal:A-1"
    );
    assert_eq!(
        t.err(&them, "get_task", json!({"task_id": "asst"})).await,
        "task asst"
    );
    // Nor is it deleted, by its own.
    assert_eq!(
        t.err(&me, "delete_task", json!({"task_id": "A-1"})).await,
        "the profile's assistant can't be deleted"
    );
}

// ---- tasks.test.ts, starting.test.ts, hops.test.ts -------------------------------------------------------------------

#[tokio::test]
async fn task_fields_are_bounded_and_paged() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let long = "é".repeat(4500);
    let made = t
        .ok(
            &me,
            "create_task",
            json!({"title": "Big", "description": long, "start": false}),
        )
        .await;
    assert_eq!(made["key"], json!("KIW-2"));
    let overview = t.ok(&me, "get_task", json!({"task_id": "KIW-2"})).await;
    assert_eq!(overview["field_lengths"]["description"], json!(4500));
    assert!(
        overview["omitted_fields"]
            .as_array()
            .unwrap()
            .contains(&json!("description"))
    );
    assert!(overview.get("description").is_none());
    let mut text = String::new();
    let mut offset = json!(0);
    while !offset.is_null() {
        let page = t
            .ok(&me, "get_task_field", json!({"task_id": "KIW-2", "field": "description", "offset": offset, "limit": 4000}))
            .await;
        text.push_str(page["content"].as_str().unwrap());
        offset = page["next_offset"].clone();
    }
    assert_eq!(text, long);
    assert_eq!(
        t.err(
            &me,
            "get_task_field",
            json!({"task_id": "KIW-2", "field": "description", "limit": null})
        )
        .await,
        "get_task_field's arguments don't fit its schema: Expected number\n  at [\"limit\"]"
    );
}

#[tokio::test]
async fn create_task_starts_its_task_unless_told_not_to() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let started = t.ok(&me, "create_task", json!({"title": "Go"})).await;
    let backlog = t
        .ok(
            &me,
            "create_task",
            json!({"title": "Later", "status": "backlog"}),
        )
        .await;
    let not = t
        .ok(&me, "create_task", json!({"title": "Not", "start": false}))
        .await;
    let sent: Vec<String> = t
        .user
        .sent
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.0.clone())
        .collect();
    assert_eq!(sent, [started["id"].as_str().unwrap()]);
    assert_eq!(t.user.sent.lock().unwrap()[0].2, 1, "one hop on");
    assert!(backlog.get("note").is_none() && not.get("note").is_none());
    // Its creator is the caller's task.
    let made = t.get(started["id"].as_str().unwrap()).unwrap();
    assert_eq!(made.created_by.as_deref(), Some(me.task.as_str()));
    // On a host that can't run agents, it's made and the agent told it wasn't started.
    *t.user.refuse.lock().unwrap() = Some(("no_agents".into(), "no".into()));
    let v = t.ok(&me, "create_task", json!({"title": "Here"})).await;
    assert_eq!(
        v["note"],
        json!(
            "The task wasn't started: this host can't run agents (it has no claude or codex CLI, or no ia-shim)."
        )
    );
    *t.user.refuse.lock().unwrap() = Some(("archived".into(), "it's archived".into()));
    let v = t.ok(&me, "create_task", json!({"title": "There"})).await;
    assert_eq!(
        v["note"],
        json!("The task was made, but not started: it's archived")
    );
}

#[tokio::test]
async fn update_task_to_in_progress_starts_a_task_that_hasnt_run() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let todo = t.task(&kiw, "Todo").await;
    let v = t
        .ok(
            &me,
            "update_task",
            json!({"task_id": "KIW-2", "status": "in_progress"}),
        )
        .await;
    assert_eq!(v["status"], json!("in_progress"));
    assert_eq!(t.user.sent.lock().unwrap().len(), 1);
    assert_eq!(t.user.sent.lock().unwrap()[0].0, todo.id);
    // Its own task isn't started by its own move.
    t.ok(
        &me,
        "update_task",
        json!({"task_id": "KIW-1", "title": "Renamed"}),
    )
    .await;
    assert_eq!(t.get(&me.task).unwrap().title, "Renamed");
    assert_eq!(t.user.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_chain_of_hops_is_refused_past_the_limit() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let mut me = t.agent(&t.task(&kiw, "Caller").await);
    t.task(&kiw, "Other").await;
    me.hops = 2;
    t.ok(
        &me,
        "send_to_task",
        json!({"task_id": "KIW-2", "message": "hi"}),
    )
    .await;
    assert_eq!(
        t.user.sent.lock().unwrap()[0],
        (t.get_key("KIW-2"), "hi".into(), 3)
    );
    me.hops = 3;
    let refused = t
        .err(
            &me,
            "send_to_task",
            json!({"task_id": "KIW-2", "message": "again"}),
        )
        .await;
    assert!(
        refused.starts_with("The message wasn't sent: agents have been waking one another"),
        "{refused}"
    );
    let made = t.ok(&me, "create_task", json!({"title": "Past it"})).await;
    assert!(
        made["note"]
            .as_str()
            .unwrap()
            .starts_with("The task was made, but its agent wasn't started: agents")
    );
    assert_eq!(
        t.err(
            &me,
            "send_to_task",
            json!({"task_id": "KIW-1", "message": "me"})
        )
        .await
        .as_str(),
        refused.replace("again", "me").as_str(),
        "the limit is checked before the task is looked for"
    );
    me.hops = 0;
    assert_eq!(
        t.err(
            &me,
            "send_to_task",
            json!({"task_id": "KIW-1", "message": "me"})
        )
        .await,
        "cannot send a message to your own task"
    );
}

impl T {
    fn get_key(&self, key: &str) -> String {
        let n: i64 = key.rsplit('-').next().unwrap().parse().unwrap();
        self.areas
            .db
            .read(|c| {
                c.query_row(
                    "SELECT id FROM tasks WHERE number = ?1 AND kind = 'task' AND project_id IS NOT NULL",
                    [n],
                    |r| r.get::<_, String>(0),
                )
            })
            .unwrap()
    }
}

#[tokio::test]
async fn stars_reminders_and_bad_marks_leave_no_task() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let v = t
        .ok(&me, "create_task", json!({"title": "Marked", "start": false, "starred": true, "remind_at": "2026-12-01T09:00:00Z", "reminder": "Check it"}))
        .await;
    assert_eq!(
        [&v["starred"], &v["remind_at"], &v["reminder"]],
        [
            &json!(true),
            &json!("2026-12-01T09:00:00.000Z"),
            &json!("Check it")
        ]
    );
    let before = t
        .ok(&me, "list_tasks", json!({}))
        .await
        .as_array()
        .unwrap()
        .len();
    assert!(
        t.err(
            &me,
            "create_task",
            json!({"title": "No", "remind_at": "someday"})
        )
        .await
        .starts_with("remind_at must be a delay")
    );
    assert_eq!(
        t.err(
            &me,
            "create_task",
            json!({"title": "No", "reminder": "a note"})
        )
        .await,
        "a reminder needs remind_at, the time to remind you"
    );
    assert_eq!(
        t.ok(&me, "list_tasks", json!({}))
            .await
            .as_array()
            .unwrap()
            .len(),
        before
    );
    let cleared = t
        .ok(
            &me,
            "update_task",
            json!({"task_id": "KIW-2", "remind_at": "", "starred": false}),
        )
        .await;
    assert!(cleared.get("remind_at").is_none() && cleared.get("starred").is_none());
}

#[tokio::test]
async fn scratch_tasks_dependencies_merges_and_pens() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let scratch = t
        .ok(
            &me,
            "create_task",
            json!({"title": "Notes", "type": "scratch", "start": false}),
        )
        .await;
    assert_eq!(
        [&scratch["key"], &scratch["project_id"], &scratch["type"]],
        [&json!("S-1"), &Value::Null, &json!("scratch")]
    );
    let base = t
        .ok(&me, "create_task", json!({"title": "Base", "start": false}))
        .await;
    let dep = t
        .ok(&me, "create_task", json!({"title": "After", "start": false, "depends_on": ["KIW-2"], "merges_into": "KIW-2"}))
        .await;
    assert_eq!(
        dep["depends_on"],
        json!([{"key": "KIW-2", "title": "Base", "status": "todo", "merged": false}])
    );
    assert_eq!(
        dep["merges_into"],
        json!({"key": "KIW-2", "title": "Base", "status": "todo", "merged": false})
    );
    let into = t.ok(&me, "get_task", json!({"task_id": base["key"]})).await;
    assert_eq!(keys(&into["merging_into_it"]), ["KIW-3"]);
    assert_eq!(
        t.err(
            &me,
            "create_task",
            json!({"title": "x", "subproject": "KIW-2"})
        )
        .await,
        "KIW-2 is not a subproject"
    );
    // Pens: put in one, listed by it, and the pen tools.
    let moved = t
        .ok(
            &me,
            "update_task",
            json!({"task_id": "KIW-2", "pen": "Release"}),
        )
        .await;
    assert_eq!(moved["pen"], json!("Release"));
    assert_eq!(
        keys(&t.ok(&me, "list_tasks", json!({"pen": "release"})).await),
        ["KIW-2"]
    );
    let pens = t.ok(&me, "list_pens", json!({})).await;
    assert_eq!(pens[0]["name"], json!("Release"));
    assert_eq!(keys(&pens[0]["tasks"]), ["KIW-2"]);
    let made = t.ok(&me, "create_pen", json!({"name": "Next"})).await;
    assert_eq!(made["index"], json!(1));
    let renamed = t
        .ok(
            &me,
            "update_pen",
            json!({"pen": "next", "name": "Soon", "index": 0}),
        )
        .await;
    assert_eq!(
        [&renamed["name"], &renamed["index"]],
        [&json!("Soon"), &json!(0)]
    );
    let gone = t.ok(&me, "delete_pen", json!({"pen": "Release"})).await;
    assert_eq!(
        gone,
        json!({"deleted": "Release", "tasks_left_in_no_pen": 1})
    );
    assert_eq!(
        t.err(&me, "update_pen", json!({"pen": "Release"})).await,
        "pen Release"
    );
}

#[tokio::test]
async fn agents_read_a_projects_settings_and_prompts() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let v = t.ok(&me, "get_project", json!({})).await;
    assert_eq!(
        [&v["key"], &v["base_branch"], &v["archived"]],
        [&json!("KIW"), &json!("main"), &json!(false)]
    );
    assert_eq!(v["start_prompt"]["default"], json!(true));
    assert!(v["start_prompt"]["instructions"].as_str().unwrap().len() > 10);
    assert_eq!(v["profile_reviewers"], json!([]));
}

// ---- approvals.test.ts ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn delete_task_deletes_a_task_only_once_the_user_confirms() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let doomed = t.task(&kiw, "Doomed").await;
    let kept = t.task(&kiw, "Kept").await;
    assert_eq!(
        t.err(&me, "delete_task", json!({"task_id": "KIW-1"})).await,
        "you can't delete your own task"
    );

    // Denied: nothing is deleted.
    let (t1, m1) = (t.clone(), me.clone());
    let denied = tokio::spawn(async move {
        t1.call(
            &m1,
            "delete_task",
            json!({"task_id": "KIW-3", "reason": "A duplicate of KIW-2"}),
            "c1",
        )
        .await
    });
    let shown = t.user.answer("c1", false).await;
    assert_eq!(
        denied.await.unwrap().unwrap_err().message,
        "The user didn't approve deleting KIW-3, so nothing was deleted: Denied by the user"
    );
    assert!(t.get(&kept.id).is_some());
    assert_eq!(
        [
            &shown["delete"]["key"],
            &shown["delete"]["title"],
            &shown["task"]["key"],
            &shown["project"]["key"]
        ],
        [
            &json!("KIW-3"),
            &json!("Kept"),
            &json!("KIW-1"),
            &json!("KIW")
        ]
    );
    assert_eq!(
        [&shown["reason"], &shown["delete_branch"]],
        [&json!("A duplicate of KIW-2"), &json!(false)]
    );

    // Confirmed: it's deleted.
    let (t2, m2) = (t.clone(), me.clone());
    let confirmed = tokio::spawn(async move {
        t2.call(&m2, "delete_task", json!({"task_id": "KIW-2"}), "c2")
            .await
    });
    t.user.answer("c2", true).await;
    let v = confirmed.await.unwrap().unwrap();
    assert_eq!([&v["deleted"], &v["key"]], [&json!(true), &json!("KIW-2")]);
    assert!(t.get(&doomed.id).is_none() && t.get(&kept.id).is_some());

    // Deleted by someone else while the user is asked: the call says so.
    let (t3, m3) = (t.clone(), me.clone());
    let meanwhile = tokio::spawn(async move {
        t3.call(&m3, "delete_task", json!({"task_id": "KIW-3"}), "c3")
            .await
    });
    t.user.asking("c3").await;
    t.areas
        .tasks_delete(&kept.id, false, &Actor::User)
        .await
        .unwrap();
    t.user.answer("c3", false).await;
    assert_eq!(
        meanwhile.await.unwrap().unwrap(),
        json!({"deleted": false, "key": "KIW-3", "note": "It was deleted meanwhile (not by this call)."})
    );
}

#[tokio::test]
async fn a_retried_delete_deletes_what_it_asked_about() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let doomed = t.task(&kiw, "Doomed").await;
    let kept = t.task(&kiw, "Kept").await;
    // The server stops while the user is asked: the call's future goes, its question stays.
    let (t1, m1) = (t.clone(), me.clone());
    let first = tokio::spawn(async move {
        t1.call(&m1, "delete_task", json!({"task_id": "KIW-2"}), "c1")
            .await
    });
    t.user.asking("c1").await;
    first.abort();
    let _ = first.await;
    // What waited on the answer in memory went with the server; what it asked is kept.
    t.user.waiting.lock().unwrap().remove("c1");
    // Redelivered with other arguments, the call waits for the same question, and deletes the task it named.
    let (t2, m2) = (t.clone(), me.clone());
    let again = tokio::spawn(async move {
        t2.call(&m2, "delete_task", json!({"task_id": "KIW-3"}), "c1")
            .await
    });
    t.user.answer("c1", true).await;
    assert_eq!(again.await.unwrap().unwrap()["key"], json!("KIW-2"));
    assert!(t.get(&doomed.id).is_none() && t.get(&kept.id).is_some());
}

#[tokio::test]
async fn update_project_changes_how_agents_are_prompted_without_asking() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let v = t
        .ok(
            &me,
            "update_project",
            json!({"merge_prompt": "Squash-merge it.", "review_rounds": 3}),
        )
        .await;
    assert_eq!(
        v["merge_prompt"],
        json!({"instructions": "Squash-merge it.", "default": false})
    );
    assert_eq!(
        [&v["start_prompt"]["default"], &v["review_rounds"]],
        [&json!(true), &json!(3)]
    );
    let v = t
        .ok(
            &me,
            "update_project",
            json!({"project_id": "KIW", "merge_prompt": "", "name": "Kiwi CD", "model": "opus"}),
        )
        .await;
    assert_eq!(
        [&v["merge_prompt"]["default"], &v["name"], &v["model"]],
        [&json!(true), &json!("Kiwi CD"), &json!("opus")]
    );
    assert_eq!(
        t.ok(&me, "update_project", json!({"model": ""})).await["model"],
        Value::Null
    );
    // Setting a risky one to what it already is asks nothing.
    t.ok(
        &me,
        "update_project",
        json!({"setup_script": "", "use_worktrees": true}),
    )
    .await;
    assert!(t.user.asked.lock().unwrap().is_empty());
    let v = t
        .ok(
            &me,
            "update_project",
            json!({"reviewers": [{"model": " opus ", "effort": ""}]}),
        )
        .await;
    assert_eq!(
        v["reviewers"],
        json!([{"claude_config_id": null, "model": "opus", "effort": null}])
    );
    assert_eq!(
        t.ok(&me, "update_project", json!({"reviewers": null}))
            .await["reviewers"],
        json!([])
    );
    let v = t
        .ok(
            &me,
            "update_project",
            json!({"summarizers": [{"name": "A"}, {"name": "B", "skills": ["tldr"]}]}),
        )
        .await;
    assert_eq!(v["summarizers"][1]["skills"], json!(["tldr"]));
    assert_eq!(
        t.ok(&me, "update_project", json!({"summarizer": null}))
            .await["summarizers"],
        json!([])
    );
    assert_eq!(
        t.ok(&me, "update_project", json!({"group_name": "Kiwi"}))
            .await["group_name"],
        json!("Kiwi")
    );
    assert_eq!(
        t.ok(&me, "update_project", json!({"group_name": ""})).await["group_name"],
        Value::Null
    );
    assert_eq!(
        t.err(&me, "update_project", json!({"move_repo": true}))
            .await,
        "move_repo needs a new repo_path to move the folder to"
    );
    assert!(t.user.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_user_approves_risky_changes_and_only_what_differs_is_made() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let change = json!({"permission_mode": "bypassPermissions", "setup_script": "npm ci", "base_branch": "develop", "reason": "Faster setup"});
    let (t1, m1, c1) = (t.clone(), me.clone(), change.clone());
    let denied = tokio::spawn(async move { t1.call(&m1, "update_project", c1, "c1").await });
    let shown = t.user.answer("c1", false).await;
    assert_eq!(
        denied.await.unwrap().unwrap_err().message,
        "The user didn't approve changing setup_script, permission_mode, so nothing was changed: Denied by the user"
    );
    let stored = t.areas.projects_get(&kiw).unwrap();
    assert_eq!(
        (
            stored.permission_mode,
            stored.setup_script.as_str(),
            stored.base_branch.as_deref()
        ),
        (None, "", Some("main"))
    );
    assert_eq!(
        [
            &shown["project"]["key"],
            &shown["task"]["key"],
            &shown["reason"]
        ],
        [&json!("KIW"), &json!("KIW-1"), &json!("Faster setup")]
    );
    let field = |f: &str| {
        shown["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["field"] == json!(f))
            .cloned()
            .unwrap()
    };
    assert_eq!(
        field("permission_mode"),
        json!({"field": "permission_mode", "from": null, "to": "bypassPermissions", "needs_approval": true})
    );
    assert_eq!(field("base_branch")["needs_approval"], json!(false));

    let (t2, m2, c2) = (t.clone(), me.clone(), change.clone());
    let approved = tokio::spawn(async move { t2.call(&m2, "update_project", c2, "c2").await });
    t.user.answer("c2", true).await;
    let v = approved.await.unwrap().unwrap();
    assert_eq!(
        [&v["permission_mode"], &v["setup_script"], &v["base_branch"]],
        [
            &json!("bypassPermissions"),
            &json!("npm ci"),
            &json!("develop")
        ]
    );

    // Only what differs is shown and made.
    let again = json!({"permission_mode": "bypassPermissions", "setup_script": "npm install"});
    let (t3, m3) = (t.clone(), me.clone());
    let third = tokio::spawn(async move { t3.call(&m3, "update_project", again, "c5").await });
    t.user.asking("c5").await;
    t.areas
        .projects_update(
            &kiw,
            &serde_json::from_value(json!({"permission_mode": "default"})).unwrap(),
        )
        .await
        .unwrap();
    let shown = t.user.answer("c5", true).await;
    let fields: Vec<&Value> = shown["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["field"])
        .collect();
    assert_eq!(fields, [&json!("setup_script")]);
    assert_eq!(
        third.await.unwrap().unwrap()["permission_mode"],
        json!("default")
    );

    // Settings given in another form, that come to what they are, aren't changes, so nothing is asked.
    let asked = t.user.asked.lock().unwrap().len();
    let same = json!({"status_scripts": {"done": "  "}, "reviewers": [], "use_worktrees": true});
    let left = t.ok(&me, "update_project", same).await;
    assert_eq!(
        [&left["status_scripts"], &left["reviewers"]],
        [&json!({}), &json!([])]
    );
    assert_eq!(t.user.asked.lock().unwrap().len(), asked);
}

#[tokio::test]
async fn create_project_adds_a_folder_only_once_the_user_approves_it() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let root = std::fs::canonicalize(t.dir.path()).unwrap();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let count = || {
        t.areas
            .db
            .read(|c| huntaway_store::rows::project::list(c, &p))
            .unwrap()
            .len()
    };

    let fresh = format!("{}/new/site", root.display());
    let (t1, m1, f1) = (t.clone(), me.clone(), fresh.clone());
    let denied = tokio::spawn(async move {
        t1.call(
            &m1,
            "create_project",
            json!({"repo_path": f1, "name": "Site", "reason": "The user asked for one"}),
            "c1",
        )
        .await
    });
    let shown = t.user.answer("c1", false).await;
    assert_eq!(
        denied.await.unwrap().unwrap_err().message,
        format!(
            "The user didn't approve adding {fresh} as a project, so nothing was added: Denied by the user"
        )
    );
    assert_eq!(count(), 1);
    assert!(!root.join("new").exists());
    assert_eq!(
        [
            &shown["op"],
            &shown["repo_path"],
            &shown["exists"],
            &shown["git"]
        ],
        [
            &json!("create"),
            &json!(fresh),
            &json!(false),
            &json!(false)
        ]
    );
    assert_eq!(
        [
            &shown["project"]["name"],
            &shown["project"]["key"],
            &shown["board"]
        ],
        [&json!("Site"), &json!("SIT"), &json!("personal")]
    );
    assert_eq!(
        [
            &shown["task"]["key"],
            &shown["reason"],
            &shown["permission_mode"]
        ],
        [
            &json!("KIW-1"),
            &json!("The user asked for one"),
            &json!("default")
        ]
    );

    // Approved: it's added where the user saw, with symlinks and `..` resolved first.
    std::os::unix::fs::symlink(&home, root.join("link")).unwrap();
    let path = format!("{}/link/../link", root.display());
    let (t2, m2) = (t.clone(), me.clone());
    let approved = tokio::spawn(async move {
        t2.call(&m2, "create_project", json!({"repo_path": path}), "c2")
            .await
    });
    let shown = t.user.answer("c2", true).await;
    let v = approved.await.unwrap().unwrap();
    let home = home.to_string_lossy().into_owned();
    assert_eq!(
        [
            &shown["repo_path"],
            &shown["exists"],
            &shown["project"]["name"]
        ],
        [&json!(home), &json!(true), &json!("home")]
    );
    assert_eq!(
        [&v["repo_path"], &v["name"], &v["profile"]],
        [&json!(home), &json!("home"), &json!("personal")]
    );
    assert_eq!(count(), 2);

    for bad in ["relative/path", "/nonexistent-ia/../x"] {
        let e = t
            .err(&me, "create_project", json!({"repo_path": bad}))
            .await;
        assert!(
            e.contains("absolute path") || e.contains("can be created"),
            "{bad}: {e}"
        );
    }
    std::fs::write(root.join("file"), "").unwrap();
    assert!(
        t.err(
            &me,
            "create_project",
            json!({"repo_path": root.join("file")})
        )
        .await
        .ends_with("is not a directory")
    );
}

// ---- tracking.test.ts, questions.test.ts, suggestions ------------------------------------------------------------

impl T {
    /// The profile's assistant, and a routine thread under it.
    fn assistant(&self, profile: &str) -> (Task, Task) {
        self.areas
            .db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO tasks (id, profile_id, kind, task_type, number, title, status, work_dir, last_activity_at, created_at, updated_at)
                      VALUES ('asst', ?1, 'task', 'assistant', 1, 'Assistant', 'todo', 'assistants/asst', ?2, ?2, ?2),
                             ('routine', ?1, 'task', 'routine', 2, 'Routine', 'todo', 'assistants/asst', ?2, ?2, ?2)",
                    rusqlite::params![profile, AT],
                )?;
                tx.execute("UPDATE tasks SET parent_id = 'asst' WHERE id = 'routine'", [])
                    .map(|_| ())
            })
            .unwrap();
        (self.get("asst").unwrap(), self.get("routine").unwrap())
    }
}

#[tokio::test]
async fn the_assistant_tracks_its_work_on_its_own_task() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let (asst, routine) = t.assistant(&p);
    let task = t.task(&kiw, "Followed").await;
    let me = t.agent(&asst);
    let made = t
        .ok(
            &me,
            "track_work",
            json!({"title": "  Write it up ", "task": "KIW-1", "url": "https://example.com/doc"}),
        )
        .await;
    let item = &made["item"];
    assert_eq!(
        [
            &item["title"],
            &item["status"],
            &item["task_key"],
            &item["task_id"]
        ],
        [
            &json!("Write it up"),
            &json!("working"),
            &json!("KIW-1"),
            &json!(task.id)
        ]
    );
    assert_eq!(
        item["task"],
        json!({"key": "KIW-1", "title": "Followed", "status": "todo", "resolution": null, "merged": false, "pr_url": null})
    );
    assert_eq!(
        made["note"],
        json!(
            "The board shows it in the assistant's details. Keep it up to date with track_work and its id."
        )
    );
    let id = item["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 8);
    // Its routine changes the assistant's list.
    let r = t.agent(&routine);
    t.ok(
        &r,
        "track_work",
        json!({"id": id, "note": "Waiting on KIW-1", "status": "waiting_task"}),
    )
    .await;
    let listed = t.ok(&me, "list_tracked_work", json!({})).await;
    assert_eq!(listed["items"][0]["note"], json!("Waiting on KIW-1"));
    // Done once the task it follows is.
    t.areas
        .tasks_update(
            &task.id,
            &serde_json::from_value(json!({"status": "done"})).unwrap(),
            &Actor::User,
        )
        .await
        .unwrap();
    let listed = t.ok(&me, "list_tracked_work", json!({})).await;
    assert_eq!(
        [
            &listed["items"][0]["status"],
            &listed["items"][0]["own_status"]
        ],
        [&json!("done"), &json!("waiting_task")]
    );
    assert_eq!(
        t.ok(&me, "untrack_work", json!({"done": true})).await,
        json!({"removed": 1, "left": 0})
    );
    // Checked, and only the assistant's.
    assert_eq!(
        t.err(&me, "track_work", json!({"note": "x"})).await,
        "title is required for a new item (pass id to change one)"
    );
    assert_eq!(
        t.err(&me, "track_work", json!({"title": "x", "url": "ftp://x"}))
            .await,
        "url must be an http(s) URL"
    );
    assert_eq!(
        t.err(&me, "untrack_work", json!({})).await,
        "give the ids of the items to remove, or done: true for the done ones"
    );
    let other = t.agent(&t.task(&kiw, "Other").await);
    assert!(
        t.err(&other, "track_work", json!({"title": "x"}))
            .await
            .starts_with("Tracked work is the profile's assistant's")
    );
}

#[tokio::test]
async fn request_user_input_puts_a_card_up_and_flags_the_run() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let v = t
        .call(
            &me,
            "request_user_input",
            json!({"question": "Which?", "options": ["A", {"label": "B"}]}),
            "q1",
        )
        .await
        .unwrap();
    assert_eq!(
        v["note"],
        json!(huntaway_mcp::board::questions::ASKED_WITH_OPTIONS)
    );
    let cards = t.user.cards.lock().unwrap().clone();
    assert_eq!(cards[0].1, "q1");
    assert_eq!(
        cards[0].2["options"],
        json!([{"label": "A"}, {"label": "B"}])
    );
    let run = t.board.runs.get(&me.run.id).unwrap().unwrap();
    assert_eq!(run.attention.as_deref(), Some("Which?"));
    t.ok(&me, "finish_work", json!({})).await;
    assert!(t.board.runs.get(&me.run.id).unwrap().unwrap().finished);
}

#[tokio::test]
async fn the_assistant_suggests_what_to_do_with_tasks() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let (asst, _) = t.assistant(&p);
    t.task(&kiw, "Old").await;
    let me = t.agent(&asst);
    let v = t
        .ok(&me, "suggest_task_actions", json!({"title": "Tidy", "suggestions": [{"task": "KIW-1", "reason": "Merged", "actions": ["done", "remind"]}]}))
        .await;
    assert_eq!([&v["ok"], &v["count"]], [&json!(true), &json!(1)]);
    assert_eq!(
        t.err(&me, "suggest_task_actions", json!({"suggestions": [{"task": "KIW-1", "reason": "a", "actions": ["done"]}, {"task": "kiw-1", "reason": "b", "actions": ["done"]}]})).await,
        "task kiw-1 is suggested twice: give it one row"
    );
    assert_eq!(
        t.err(
            &me,
            "suggest_task_actions",
            json!({"suggestions": [{"task": "KIW-9", "reason": "a", "actions": ["done"]}]})
        )
        .await,
        "task KIW-9: not on a board on this host you can use (suggestions are for this host's tasks)"
    );
    let card: String = t
        .areas
        .db
        .read(|c| {
            c.query_row(
                "SELECT data FROM thread_items WHERE task_id = 'asst' AND type = 'notice'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    let card: Value = serde_json::from_str(&card).unwrap();
    assert_eq!(card["code"], json!("task_suggestions"));
    assert_eq!(
        card["text"],
        json!(
            "Tidy: the assistant suggests what to do with 1 task (KIW-1). Open the board to pick."
        )
    );
    assert_eq!(card["metadata"]["suggestions"][0]["remind_at"], json!("1d"));
}

// ---- wait.test.ts, Wait.test.ts -------------------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_wait_lasts_its_period_showing_as_waiting() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let (t1, m1) = (t.clone(), me.clone());
    let waiting = tokio::spawn(async move {
        t1.call(
            &m1,
            "wait",
            json!({"reason": "for CI", "seconds": 20}),
            "w1",
        )
        .await
    });
    loop {
        tokio::task::yield_now().await;
        if t.get(&me.task).unwrap().agent_wait.is_some() {
            break;
        }
    }
    let shown = t.get(&me.task).unwrap().agent_wait.unwrap();
    assert_eq!(
        (shown.reason.as_deref(), shown.call_id.as_str()),
        (Some("for CI"), "w1")
    );
    let v = waiting.await.unwrap().unwrap();
    assert_eq!(
        [&v["ended"], &v["waited_seconds"]],
        [&json!("timeout"), &json!(20)]
    );
    assert!(t.get(&me.task).unwrap().agent_wait.is_none());
}

#[tokio::test(start_paused = true)]
async fn an_agent_waits_for_the_tasks_it_watches() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let other = t.task(&kiw, "Other").await;
    let (t1, m1) = (t.clone(), me.clone());
    let waiting = tokio::spawn(async move {
        t1.call(
            &m1,
            "wait",
            json!({"reason": "on KIW-2", "tasks": ["KIW-2"]}),
            "w1",
        )
        .await
    });
    while t.get(&me.task).unwrap().agent_wait.is_none() {
        tokio::task::yield_now().await;
    }
    t.areas
        .tasks_update(
            &other.id,
            &serde_json::from_value(json!({"status": "backlog"})).unwrap(),
            &Actor::User,
        )
        .await
        .unwrap();
    let v = waiting.await.unwrap().unwrap();
    assert_eq!(v["ended"], json!("tasks_changed"));
    assert_eq!(v["note"], json!("KIW-2 changed status (see tasks)."));
    assert_eq!(v["tasks"][0]["status"], json!("backlog"));
    assert_eq!(v["waited_seconds"], json!(0));
    // Seen otherwise than it is, the wait ends at once.
    let v = t
        .ok(
            &me,
            "wait",
            json!({"reason": "r", "tasks": ["KIW-2"], "last_seen": {"KIW-2": "todo"}}),
        )
        .await;
    assert_eq!(v["ended"], json!("tasks_changed"));
}

#[tokio::test(start_paused = true)]
async fn another_board_call_or_another_wait_ends_a_wait() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let hooks = t.board.hooks(Arc::new(huntaway_mcp::hooks::NoHooks));
    let (t1, m1) = (t.clone(), me.clone());
    let first = tokio::spawn(async move {
        t1.call(&m1, "wait", json!({"reason": "r", "seconds": 30}), "w1")
            .await
    });
    while t.get(&me.task).unwrap().agent_wait.is_none() {
        tokio::task::yield_now().await;
    }
    hooks.call_made(&t.caller(&me, "x")).await;
    let v = first.await.unwrap().unwrap();
    assert_eq!(v["ended"], json!("resumed"));
    assert_eq!(
        v["note"],
        json!("The wait ended because you carried on with other work (another tool call).")
    );
    // A second wait of the run takes the first's place.
    let (t2, m2) = (t.clone(), me.clone());
    let second = tokio::spawn(async move {
        t2.call(&m2, "wait", json!({"reason": "r", "seconds": 30}), "w2")
            .await
    });
    while t.get(&me.task).unwrap().agent_wait.is_none() {
        tokio::task::yield_now().await;
    }
    let (t3, m3) = (t.clone(), me.clone());
    let third = tokio::spawn(async move {
        t3.call(&m3, "wait", json!({"reason": "r", "seconds": 2}), "w3")
            .await
    });
    assert_eq!(second.await.unwrap().unwrap()["ended"], json!("resumed"));
    assert_eq!(third.await.unwrap().unwrap()["ended"], json!("timeout"));
    // The agent gives up on a call: its wait ends, the stored wait cleared.
    let (t4, m4) = (t.clone(), me.clone());
    let fourth = tokio::spawn(async move {
        t4.call(&m4, "wait", json!({"reason": "r", "seconds": 30}), "w4")
            .await
    });
    while t.get(&me.task).unwrap().agent_wait.is_none() {
        tokio::task::yield_now().await;
    }
    hooks.cancelled(&me.run, "w4").await;
    assert_eq!(fourth.await.unwrap().unwrap()["ended"], json!("resumed"));
}

#[tokio::test(start_paused = true)]
async fn a_wait_ends_on_a_message_a_stop_or_a_move() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let task = t.task(&kiw, "Caller").await;
    let me = t.agent(&task);
    let started = |call: &'static str| {
        let (t1, m1) = (t.clone(), me.clone());
        tokio::spawn(async move {
            t1.call(&m1, "wait", json!({"reason": "r", "seconds": 30}), call)
                .await
        })
    };
    let wait_for_it = async || {
        while t.get(&me.task).unwrap().agent_wait.is_none() {
            tokio::task::yield_now().await;
        }
    };
    // A message queued for the agent.
    let w = started("w1");
    wait_for_it().await;
    t.sql(
        "INSERT INTO task_queue (task_id, text, source, created_at) VALUES (?1, 'hello', 'user', ?2)",
        rusqlite::params![task.id, AT],
    );
    let v = w.await.unwrap().unwrap();
    assert_eq!(v["ended"], json!("message"));
    t.sql("DELETE FROM task_queue", []);
    // The task moved on the board.
    let w = started("w2");
    wait_for_it().await;
    let mut moved = t.get(&task.id).unwrap().agent_wait.unwrap();
    moved.moved_to = Some(huntaway_protocol::contracts::Status::InReview);
    t.sql(
        "UPDATE tasks SET agent_wait = ?1 WHERE id = ?2",
        rusqlite::params![serde_json::to_string(&moved).unwrap(), task.id],
    );
    let v = w.await.unwrap().unwrap();
    assert_eq!(
        [&v["ended"], &v["note"]],
        [
            &json!("task_moved"),
            &json!("The task was moved to in_review on the board.")
        ]
    );
    // The run stopped: seen on the next tick.
    let w = started("w3");
    wait_for_it().await;
    t.sql(
        "UPDATE runs SET stop = 'requested' WHERE id = ?1",
        [&me.run.id],
    );
    let v = w.await.unwrap().unwrap();
    assert_eq!(
        [&v["ended"], &v["note"]],
        [&json!("stopped"), &json!("The run was stopped.")]
    );
}

// ---- Wait.test.ts with the run's output (`RunWaits`: huntaway_runs::waits through the Claude line handler) ----------

/// Publishes a task its line wrote, as the server's `TaskEvents` does, so a wait looks again.
struct Published;

impl huntaway_threads::TaskChanged for Published {
    fn changed(&self, tx: &mut huntaway_platform::db::Tx<'_>, task: &str) -> rusqlite::Result<()> {
        let now = huntaway_board::tasks::repo::load(tx, task)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(format!("{e:?}").into()))?;
        tx.emit(
            "task",
            [("task".to_owned(), serde_json::to_value(now).unwrap())],
        );
        Ok(())
    }
}

/// The agents' output, as the follower hands each line to a Claude run's line handler.
struct Output {
    handler: huntaway_runs::claude::ClaudeOutput,
    ends: Mutex<HashMap<String, u64>>,
}

impl T {
    fn output(&self) -> Output {
        let threads = Arc::new(Threads::new(
            self.areas.db.clone(),
            "boot",
            Arc::new(Published),
        ));
        Output {
            handler: huntaway_runs::claude::ClaudeOutput::new(
                self.areas.db.clone(),
                Arc::new(RunDir::with_boot(
                    self.dir.path().join("data/runs"),
                    None,
                    "test",
                )),
                threads,
                Arc::new(Published),
                Arc::new(huntaway_runs::claude::NoHooks),
            ),
            ends: Mutex::default(),
        }
    }

    /// Another run of `task` (its id `id`), going.
    fn run_of(&self, task: &str, id: &str) -> Run {
        self.areas
            .db
            .tx(|tx| {
                run_rows::insert(
                    tx,
                    &run_rows::NewRun {
                        id: id.into(),
                        task_id: task.into(),
                        kind: run_rows::RunKind::Prompt,
                        hops: 0,
                        created_at: AT.into(),
                    },
                )
            })
            .unwrap()
    }

    /// Waits until the agent's wait is stored (the call has started it).
    async fn waiting(&self, a: &Agent) -> huntaway_protocol::contracts::AgentWait {
        loop {
            if let Some(w) = self.get(&a.task).unwrap().agent_wait {
                return w;
            }
            tokio::task::yield_now().await;
        }
    }
}

impl Output {
    /// Run `run` writes `line`.
    async fn feed(&self, run: &Run, line: Value) {
        use huntaway_runs::output::RunOutput;
        let raw = line.to_string();
        let end = {
            let mut ends = self.ends.lock().unwrap();
            let end = ends.entry(run.id.clone()).or_default();
            *end += raw.len() as u64 + 1;
            *end
        };
        self.handler.handle(run, &raw, end).await.unwrap();
    }
}

/// An assistant message of the agent's (`parent`: a subagent's) calling `name`.
fn tool_call(id: &str, name: &str, parent: Option<&str>) -> Value {
    json!({
        "type": "assistant",
        "parent_tool_use_id": parent,
        "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": {}}]},
    })
}

#[tokio::test(start_paused = true)]
async fn its_own_threads_other_tool_calls_end_a_wait_its_subagents_dont() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let out = t.output();
    out.feed(&me.run, tool_call("sub", "Agent", None)).await;
    let (t1, m1) = (t.clone(), me.clone());
    let waiting = tokio::spawn(async move {
        t1.call(&m1, "wait", json!({"reason": "r", "seconds": 30}), "w1")
            .await
    });
    t.waiting(&me).await;
    out.feed(&me.run, tool_call("t1", "Bash", Some("sub")))
        .await;
    assert!(t.get(&me.task).unwrap().agent_wait.is_some());
    // Nor does its own call of the wait.
    out.feed(&me.run, tool_call("t0", "mcp__huntaway__wait", None))
        .await;
    assert!(t.get(&me.task).unwrap().agent_wait.is_some());
    out.feed(&me.run, tool_call("t2", "Read", None)).await;
    assert_eq!(waiting.await.unwrap().unwrap()["ended"], json!("resumed"));
    assert!(t.get(&me.task).unwrap().agent_wait.is_none());
}

#[tokio::test(start_paused = true)]
async fn only_a_subagents_terminal_status_wakes_its_own_runs_wait_the_first_only() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let planner = t.task(&kiw, "Planner").await;
    let other = t.task(&kiw, "Other").await;
    let me = t.agent(&planner);
    let out = t.output();
    // An Agent call needn't be the first content block.
    out.feed(
        &me.run,
        json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "Starting a worker"},
            {"type": "tool_use", "name": "Agent", "id": "child", "input": {}},
        ]}}),
    )
    .await;
    let other_run = t.agent(&other).run;
    let stale_run = t.run_of(&planner.id, "stale-run");
    let done = json!({"type": "system", "subtype": "task_notification", "tool_use_id": "child", "status": "completed", "summary": "Ready"});
    let (t1, m1) = (t.clone(), me.clone());
    let waiting = tokio::spawn(async move {
        t1.call(&m1, "wait", json!({"reason": "r", "seconds": 30}), "w1")
            .await
    });
    let original = t.waiting(&me).await;
    for event in [
        json!({"subtype": "task_started", "tool_use_id": "child"}),
        json!({"subtype": "task_progress", "tool_use_id": "child", "description": "Working"}),
        json!({"subtype": "task_updated", "tool_use_id": "child", "patch": {"status": "running"}}),
        json!({"subtype": "task_notification", "tool_use_id": "shell-or-internal-agent", "status": "completed"}),
    ] {
        let mut line = json!({"type": "system"});
        line.as_object_mut()
            .unwrap()
            .extend(event.as_object().unwrap().clone());
        out.feed(&me.run, line).await;
        assert_eq!(
            t.get(&planner.id).unwrap().agent_wait.as_ref(),
            Some(&original)
        );
    }
    // Another run's, or a stale run's of the same task: not this wait's.
    out.feed(&stale_run, done.clone()).await;
    out.feed(&other_run, done.clone()).await;
    assert_eq!(
        t.get(&planner.id).unwrap().agent_wait.as_ref(),
        Some(&original)
    );
    out.feed(&me.run, done).await;
    // The first completion wins even if several children finish together.
    out.feed(
        &me.run,
        json!({"type": "system", "subtype": "task_notification", "tool_use_id": "child", "status": "failed"}),
    )
    .await;
    let v = waiting.await.unwrap().unwrap();
    assert_eq!(v["ended"], json!("subagent_finished"));
    assert_eq!(
        v["subagent"],
        json!({"status": "completed", "summary": "Ready", "task_id": null, "tool_use_id": "child"})
    );
    assert!(t.get(&planner.id).unwrap().agent_wait.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_subagents_completion_is_kept_until_a_retried_wait_returns() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let planner = t.task(&kiw, "Planner").await;
    let me = t.agent(&planner);
    let out = t.output();
    out.feed(
        &me.run,
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Task", "id": "child", "input": {}}]}}),
    )
    .await;
    out.feed(
        &me.run,
        json!({"type": "system", "subtype": "task_started", "tool_use_id": "child", "task_id": "background"}),
    )
    .await;
    // The wait of call c1 is stored (the server stopped while it waited).
    let created = t.get(&planner.id).unwrap().created_at;
    let stored = json!({"reason": null, "since": created, "until": created, "tasks": [], "call_id": "c1", "run_id": me.run.id});
    t.sql(
        "UPDATE tasks SET agent_wait = ?1 WHERE id = ?2",
        rusqlite::params![stored.to_string(), planner.id],
    );
    // Claude can name a background child by its task_id instead of its tool_use_id.
    out.feed(
        &me.run,
        json!({"type": "system", "subtype": "task_notification", "task_id": "background", "status": "completed", "summary": "Report"}),
    )
    .await;
    assert!(
        t.get(&planner.id)
            .unwrap()
            .agent_wait
            .unwrap()
            .subagent_finished
            .is_some()
    );
    let v = t
        .call(&me, "wait", json!({"reason": "r", "seconds": 30}), "c1")
        .await
        .unwrap();
    assert_eq!(
        [&v["ended"], &v["note"]],
        [
            &json!("subagent_finished"),
            &json!("A subagent finished (see subagent).")
        ]
    );
    assert_eq!(
        v["subagent"],
        json!({"status": "completed", "summary": "Report", "task_id": "background", "tool_use_id": "child"})
    );
    // A new wait doesn't replay an old completion.
    let v = t
        .call(&me, "wait", json!({"reason": "r", "seconds": 1}), "c2")
        .await
        .unwrap();
    assert_eq!(v["ended"], json!("timeout"));
}

#[tokio::test(start_paused = true)]
async fn a_turns_end_ends_its_wait() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    let out = t.output();
    let (t1, m1) = (t.clone(), me.clone());
    let waiting = tokio::spawn(async move {
        t1.call(&m1, "wait", json!({"reason": "r", "seconds": 30}), "w1")
            .await
    });
    t.waiting(&me).await;
    // The agent gave up on the call, and its turn ended: it isn't waiting any more.
    out.feed(
        &me.run,
        json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0, "num_turns": 1, "session_id": "s1"}),
    )
    .await;
    assert!(t.get(&me.task).unwrap().agent_wait.is_none());
    assert_eq!(waiting.await.unwrap().unwrap()["ended"], json!("resumed"));
}

#[tokio::test(start_paused = true)]
async fn a_restart_picks_the_stored_wait_up() {
    let t = Arc::new(t());
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    t.task(&kiw, "Watched").await;
    let (t1, m1) = (t.clone(), me.clone());
    let first = tokio::spawn(async move {
        t1.call(
            &m1,
            "wait",
            json!({"reason": "on it", "tasks": ["KIW-2"], "seconds": 100}),
            "w1",
        )
        .await
    });
    while t.get(&me.task).unwrap().agent_wait.is_none() {
        tokio::task::yield_now().await;
    }
    let stored = t.get(&me.task).unwrap().agent_wait.unwrap();
    // The server stops under the call: the stored wait stays.
    first.abort();
    let _ = first.await;
    assert_eq!(t.get(&me.task).unwrap().agent_wait.as_ref(), Some(&stored));
    tokio::time::advance(std::time::Duration::from_secs(40)).await;
    // Retried with other arguments, it carries on with its deadline and watched tasks.
    let v = t
        .call(&me, "wait", json!({"reason": "other", "seconds": 5}), "w1")
        .await
        .unwrap();
    assert_eq!(v["ended"], json!("timeout"));
    assert_eq!(keys(&v["tasks"]), ["KIW-2"]);
    assert_eq!(v["waited_seconds"], json!(60));
}

#[tokio::test]
async fn a_waits_command_ends_it_with_its_code_and_output() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let me = t.agent(&t.task(&kiw, "Caller").await);
    // Approved like a Bash call: denied, the wait doesn't start.
    assert_eq!(
        t.err(&me, "wait", json!({"reason": "build", "command": "exit 3"}))
            .await,
        "The command wasn't approved, so the wait didn't start: no"
    );
    *t.user.commands.lock().unwrap() = Some(CommandAnswer::Allowed);
    let v = t
        .ok(
            &me,
            "wait",
            json!({"reason": "build", "command": "echo built; pwd; exit 3"}),
        )
        .await;
    assert_eq!(v["ended"], json!("command_exited"));
    assert_eq!(
        v["note"],
        json!("Your command exited with code 3 (see command.output).")
    );
    let repo = t.areas.projects_get(&kiw).unwrap().repo_path;
    assert_eq!(
        v["command"],
        json!({"exit_code": 3, "output": format!("built\n{repo}\n")})
    );
}

#[tokio::test]
async fn background_wait_records_only_the_shells_the_agent_has_going() {
    let t = t();
    let p = t.profile("personal", &[]);
    let kiw = t.project(&p, "kiwicd", "KIW");
    let task = t.task(&kiw, "Caller").await;
    let me = t.agent(&task);
    assert_eq!(
        t.err(&me, "background_wait", json!({"task_id": "b1"}))
            .await,
        "You have no background task \"b1\" going. Pass the ID the Bash tool gave back when it started the command in the background; you have none going."
    );
    let work = json!({"run_id": me.run.id, "idle": false, "tasks": [{"id": "b1", "kind": "shell", "description": null, "command": "make", "since": null, "waited": false}]});
    t.sql(
        "UPDATE tasks SET background_work = ?1 WHERE id = ?2",
        rusqlite::params![work.to_string(), task.id],
    );
    let folder = t.board.dirs.folder(&me.run.id);
    folder.make().unwrap();
    assert_eq!(
        t.err(&me, "background_wait", json!({"task_id": "b2"}))
            .await,
        "You have no background task \"b2\" going. Pass the ID the Bash tool gave back when it started the command in the background; yours are b1 (make)."
    );
    let v = t
        .ok(&me, "background_wait", json!({"task_id": " b1 "}))
        .await;
    assert_eq!(
        v["note"],
        json!(huntaway_mcp::board::wait::BACKGROUND_WAITING)
    );
    assert_eq!(folder.background_waited(), ["b1"]);
    t.ok(
        &me,
        "background_wait",
        json!({"task_id": "b1", "waiting": false}),
    )
    .await;
    assert!(folder.background_waited().is_empty());
}
