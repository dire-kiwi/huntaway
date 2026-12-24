//! The board's tools as an agent calls them.

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::calls::{self, Call};
use super::*;
use crate::contract::types::{NewProject, Status};
use crate::error::Res;
use crate::permissions;
use crate::platform::row::Rows;
use crate::platform::time;
use crate::runs::run::{self, Kind};
use crate::tasks::repo;
use crate::testing::{Board, board};
use crate::threads::store;

/// A board with a project "Code" (COD), and the agent of a task there at work.
struct Agent {
    board: Board,
    project: String,
    task: String,
    calls: AtomicU32,
}
impl Agent {
    async fn at_work(hops: i64) -> Self {
        let board = board().await;
        let new = NewProject { profile_id: "p".into(), name: Some("Code".into()), repo_path: format!("{}/code", board.config.home), ..NewProject::default() };
        let project = crate::projects::create(&board, &new).await.unwrap().id;
        let task = json!({"project_id": project, "title": "Build it"});
        let task = crate::tasks::create(&board, &serde_json::from_value(task).unwrap(), &crate::platform::changes::Actor::User).await.unwrap().id;
        let me = Self { board, project, task, calls: AtomicU32::new(0) };
        me.runs(&me.task, "r", hops);
        me
    }
    fn runs(&self, task: &str, run: &str, hops: i64) {
        self.tx(|t| {
            t.run("UPDATE tasks SET running = 1, status = 'in_progress' WHERE id = ?", [task])?;
            run::insert(t, run, task, Kind::Prompt, hops, &time::now())
        });
    }
    fn tx<T>(&self, f: impl FnOnce(&crate::platform::db::Tx<'_>) -> Res<T>) -> T {
        self.board.tx(f).unwrap()
    }
    fn is(&self, tool: &str, args: Value) -> Call {
        let id = format!("call-{}", self.calls.fetch_add(1, Ordering::Relaxed));
        Call { id, run: "r".into(), server: BOARD_SERVER.into(), tool: tool.into(), args, answer: None, from: None }
    }
    async fn call(&self, tool: &str, args: Value) -> Told<Value> {
        calls::call(&self.board, self.is(tool, args)).await
    }
    async fn refused(&self, tool: &str, args: Value) -> String {
        self.call(tool, args).await.unwrap_err().message
    }
    fn get(&self, id: &str) -> Task {
        self.board.read(|t| repo::need(t, id)).unwrap()
    }
}

#[tokio::test]
async fn an_agent_makes_reads_and_changes_tasks() {
    let a = Agent::at_work(0).await;
    let made = a.call("create_task", json!({"title": "Part one", "description": "Do it", "start": false, "starred": true, "pen": "Today", "effort": null}));
    let made = made.await.unwrap();
    assert_eq!((&made["key"], &made["status"], &made["starred"], &made["pen"]), (&json!("COD-2"), &json!("todo"), &json!(true), &json!("Today")));
    let id = made["id"].as_str().unwrap();
    assert_eq!(a.get(id).created_by.as_ref(), Some(&a.task));

    let up = json!({"task_id": "cod-2", "status": "backlog", "remind_at": "2h", "reminder": "Look", "merges_into": "COD-1", "last": 1});
    assert!(a.refused("update_task", up.clone()).await.starts_with("update_task has no argument \"last\"; its arguments are claude_config_id"));
    let mut up = up;
    up.as_object_mut().unwrap().remove("last");
    let changed = a.call("update_task", up).await.unwrap();
    assert_eq!((&changed["status"], &changed["reminder"], &changed["merges_into"]["key"]), (&json!("backlog"), &json!("Look"), &json!("COD-1")));

    let own = a.call("get_task", json!({"task_id": "COD-1"})).await.unwrap();
    assert_eq!((&own["merging_into_it"][0]["key"], &own["created_tasks"][0]["key"]), (&json!("COD-2"), &json!("COD-2")));
    assert!(own["field_lengths"]["description"].is_number());
    let page = a.call("get_task_field", json!({"task_id": id, "field": "description"})).await.unwrap();
    assert_eq!((&page["content"], &page["next_offset"]), (&json!("Do it"), &Value::Null));

    let keys = async |args| -> Vec<String> {
        a.call("list_tasks", args).await.unwrap().as_array().unwrap().iter().map(|t| t["key"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(keys(json!({})).await, ["COD-1", "COD-2"]);
    assert_eq!(keys(json!({"status": "backlog"})).await, ["COD-2"]);
    assert_eq!(keys(json!({"pen": "today"})).await, ["COD-2"]);
    assert_eq!(keys(json!({"pen": "none", "project_id": "Code"})).await, ["COD-1"]);
    assert_eq!(a.refused("get_task", json!({"task_id": "COD-9"})).await, "not found: task COD-9");
    assert_eq!(a.refused("send_to_task", json!({"task_id": "COD-1", "message": "Hello"})).await, "cannot send a message to your own task");
    assert!(a.refused("create_task", json!({"title": "x", "remind_at": "soon"})).await.starts_with("remind_at must be"));
    assert!(a.refused("update_task", json!({"task_id": id, "status": "gone"})).await.contains("don't fit its schema: status: expected"));
}

#[tokio::test]
async fn agents_wake_one_another_only_so_often() {
    let a = Agent::at_work(3).await;
    let made = a.call("create_task", json!({"title": "Another"})).await.unwrap();
    assert!(made["note"].as_str().unwrap().starts_with("The task was made, but its agent wasn't started: agents have been waking one another"));
    assert!(a.refused("send_to_task", json!({"task_id": "COD-2", "message": "Go"})).await.starts_with("The message wasn't sent: agents"));
    // Unless the user lets them, in both their projects.
    a.tx(|t| t.run("UPDATE projects SET unlimited_agent_messages = 1 WHERE id = ?", [&a.project]));
    a.call("send_to_task", json!({"task_id": "COD-2", "message": "Go"})).await.unwrap();
}

#[tokio::test]
async fn other_profiles_are_asked_for() {
    let a = Agent::at_work(0).await;
    a.tx(|t| {
        t.run("INSERT INTO profiles (id, name, created_at) VALUES ('w', 'work', '')", [])?;
        t.run("INSERT INTO tasks (id, profile_id, task_type, title, number, last_activity_at, created_at, updated_at) VALUES ('ws', 'w', 'scratch', 'W', 1, '', '', '')", [])
    });
    let why = a.refused("get_task", json!({"task_id": "work:S-1"})).await;
    assert!(why.starts_with("not found: profile work's board on "), "{why}");
    a.tx(|t| t.run("UPDATE profiles SET agent_access = '[\"Test\"]' WHERE id = 'w'", []));
    assert_eq!(a.call("get_task", json!({"task_id": "work:S-1"})).await.unwrap()["id"], "ws");
    let listed = a.call("list_tasks", json!({"profile": "work"})).await.unwrap();
    assert_eq!(listed[0]["profile"], "work");
    let projects = a.call("list_projects", json!({})).await.unwrap();
    assert_eq!((&projects[0]["key"], &projects[0]["profile"]), (&json!("COD"), &json!("Test")));
    let settings = a.call("get_project", json!({"project_id": "code"})).await.unwrap();
    assert_eq!((&settings["start_prompt"]["default"], &settings["archived"]), (&json!(true), &json!(false)));
}

#[tokio::test]
async fn a_question_is_put_in_the_thread() {
    let a = Agent::at_work(0).await;
    let done = a.call("request_user_input", json!({"question": "Which?", "options": ["One", {"label": "Two"}], "multi_select": null})).await.unwrap();
    assert!(done["note"].as_str().unwrap().contains("with its options"));
    let asked = a.board.read(|t| store::requests(t, &a.task)).unwrap().pop().unwrap();
    assert_eq!(asked["questions"][0]["options"], json!([{"label": "One"}, {"label": "Two"}]));
    let run = a.board.read(|t| run::get(t, "r")).unwrap().unwrap();
    assert_eq!(run.attention.as_deref(), Some("Which?"));
    a.call("finish_work", json!({})).await.unwrap();
    assert!(a.board.read(|t| run::get(t, "r")).unwrap().unwrap().finished);
}

#[tokio::test]
async fn some_tools_are_for_some_threads() {
    let a = Agent::at_work(0).await;
    assert!(a.refused("submit_review", json!({"verdict": "pass", "summary": "Fine", "serious_issues": "x"})).await.contains("only for review threads"));
    assert!(a.refused("track_work", json!({"title": "x"})).await.contains("only available to the profile's assistant"));
    a.board.thread("t");
    a.tx(|t| t.run("UPDATE tasks SET kind = 'review', parent_id = 't' WHERE id = ?", [&a.task]));
    assert!(a.refused("create_task", json!({"title": "x"})).await.contains("isn't available to reviewers"));
    a.tx(|t| t.run("UPDATE tasks SET kind = 'task', task_type = 'assistant', project_id = NULL WHERE id = ?", [&a.task]));
    let tracked = a.call("track_work", json!({"title": "Follow it", "status": "waiting_user"})).await.unwrap();
    let id = tracked["item"]["id"].clone();
    a.call("track_work", json!({"id": id, "status": "done"})).await.unwrap();
    assert_eq!(a.call("list_tracked_work", json!({})).await.unwrap()["items"][0]["status"], "done");
    assert_eq!(a.call("untrack_work", json!({"done": true})).await.unwrap(), json!({"removed": 1, "left": 0}));
    a.tx(|t| t.run("UPDATE tasks SET permission_mode = 'plan' WHERE id = ?", [&a.task]));
    assert!(a.refused("create_task", json!({"title": "x"})).await.contains("isn't available in plan mode"));
}

#[tokio::test]
async fn a_task_is_deleted_once_the_user_says_so() {
    let a = Agent::at_work(0).await;
    a.call("create_task", json!({"title": "Old", "start": false})).await.unwrap();
    let id = a.board.read(|t| repo::project_tasks(t, &a.project)).unwrap()[1].id.clone();
    let (call, app) = (a.is("delete_task", json!({"task_id": "COD-2", "reason": "Done with"})), (*a.board).clone());
    let asked = tokio::spawn(async move { calls::call(&app, call).await });
    let open = loop {
        tokio::task::yield_now().await;
        if let Some(open) = permissions::pending(&a.board, Some(&a.task), None).unwrap().pop() {
            break open;
        }
    };
    let yes = serde_json::from_value(json!({"decision": "allow"})).unwrap();
    permissions::answer(&a.board, &open.id, &yes, crate::contract::types::AnsweredBy::User).await.unwrap();
    assert_eq!(asked.await.unwrap().unwrap(), json!({"deleted": true, "key": "COD-2", "title": "Old"}));
    assert!(a.board.read(|t| repo::get(t, &id)).unwrap().is_none());
    assert_eq!(a.refused("delete_task", json!({"task_id": "COD-1"})).await, "you can't delete your own task");
}

/// The wait, once it is shown on the task.
async fn waits(a: &Agent, args: Value) -> tokio::task::JoinHandle<Told<Value>> {
    let (call, app) = (a.is("wait", args), (*a.board).clone());
    let done = tokio::spawn(async move { calls::call(&app, call).await });
    while a.get(&a.task).agent_wait.is_none() && !done.is_finished() {
        tokio::task::yield_now().await;
    }
    done
}

#[tokio::test]
async fn a_wait_ends_when_something_happens() {
    let a = Agent::at_work(0).await;
    a.call("create_task", json!({"title": "Other", "start": false})).await.unwrap();
    let wait = waits(&a, json!({"reason": "for the other", "tasks": ["COD-2"]})).await;
    assert_eq!(a.get(&a.task).agent_wait.unwrap().reason.as_deref(), Some("for the other"));
    a.call("list_projects", json!({})).await.unwrap();
    assert_eq!(wait.await.unwrap().unwrap()["ended"], "resumed");
    assert_eq!(a.get(&a.task).agent_wait, None);

    let wait = waits(&a, json!({"reason": "CI", "tasks": ["COD-2"]})).await;
    let patch = serde_json::from_value(json!({"status": "backlog"})).unwrap();
    let other = a.board.read(|t| repo::project_tasks(t, &a.project)).unwrap()[1].id.clone();
    crate::tasks::update(&a.board, &other, &patch, &crate::platform::changes::Actor::User).await.unwrap();
    let ended = wait.await.unwrap().unwrap();
    assert_eq!((&ended["ended"], &ended["tasks"][0]["status"]), (&json!("tasks_changed"), &json!("backlog")));
    assert_eq!(ended["note"], "COD-2 changed status (see tasks).");

    // It had changed before the wait started.
    let seen = json!({"reason": "CI", "tasks": ["COD-2"], "last_seen": {"COD-2": "todo"}});
    assert_eq!(a.call("wait", seen).await.unwrap()["ended"], "tasks_changed");
    assert!(a.refused("wait", json!({"reason": "CI", "seconds": 60})).await.contains("30 seconds at most"));

    let wait = waits(&a, json!({"reason": "CI", "tasks": ["COD-2"]})).await;
    a.tx(|t| {
        t.run("UPDATE runs SET stop = 'requested' WHERE id = 'r'", [])?;
        repo::told(t, &repo::need(t, &a.task)?);
        Ok(())
    });
    assert_eq!(wait.await.unwrap().unwrap()["ended"], "stopped");
    assert_eq!(a.get(&a.task).status, Status::InProgress);
}

#[tokio::test]
async fn a_wait_runs_a_command_the_user_approves() {
    let a = Agent::at_work(0).await;
    a.tx(|t| t.run("UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ?", [&a.task]));
    let ended = a.call("wait", json!({"reason": "CI", "command": "echo $TMPDIR; exit 3"})).await.unwrap();
    assert_eq!((&ended["ended"], &ended["command"]["exit_code"]), (&json!("command_exited"), &json!(3)));
    assert!(ended["command"]["output"].as_str().unwrap().contains("task-tmp"), "{ended}");
    let wait = waits(&a, json!({"reason": "CI", "command": "echo so far; exec sleep 600"})).await;
    a.board.mcp.waits.stop("r");
    let ended = wait.await.unwrap().unwrap();
    assert_eq!((&ended["ended"], &ended["command"]["stopped"]), (&json!("resumed"), &json!(true)));
}

#[tokio::test]
async fn a_call_is_run_once() {
    let a = Agent::at_work(0).await;
    let call = a.is("create_task", json!({"title": "Once", "start": false}));
    let (first, again) = tokio::join!(calls::call(&a.board, call.clone()), calls::call(&a.board, call.clone()));
    assert_eq!(first, again);
    assert_eq!(calls::call(&a.board, call.clone()).await, first);
    assert_eq!(a.board.read(|t| repo::project_tasks(t, &a.project)).unwrap().len(), 2);
    // One that the board's restart cut short isn't: it may have been done.
    a.tx(|t| t.run("UPDATE mcp_calls SET status = 'executing' WHERE id = ?", [&call.id]));
    assert!(calls::call(&a.board, call).await.unwrap_err().message.contains("was interrupted"));
    a.board.end_run(&a.task);
    assert!(a.refused("list_projects", json!({})).await.starts_with("This run has ended on the board"));
}

#[tokio::test]
async fn a_reply_is_checked_as_the_board_draws_it() {
    let a = Agent::at_work(0).await;
    assert!(a.call("a2ui_rules", json!({})).await.unwrap().as_str().unwrap().contains("a2ui"));
    let checked = a.call("a2ui_check", json!({"text": "Say <a2ui> here"})).await.unwrap();
    assert_eq!((&checked["ok"], &checked["block"]), (&json!(false), &json!(1)));
}
