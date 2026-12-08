//! A project's column scripts on the Rust host (apps/server/src/lifecycle/Reactor.ts, `statusScripts.changed`): the
//! reactor runs them for each move of a task, on the task as that move left it.

use std::sync::Arc;

use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::envelope::{Exit, Request};
use huntaway_server::board::Board;
use huntaway_server::lifecycle::reactor::{self, Reactor};
use huntaway_server::rpc::{Reply, Server};
use huntaway_store::rows::profile::{self, ProfileRow};
use serde_json::{Value, json};

async fn call(server: &Arc<Server>, tag: &str, payload: Value) -> Value {
    let request: Request = serde_json::from_value(json!({
        "_tag": "Request", "id": "1", "tag": tag, "payload": payload, "headers": []
    }))
    .unwrap();
    let headers = vec![("authorization".to_owned(), "Bearer test-token".to_owned())];
    match server.dispatch(&request, headers).await {
        Reply::Exit(Exit::Success { value }) => value.unwrap_or(Value::Null),
        Reply::Exit(other) => panic!("{tag}: {other:?}"),
        _ => panic!("{tag} streamed"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_columns_script_runs_on_each_move_with_the_task_as_the_move_left_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let folder = |name: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path.to_string_lossy().into_owned()
    };
    let (repo, worktree, log) = (folder("repo"), folder("worktree"), root.join("log"));
    let config = ServerConfig::test(&root);
    let identity = Identity::load(&huntaway_platform::DataDir::at(&root), &config).unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    db.tx(|tx| profile::insert(tx, &ProfileRow::new("p-1", "p", "2026-11-30T00:00:00.000Z")))
        .unwrap();
    let board = Board::new(db.clone(), None);
    let server = Arc::new(Server::new(config, identity, db, board, events));

    let project = call(
        &server,
        "projects.create",
        json!({ "project": { "profile_id": "p-1", "name": "Shop", "key": "SH", "repo_path": repo } }),
    )
    .await;
    let script = |column: &str| {
        format!(
            "echo \"{column}: $IA_TASK_KEY $IA_OLD_STATUS $IA_NEW_STATUS $PWD\" >> '{}'",
            log.display()
        )
    };
    call(
        &server,
        "projects.update",
        json!({ "id": project["id"], "patch": { "status_scripts": {
            "backlog": script("backlog"), "in_review": script("in_review"), "todo": script("todo"),
        } } }),
    )
    .await;
    // Made in a column with a script: not a move.
    let task = call(
        &server,
        "tasks.create",
        json!({ "task": { "project_id": project["id"], "title": "Pay", "status": "backlog" } }),
    )
    .await;
    let id = task["id"].as_str().unwrap();
    let worktree_is = |path: Option<&str>, state: &str| {
        server
            .db
            .tx(|tx| {
                tx.execute(
                    "UPDATE tasks SET worktree_path = ?1, worktree_state = ?2 WHERE id = ?3",
                    (path, state, id),
                )
            })
            .unwrap();
    };
    let move_to = async |status: &str| {
        let patch = json!({ "id": id, "patch": { "status": status } });
        call(&server, "tasks.update", patch).await;
    };
    // Both moves are made before the reactor takes the first: by then the task is elsewhere, its worktree gone.
    worktree_is(Some(&worktree), "ready");
    move_to("in_review").await;
    worktree_is(None, "none");
    move_to("todo").await;

    let git = server.git().clone();
    let reactor = reactor::spawn(Reactor {
        threads: Some(server.threads.clone()),
        git: Some(git.clone()),
        ..Reactor::bare(server.areas.clone())
    });
    server.areas.changes.idle().await;
    git.status_scripts.idle().await;
    assert_eq!(
        std::fs::read_to_string(&log).unwrap_or_default(),
        format!("in_review: SH-1 backlog in_review {worktree}\ntodo: SH-1 in_review todo {repo}\n")
    );
    // What ran is said in the task's thread.
    let page = call(
        &server,
        "threads.page",
        json!({ "task_id": id, "before": 1000, "limit": 50 }),
    )
    .await
    .to_string();
    for text in [
        "In review script ran (Backlog → In review)",
        "To do script ran (In review → To do)",
    ] {
        assert!(page.contains(text), "{text} in {page}");
    }
    reactor.abort();
}
