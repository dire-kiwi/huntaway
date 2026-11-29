//! Stack threads and stack titles on the board's services (apps/server/src/tasks/StackThreads.test.ts and
//! apps/server/src/agents/StackTitles.test.ts), with a reactor of the two steps the server's reactor runs for a
//! `TaskChanged` (`StackTitles::changed`, then `StackThreads::settle` and the threads it gives deleted), a scripted
//! title model, and the clock paused. Left out: the system prompts a stack thread and its levels are told (huntaway's
//! `Prompts`, which leaves the stack facts out on this host), the agent's login a title is written with as Codex (the
//! title model is R3.6's: the writer is given the bottom's config, which the case checks), MCP's `get_task`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_flow::merge::stack_threads::StackThreads;
use huntaway_flow::merge::stack_titles::{
    BoxFuture, StackEdit, StackTitleWriter, StackTitles, stack_input,
};
use huntaway_platform::changes::{Actor, Change};
use huntaway_protocol::contracts::{NewTask, StartFrom, Status, Task, TaskType};
use huntaway_store::rows::agent_config::AgentConfigRow;
use serde_json::json;
use tokio::sync::Notify;

const AT: &str = "2026-11-12T00:00:00.000Z";

/// A reply held until released: (released, taken).
type Gate = (Arc<Notify>, Arc<Notify>);

/// The title model, scripted: what it was asked, the configs it was asked as, and its replies (pushed ones first, each
/// optionally held until released, else the standing reply).
#[derive(Default)]
struct Script {
    asked: Mutex<Vec<String>>,
    configs: Mutex<Vec<Option<String>>>,
    reply: Mutex<String>,
    pushed: Mutex<Vec<(String, Option<Gate>)>>,
}

impl StackTitleWriter for Script {
    fn ask<'a>(
        &'a self,
        _: &'a Task,
        config: Option<&'a AgentConfigRow>,
        text: &'a str,
    ) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(text.to_owned());
            self.configs.lock().unwrap().push(config.and_then(|c| {
                serde_json::to_value(c.agent)
                    .ok()?
                    .as_str()
                    .map(str::to_owned)
            }));
            let next = {
                let mut p = self.pushed.lock().unwrap();
                (!p.is_empty()).then(|| p.remove(0))
            };
            match next {
                Some((text, gate)) => {
                    if let Some((gate, took)) = gate {
                        took.notify_one();
                        gate.notified().await;
                    }
                    Some(text)
                }
                None => Some(self.reply.lock().unwrap().clone()),
            }
        })
    }
}

struct Board {
    _tmp: tempfile::TempDir,
    areas: Arc<Areas>,
    titles: Arc<StackTitles>,
    threads: Arc<StackThreads>,
    script: Arc<Script>,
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
        let script = Arc::new(Script::default());
        let titles = StackTitles::new(areas.clone(), script.clone());
        let threads = Arc::new(StackThreads::new(areas.clone()));
        let reactor = tokio::spawn({
            let (areas, titles, threads) = (areas.clone(), titles.clone(), threads.clone());
            async move {
                loop {
                    let change = areas.changes.take().await;
                    if let Change::TaskChanged { before, after, .. } = &change {
                        titles.changed(before.as_deref(), after.as_deref()).await;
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
            titles,
            threads,
            script,
            reactor,
        };
        b.profile("p");
        b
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

    fn fields(&self, id: &str) -> (Option<String>, Option<String>, bool) {
        let t = self.reload(id);
        (t.stack_title, t.stack_description, t.stack_pinned)
    }

    fn reply(&self, text: &str) {
        *self.script.reply.lock().unwrap() = text.to_owned();
    }

    fn asked(&self) -> Vec<String> {
        self.script.asked.lock().unwrap().clone()
    }

    /// Let what the changes scheduled settle: the reactor's steps, the pause, and the writes.
    async fn settled(&self) {
        for _ in 0..2 {
            self.areas.changes.idle().await;
            tokio::time::advance(Duration::from_secs(5)).await;
            self.titles.settled().await;
            self.areas.changes.idle().await;
        }
    }

    async fn update(&self, id: &str, edit: StackEdit) -> Result<Task, huntaway_board::Fail> {
        self.titles.update(id, &edit).await
    }

    fn parent_of(&self, id: &str) -> String {
        match self.get(id) {
            None => "gone".into(),
            Some(t) => t.parent_id.unwrap_or_default(),
        }
    }
}

fn none() -> (Option<String>, Option<String>, bool) {
    (None, None, false)
}

fn f(title: &str, description: &str, pinned: bool) -> (Option<String>, Option<String>, bool) {
    (Some(title.into()), Some(description.into()), pinned)
}

fn title(t: &str) -> StackEdit {
    StackEdit {
        title: Some(t.into()),
        ..Default::default()
    }
}

fn regenerate() -> StackEdit {
    StackEdit {
        regenerate: true,
        ..Default::default()
    }
}

fn status(s: Status) -> TaskColumns {
    TaskColumns {
        status: Some(s),
        ..Default::default()
    }
}

fn describe(d: &str) -> TaskColumns {
    TaskColumns {
        description: Some(d.into()),
        ..Default::default()
    }
}

fn retitle(t: &str) -> TaskColumns {
    TaskColumns {
        title: Some(t.into()),
        ..Default::default()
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

// ---- stack titles (StackTitles.test.ts) ----------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn a_stacks_title_is_written_as_it_forms_from_its_levels_in_landing_order_and_kept_on_its_bottom()
 {
    let b = Board::new();
    b.reply("Title: Ship the login rework\nDescription: Rebuilds login on sessions. In two steps.");
    let a = b
        .mk(
            "Add the session table",
            None,
            json!({"description": "Sessions in SQLite"}),
        )
        .await;
    b.settled().await;
    // A task alone isn't a stack.
    assert_eq!(b.asked().len(), 0);
    let t2 = b.mk("Use sessions in login", Some(&a), json!({})).await;
    b.settled().await;
    assert_eq!(
        b.asked(),
        [
            "<stack>\n<task n=\"1\">\n<title>Add the session table</title>\n<description>\nSessions in SQLite\n</description>\n</task>\n<task n=\"2\">\n<title>Use sessions in login</title>\n</task>\n</stack>"
        ]
    );
    assert_eq!(
        b.fields(&a.id),
        f(
            "Ship the login rework",
            "Rebuilds login on sessions. In two steps.",
            false
        )
    );
    assert_eq!(b.fields(&t2.id), none());

    // A change that doesn't change what they're written from doesn't ask again.
    b.change(&t2.id, status(Status::InProgress)).await;
    b.change(
        &a.id,
        TaskColumns {
            starred: Some(true),
            ..Default::default()
        },
    )
    .await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
    // A level's description does, and so does a new title.
    b.reply("Title: Ship sessions\nDescription: Login and logout on sessions.");
    b.change(&t2.id, describe("And logout")).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 2);
    assert_eq!(
        b.fields(&a.id),
        f("Ship sessions", "Login and logout on sessions.", false)
    );
    b.change(&t2.id, retitle("Move login to sessions")).await;
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 3);
    assert!(all[2].contains("<title>Move login to sessions</title>"));
}

#[tokio::test(start_paused = true)]
async fn a_task_created_on_another_forms_a_stack_one_merging_into_it_isnt_a_level() {
    let b = Board::new();
    b.project("pr", "WEB");
    b.reply("Title: Dark mode\nDescription: Adds a dark theme.");
    let first = b
        .create(json!({"project_id": "pr", "title": "Theme tokens", "use_worktree": true}))
        .await;
    b.create(json!({"project_id": "pr", "title": "Dark palette", "use_worktree": true, "start_from": "WEB-1"}))
        .await;
    b.create(json!({"project_id": "pr", "title": "Into it", "use_worktree": true, "merges_into": "WEB-1"}))
        .await;
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 1);
    assert!(!all[0].contains("Into it"));
    assert_eq!(
        b.fields(&first.id),
        f("Dark mode", "Adds a dark theme.", false)
    );
}

#[tokio::test(start_paused = true)]
async fn levels_made_in_a_row_are_written_once_and_never_two_at_once() {
    let b = Board::new();
    b.reply("Title: Four steps\nDescription: All four.");
    let a = b.mk("One", None, json!({})).await;
    let t2 = b.mk("Two", Some(&a), json!({})).await;
    let c = b.mk("Three", Some(&t2), json!({})).await;
    b.mk("Four", Some(&c), json!({})).await;
    b.change(&t2.id, describe("more")).await;
    b.change(&t2.id, describe("more still")).await;
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 1);
    assert!(all[0].contains("<title>Four</title>") && all[0].contains("more still"));

    // A change while one's being written waits for it, and is then written from what the levels say by then.
    let (gate, took) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    b.script.pushed.lock().unwrap().push((
        "Title: Slow\nDescription: x".into(),
        Some((gate.clone(), took.clone())),
    ));
    b.change(&c.id, retitle("Three, changed")).await;
    b.areas.changes.idle().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    took.notified().await;
    b.change(&c.id, retitle("Three, changed again")).await;
    b.areas.changes.idle().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    assert_eq!(b.asked().len(), 2);
    gate.notify_one();
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 3);
    assert!(all[2].contains("Three, changed again"));
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Four steps"));
}

#[tokio::test(start_paused = true)]
async fn a_fork_is_one_stack_in_landing_order() {
    let b = Board::new();
    b.reply("Title: Search\nDescription: Search everywhere.");
    let a = b.mk("Index", None, json!({})).await;
    let q = b.mk("Query", Some(&a), json!({})).await;
    b.mk("Beside it", Some(&a), json!({})).await;
    b.mk("Ranking", Some(&q), json!({})).await;
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 1);
    assert!(all[0].contains("<task n=\"3\">\n<title>Ranking</title>"));
    assert!(all[0].contains("<task n=\"4\" lands_after=\"1\">\n<title>Beside it</title>"));
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Search"));
}

#[tokio::test(start_paused = true)]
async fn a_stack_whose_tasks_are_all_done_isnt_written_unless_asked() {
    let b = Board::new();
    b.reply("Title: Done work\nDescription: Old.");
    let a = b.mk("A", None, json!({"status": "done"})).await;
    b.mk("B", Some(&a), json!({"status": "done"})).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 0);
    b.update(&a.id, regenerate()).await.unwrap();
    b.settled().await;
    assert_eq!(b.fields(&a.id), f("Done work", "Old.", false));
}

#[tokio::test(start_paused = true)]
async fn edited_by_hand_they_stay_until_regenerated() {
    let b = Board::new();
    b.reply("Title: Model's\nDescription: The model's.");
    let a = b.mk("A", None, json!({})).await;
    let t2 = b.mk("B", Some(&a), json!({})).await;
    b.settled().await;
    // Through any task of the stack, answered with its bottom.
    let t = b.update(&t2.id, title("  Mine  ")).await.unwrap();
    assert_eq!(
        (
            t.id.as_str(),
            t.stack_title.as_deref(),
            t.stack_description.as_deref(),
            t.stack_pinned
        ),
        (a.id.as_str(), Some("Mine"), Some("The model's."), true)
    );
    b.update(
        &a.id,
        StackEdit {
            description: Some("My own.".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    b.mk("C", Some(&t2), json!({})).await;
    b.change(&t2.id, describe("changed")).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
    assert_eq!(b.fields(&a.id), f("Mine", "My own.", true));
    let u = b.update(&t2.id, regenerate()).await.unwrap();
    assert!(!u.stack_pinned);
    b.settled().await;
    assert_eq!(b.asked().len(), 2);
    assert_eq!(b.fields(&a.id), f("Model's", "The model's.", false));

    for edit in [
        StackEdit::default(),
        StackEdit {
            title: Some("x".into()),
            regenerate: true,
            ..Default::default()
        },
        title(&"x".repeat(201)),
    ] {
        assert!(invalid(b.update(&t2.id, edit).await));
    }
    // Not for a task that isn't in a stack, or isn't there.
    let alone = b.mk("Alone", None, json!({})).await;
    assert!(invalid(b.update(&alone.id, title("x")).await));
    assert!(matches!(
        b.update("nope", title("x")).await,
        Err(huntaway_board::Fail::Error(
            huntaway_protocol::errors::RpcError::NotFound { .. }
        ))
    ));
    // Nor for another profile's: a task of its that names one of this one's as the task it starts from.
    b.profile("q");
    let theirs = b.mk("Theirs", None, json!({"profile_id": "q"})).await;
    b.areas
        .db
        .tx(|tx| {
            tx.execute(
                "UPDATE tasks SET start_from = ?1 WHERE id = ?2",
                rusqlite::params![
                    json!({"type": "task", "task_id": a.id}).to_string(),
                    theirs.id
                ],
            )
        })
        .unwrap();
    assert!(invalid(b.update(&theirs.id, title("Taken")).await));
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Model's"));
}

#[tokio::test(start_paused = true)]
async fn given_a_level_below_or_joined_to_another_stack_the_fields_go_to_the_new_bottom() {
    let b = Board::new();
    b.reply("Title: First\nDescription: One.");
    let a = b.mk("A", None, json!({})).await;
    let t2 = b.mk("B", Some(&a), json!({})).await;
    b.settled().await;
    b.update(&a.id, title("Pinned")).await.unwrap();
    let z = b.mk("Z", None, json!({})).await;
    b.lands_after(&b.reload(&a.id), Some(&z)).await;
    b.settled().await;
    assert_eq!(b.fields(&z.id), f("Pinned", "One.", true));
    assert_eq!(b.fields(&a.id), none());
    assert_eq!(b.asked().len(), 1);

    // Joined to another stack, whose bottom keeps its own (unpinned, so they're written again).
    b.reply("Title: Other\nDescription: Two.");
    let x = b.mk("X", None, json!({})).await;
    let y = b.mk("Y", Some(&x), json!({})).await;
    b.settled().await;
    assert_eq!(b.fields(&x.id), f("Other", "Two.", false));
    b.update(&z.id, regenerate()).await.unwrap();
    b.settled().await;
    assert_eq!(b.reload(&z.id).stack_title.as_deref(), Some("Other"));
    b.reply("Title: Joined\nDescription: Both.");
    b.lands_after(&b.reload(&z.id), Some(&y)).await;
    b.settled().await;
    assert_eq!(b.fields(&x.id), f("Joined", "Both.", false));
    for t in [&z, &a, &t2, &y] {
        assert_eq!(b.fields(&t.id), none(), "{}", t.title);
    }
    assert!(b.asked().last().unwrap().contains("<title>B</title>"));
}

#[tokio::test(start_paused = true)]
async fn a_stack_split_in_two_keeps_its_fields_and_the_part_split_off_is_written() {
    let b = Board::new();
    b.reply("Title: Whole\nDescription: All of it.");
    let a = b.mk("A", None, json!({})).await;
    let t2 = b.mk("B", Some(&a), json!({})).await;
    let c = b.mk("C", Some(&t2), json!({})).await;
    b.mk("D", Some(&c), json!({})).await;
    b.settled().await;
    b.update(&a.id, title("Kept")).await.unwrap();
    b.reply("Title: Split off\nDescription: The top.");
    b.lands_after(&b.reload(&c.id), None).await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), f("Kept", "All of it.", true));
    assert_eq!(b.fields(&c.id), f("Split off", "The top.", false));
    // It stops being a level by merging into a task instead: A's stack is A alone, and has none.
    b.change(
        &t2.id,
        TaskColumns {
            merges_into: Some(Some(a.id.clone())),
            ..Default::default()
        },
    )
    .await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), none());
}

#[tokio::test(start_paused = true)]
async fn deleting_the_bottom_a_middle_level_or_the_last_level() {
    let b = Board::new();
    b.reply("Title: Gen\nDescription: Generated.");
    // The bottom: its fields go to the new bottom.
    let a = b.mk("A", None, json!({})).await;
    let t2 = b.mk("B", Some(&a), json!({})).await;
    b.mk("C", Some(&t2), json!({})).await;
    b.settled().await;
    b.update(&a.id, title("Mine")).await.unwrap();
    b.delete(&a.id).await;
    b.settled().await;
    assert_eq!(b.fields(&t2.id), f("Mine", "Generated.", true));

    // Unpinned, they go there too and are written again, without what was deleted.
    let a = b.mk("A2", None, json!({})).await;
    let t2 = b.mk("B2", Some(&a), json!({})).await;
    b.mk("C2", Some(&t2), json!({})).await;
    b.settled().await;
    b.reply("Title: After\nDescription: Without A2.");
    b.delete(&a.id).await;
    b.settled().await;
    assert_eq!(b.fields(&t2.id), f("After", "Without A2.", false));
    assert!(!b.asked().last().unwrap().contains("A2"));

    // A level in the middle: the levels below and above are each alone, and so not stacks.
    b.reply("Title: Gen\nDescription: Generated.");
    let a = b.mk("A3", None, json!({})).await;
    let t2 = b.mk("B3", Some(&a), json!({})).await;
    let c = b.mk("C3", Some(&t2), json!({})).await;
    b.settled().await;
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Gen"));
    b.delete(&t2.id).await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), none());
    assert_eq!(b.fields(&c.id), none());

    // The last level: the stack's gone.
    let a = b.mk("A4", None, json!({})).await;
    let t2 = b.mk("B4", Some(&a), json!({})).await;
    b.settled().await;
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Gen"));
    b.delete(&t2.id).await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), none());
}

#[tokio::test(start_paused = true)]
async fn stacks_from_before_are_written_once_after_a_start() {
    let b = Board::new();
    let a = b.mk("A", None, json!({})).await;
    let t2 = b.mk("B", None, json!({})).await;
    let d = b.mk("D", None, json!({"status": "done"})).await;
    let e = b.mk("E", None, json!({"status": "done"})).await;
    // Made as stacks while the board wasn't looking (no change told).
    for (t, below) in [(&t2, &a), (&e, &d)] {
        b.sql(
            "UPDATE tasks SET start_from = ?1 WHERE id = ?2",
            rusqlite::params![
                json!({"type": "task", "task_id": below.id}).to_string(),
                t.id
            ],
        );
    }
    b.reply("Title: Upgraded\nDescription: From before.");
    b.areas.changes.idle().await;
    b.titles.resume();
    tokio::time::advance(Duration::from_secs(60)).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
    assert_eq!(b.fields(&a.id), f("Upgraded", "From before.", false));
    // The next start has nothing to write.
    b.titles.resume();
    tokio::time::advance(Duration::from_secs(60)).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn written_with_the_bottoms_config() {
    let b = Board::new();
    b.reply("Title: T\nDescription: D.");
    for agent in ["codex", "claude"] {
        let id = format!("cfg-{agent}");
        b.sql(
            "INSERT INTO agent_configs (id, name, config_dir, agent, created_at) VALUES (?1, ?2, ?3, ?2, ?4)",
            rusqlite::params![id, agent, format!("/tmp/.{agent}-a"), AT],
        );
        b.sql(
            "UPDATE profiles SET claude_config_ids = ?1 WHERE id = 'p'",
            [json!([id]).to_string()],
        );
        let a = b
            .mk(
                &format!("On {agent}"),
                None,
                json!({"claude_config_id": id}),
            )
            .await;
        b.mk("Above", Some(&a), json!({})).await;
        b.settled().await;
        assert_eq!(
            b.script
                .configs
                .lock()
                .unwrap()
                .last()
                .cloned()
                .flatten()
                .as_deref(),
            Some(agent)
        );
        assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("T"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_split_that_leaves_the_bottom_on_its_own_hands_its_fields_to_the_rest() {
    let b = Board::new();
    for how in ["deleted", "detached"] {
        for pinned in [true, false] {
            let what = format!("{how}, {}", if pinned { "pinned" } else { "unpinned" });
            b.reply("Title: Whole\nDescription: All four.");
            let a = b.mk(&format!("A {what}"), None, json!({})).await;
            let t2 = b.mk(&format!("B {what}"), Some(&a), json!({})).await;
            let c = b.mk(&format!("C {what}"), Some(&t2), json!({})).await;
            b.mk(&format!("D {what}"), Some(&c), json!({})).await;
            b.settled().await;
            if pinned {
                b.update(&a.id, title("Mine")).await.unwrap();
            }
            b.reply("Title: Rest\nDescription: Without A.");
            let calls = b.asked().len();
            if how == "deleted" {
                b.delete(&t2.id).await;
            } else {
                b.lands_after(&b.reload(&t2.id), None).await;
            }
            b.settled().await;
            let rest = if how == "deleted" { &c } else { &t2 };
            assert_eq!(b.fields(&a.id), none(), "{what}");
            assert_eq!(
                b.fields(&rest.id),
                if pinned {
                    f("Mine", "All four.", true)
                } else {
                    f("Rest", "Without A.", false)
                },
                "{what}"
            );
            assert_eq!(b.asked().len(), calls + usize::from(!pinned), "{what}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn what_its_written_from_cuts_long_descriptions() {
    let b = Board::new();
    let a = b
        .mk("A", None, json!({"description": "y".repeat(5000)}))
        .await;
    let t2 = b.mk("B", Some(&a), json!({})).await;
    let rows = vec![b.reload(&a.id), b.reload(&t2.id)];
    let st = huntaway_board::tasks::lanes::stack_of(&rows, &rows[1]).unwrap();
    let text = stack_input(&rows, &st.levels);
    assert!(text.contains(&format!("{}…\n</description>", "y".repeat(1000))));
    assert!(!text.contains(&"y".repeat(1001)));
}

// ---- stack threads (StackThreads.test.ts) --------------------------------------------------------------------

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

    /// A merged task deleted as TaskDeletion deletes it: the levels on it unstacked first (`TaskBase.unstack`, which
    /// starts them from where their own work starts), then its row.
    async fn delete_merged(&self, id: &str) {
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
        // TaskDeletion's `rehome` (the thread moved where its stack is before the row goes) is the reactor's settle
        // here, once the levels are unstacked: the board's delete gives a thread only to a level still on the task.
        self.areas.changes.idle().await;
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
