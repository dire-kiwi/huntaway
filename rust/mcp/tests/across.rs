//! A board tool call across hosts (apps/server/src/mcp/acrossHosts.test.ts, and the cases of hosts/HostTools.test.ts
//! that are the dispatcher's: `remote`, `up_call`) against scripted other hosts: what each is asked, and how their
//! answers come together. The board's tools run through the dispatcher (`ToolCalls::call`), as an agent's calls do.
//! The calls between whole servers are scripts/hosts-pairs.mjs's, in every pairing of the two servers.

use std::sync::{Arc, Mutex};

use huntaway_board::Areas;
use huntaway_mcp::board::links::NoLinks;
use huntaway_mcp::board::{Board, BoardParts, register};
use huntaway_mcp::calls::{CallInput, OtherHost, OtherHosts, Parts, ToolCalls, UpCallInput};
use huntaway_mcp::hooks::{NoHooks, NoRules};
use huntaway_mcp::servers::McpServers;
use huntaway_mcp::tool::ToolResult;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::Task;
use huntaway_protocol::rpc::tools::{RemoteToolCall, ToolOutcome};
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::{NewRun, RunKind, RunPhase};
use huntaway_threads::NoTaskEvents;
use huntaway_threads::threads::Threads;
use serde_json::{Value, json};
use tempfile::TempDir;

const AT: &str = "2026-11-12T00:00:00.000Z";

/// A host that answers each call with `answer`, recording what it was asked.
#[derive(Clone)]
struct Scripted {
    host: OtherHost,
    asked: Arc<Mutex<Vec<RemoteToolCall>>>,
}

fn scripted(
    id: &str,
    name: &str,
    answer: impl Fn(&RemoteToolCall) -> ToolOutcome + Send + Sync + 'static,
) -> Scripted {
    let asked: Arc<Mutex<Vec<RemoteToolCall>>> = Arc::default();
    let (log, answer) = (asked.clone(), Arc::new(answer));
    Scripted {
        host: OtherHost {
            id: id.into(),
            name: name.into(),
            call: Arc::new(move |c: RemoteToolCall| {
                let out = answer(&c);
                log.lock().unwrap().push(c);
                Box::pin(async move { out })
            }),
        },
        asked,
    }
}

impl Scripted {
    fn last(&self) -> Option<RemoteToolCall> {
        self.asked.lock().unwrap().last().cloned()
    }

    fn count(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

struct Others {
    links: Vec<OtherHost>,
    hubs: Vec<OtherHost>,
}

impl OtherHosts for Others {
    fn links(&self) -> Vec<OtherHost> {
        self.links.clone()
    }

    fn hubs(&self) -> Vec<OtherHost> {
        self.hubs.clone()
    }
}

fn not_found(what: &str) -> ToolOutcome {
    ToolOutcome::Err {
        message: format!("not found: {what}"),
        not_found: true,
    }
}

fn task_of(c: &RemoteToolCall) -> String {
    c.args
        .get("task_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn laptop() -> Scripted {
    scripted("l1", "Laptop", |c| {
        if ["LAP-1", "t-lap"].contains(&task_of(c).as_str()) {
            ToolOutcome::Ok {
                value: json!({ "id": "t-lap", "key": "LAP-1", "title": "On the laptop", "status": "todo" }),
            }
        } else {
            not_found(&format!("task {}", task_of(c)))
        }
    })
}

fn lister(id: &'static str, name: &str) -> Scripted {
    scripted(id, name, move |_| match id {
        "l1" => ToolOutcome::Ok {
            value: json!([{ "id": "p-lap", "key": "LAP" }]),
        },
        "hub" => ToolOutcome::Ok {
            value: json!([{ "id": "p-lap", "key": "LAP" }, { "id": "p-hub", "key": "HUB" }]),
        },
        _ => not_found("?"),
    })
}

struct T {
    areas: Arc<Areas>,
    calls: ToolCalls,
    runs: RunRepo,
    dir: TempDir,
}

/// The board's tools through the dispatcher on host "mybox", over `links` and `hubs`.
fn over(links: &[&Scripted], hubs: &[&Scripted]) -> T {
    let dir = tempfile::tempdir().unwrap();
    let areas = Arc::new(Areas::test(dir.path().join("data")));
    let threads = Arc::new(Threads::new(
        areas.db.clone(),
        "boot",
        Arc::new(NoTaskEvents),
    ));
    let dirs = Arc::new(RunDir::with_boot(
        dir.path().join("data/runs"),
        None,
        "test",
    ));
    let board = Board::new(BoardParts {
        areas: areas.clone(),
        threads,
        dirs: dirs.clone(),
        host_name: "mybox".into(),
        links: Arc::new(NoLinks),
        agent_env: vec![],
    });
    let servers = Arc::new(McpServers::new("test"));
    huntaway_mcp::builtin::register(&servers, areas.db.clone());
    register(&servers, &board);
    let calls = ToolCalls::new(Parts {
        db: areas.db.clone(),
        dirs,
        servers,
        hooks: Arc::new(NoHooks),
        rules: Arc::new(NoRules),
        host_id: "mybox-id".into(),
        host_name: "mybox".into(),
    });
    calls.set_other_hosts(Arc::new(Others {
        links: links.iter().map(|s| s.host.clone()).collect(),
        hubs: hubs.iter().map(|s| s.host.clone()).collect(),
    }));
    board.set_across(calls.across());
    T {
        runs: RunRepo::new(areas.db.clone()),
        areas,
        calls,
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

    fn profile(&self, name: &str) -> String {
        let id = format!("p-{name}");
        self.sql(
            "INSERT INTO profiles (id, name, created_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, name, AT],
        );
        id
    }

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

    /// An agent of `profile`: a live run of a task of its in no project (an assistant, when `assistant`).
    fn agent(&self, profile: &str, assistant: bool) -> String {
        let task = format!("caller-{profile}-{assistant}");
        self.sql(
            "INSERT INTO tasks (id, profile_id, title, status, task_type, number, running, last_activity_at, created_at, updated_at)
              VALUES (?1, ?2, 'The caller', 'in_progress', ?3, ?4, 1, ?5, ?5, ?5)",
            rusqlite::params![
                task,
                profile,
                if assistant { "assistant" } else { "scratch" },
                if assistant { 1 } else { 2 },
                AT
            ],
        );
        let run = self
            .runs
            .insert(&NewRun {
                id: format!("run-{task}"),
                task_id: task,
                kind: RunKind::Prompt,
                hops: 0,
                created_at: AT.into(),
            })
            .unwrap();
        self.runs.set_phase(&run.id, RunPhase::Running).unwrap();
        run.id
    }

    async fn call(&self, run: &str, tool: &str, args: Value) -> ToolResult {
        self.calls
            .call(CallInput {
                call_id: uuid::Uuid::new_v4().to_string(),
                run: run.into(),
                server: "huntaway".into(),
                tool: tool.into(),
                args,
                answer: None,
            })
            .await
    }

    async fn ok(&self, run: &str, tool: &str, args: Value) -> Value {
        match self.call(run, tool, args.clone()).await {
            ToolResult::Ok(v) => v,
            ToolResult::Err { message, .. } => panic!("{tool} {args}: {message}"),
        }
    }

    async fn err(&self, run: &str, tool: &str, args: Value) -> String {
        match self.call(run, tool, args.clone()).await {
            ToolResult::Ok(v) => panic!("{tool} {args} gave {v}"),
            ToolResult::Err { message, .. } => message,
        }
    }
}

fn keys(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn what_isnt_here_is_asked_of_each_link_then_each_hub_and_a_host_that_refuses_says_why() {
    let laptop = laptop();
    let strict = scripted("l2", "strict", |c| {
        if task_of(c) == "STR-1" {
            ToolOutcome::Err {
                message: "deleting STR-1 needs the user's approval".into(),
                not_found: false,
            }
        } else {
            not_found(&format!("task {}", task_of(c)))
        }
    });
    let off = scripted("hub", "desktop", |_| ToolOutcome::Off { why: None });
    let t = over(&[&laptop, &strict], &[&off]);
    let me = t.agent(&t.profile("personal"), false);
    let found = t.ok(&me, "get_task", json!({ "task_id": "LAP-1" })).await;
    assert_eq!(found["title"], "On the laptop");
    // Asked as the caller's profile by name, `host` taken out, with no call id (a link doesn't record it), and the hops
    // of the agent's turn (the user's: none).
    assert_eq!(
        laptop.last().unwrap(),
        RemoteToolCall {
            profile: "personal".into(),
            tool: "get_task".into(),
            args: json!({ "task_id": "LAP-1" }),
            call_id: None,
            hops: Some(0),
        }
    );
    // A host that has it but refuses: its reason, not "not found".
    assert_eq!(
        t.err(&me, "delete_task", json!({ "task_id": "STR-1" }))
            .await,
        "deleting STR-1 needs the user's approval"
    );
    // Nowhere: not found here, with why a hub may have it and didn't say.
    assert_eq!(
        t.err(&me, "get_task", json!({ "task_id": "NOPE-1" })).await,
        "not found: task NOPE-1 (desktop doesn't let this host's agents use its board; the user can switch on \"Let this host's agents use this board\" for mybox in Settings → Hosts there)"
    );
    // The hub was asked with the agent's own call id, by which it runs it at most once.
    assert!(!off.last().unwrap().call_id.unwrap_or_default().is_empty());
    // What's here (on a board this agent can't use) stays here.
    let kiw = t.project(&t.profile("other"), "kiwi", "KIW");
    t.task(&kiw, "Mine").await;
    let asked = laptop.count();
    assert!(
        t.err(&me, "get_task", json!({ "task_id": "KIW-1" }))
            .await
            .starts_with("not found")
    );
    assert_eq!(laptop.count(), asked + 1);
}

#[tokio::test]
async fn lists_come_from_every_host_a_hubs_without_what_another_list_had() {
    let (link, hub) = (lister("l1", "Laptop"), lister("hub", "desktop"));
    let t = over(&[&link], &[&hub]);
    let p = t.profile("personal");
    t.project(&p, "web", "WEB");
    let me = t.agent(&p, false);
    assert_eq!(
        keys(&t.ok(&me, "list_projects", json!({})).await),
        ["WEB", "LAP", "HUB"]
    );
    // A list of one project isn't asked elsewhere.
    let asked = link.count();
    t.ok(&me, "list_tasks", json!({ "project_id": "WEB" }))
        .await;
    assert_eq!(link.count(), asked);
    // `all` is.
    t.ok(&me, "list_tasks", json!({ "project_id": "all" }))
        .await;
    assert_eq!(link.count(), asked + 1);
}

#[tokio::test]
async fn host_picks_one_a_link_by_its_name_in_any_case_a_hub_with_host_as_it_is_this_host_or_none()
{
    let (link, hub) = (lister("l1", "Laptop"), lister("hub", "desktop"));
    let t = over(&[&link], &[&hub]);
    let me = t.agent(&t.profile("personal"), false);
    let n = |v: Value| v.as_array().unwrap().len();
    assert_eq!(
        n(t.ok(&me, "list_projects", json!({ "host": "LAPTOP" }))
            .await),
        1
    );
    assert_eq!(link.last().unwrap().args, json!({}));
    assert_eq!(
        n(t.ok(&me, "list_projects", json!({ "host": "l1" })).await),
        1
    );
    // Not a link: up to the hub of that name, or the first hub (which may link it), with `host` as it is.
    assert_eq!(
        n(t.ok(&me, "list_projects", json!({ "host": "far-away" }))
            .await),
        2
    );
    assert_eq!(hub.last().unwrap().args, json!({ "host": "far-away" }));
    // This host by its own name, or its id.
    assert_eq!(
        t.ok(&me, "list_projects", json!({ "host": "MyBox" })).await,
        json!([])
    );
    assert_eq!(
        t.ok(&me, "list_projects", json!({ "host": "mybox-id" }))
            .await,
        json!([])
    );
}

#[tokio::test]
async fn with_no_hub_a_host_it_doesnt_link_isnt_one() {
    let t = over(&[], &[]);
    let me = t.agent(&t.profile("personal"), false);
    assert_eq!(
        t.err(&me, "list_projects", json!({ "host": "far-away" }))
            .await,
        "no linked host named far-away"
    );
}

#[tokio::test]
async fn an_assistant_tracks_a_task_on_another_host_and_sees_it_as_it_is_there() {
    let laptop = laptop();
    let t = over(&[&laptop], &[]);
    let me = t.agent(&t.profile("personal"), true);
    let tracked = t
        .ok(
            &me,
            "track_work",
            json!({ "title": "The laptop's task", "task": "LAP-1" }),
        )
        .await;
    assert_eq!(
        (&tracked["item"]["task_id"], &tracked["item"]["task_key"]),
        (&json!("t-lap"), &json!("LAP-1"))
    );
    let items = t.ok(&me, "list_tracked_work", json!({})).await;
    let first = &items["items"][0]["task"];
    assert_eq!(
        (&first["key"], &first["title"], &first["status"]),
        (&json!("LAP-1"), &json!("On the laptop"), &json!("todo"))
    );
    // One that is nowhere is refused.
    let refused = t
        .err(
            &me,
            "track_work",
            json!({ "title": "Lost", "task": "NOPE-1" }),
        )
        .await;
    assert!(
        refused.contains("task NOPE-1: not found: task NOPE-1"),
        "{refused}"
    );
}

// HostTools.test.ts's dispatcher cases: calls up a link run once, and never go back down or further up; a call down
// runs here only.
#[tokio::test]
async fn calls_up_a_link_run_once_and_never_go_back_down_or_further_up() {
    let from = laptop();
    let other = laptop();
    let other = Scripted {
        host: OtherHost {
            id: "l3".into(),
            name: "Other".into(),
            ..other.host
        },
        ..other
    };
    let hub = lister("hub", "desktop");
    let t = over(&[&from.clone(), &other], &[&hub]);
    let p = t.profile("personal");
    let web = t.project(&p, "web", "WEB");
    t.task(&web, "Here").await;
    let up = |call_id: &str, tool: &str, args: Value| UpCallInput {
        host: "l1".into(),
        call_id: call_id.into(),
        profile: "personal".into(),
        tool: tool.into(),
        args,
        hops: 0,
    };
    // Here.
    let ToolOutcome::Ok { value } = t
        .calls
        .up_call(up("c1", "get_task", json!({ "task_id": "WEB-1" })))
        .await
    else {
        panic!("not found")
    };
    assert_eq!(value["title"], "Here");
    // A create, delivered twice, runs once.
    let made = |o: ToolOutcome| match o {
        ToolOutcome::Ok { value } => value["id"].as_str().unwrap().to_owned(),
        other => panic!("{other:?}"),
    };
    let create = || {
        up(
            "c2",
            "create_task",
            json!({ "project_id": "WEB", "title": "Twice", "start": false }),
        )
    };
    let first = made(t.calls.up_call(create()).await);
    let second = made(t.calls.up_call(create()).await);
    assert_eq!(first, second);
    // Not here: the other links are asked, never the host it came from, and no hub.
    let (asked_from, asked_hub) = (from.count(), hub.count());
    let ToolOutcome::Ok { value } = t
        .calls
        .up_call(up("c3", "get_task", json!({ "task_id": "LAP-1" })))
        .await
    else {
        panic!("not found")
    };
    assert_eq!(value["title"], "On the laptop");
    assert_eq!(other.count(), 1);
    assert_eq!((from.count(), hub.count()), (asked_from, asked_hub));
    // Named, the host it came from is refused.
    let ToolOutcome::Err { message, .. } = t
        .calls
        .up_call(up("c4", "list_projects", json!({ "host": "laptop" })))
        .await
    else {
        panic!("taken")
    };
    assert_eq!(
        message,
        "laptop is the host this call came up from (Laptop), and mybox doesn't pass calls back down: leave out host to use that host's own board"
    );
    // A thread tool only works on its own host.
    let ToolOutcome::Err { message, .. } = t
        .calls
        .up_call(up("c5", "wait", json!({ "reason": "r" })))
        .await
    else {
        panic!("taken")
    };
    assert_eq!(message, "wait only works on the host the agent runs on");
}

#[tokio::test]
async fn a_call_down_runs_here_only_as_the_profile_of_its_name() {
    let link = laptop();
    let t = over(&[&link], &[]);
    let p = t.profile("personal");
    let web = t.project(&p, "web", "WEB");
    t.task(&web, "Here").await;
    let down = |profile: &str, task: &str| RemoteToolCall {
        profile: profile.into(),
        tool: "get_task".into(),
        args: json!({ "task_id": task }),
        call_id: None,
        hops: Some(0),
    };
    let ToolOutcome::Ok { value } = t.calls.remote(down("personal", "WEB-1")).await else {
        panic!("not found")
    };
    assert_eq!(value["title"], "Here");
    // What isn't here is not found, and never asked of the links.
    assert_eq!(
        t.calls.remote(down("personal", "LAP-1")).await,
        ToolOutcome::Err {
            message: "not found: task LAP-1".into(),
            not_found: true
        }
    );
    assert_eq!(link.count(), 0);
    // A profile this host hasn't, and none that lets it in.
    assert_eq!(
        t.calls.remote(down("work", "WEB-1")).await,
        ToolOutcome::Err {
            message: "not found: mybox has no profile named work, and no profile there lets its agents in".into(),
            not_found: true
        }
    );
}
