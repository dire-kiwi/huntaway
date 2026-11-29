//! The cases of apps/server/src/tasks/Tasks.test.ts that write (the reads' are R1.4's): the tasks service on an
//! in-memory database, rows of profiles and projects put in with SQL. The rules themselves are decide_tests.rs's.

use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{ConflictReason, NewTask, Status, Task, TaskPatch, TaskType};
use huntaway_protocol::errors::RpcError;
use serde_json::json;

use super::facts::{NewRow, NumberFamily};
use super::{TaskColumns, repo};
use crate::{Areas, Fail};

const AT: &str = "2026-11-12T00:00:00.000Z";

fn areas() -> Areas {
    Areas::test(std::env::temp_dir().join("huntaway-board-service-tests"))
}

/// A profile `name` (its id too) and a project in it keyed `key`, with id `<name>-<key>`.
fn seed(a: &Areas, name: &str, key: &str, archived: bool) -> (String, String) {
    let project = format!("{name}-{key}");
    a.db.tx(|tx| {
        tx.execute(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (?1, ?1, ?2)",
            rusqlite::params![name, AT],
        )?;
        tx.execute(
            "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, former_keys, archived_at, group_name)
              VALUES (?1, ?2, ?3, ?4, '/tmp/x', '/tmp/x/s', '/tmp/x/w', ?5, '[]', ?6, 'Shop')",
            rusqlite::params![project, name, format!("Project {key}"), key, AT, archived.then_some(AT)],
        )?;
        Ok::<_, rusqlite::Error>(())
    })
    .unwrap();
    (name.to_owned(), project)
}

fn new_task(v: serde_json::Value) -> NewTask {
    serde_json::from_value(v).unwrap()
}

fn patch(v: serde_json::Value) -> TaskPatch {
    serde_json::from_value(v).unwrap()
}

async fn create(a: &Areas, v: serde_json::Value) -> Result<Task, Fail> {
    a.tasks_create(&new_task(v), &Actor::User).await
}

fn tag(f: &Fail) -> String {
    match f {
        Fail::Error(e) => e.tag().to_owned(),
        Fail::Defect(d) => format!("defect {d}"),
    }
}

fn sql(a: &Areas, statement: &str) {
    a.db.tx(|tx| tx.execute_batch(statement)).unwrap();
}

fn get(a: &Areas, id: &str) -> Result<Task, Fail> {
    a.tasks_get_by_id(id)
}

#[tokio::test]
async fn numbers_a_projects_tasks_never_reusing_one_and_keys_them_with_its_key() {
    let a = areas();
    let (_, project) = seed(&a, "me", "WEB", false);
    let one = create(&a, json!({ "project_id": project, "title": "One" }))
        .await
        .unwrap();
    let two = create(&a, json!({ "project_id": project, "title": "Two" }))
        .await
        .unwrap();
    assert_eq!(
        (
            one.number,
            one.key.as_str(),
            two.number,
            two.key.as_str(),
            two.position
        ),
        (1, "WEB-1", 2, "WEB-2", 2.0)
    );
    a.tasks_delete(&two.id, false, &Actor::User).await.unwrap();
    let three = create(&a, json!({ "project_id": project, "title": "Three" }))
        .await
        .unwrap();
    assert_eq!(three.key, "WEB-3");
}

#[tokio::test]
async fn numbers_tasks_in_no_project_by_family_as_before() {
    let a = areas();
    let (profile, _) = seed(&a, "me", "WEB", false);
    let s1 = create(&a, json!({ "profile_id": profile })).await.unwrap();
    let s2 = create(&a, json!({ "profile_id": profile, "title": "Notes" }))
        .await
        .unwrap();
    let g1 = create(
        &a,
        json!({ "profile_id": profile, "group": "Shop", "title": "Plan" }),
    )
    .await
    .unwrap();
    assert_eq!(
        (
            s1.key.as_str(),
            s1.title.as_str(),
            s1.task_type,
            s2.key.as_str(),
            g1.key.as_str(),
            g1.group_name.as_deref()
        ),
        (
            "S-1",
            "New scratch task",
            Some(TaskType::Scratch),
            "S-2",
            "G-1",
            Some("Shop")
        )
    );
    // Not a counter: deleting the highest lets its number be used again.
    a.tasks_delete(&s2.id, false, &Actor::User).await.unwrap();
    assert_eq!(
        create(&a, json!({ "profile_id": profile }))
            .await
            .unwrap()
            .key,
        "S-2"
    );
}

#[tokio::test]
async fn doesnt_use_up_a_number_on_a_task_that_cant_be_added() {
    let a = areas();
    let (profile, project) = seed(&a, "me", "WEB", false);
    let row = |profile_id: &str| NewRow {
        family: NumberFamily::Project,
        profile_id: profile_id.to_owned(),
        project_id: Some(project.clone()),
        columns: TaskColumns {
            title: Some("x".into()),
            status: Some(Status::Todo),
            ..Default::default()
        },
        generate_title: false,
    };
    let failed = a.db.tx(|tx| repo::insert(tx, "a", &row("nobody"), AT));
    assert!(failed.is_err());
    a.db.tx(|tx| repo::insert(tx, "b", &row(&profile), AT))
        .unwrap();
    assert_eq!(get(&a, "b").unwrap().number, 1);
}

#[tokio::test]
async fn refuses_a_task_in_a_project_that_isnt_there_or_is_archived() {
    let a = areas();
    let (_, project) = seed(&a, "me", "OLD", true);
    let missing = create(&a, json!({ "project_id": "nope", "title": "x" }))
        .await
        .unwrap_err();
    assert_eq!(missing, Fail::Error(RpcError::not_found("project", "nope")));
    let archived = create(&a, json!({ "project_id": project, "title": "x" }))
        .await
        .unwrap_err();
    assert!(matches!(
        archived,
        Fail::Error(RpcError::Conflict {
            reason: ConflictReason::Archived,
            ..
        })
    ));
    let no_profile = create(&a, json!({ "profile_id": "nobody" }))
        .await
        .unwrap_err();
    assert_eq!(
        no_profile,
        Fail::Error(RpcError::not_found("profile", "nobody"))
    );
}

#[tokio::test]
async fn emits_one_task_event_after_an_update_commits_and_none_for_one_refused() {
    let a = areas();
    let (_, project) = seed(&a, "me", "WEB", false);
    let t = create(&a, json!({ "project_id": project, "title": "Fix it" }))
        .await
        .unwrap();
    let events = a.db.events().clone();
    let mut watch = events.watch(None);
    let refused = a
        .tasks_update(&t.id, &patch(json!({ "title": " " })), &Actor::User)
        .await
        .unwrap_err();
    assert_eq!(tag(&refused), "Invalid");
    assert_eq!(
        events.seq(),
        watch.seq,
        "nothing published for a refused update"
    );
    let updated = a
        .tasks_update(&t.id, &patch(json!({ "title": "Fixed" })), &Actor::User)
        .await
        .unwrap();
    assert_eq!(
        (updated.title.as_str(), updated.title_pinned),
        ("Fixed", true)
    );
    let event = serde_json::to_value(watch.live.recv().await.unwrap()).unwrap();
    assert_eq!(
        (
            &event["type"],
            &event["task"]["id"],
            &event["task"]["title"]
        ),
        (&json!("task"), &json!(t.id), &json!("Fixed"))
    );
    assert_eq!(events.seq(), watch.seq + 1);
    // An update that changes nothing writes nothing and tells nobody.
    let same = a
        .tasks_update(&t.id, &patch(json!({})), &Actor::User)
        .await
        .unwrap();
    assert_eq!(same.updated_at, updated.updated_at);
    assert_eq!(events.seq(), watch.seq + 1);
}

// A stack's merge moves each level and joins it to the run in one transaction (`tasks_update_then`): nothing reads it
// moved but not in the run, and each write is still told as its own change.
#[tokio::test]
async fn an_update_then_its_follow_up_is_one_transaction_told_as_two_changes() {
    let a = areas();
    let (_, project) = seed(&a, "me", "WEB", false);
    let t = create(&a, json!({ "project_id": project, "title": "Level" }))
        .await
        .unwrap();
    let events = a.db.events().clone();
    let watch = events.watch(None);
    let after = a
        .tasks_update_then(
            &t.id,
            &patch(json!({ "title": "Renamed" })),
            &Actor::User,
            |now| {
                (now.title == "Renamed").then(|| TaskColumns {
                    stack_run: Some(Some("run-1".into())),
                    ..Default::default()
                })
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (after.title.as_str(), after.stack_run.as_deref()),
        ("Renamed", Some("run-1"))
    );
    let read = a.tasks_get_by_id(&t.id).unwrap();
    assert_eq!(read.stack_run.as_deref(), Some("run-1"));
    assert_eq!(events.seq(), watch.seq + 2, "two changes told");
}

#[tokio::test]
async fn serialises_changes_to_one_task_no_write_is_lost() {
    let a = areas();
    let (_, project) = seed(&a, "me", "WEB", false);
    let t = create(&a, json!({ "project_id": project, "title": "Count" }))
        .await
        .unwrap();
    // Each reads the position and writes it plus one: interleaved, one of them would be lost.
    let bump = || {
        a.tasks_change(
            &t.id,
            |now| {
                Some(TaskColumns {
                    position: Some(now.position + 1.0),
                    ..Default::default()
                })
            },
            &Actor::Board,
        )
    };
    let (x, y, z) = tokio::join!(bump(), bump(), bump());
    x.unwrap();
    y.unwrap();
    z.unwrap();
    assert_eq!(get(&a, &t.id).unwrap().position, t.position + 3.0);
    // Two updates at once each land, in one order or the other.
    let pa = patch(json!({ "title": "A", "description": "from A" }));
    let pb = patch(json!({ "title": "B", "model": "haiku" }));
    let (ra, rb) = tokio::join!(
        a.tasks_update(&t.id, &pa, &Actor::User),
        a.tasks_update(&t.id, &pb, &Actor::User)
    );
    ra.unwrap();
    rb.unwrap();
    let both = get(&a, &t.id).unwrap();
    assert!(["A", "B"].contains(&both.title.as_str()));
    assert_eq!(
        (both.description.as_str(), both.model.as_deref()),
        ("from A", Some("haiku"))
    );
}

#[tokio::test]
async fn deletes_a_task_and_puts_right_what_pointed_at_it() {
    let a = areas();
    let (_, project) = seed(&a, "me", "WEB", false);
    let target = create(
        &a,
        json!({ "project_id": project, "title": "Target", "use_worktree": true }),
    )
    .await
    .unwrap();
    let into = create(
        &a,
        json!({ "project_id": project, "title": "Into", "use_worktree": true, "merges_into": target.key }),
    )
    .await
    .unwrap();
    let dependant = create(
        &a,
        json!({ "project_id": project, "title": "After", "depends_on": [target.id] }),
    )
    .await
    .unwrap();
    a.tasks_update(
        &into.id,
        &patch(json!({ "status": "in_review" })),
        &Actor::Board,
    )
    .await
    .unwrap();
    sql(
        &a,
        &format!(
            "INSERT INTO tasks (id, profile_id, project_id, kind, parent_id, title, last_activity_at, created_at, updated_at)
               VALUES ('review', 'me', '{project}', 'review', '{}', 'Review', '{AT}', '{AT}', '{AT}');
             INSERT INTO task_queue (task_id, text, source, created_at) VALUES ('{}', 'next', 'user', '{AT}');",
            target.id, target.id
        ),
    );
    let events = a.db.events().clone();
    let mut watch = events.watch(None);
    a.tasks_delete(&target.id, false, &Actor::User)
        .await
        .unwrap();

    assert_eq!(
        get(&a, &target.id).unwrap_err(),
        Fail::Error(RpcError::not_found("task", target.id.as_str()))
    );
    assert!(get(&a, &dependant.id).unwrap().depends_on.is_empty());
    let held = get(&a, &into.id).unwrap();
    // Its link stays, to the task that's gone, until the user chooses.
    assert_eq!(
        (
            held.merges_into.as_deref(),
            held.status,
            held.attention_reason.as_deref()
        ),
        (
            Some(target.id.as_str()),
            Status::NeedsAttention,
            Some("WEB-1, which this task merges into, was deleted: choose where it merges now")
        )
    );
    let left: i64 = a
        .db
        .read(|c| {
            c.query_row(
                "SELECT (SELECT COUNT(*) FROM task_queue) + (SELECT COUNT(*) FROM tasks WHERE id IN ('review', ?1))",
                [&target.id],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(left, 0);
    let mut seen = vec![];
    for _ in 0..4 {
        let e = serde_json::to_value(watch.live.recv().await.unwrap()).unwrap();
        seen.push(match e["type"].as_str().unwrap() {
            "task" => format!("task {}", e["task"]["title"].as_str().unwrap()),
            "task_deleted" => format!("deleted {}", e["id"].as_str().unwrap()),
            other => other.to_owned(),
        });
    }
    let deleted: Vec<&String> = seen.iter().filter(|d| d.starts_with("deleted")).collect();
    // The review thread goes before its task.
    assert_eq!(
        deleted,
        [
            &"deleted review".to_owned(),
            &format!("deleted {}", target.id)
        ]
    );
    let mut sorted = seen.clone();
    sorted.sort();
    let mut want = vec![
        "deleted review".to_owned(),
        format!("deleted {}", target.id),
        "task After".to_owned(),
        "task Into".to_owned(),
    ];
    want.sort();
    assert_eq!(sorted, want);
}

#[tokio::test]
async fn never_deletes_the_profiles_assistant() {
    let a = areas();
    seed(&a, "me", "WEB", false);
    sql(
        &a,
        &format!(
            "INSERT INTO tasks (id, profile_id, task_type, number, title, last_activity_at, created_at, updated_at)
               VALUES ('assistant', 'me', 'assistant', 1, 'Assistant', '{AT}', '{AT}', '{AT}')"
        ),
    );
    let refused = a
        .tasks_delete("assistant", false, &Actor::User)
        .await
        .unwrap_err();
    assert!(matches!(
        refused,
        Fail::Error(RpcError::Conflict {
            reason: ConflictReason::InUse,
            ..
        })
    ));
}

#[tokio::test]
async fn a_pen_named_on_create_or_update_is_made_once_and_out_with_null() {
    let a = areas();
    let (profile, project) = seed(&a, "me", "WEB", false);
    let t = create(
        &a,
        json!({ "project_id": project, "title": "Penned", "pen": "Launch" }),
    )
    .await
    .unwrap();
    let pens = a.db.read(|c| crate::wire::pens_of(c, &profile)).unwrap();
    assert_eq!(
        pens.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Launch"]
    );
    let pen = t.pen_id.clone().expect("in a pen");
    let u = create(&a, json!({ "project_id": project, "title": "Also" }))
        .await
        .unwrap();
    let moved = a
        .tasks_update(&u.id, &patch(json!({ "pen": "launch" })), &Actor::User)
        .await
        .unwrap();
    assert_eq!(
        moved.pen_id.as_deref(),
        Some(pen.as_str()),
        "the same pen, whatever its case"
    );
    let out = a
        .tasks_update(&u.id, &patch(json!({ "pen": null })), &Actor::User)
        .await
        .unwrap();
    assert_eq!(out.pen_id, None);
    let missing = a
        .tasks_update(&u.id, &patch(json!({ "pen_id": "nope" })), &Actor::User)
        .await
        .unwrap_err();
    assert_eq!(missing, Fail::Error(RpcError::not_found("pen", "nope")));
}
