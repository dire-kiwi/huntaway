//! agents/StackTitles.test.ts: a stack's title and description, kept on its bottom task and written by the scripted
//! title model as the stack forms and its levels change, on the board's tasks service with a stand-in reactor that hands
//! each change to `StackTitles::changed`. The pause (5 s) and the pass after a start (60 s) are on tokio's paused
//! clock.

use std::sync::Arc;
use std::time::Duration;

use huntaway_agents::titles::model::ScriptedTitleModel;
use huntaway_agents::titles::stack::{StackEdit, StackTitles, parse_stack_reply, stack_input_of};
use huntaway_board::Areas;
use huntaway_board::tasks::TaskColumns;
use huntaway_board::tasks::lanes::stack_of;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{NewProject, NewTask, StartFrom, Status, Task};
use serde_json::{Value, json};
use tokio::sync::oneshot;

const AT: &str = "2026-11-12T00:00:00.000Z";

struct Board {
    _tmp: tempfile::TempDir,
    areas: Arc<Areas>,
    script: Arc<ScriptedTitleModel>,
    stacks: Arc<StackTitles>,
}

type F = (Option<String>, Option<String>, bool);

fn none() -> F {
    (None, None, false)
}

fn f(t: &str, d: &str, pinned: bool) -> F {
    (Some(t.into()), Some(d.into()), pinned)
}

impl Board {
    fn new() -> Board {
        let tmp = tempfile::tempdir().unwrap();
        let areas = Arc::new(Areas::test(tmp.path()));
        let script = Arc::new(ScriptedTitleModel::new());
        let stacks = StackTitles::new(areas.clone(), script.clone());
        let (a, s) = (areas.clone(), stacks.clone());
        // The reactor's step for stacks.
        tokio::spawn(async move {
            loop {
                let c = a.changes.take().await;
                s.changed(&c).await;
                a.changes.done();
            }
        });
        let b = Board {
            _tmp: tmp,
            areas,
            script,
            stacks,
        };
        b.profile("p");
        b
    }

    fn sql(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) {
        self.areas.db.tx(|tx| tx.execute(sql, p)).unwrap();
    }

    fn profile(&self, id: &str) {
        self.sql(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (?1, ?1, ?2)",
            &[&id, &AT],
        );
    }

    async fn lands_after(&self, t: &str, below: Option<&str>) -> Task {
        let start = below.map(|b| StartFrom::Task {
            task_id: b.to_owned(),
        });
        self.areas
            .tasks_change(
                t,
                |_| {
                    Some(TaskColumns {
                        start_from: Some(start),
                        ..TaskColumns::default()
                    })
                },
                &Actor::User,
            )
            .await
            .unwrap()
    }

    async fn mk_in(&self, title: &str, below: Option<&str>, more: Value, profile: &str) -> Task {
        self.profile(profile);
        let mut v = json!({"profile_id": profile, "title": title});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        let input: NewTask = serde_json::from_value(v).unwrap();
        let made = self.areas.tasks_create(&input, &Actor::User).await.unwrap();
        match below {
            Some(b) => self.lands_after(&made.id, Some(b)).await,
            None => made,
        }
    }

    async fn mk(&self, title: &str, below: Option<&Task>) -> Task {
        self.mk_in(title, below.map(|b| b.id.as_str()), json!({}), "p")
            .await
    }

    fn reload(&self, id: &str) -> Task {
        self.areas.tasks_get_by_id(id).unwrap()
    }

    fn fields(&self, id: &str) -> F {
        let t = self.reload(id);
        (t.stack_title, t.stack_description, t.stack_pinned)
    }

    async fn settled(&self) {
        for _ in 0..2 {
            self.areas.changes.idle().await;
            tokio::time::advance(Duration::from_secs(5)).await;
            self.stacks.settled().await;
            self.areas.changes.idle().await;
        }
    }

    fn reply(&self, text: &str) {
        self.script.set_reply(Some(text));
    }

    fn asked(&self) -> Vec<String> {
        self.script.asked()
    }

    async fn edit(&self, id: &str, columns: TaskColumns) {
        self.areas
            .tasks_change(id, |_| Some(columns), &Actor::User)
            .await
            .unwrap();
    }

    async fn del(&self, id: &str) {
        self.areas
            .tasks_delete(id, false, &Actor::User)
            .await
            .unwrap();
    }

    async fn update(&self, id: &str, edit: StackEdit) -> Result<Task, String> {
        self.stacks.update(id, &edit).await.map_err(|e| match e {
            huntaway_board::Fail::Error(e) => e.tag().to_owned(),
            huntaway_board::Fail::Defect(d) => d,
        })
    }

    /// `start_from` written as if the board wasn't looking (no change told).
    fn starts_on_quietly(&self, id: &str, on: &str) {
        let v = json!({"type": "task", "task_id": on}).to_string();
        self.sql("UPDATE tasks SET start_from = ?1 WHERE id = ?2", &[&v, &id]);
    }

    fn projectless(&self) -> Vec<Task> {
        self.areas
            .db
            .read(|c| -> Result<Vec<Task>, huntaway_board::Fail> {
                let mut st = c.prepare(
                    "SELECT id FROM tasks WHERE project_id IS NULL AND profile_id = 'p' ORDER BY created_at",
                )?;
                let ids = st
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                huntaway_board::tasks::repo::get_many(c, &ids)
            })
            .unwrap()
    }
}

fn title(t: &str) -> StackEdit {
    StackEdit {
        title: Some(t.into()),
        ..StackEdit::default()
    }
}

fn regenerate() -> StackEdit {
    StackEdit {
        regenerate: Some(true),
        ..StackEdit::default()
    }
}

#[tokio::test(start_paused = true)]
async fn a_stacks_title_is_written_as_it_forms_from_its_levels_in_landing_order_and_kept_on_its_bottom()
 {
    let b = Board::new();
    b.reply("Title: Ship the login rework\nDescription: Rebuilds login on sessions. In two steps.");
    let a = b
        .mk_in(
            "Add the session table",
            None,
            json!({"description": "Sessions in SQLite"}),
            "p",
        )
        .await;
    b.settled().await;
    assert_eq!(b.asked().len(), 0);
    let t2 = b.mk("Use sessions in login", Some(&a)).await;
    b.settled().await;
    assert_eq!(
        b.asked(),
        vec!["<stack>\n<task n=\"1\">\n<title>Add the session table</title>\n<description>\nSessions in SQLite\n</description>\n</task>\n<task n=\"2\">\n<title>Use sessions in login</title>\n</task>\n</stack>".to_owned()]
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

    b.edit(
        &t2.id,
        TaskColumns {
            status: Some(Status::InProgress),
            ..TaskColumns::default()
        },
    )
    .await;
    b.edit(
        &a.id,
        TaskColumns {
            starred: Some(true),
            ..TaskColumns::default()
        },
    )
    .await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
    b.reply("Title: Ship sessions\nDescription: Login and logout on sessions.");
    b.edit(
        &t2.id,
        TaskColumns {
            description: Some("And logout".into()),
            ..TaskColumns::default()
        },
    )
    .await;
    b.settled().await;
    assert_eq!(b.asked().len(), 2);
    assert_eq!(
        b.fields(&a.id),
        f("Ship sessions", "Login and logout on sessions.", false)
    );
    b.edit(
        &t2.id,
        TaskColumns {
            title: Some("Move login to sessions".into()),
            ..TaskColumns::default()
        },
    )
    .await;
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 3);
    assert!(all[2].contains("<title>Move login to sessions</title>"));
}

#[tokio::test(start_paused = true)]
async fn a_task_created_on_another_forms_a_stack_one_merging_into_it_isnt_a_level() {
    let b = Board::new();
    let project: NewProject = serde_json::from_value(
        json!({"profile_id": "p", "name": "web", "key": "WEB", "repo_path": "/tmp/no-such-repo"}),
    )
    .unwrap();
    let project = b.areas.projects_create(&project).await.unwrap();
    b.reply("Title: Dark mode\nDescription: Adds a dark theme.");
    let mk = |v: Value| {
        let areas = b.areas.clone();
        async move {
            let input: NewTask = serde_json::from_value(v).unwrap();
            areas.tasks_create(&input, &Actor::User).await.unwrap()
        }
    };
    let first =
        mk(json!({"project_id": project.id, "title": "Theme tokens", "use_worktree": true})).await;
    mk(json!({"project_id": project.id, "title": "Dark palette", "use_worktree": true, "start_from": "WEB-1"})).await;
    mk(json!({"project_id": project.id, "title": "Into it", "use_worktree": true, "merges_into": "WEB-1"})).await;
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
    let a = b.mk("One", None).await;
    let t2 = b.mk("Two", Some(&a)).await;
    let c = b.mk("Three", Some(&t2)).await;
    b.mk("Four", Some(&c)).await;
    let desc = |d: &str| TaskColumns {
        description: Some(d.into()),
        ..TaskColumns::default()
    };
    b.edit(&t2.id, desc("more")).await;
    b.edit(&t2.id, desc("more still")).await;
    b.settled().await;
    let all = b.asked();
    assert_eq!(all.len(), 1);
    assert!(
        all[0].contains("<title>Four</title>") && all[0].contains("more still"),
        "{}",
        all[0]
    );

    let (open, gate) = oneshot::channel();
    let (took_tx, took) = oneshot::channel();
    b.script
        .push("Title: Slow\nDescription: x", Some(gate), Some(took_tx));
    let named = |t: &str| TaskColumns {
        title: Some(t.into()),
        ..TaskColumns::default()
    };
    b.edit(&c.id, named("Three, changed")).await;
    b.areas.changes.idle().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    took.await.unwrap();
    b.edit(&c.id, named("Three, changed again")).await;
    b.areas.changes.idle().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    assert_eq!(b.asked().len(), 2);
    open.send(()).unwrap();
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
    let a = b.mk("Index", None).await;
    let t2 = b.mk("Query", Some(&a)).await;
    let c = b.mk("Beside it", Some(&a)).await;
    let d = b.mk("Ranking", Some(&t2)).await;
    b.settled().await;
    let rows = b.projectless();
    for t in [&a, &t2, &c, &d] {
        let now = rows.iter().find(|x| x.id == t.id).unwrap();
        assert_eq!(stack_of(&rows, now).unwrap().bottom.id, a.id);
    }
    let now = rows.iter().find(|x| x.id == c.id).unwrap();
    let titles: Vec<&str> = stack_of(&rows, now)
        .unwrap()
        .levels
        .iter()
        .map(|t| t.title.as_str())
        .collect();
    assert_eq!(titles, ["Index", "Query", "Ranking", "Beside it"]);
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
    let a = b.mk_in("A", None, json!({"status": "done"}), "p").await;
    b.mk_in("B", Some(&a.id), json!({"status": "done"}), "p")
        .await;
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
    let a = b.mk("A", None).await;
    let t2 = b.mk("B", Some(&a)).await;
    b.settled().await;
    let t = b.update(&t2.id, title("  Mine  ")).await.unwrap();
    assert_eq!(
        (
            t.id.clone(),
            t.stack_title.clone(),
            t.stack_description.clone(),
            t.stack_pinned
        ),
        (
            a.id.clone(),
            Some("Mine".into()),
            Some("The model's.".into()),
            true
        )
    );
    b.update(
        &a.id,
        StackEdit {
            description: Some("My own.".into()),
            ..StackEdit::default()
        },
    )
    .await
    .unwrap();
    b.mk("C", Some(&t2)).await;
    b.edit(
        &t2.id,
        TaskColumns {
            description: Some("changed".into()),
            ..TaskColumns::default()
        },
    )
    .await;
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
            regenerate: Some(true),
            ..StackEdit::default()
        },
        title(&"x".repeat(201)),
    ] {
        assert_eq!(
            b.update(&t2.id, edit.clone()).await.err().as_deref(),
            Some("Invalid"),
            "{edit:?}"
        );
    }
    let alone = b.mk("Alone", None).await;
    assert_eq!(
        b.update(&alone.id, title("x")).await.err().as_deref(),
        Some("Invalid")
    );
    assert_eq!(
        b.update("nope", title("x")).await.err().as_deref(),
        Some("NotFound")
    );
    let theirs = b.mk_in("Theirs", None, json!({}), "q").await;
    b.starts_on_quietly(&theirs.id, &a.id);
    assert_eq!(
        b.update(&theirs.id, title("Taken")).await.err().as_deref(),
        Some("Invalid")
    );
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Model's"));
}

#[tokio::test(start_paused = true)]
async fn given_a_level_below_or_joined_to_another_stack_the_fields_go_to_the_new_bottom() {
    let b = Board::new();
    b.reply("Title: First\nDescription: One.");
    let a = b.mk("A", None).await;
    let t2 = b.mk("B", Some(&a)).await;
    b.settled().await;
    b.update(&a.id, title("Pinned")).await.unwrap();
    let z = b.mk("Z", None).await;
    b.lands_after(&a.id, Some(&z.id)).await;
    b.settled().await;
    assert_eq!(b.fields(&z.id), f("Pinned", "One.", true));
    assert_eq!(b.fields(&a.id), none());
    assert_eq!(b.asked().len(), 1);

    b.reply("Title: Other\nDescription: Two.");
    let x = b.mk("X", None).await;
    let y = b.mk("Y", Some(&x)).await;
    b.settled().await;
    assert_eq!(b.fields(&x.id), f("Other", "Two.", false));
    b.update(&z.id, regenerate()).await.unwrap();
    b.settled().await;
    assert_eq!(b.reload(&z.id).stack_title.as_deref(), Some("Other"));
    b.reply("Title: Joined\nDescription: Both.");
    b.lands_after(&z.id, Some(&y.id)).await;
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
    let a = b.mk("A", None).await;
    let t2 = b.mk("B", Some(&a)).await;
    let c = b.mk("C", Some(&t2)).await;
    b.mk("D", Some(&c)).await;
    b.settled().await;
    b.update(&a.id, title("Kept")).await.unwrap();
    b.reply("Title: Split off\nDescription: The top.");
    b.lands_after(&c.id, None).await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), f("Kept", "All of it.", true));
    assert_eq!(b.fields(&c.id), f("Split off", "The top.", false));
    b.edit(
        &t2.id,
        TaskColumns {
            merges_into: Some(Some(a.id.clone())),
            ..TaskColumns::default()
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
    let a = b.mk("A", None).await;
    let t2 = b.mk("B", Some(&a)).await;
    b.mk("C", Some(&t2)).await;
    b.settled().await;
    b.update(&a.id, title("Mine")).await.unwrap();
    b.del(&a.id).await;
    b.settled().await;
    assert_eq!(b.fields(&t2.id), f("Mine", "Generated.", true));

    let a = b.mk("A2", None).await;
    let t2 = b.mk("B2", Some(&a)).await;
    b.mk("C2", Some(&t2)).await;
    b.settled().await;
    b.reply("Title: After\nDescription: Without A2.");
    b.del(&a.id).await;
    b.settled().await;
    assert_eq!(b.fields(&t2.id), f("After", "Without A2.", false));
    assert!(!b.asked().last().unwrap().contains("A2"));

    b.reply("Title: Gen\nDescription: Generated.");
    let a = b.mk("A3", None).await;
    let t2 = b.mk("B3", Some(&a)).await;
    let c = b.mk("C3", Some(&t2)).await;
    b.settled().await;
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Gen"));
    b.del(&t2.id).await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), none());
    assert_eq!(b.fields(&c.id), none());

    let a = b.mk("A4", None).await;
    let t2 = b.mk("B4", Some(&a)).await;
    b.settled().await;
    assert_eq!(b.reload(&a.id).stack_title.as_deref(), Some("Gen"));
    b.del(&t2.id).await;
    b.settled().await;
    assert_eq!(b.fields(&a.id), none());
}

#[tokio::test(start_paused = true)]
async fn stacks_from_before_are_written_once_after_a_start() {
    let b = Board::new();
    let a = b.mk("A", None).await;
    let t2 = b.mk("B", None).await;
    b.starts_on_quietly(&t2.id, &a.id);
    let d = b.mk_in("D", None, json!({"status": "done"}), "p").await;
    let e = b.mk_in("E", None, json!({"status": "done"}), "p").await;
    b.starts_on_quietly(&e.id, &d.id);
    b.reply("Title: Upgraded\nDescription: From before.");
    b.areas.changes.idle().await;
    b.stacks.resume();
    tokio::time::advance(Duration::from_secs(60)).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
    assert_eq!(b.fields(&a.id), f("Upgraded", "From before.", false));
    b.stacks.resume();
    tokio::time::advance(Duration::from_secs(60)).await;
    b.settled().await;
    assert_eq!(b.asked().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn written_with_the_bottoms_login_claude_or_codex() {
    let b = Board::new();
    b.reply("Title: T\nDescription: D.");
    let mut seen = 0;
    for agent in ["codex", "claude"] {
        let id = format!("cfg-{agent}");
        b.sql(
            "INSERT INTO agent_configs (id, name, config_dir, agent, created_at) VALUES (?1, ?2, ?3, ?2, ?4)",
            &[&id, &agent, &format!("/tmp/.{agent}-a"), &AT],
        );
        b.sql(
            "UPDATE profiles SET claude_config_ids = ?1 WHERE id = 'p'",
            &[&format!("[\"{id}\"]")],
        );
        let a = b
            .mk_in(
                &format!("On {agent}"),
                None,
                json!({"claude_config_id": id}),
                "p",
            )
            .await;
        b.mk("Above", Some(&a)).await;
        b.settled().await;
        let runtimes = b.script.runtimes();
        assert_eq!(runtimes[seen..], [agent.to_owned()]);
        seen = runtimes.len();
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
            let a = b.mk(&format!("A {what}"), None).await;
            let t2 = b.mk(&format!("B {what}"), Some(&a)).await;
            let c = b.mk(&format!("C {what}"), Some(&t2)).await;
            b.mk(&format!("D {what}"), Some(&c)).await;
            b.settled().await;
            if pinned {
                b.update(&a.id, title("Mine")).await.unwrap();
            }
            b.reply("Title: Rest\nDescription: Without A.");
            let calls = b.asked().len();
            if how == "deleted" {
                b.del(&t2.id).await;
            } else {
                b.lands_after(&t2.id, None).await;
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

#[test]
fn replies_give_a_title_and_a_description() {
    let p = |r: &str| parse_stack_reply(r).map(|x| (x.title, x.description));
    let s = |t: &str, d: Option<&str>| Some((t.to_owned(), d.map(str::to_owned)));
    assert_eq!(
        p("Title: Ship sessions\nDescription: Login on sessions."),
        s("Ship sessions", Some("Login on sessions."))
    );
    assert_eq!(
        p("**Title:** \"Ship sessions.\"\n\n**Description:** Login on sessions.\nThen logout."),
        s("Ship sessions", Some("Login on sessions. Then logout."))
    );
    assert_eq!(
        p("Description: Login on sessions.\nTitle: Ship sessions"),
        s("Ship sessions", Some("Login on sessions."))
    );
    assert_eq!(
        p("Ship sessions\nLogin on sessions."),
        s("Ship sessions", Some("Login on sessions."))
    );
    assert_eq!(p("Title: Ship sessions"), s("Ship sessions", None));
    assert_eq!(p(""), None);
    assert_eq!(
        p(
            "Title: one two three four five six seven eight nine ten eleven twelve thirteen\nDescription: x"
        ),
        None
    );
    assert_eq!(
        parse_stack_reply(&format!("Title: T\nDescription: {}", "x".repeat(1000)))
            .and_then(|r| r.description)
            .map(|d| d.chars().count()),
        Some(401)
    );
}

#[tokio::test(start_paused = true)]
async fn what_its_written_from_cuts_long_descriptions() {
    let b = Board::new();
    let a = b
        .mk_in("A", None, json!({"description": "y".repeat(5000)}), "p")
        .await;
    let t2 = b.mk("B", Some(&a)).await;
    let rows = b.projectless();
    let now = rows.iter().find(|x| x.id == t2.id).unwrap();
    let text = stack_input_of(&rows, &stack_of(&rows, now).unwrap().levels);
    assert!(
        text.contains(&format!("{}…\n</description>", "y".repeat(1000)))
            && !text.contains(&"y".repeat(1001)),
        "{}",
        text.len()
    );
}
