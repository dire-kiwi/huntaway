//! Stack threads on the board's services (apps/server/src/tasks/StackThreads.test.ts), with a reactor of the step the
//! server's reactor runs for a `TaskChanged` (`StackThreads::settle` and the threads it gives deleted), and the clock
//! paused; and what the stack's thread and its levels are told (`Prompts`). Stack titles are huntaway-agents'
//! (`titles::stack`, R3.6) and tested there. Left out: MCP's `get_task`.

use std::sync::Arc;

use huntaway_agents::prompts::{Prompts, RunTold};
use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_flow::merge::stack_threads::StackThreads;
use huntaway_platform::changes::{Actor, Change};
use huntaway_protocol::contracts::{NewTask, StartFrom, Status, Task, TaskType};
use serde_json::json;

const AT: &str = "2026-11-12T00:00:00.000Z";

struct Board {
    _tmp: tempfile::TempDir,
    areas: Arc<Areas>,
    threads: Arc<StackThreads>,
    reactor: tokio::task::JoinHandle<()>,
}

impl Drop for Board {
    fn drop(&mut self) {
        self.reactor.abort();
    }
}

impl Board {
    fn new() -> Board {
        let tmp = tempfile::tempdir().unwrap();
        let areas = Arc::new(Areas::test(tmp.path()));
        let threads = Arc::new(StackThreads::new(areas.clone()));
        let reactor = tokio::spawn({
            let (areas, threads) = (areas.clone(), threads.clone());
            async move {
                loop {
                    let change = areas.changes.take().await;
                    if let Change::TaskChanged { before, after, .. } = &change {
                        for id in threads.settle(before.as_deref(), after.as_deref()).await {
                            let _ = areas.tasks_delete(&id, false, &Actor::Board).await;
                        }
                    }
                    areas.changes.done();
                }
            }
        });
        let b = Board {
            _tmp: tmp,
            areas,
            threads,
            reactor,
        };
        b.profile("p");
        b
    }

    /// What a run of task `id` is told, its stack's thread made as the server's composition root has it made.
    async fn told(&self, id: &str) -> String {
        self.prompts()
            .system(id, &RunTold::default())
            .await
            .unwrap()
    }

    fn prompts(&self) -> Prompts {
        let root = self._tmp.path();
        let prompts = Prompts::new(self.areas.db.clone(), root, root, None);
        let threads = self.threads.clone();
        prompts.set_stack_threads(Arc::new(move |id| threads.thread(id).ok()));
        prompts
    }

    fn sql(&self, sql: &str, params: impl rusqlite::Params) {
        self.areas
            .db
            .tx(|tx| tx.execute(sql, params).map(|_| ()))
            .unwrap();
    }

    fn profile(&self, id: &str) {
        self.sql(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (?1, ?1, ?2)",
            rusqlite::params![id, AT],
        );
    }

    fn project(&self, id: &str, key: &str) {
        self.sql(
            "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, base_branch, created_at) \
             VALUES (?1, 'p', ?2, ?2, '/tmp/no-such-repo', '/tmp/no-such-repo/.s', '/tmp/no-such-repo/.w', 'main', ?3)",
            rusqlite::params![id, key, AT],
        );
    }

    async fn create(&self, task: serde_json::Value) -> Task {
        let input: NewTask = serde_json::from_value(task).unwrap();
        self.areas.tasks_create(&input, &Actor::User).await.unwrap()
    }

    /// A task of profile `p` titled `title`, in project `project` or none, landing after `below` if given.
    async fn mk(&self, title: &str, below: Option<&Task>, more: serde_json::Value) -> Task {
        let mut t = json!({ "title": title });
        if more.get("project_id").is_none() {
            t["profile_id"] = json!("p");
        }
        for (k, v) in more.as_object().cloned().unwrap_or_default() {
            t[k] = v;
        }
        let made = self.create(t).await;
        match below {
            None => made,
            Some(b) => self.lands_after(&made, Some(b)).await,
        }
    }

    async fn lands_after(&self, t: &Task, below: Option<&Task>) -> Task {
        let start = below.map(|b| StartFrom::Task {
            task_id: b.id.clone(),
        });
        self.change(
            &t.id,
            TaskColumns {
                start_from: Some(start),
                ..Default::default()
            },
        )
        .await
    }

    async fn change(&self, id: &str, columns: TaskColumns) -> Task {
        self.areas
            .tasks_change(id, |_| Some(columns), &Actor::User)
            .await
            .unwrap()
    }

    async fn delete(&self, id: &str) {
        self.areas
            .tasks_delete(id, false, &Actor::User)
            .await
            .unwrap();
    }

    fn reload(&self, id: &str) -> Task {
        self.get(id).unwrap_or_else(|| panic!("task {id} is gone"))
    }

    fn get(&self, id: &str) -> Option<Task> {
        self.areas
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, id))
            .unwrap()
    }

    fn parent_of(&self, id: &str) -> String {
        match self.get(id) {
            None => "gone".into(),
            Some(t) => t.parent_id.unwrap_or_default(),
        }
    }
}

fn invalid(r: Result<Task, huntaway_board::Fail>) -> bool {
    matches!(
        r,
        Err(huntaway_board::Fail::Error(
            huntaway_protocol::errors::RpcError::Invalid { .. }
        ))
    )
}

/// A project with a stack of three levels (WEB-1, then WEB-2 on it, then WEB-3 on that) and a task in no stack (WEB-4).
async fn stack_board() -> (Board, Task, Task, Task, Task) {
    let b = Board::new();
    b.project("pr", "WEB");
    // Titles pinned, so no model is asked for the stack's title.
    let a = b.mk("Sign-in", None, json!({"project_id": "pr"})).await;
    b.update_pinned(&a).await;
    let t2 = b
        .mk("Admin portal", Some(&a), json!({"project_id": "pr"}))
        .await;
    let c = b
        .mk("Word import", Some(&t2), json!({"project_id": "pr"}))
        .await;
    let lone = b.mk("Unrelated", None, json!({"project_id": "pr"})).await;
    b.areas.changes.idle().await;
    (b, a, t2, c, lone)
}

impl Board {
    async fn update_pinned(&self, a: &Task) {
        self.change(
            &a.id,
            TaskColumns {
                stack_pinned: Some(true),
                ..Default::default()
            },
        )
        .await;
    }

    /// A merged task deleted as TaskDeletion deletes it: its stack's thread read (`before_delete`), the levels on it
    /// unstacked (`TaskBase.unstack`, which starts them from where their own work starts), the thread rehomed, then its
    /// row.
    async fn delete_merged(&self, id: &str) {
        let facts = self.threads.before_delete(&self.reload(id)).unwrap();
        let on: Vec<String> = self
            .areas
            .db
            .read(|c| huntaway_board::tasks::repo::project_tasks(c, "pr"))
            .unwrap()
            .into_iter()
            .filter(|t| matches!(&t.start_from, Some(StartFrom::Task { task_id }) if task_id == id))
            .map(|t| t.id)
            .collect();
        for level in on {
            self.change(
                &level,
                TaskColumns {
                    start_from: Some(Some(StartFrom::Commit {
                        commit: "0123456789abcdef".into(),
                    })),
                    ..Default::default()
                },
            )
            .await;
        }
        // The thread goes where its stack will have a home before the row goes: the board's delete gives a thread only
        // to a level still on the task.
        // With no home, the thread goes with the row (its run is TaskDeletion's to stop).
        let _homeless = self.threads.rehome(&self.reload(id), &facts).await.unwrap();
        self.delete(id).await;
    }

    async fn settle_all(&self) {
        self.areas.changes.idle().await;
    }

    async fn done(&self, id: &str, resolution: &str) {
        let r: huntaway_protocol::contracts::Resolution =
            serde_json::from_value(json!(resolution)).unwrap();
        self.change(
            id,
            TaskColumns {
                status: Some(Status::Done),
                resolution: Some(Some(r)),
                ..Default::default()
            },
        )
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn makes_a_stacks_thread_once_in_its_project_under_its_bottom_from_any_level() {
    let (b, a, t2, c, lone) = stack_board().await;
    let made = b.threads.thread(&c.id).unwrap();
    assert_eq!(
        (
            made.key.as_str(),
            made.title.as_str(),
            made.task_type,
            made.parent_id.as_deref(),
            made.project_id.as_deref(),
            made.status,
            made.use_worktree
        ),
        (
            "WEB-5",
            "Stack: Sign-in",
            Some(TaskType::Stack),
            Some(a.id.as_str()),
            Some("pr"),
            Status::Todo,
            false
        )
    );
    // Any level, or the thread itself, gives the same thread.
    assert_eq!(b.threads.thread(&t2.id).unwrap().id, made.id);
    assert_eq!(b.threads.thread(&made.id).unwrap().id, made.id);
    assert_eq!(
        b.threads.find(&a).unwrap().map(|t| t.id),
        Some(made.id.clone())
    );
    // A task in no stack has none.
    assert!(invalid(b.threads.thread(&lone.id)));
    assert_eq!(b.threads.find(&lone).unwrap(), None);
    // It never goes to review, merge or Done.
    let patch = serde_json::from_value(json!({"status": "in_review"})).unwrap();
    assert!(invalid(
        b.areas.tasks_update(&made.id, &patch, &Actor::User).await
    ));
}

#[tokio::test(start_paused = true)]
async fn tells_a_level_of_the_thread_making_it_and_the_thread_of_its_stack() {
    let (b, a, t2, c, lone) = stack_board().await;
    let level = b.told(&t2.id).await;
    // Made by the level's run, not by asking for it here.
    let thread = b.threads.find(&a).unwrap().expect("the stack's thread");
    let says = format!(
        "This task is level 2 of 3 of a stack (\"Sign-in\"), whose own thread, {}, manages the stack",
        thread.key
    );
    assert!(level.contains(&says), "{level}");
    assert!(!b.told(&lone.id).await.contains("manages the stack"));
    let told = b.told(&thread.id).await;
    assert!(
        told.starts_with("You look after one stack of tasks on the Huntaway board"),
        "{told}"
    );
    for line in [
        "Your stack, as it was when this run started: \"Sign-in\"\n".to_owned(),
        format!("\n1. WEB-1 [todo] Sign-in (id {})\n", a.id),
        format!(
            "\n2. WEB-2 [todo] Admin portal (id {}), lands after WEB-1\n",
            t2.id
        ),
        format!(
            "\n3. WEB-3 [todo] Word import (id {}), lands after WEB-2",
            c.id
        ),
    ] {
        assert!(told.contains(&line), "no {line:?} in {told}");
    }
    // Its first prompt is the message, as a conversation's.
    assert_eq!(
        b.prompts()
            .start(&thread.id, "Restack it, please.", vec![])
            .unwrap(),
        "Restack it, please."
    );
}

#[tokio::test(start_paused = true)]
async fn tells_the_thread_where_each_levels_work_is() {
    let (b, a, t2, c, _) = stack_board().await;
    let thread = b.threads.thread(&a.id).unwrap();
    b.done(&a.id, "done").await;
    b.sql(
        "UPDATE tasks SET stack_title = ' Login ', stack_description = ' All of it. ' WHERE id = ?1",
        [&a.id],
    );
    b.sql(
        "UPDATE tasks SET branch = 'ia/web-2', base_branch = 'ia/web-1', worktree_path = '/w/2', worktree_state = 'ready', \
         pr_url = 'https://github.com/o/web/pull/2', github_stack = 7, restack = 'due', running = 1 WHERE id = ?1",
        [&t2.id],
    );
    // Its folder is still being made, and the board couldn't restack it.
    b.sql(
        "UPDATE tasks SET worktree_path = '/w/3', worktree_state = 'setting_up', restack = 'conflict' WHERE id = ?1",
        [&c.id],
    );
    let told = b.told(&thread.id).await;
    let brief = format!(
        "\n\nYour stack, as it was when this run started: \"Login\": All of it.\nIts levels, bottom first:\n\
         1. WEB-1 [merged] Sign-in (id {a})\n\
         2. WEB-2 [todo, its agent is running] Admin portal (id {t2}), lands after WEB-1\n   \
         branch `ia/web-2` on `ia/web-1`, start ref `refs/huntaway/start/{t2}`\n   worktree /w/2\n   \
         pull request https://github.com/o/web/pull/2 (in GitHub stack #7)\n   \
         restack due: the board is restacking it\n\
         3. WEB-3 [todo] Word import (id {c}), lands after WEB-2\n   restack conflict: the board couldn't restack it",
        a = a.id,
        t2 = t2.id,
        c = c.id
    );
    assert!(told.contains(&brief), "{told}");
}

#[tokio::test(start_paused = true)]
async fn stays_with_the_stack_when_its_bottom_is_deleted_and_goes_with_the_last_of_it() {
    let (b, a, t2, c, _) = stack_board().await;
    let made = b.threads.thread(&t2.id).unwrap();
    b.delete(&a.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), t2.id);
    assert_eq!(b.threads.thread(&c.id).unwrap().id, made.id);
    // With nothing landing after it, the thread goes with it.
    b.delete(&c.id).await;
    b.delete(&t2.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), "gone");
}

#[tokio::test(start_paused = true)]
async fn keeps_the_thread_with_the_stack_when_its_merged_bottom_is_deleted() {
    let (b, a, t2, c, _) = stack_board().await;
    let made = b.threads.thread(&c.id).unwrap();
    b.done(&a.id, "done").await;
    b.settle_all().await;
    b.delete_merged(&a.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), t2.id);
    assert_eq!(b.threads.thread(&c.id).unwrap().id, made.id);
    // Two levels merged and deleted from the bottom: the last one left is no stack, and its thread goes.
    b.done(&t2.id, "done").await;
    b.settle_all().await;
    b.delete_merged(&t2.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), "gone");
}

#[tokio::test(start_paused = true)]
async fn follows_the_stacks_bottom_and_the_part_a_split_takes_and_goes_once_theres_no_stack() {
    let (b, a, t2, c, lone) = stack_board().await;
    let made = b.threads.thread(&t2.id).unwrap();
    // A level put below the bottom is the bottom now.
    b.lands_after(&a, Some(&lone)).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), lone.id);
    // Split off below the bottom: it stays with the rest of the stack.
    b.lands_after(&a, None).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), a.id);
    // Split in the middle, leaving the bottom alone: it goes with the part that's still a stack.
    b.lands_after(&t2, None).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), t2.id);
    assert_eq!(b.threads.thread(&c.id).unwrap().id, made.id);
    assert!(invalid(b.threads.thread(&a.id)));
    // The two-level stack's bottom deleted (not merged): what's left waits for the user under the level held on it.
    b.delete(&t2.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), c.id);
    // Closed too: no stack is left, and its thread goes.
    b.done(&c.id, "not_done").await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), "gone");
}

#[tokio::test(start_paused = true)]
async fn stays_with_the_stack_when_a_middle_level_is_deleted_held_and_once_restacked() {
    let (b, a, t2, c, _) = stack_board().await;
    let made = b.threads.thread(&c.id).unwrap();
    b.delete(&t2.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), c.id);
    let told = b.told(&made.id).await;
    let says = format!(
        "the level below WEB-3 (\"Word import\", id {}) was deleted",
        c.id
    );
    assert!(told.contains(&says), "{told}");
    // Restacked onto the bottom: one stack again, with the same thread under its bottom.
    b.lands_after(&b.reload(&c.id), Some(&a)).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), a.id);
    assert_eq!(b.threads.thread(&c.id).unwrap().id, made.id);
}

#[tokio::test(start_paused = true)]
async fn follows_the_levels_on_a_deleted_middle_level_thats_still_a_stack() {
    let (b, _a, t2, c, _) = stack_board().await;
    let d = b.mk("Export", Some(&c), json!({"project_id": "pr"})).await;
    let made = b.threads.thread(&d.id).unwrap();
    b.change(
        &c.id,
        TaskColumns {
            running: Some(true),
            ..Default::default()
        },
    )
    .await;
    b.settle_all().await;
    b.delete(&t2.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), c.id);
    assert_eq!(b.threads.thread(&d.id).unwrap().id, made.id);
}

#[tokio::test(start_paused = true)]
async fn isnt_something_a_task_can_wait_for_start_from_or_merge_into() {
    let (b, _a, t2, _c, lone) = stack_board().await;
    let made = b.threads.thread(&t2.id).unwrap();
    for patch in [
        json!({"depends_on": [made.id]}),
        json!({"merges_into": made.id}),
        json!({"start_from": {"type": "task", "task_id": made.id}}),
    ] {
        let patch = serde_json::from_value(patch).unwrap();
        assert!(invalid(
            b.areas.tasks_update(&lone.id, &patch, &Actor::User).await
        ));
    }
}

#[tokio::test(start_paused = true)]
async fn keeps_the_stacks_thread_when_a_merged_level_above_the_bottom_is_deleted() {
    let (b, a, t2, c, _) = stack_board().await;
    let d = b.mk("Export", Some(&c), json!({"project_id": "pr"})).await;
    let made = b.threads.thread(&d.id).unwrap();
    for t in [&a, &t2] {
        b.done(&t.id, "done").await;
    }
    b.settle_all().await;
    b.delete(&t2.id).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&made.id), c.id);
    assert_eq!(b.threads.thread(&d.id).unwrap().id, made.id);
}

#[tokio::test(start_paused = true)]
async fn keeps_the_older_thread_when_two_stacks_are_joined_whichever_side_its_on() {
    let (b, a, t2, c, _) = stack_board().await;
    let x = b.mk("Other", None, json!({"project_id": "pr"})).await;
    b.update_pinned(&x).await;
    let y = b
        .mk("Other on it", Some(&x), json!({"project_id": "pr"}))
        .await;
    let older = b.threads.thread(&y.id).unwrap();
    // Made a second later.
    let newer = b.threads.thread(&c.id).unwrap();
    b.sql(
        "UPDATE tasks SET created_at = '2099-01-01T00:00:00.000Z' WHERE id = ?1",
        [&newer.id],
    );
    b.settle_all().await;
    b.lands_after(&b.reload(&x.id), Some(&c)).await;
    b.settle_all().await;
    assert_eq!(b.parent_of(&newer.id), "gone");
    assert_eq!(b.parent_of(&older.id), a.id);
    assert_eq!(b.threads.thread(&t2.id).unwrap().id, older.id);
}
