//! Deleting what has worktrees on the Rust host (HE-141; apps/server/src/runs/TaskDeletion.ts, Worktrees.deleteProject,
//! deleteProfile, recover): `tasks.delete`, `projects.delete` and `profiles.delete` over the server's RPC, on a server
//! built as the composition root builds it (its `TaskDeletion` registered), on a real repository. Their worktrees go;
//! a task's branch with `delete_branch`, a project's and a profile's tasks' branches kept. A worktree's teardown ends
//! its task's terminals (where tmux is installed), and recovery settles worktrees a stopped server left in flux.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use futures_util::FutureExt as _;
use huntaway_platform::changes::Change;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::envelope::{Cause, Exit, Request};
use huntaway_server::board::Board;
use huntaway_server::lifecycle::reactor::{self, Reactor};
use huntaway_server::rpc::{Reply, Server};
use huntaway_store::rows::json::WorktreeState;
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::task;
use serde_json::{Value, json};

struct Host {
    server: Arc<Server>,
    repo: String,
    _dir: tempfile::TempDir,
}

fn git(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A server with one profile (`p-1`), as `serve` builds it for deletion, and a repository with a commit.
fn host() -> Host {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = repo.to_string_lossy().into_owned();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(Path::new(&repo).join("README.md"), "# Repo\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "First"]);
    let config = ServerConfig::test(&root);
    let identity = Identity::load(&huntaway_platform::DataDir::at(&root), &config).unwrap();
    let events = Arc::new(Events::new());
    let db = Arc::new(Db::memory(events.clone()));
    db.tx(|tx| -> huntaway_store::Result<()> {
        profile::insert(tx, &ProfileRow::new("p-1", "p", "2026-11-30T00:00:00.000Z"))
    })
    .unwrap();
    let board = Board::new(db.clone(), None);
    let server = Arc::new(Server::new(config, identity, db, board, events));
    huntaway_server::task_deletion::register(&server);
    Host {
        server,
        repo,
        _dir: dir,
    }
}

impl Host {
    /// One RPC as the board token's: its value, or its failure's error.
    async fn call(&self, tag: &str, payload: Value) -> Result<Value, Value> {
        let request: Request = serde_json::from_value(json!({
            "_tag": "Request", "id": "1", "tag": tag, "payload": payload, "headers": []
        }))
        .unwrap();
        let headers = vec![("authorization".to_owned(), "Bearer test-token".to_owned())];
        match self.server.dispatch(&request, headers).await {
            Reply::Exit(Exit::Success { value }) => Ok(value.unwrap_or(Value::Null)),
            Reply::Exit(Exit::Failure { cause }) => Err(match cause.into_iter().next() {
                Some(Cause::Fail { error }) => error,
                other => json!(format!("{other:?}")),
            }),
            _ => panic!("{tag} streamed"),
        }
    }

    async fn project(&self, name: &str) -> String {
        let p = self
            .call(
                "projects.create",
                json!({ "project": { "profile_id": "p-1", "name": name, "repo_path": self.repo } }),
            )
            .await
            .unwrap();
        p["id"].as_str().unwrap().to_owned()
    }

    /// A task in `project` with its worktree set up: its id, worktree and branch.
    async fn task_with_worktree(&self, project: &str, title: &str) -> (String, String, String) {
        let t = self
            .call(
                "tasks.create",
                json!({ "task": { "project_id": project, "title": title } }),
            )
            .await
            .unwrap();
        let id = t["id"].as_str().unwrap().to_owned();
        let row = self.server.git().worktrees.setup(&id, true).await.unwrap();
        assert_eq!(row.worktree_state, WorktreeState::Ready);
        (id, row.worktree_path.unwrap(), row.branch.unwrap())
    }

    fn branches(&self) -> String {
        git(&self.repo, &["branch", "--format=%(refname:short)"])
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_with_a_worktree_is_deleted_with_it_and_its_branch() {
    let h = host();
    let project = h.project("Shop").await;
    let (id, wt, branch) = h.task_with_worktree(&project, "Build the cart").await;
    let (kept, kept_wt, kept_branch) = h.task_with_worktree(&project, "Keep it").await;
    assert!(Path::new(&wt).is_dir() && h.branches().contains(&branch));
    h.call("tasks.delete", json!({ "id": id, "delete_branch": true }))
        .await
        .unwrap();
    assert!(!Path::new(&wt).exists(), "its worktree went");
    assert!(!h.branches().contains(&branch), "and its branch");
    // Its branch kept unless asked.
    h.call("tasks.delete", json!({ "id": kept })).await.unwrap();
    assert!(!Path::new(&kept_wt).exists());
    assert!(h.branches().contains(&kept_branch));
    assert_eq!(
        h.call("tasks.get", json!({ "id": id })).await.unwrap_err()["_tag"],
        "NotFound"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_and_a_profile_go_with_their_tasks_worktrees_keeping_their_branches() {
    let h = host();
    let shop = h.project("Shop").await;
    let (_, wt, branch) = h.task_with_worktree(&shop, "Build the cart").await;
    h.call("projects.delete", json!({ "id": shop }))
        .await
        .unwrap();
    assert!(!Path::new(&wt).exists());
    assert!(h.branches().contains(&branch), "no committed work is lost");
    let again = h.project("Again").await;
    let (_, wt, branch) = h.task_with_worktree(&again, "Pay").await;
    h.call("profiles.delete", json!({ "id": "p-1" }))
        .await
        .unwrap();
    assert!(!Path::new(&wt).exists());
    assert!(h.branches().contains(&branch));
    assert_eq!(
        h.call("projects.delete", json!({ "id": again }))
            .await
            .unwrap_err()["_tag"],
        "NotFound"
    );
    assert_eq!(
        h.call("profiles.delete", json!({ "id": "p-1" }))
            .await
            .unwrap_err()["_tag"],
        "NotFound"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_whose_agent_runs_is_refused() {
    let h = host();
    let shop = h.project("Shop").await;
    let (id, wt, _) = h.task_with_worktree(&shop, "Build the cart").await;
    h.server
        .db
        .tx(|tx| tx.execute("UPDATE tasks SET running = 1 WHERE id = ?1", [&id]))
        .unwrap();
    let refused = h
        .call("projects.delete", json!({ "id": shop }))
        .await
        .unwrap_err();
    assert_eq!(refused["_tag"], "Conflict");
    assert_eq!(refused["reason"], "agent_running");
    assert!(Path::new(&wt).is_dir(), "nothing was removed");
    let refused = h
        .call("profiles.delete", json!({ "id": "p-1" }))
        .await
        .unwrap_err();
    assert_eq!(refused["reason"], "agent_running");
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_settles_worktrees_left_in_flux() {
    let h = host();
    let shop = h.project("Shop").await;
    let (there, _, _) = h.task_with_worktree(&shop, "Still there").await;
    let (gone, gone_wt, _) = h.task_with_worktree(&shop, "Gone").await;
    let (setting, _, _) = h.task_with_worktree(&shop, "Setting up").await;
    git(&h.repo, &["worktree", "remove", "--force", &gone_wt]);
    h.server
        .db
        .tx(|tx| {
            tx.execute(
                "UPDATE tasks SET worktree_state = 'tearing_down' WHERE id IN (?1, ?2)",
                [&there, &gone],
            )?;
            tx.execute(
                "UPDATE tasks SET worktree_state = 'setting_up' WHERE id = ?1",
                [&setting],
            )
        })
        .unwrap();
    huntaway_server::lifecycle::recovery::run(&h.server.areas, None, Some(h.server.git()), None)
        .await;
    let row = |id: &str| h.server.db.read(|c| task::get(c, id)).unwrap().unwrap();
    assert_eq!(row(&there).worktree_state, WorktreeState::Ready);
    let gone = row(&gone);
    assert_eq!(
        (gone.worktree_state, gone.worktree_path),
        (WorktreeState::None, None)
    );
    let setting = row(&setting);
    assert_eq!(setting.worktree_state, WorktreeState::Error);
    assert_eq!(
        setting.worktree_error.as_deref(),
        Some("the server stopped while the worktree was being set up")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_that_goes_ends_its_tasks_terminals() {
    let has_tmux = Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_tmux {
        return;
    }
    let h = host();
    let shop = h.project("Shop").await;
    let (id, wt, _) = h.task_with_worktree(&shop, "Build the cart").await;
    let socket = h.server.terminals.socket().to_owned();
    let tmux = |args: &[&str]| {
        Command::new("tmux")
            .arg("-S")
            .arg(&socket)
            .args(args)
            .output()
            .unwrap()
    };
    let name = huntaway_machine::terminal::tmux::session_name(&id, None);
    assert!(
        tmux(&["new-session", "-d", "-s", &name, "-c", &wt])
            .status
            .success()
    );
    let running = |h: &Host| {
        let (terminals, id) = (h.server.terminals.clone(), id.clone());
        async move { terminals.status(&id, None).await.unwrap().running }
    };
    assert!(running(&h).await);
    h.server
        .git()
        .worktrees
        .teardown(&id, true, true, false)
        .await
        .unwrap();
    assert!(!Path::new(&wt).exists());
    assert!(!running(&h).await, "its shell ended before its folder went");
    let _ = tmux(&["kill-server"]);
}

/// Every change offered and not yet taken, in order.
fn offered(h: &Host) -> Vec<Change> {
    let mut out = vec![];
    while let Some(c) = h.server.areas.changes.take().now_or_never() {
        h.server.areas.changes.done();
        out.push(c);
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_git_area_writes_is_offered_to_the_reactor_as_any_change() {
    let h = host();
    let shop = h.project("Shop").await;
    let (first, _, _) = h.task_with_worktree(&shop, "First").await;
    let second = h
        .call(
            "tasks.create",
            json!({ "task": { "project_id": shop, "title": "Second", "start_from": { "type": "task", "task_id": first } } }),
        )
        .await
        .unwrap();
    let second = second["id"].as_str().unwrap().to_owned();
    h.server.git().worktrees.setup(&second, true).await.unwrap();
    h.call(
        "tasks.update",
        json!({ "id": first, "patch": { "status": "done" } }),
    )
    .await
    .unwrap();
    offered(&h);

    // First, merged, is deleted: its worktree goes, the level on it goes on to where it went, then its row goes.
    h.call("tasks.delete", json!({ "id": first }))
        .await
        .unwrap();
    let changes = offered(&h);
    let mut last: std::collections::HashMap<String, Value> = Default::default();
    let mut said = vec![];
    for c in &changes {
        let Change::TaskChanged { before, after, .. } = c else {
            panic!("{c:?}");
        };
        let before = before.as_deref().expect("none was made");
        // In the order they were committed: each goes on from the task's last.
        let was = serde_json::to_value(before).unwrap();
        if let Some(l) = last.get(&before.id) {
            assert_eq!(*l, was);
        }
        said.push(match after.as_deref() {
            None => format!("{} deleted", before.title),
            Some(a) if a.worktree_state != before.worktree_state => {
                format!("{} {:?}", a.title, a.worktree_state)
            }
            Some(a) => format!(
                "{} from {} to {}",
                a.title,
                serde_json::to_value(&before.start_from).unwrap()["type"],
                serde_json::to_value(&a.start_from).unwrap()["type"]
            ),
        });
        if let Some(a) = after {
            last.insert(a.id.clone(), serde_json::to_value(a).unwrap());
        }
    }
    assert_eq!(
        said,
        [
            "First TearingDown",
            "First None",
            r#"Second from "task" to "commit""#,
            "First deleted",
        ]
    );

    // The reactor's own handling of them comes to an end: none offers itself again.
    for c in changes {
        h.server.areas.changes.offer(c);
    }
    let reactor = reactor::spawn(Reactor {
        threads: Some(h.server.threads.clone()),
        git: Some(h.server.git().clone()),
        ..Reactor::bare(h.server.areas.clone())
    });
    h.server.areas.changes.idle().await;
    reactor.abort();
}
