//! The cases of apps/server/src/tasks/Pens.test.ts on the board's services. What a task's update does with `pen` and
//! `pen_id` (by name, made when missing; another profile's pen refused) is the Tasks service's, and is tested with it;
//! here a task is put in a pen by its row.

use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{NewPen, Pen, PenColor, PenPatch};
use huntaway_protocol::events::BoardEvent;
use huntaway_store::rows::json::TaskType as RowTaskType;
use huntaway_store::rows::profile::{self, ProfileRow};
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::task::{self, TaskRow};

use super::*;
use crate::tasks::pen_checks::PEN_COLORS;

struct Board {
    _dir: tempfile::TempDir,
    a: Areas,
    profile: String,
    web_task: String,
    api_task: String,
    scratch: String,
}

fn add_profile(a: &Areas, id: &str, name: &str) {
    a.db.tx(|tx| profile::insert(tx, &ProfileRow::new(id, name, now())))
        .unwrap();
}

/// A profile with two projects and a task in each, and a scratch task (`S-1`).
fn board() -> Board {
    let dir = tempfile::tempdir().unwrap();
    let a = Areas::test(dir.path());
    add_profile(&a, "me", "personal");
    a.db.tx(|tx| {
        for (id, key) in [("web", "WEB"), ("api", "API")] {
            project::insert(
                tx,
                &ProjectRow::new(id, "me", id, key, format!("/r/{id}"), "/s", "/w", now()),
            )?;
        }
        for (id, project, title) in [
            ("t-web", Some("web"), "Web thing"),
            ("t-api", Some("api"), "API thing"),
        ] {
            let mut row = TaskRow::new(id, "me", title, now());
            row.project_id = project.map(str::to_owned);
            row.number = 1;
            task::insert(tx, &row)?;
        }
        let mut row = TaskRow::new("t-notes", "me", "Notes", now());
        row.task_type = Some(RowTaskType::Scratch);
        row.number = 1;
        task::insert(tx, &row)
    })
    .unwrap();
    Board {
        _dir: dir,
        a,
        profile: "me".into(),
        web_task: "t-web".into(),
        api_task: "t-api".into(),
        scratch: "t-notes".into(),
    }
}

fn new_pen(profile: &str, name: &str) -> NewPen {
    NewPen {
        profile_id: profile.into(),
        name: name.into(),
        active: None,
        color: None,
    }
}

fn patch() -> PenPatch {
    PenPatch {
        name: None,
        active: None,
        color: None,
        index: None,
    }
}

fn tag<A: std::fmt::Debug>(r: Result<A, Fail>) -> &'static str {
    match r.unwrap_err() {
        Fail::Error(e) => e.tag(),
        Fail::Defect(d) => panic!("a defect: {d}"),
    }
}

fn names(pens: &[Pen]) -> Vec<(String, i64)> {
    pens.iter()
        .map(|p| (p.name.clone(), p.task_count))
        .collect()
}

fn put_in(a: &Areas, task: &str, pen: Option<&str>) {
    a.db.tx(|tx| {
        tx.execute(
            "UPDATE tasks SET pen_id = ?2 WHERE id = ?1",
            rusqlite::params![task, pen],
        )
    })
    .unwrap();
}

fn pen_of(a: &Areas, task: &str) -> Option<String> {
    a.db.read(|c| repo::get(c, task)).unwrap().unwrap().pen_id
}

#[tokio::test]
async fn arranges_tasks_into_pens_renames_moves_and_deletes_them() {
    let b = board();
    let a = &b.a;
    let today = a.pens_create(&new_pen(&b.profile, "  Today  ")).unwrap();
    assert_eq!(
        (
            today.name.as_str(),
            today.position,
            today.active,
            today.color,
            today.task_count,
            today.thread_id.clone()
        ),
        ("Today", 1.0, true, PenColor::Blue, 0, None)
    );
    put_in(a, &b.web_task, Some(&today.id));
    put_in(a, &b.api_task, Some(&today.id));
    let parked = a.pens_create(&new_pen(&b.profile, "Parked")).unwrap();
    put_in(a, &b.scratch, Some(&parked.id));
    assert_eq!(
        names(&a.pens_list(&b.profile).unwrap()),
        [("Today".into(), 2), ("Parked".into(), 1)]
    );
    // Made inactive, renamed and moved to the front.
    let later = a
        .pens_update(
            &parked.id,
            &PenPatch {
                active: Some(false),
                name: Some("Later on".into()),
                index: Some(0),
                ..patch()
            },
        )
        .await
        .unwrap();
    assert_eq!((later.active, later.name.as_str()), (false, "Later on"));
    let order: Vec<(String, f64, bool)> = a
        .pens_list(&b.profile)
        .unwrap()
        .iter()
        .map(|p| (p.name.clone(), p.position, p.active))
        .collect();
    assert_eq!(
        order,
        [("Later on".into(), 1.0, false), ("Today".into(), 2.0, true)]
    );
    // Active again, leaving the rest as it was; and a pen can start inactive.
    let again = a
        .pens_update(
            &parked.id,
            &PenPatch {
                active: Some(true),
                ..patch()
            },
        )
        .await
        .unwrap();
    assert!(again.active);
    assert_eq!(a.pens_list(&b.profile).unwrap()[0].name, "Later on");
    let someday = a
        .pens_create(&NewPen {
            active: Some(false),
            ..new_pen(&b.profile, "Someday")
        })
        .unwrap();
    assert!(!someday.active);
    // A name is the profile's once, in any case; and never blank or too long.
    assert_eq!(
        tag(a
            .pens_update(
                &today.id,
                &PenPatch {
                    name: Some("later ON".into()),
                    ..patch()
                }
            )
            .await),
        "Conflict"
    );
    assert_eq!(
        tag(a.pens_create(&new_pen(&b.profile, "TODAY"))),
        "Conflict"
    );
    assert_eq!(tag(a.pens_create(&new_pen(&b.profile, "  "))), "Invalid");
    assert_eq!(
        tag(a.pens_create(&new_pen(&b.profile, &"x".repeat(61)))),
        "Invalid"
    );
    // A pen deleted: its tasks stay, in no pen.
    put_in(a, &b.api_task, None);
    assert_eq!(
        a.pens_delete(&today.id, &Actor::User).await.unwrap(),
        std::slice::from_ref(&b.web_task)
    );
    assert_eq!(pen_of(a, &b.web_task), None);
    assert_eq!(
        names(&a.pens_list(&b.profile).unwrap()),
        [("Later on".into(), 1), ("Someday".into(), 0)]
    );
    assert_eq!(
        a.pens_delete(&today.id, &Actor::User).await.unwrap_err(),
        Fail::Error(RpcError::not_found("pen", today.id.clone()))
    );
    assert_eq!(
        tag(a
            .pens_update(
                &today.id,
                &PenPatch {
                    active: Some(true),
                    ..patch()
                }
            )
            .await),
        "NotFound"
    );
}

#[test]
fn keeps_another_profiles_pens_apart() {
    let b = board();
    let a = &b.a;
    add_profile(a, "work", "work");
    a.pens_create(&new_pen("work", "Secret")).unwrap();
    // The same name is another profile's pen.
    a.pens_create(&new_pen(&b.profile, "Secret")).unwrap();
    assert_eq!(names(&a.pens_list("work").unwrap()), [("Secret".into(), 0)]);
    assert_eq!(
        a.pens_list("nobody").unwrap_err(),
        Fail::Error(RpcError::not_found("profile", "nobody"))
    );
    assert_eq!(
        a.pens_create(&new_pen("nobody", "X")).unwrap_err(),
        Fail::Error(RpcError::not_found("profile", "nobody"))
    );
}

fn said(e: &BoardEvent) -> String {
    let v = &e.0;
    match e.kind() {
        "pens" => format!(
            "pens {}",
            v["pens"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["name"].as_str().unwrap())
                .collect::<Vec<_>>()
                .join(",")
        ),
        "task" => format!(
            "task {}",
            if v["task"]["pen_id"].is_null() {
                "out"
            } else {
                "in"
            }
        ),
        other => other.to_owned(),
    }
}

#[tokio::test]
async fn tells_the_boards_pens_and_a_task_event_for_each_task_a_deleted_pen_leaves() {
    let b = board();
    let a = &b.a;
    let mut watch = a.db.events().watch(None);
    let today = a.pens_create(&new_pen(&b.profile, "Today")).unwrap();
    a.pens_create(&new_pen(&b.profile, "Parked")).unwrap();
    put_in(a, &b.web_task, Some(&today.id));
    a.pens_delete(&today.id, &Actor::User).await.unwrap();
    let mut got = vec![];
    while let Ok(e) = watch.live.try_recv() {
        got.push(said(&e));
    }
    assert_eq!(
        got,
        ["pens Today", "pens Today,Parked", "task out", "pens Parked"]
    );
    // A refused change says nothing.
    let before = a.db.events().seq();
    assert_eq!(tag(a.pens_create(&new_pen(&b.profile, " "))), "Invalid");
    assert_eq!(
        tag(a.pens_create(&new_pen(&b.profile, "parked"))),
        "Conflict"
    );
    assert_eq!(a.db.events().seq(), before);
}

#[tokio::test]
async fn gives_each_new_pen_a_colour_the_others_dont_have_else_one_the_fewest_have() {
    let b = board();
    let a = &b.a;
    let made: Vec<Pen> = (0..PEN_COLORS.len())
        .map(|i| {
            a.pens_create(&new_pen(&b.profile, &format!("Pen {i}")))
                .unwrap()
        })
        .collect();
    assert_eq!(made.iter().map(|p| p.color).collect::<Vec<_>>(), PEN_COLORS);
    // Another profile starts again from the first.
    add_profile(a, "work", "work");
    assert_eq!(
        a.pens_create(&new_pen("work", "Theirs")).unwrap().color,
        PenColor::Blue
    );
    // A colour that's free again goes to the next pen.
    a.pens_delete(&made[3].id, &Actor::User).await.unwrap();
    assert_eq!(
        a.pens_create(&new_pen(&b.profile, "Fourth again"))
            .unwrap()
            .color,
        made[3].color
    );
    // Blue is free once its pen goes green; then all are taken (green twice), so the first of the rest.
    let green = a
        .pens_update(
            &made[0].id,
            &PenPatch {
                color: Some(PenColor::Green),
                ..patch()
            },
        )
        .await
        .unwrap();
    assert_eq!(green.color, PenColor::Green);
    for (name, color) in [
        ("Blue again", PenColor::Blue),
        ("Blue twice", PenColor::Blue),
        ("Orange twice", PenColor::Orange),
    ] {
        assert_eq!(
            a.pens_create(&new_pen(&b.profile, name)).unwrap().color,
            color
        );
    }
    // Or the one asked for.
    let teal = a
        .pens_create(&NewPen {
            color: Some(Some(PenColor::Teal)),
            ..new_pen(&b.profile, "Today")
        })
        .unwrap();
    assert_eq!(teal.color, PenColor::Teal);
}

fn insert_thread(a: &Areas, id: &str, kind: RowTaskType, number: i64) {
    a.db.tx(|tx| {
        let mut row = TaskRow::new(id, "me", kind.as_str(), now());
        row.task_type = Some(kind);
        row.number = number;
        task::insert(tx, &row)
    })
    .unwrap();
}

#[tokio::test]
async fn renames_a_pens_thread_with_it_and_deletes_it_with_its_pen() {
    let b = board();
    let a = &b.a;
    insert_thread(a, "pen-thread", RowTaskType::Pen, 3);
    let today = a.pens_create(&new_pen(&b.profile, "Today")).unwrap();
    a.db.tx(|tx| {
        tx.execute(
            "UPDATE pens SET thread_id = 'pen-thread' WHERE id = ?1",
            [&today.id],
        )
    })
    .unwrap();
    put_in(a, &b.web_task, Some(&today.id));
    let renamed = a
        .pens_update(
            &today.id,
            &PenPatch {
                name: Some("This week".into()),
                ..patch()
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed.thread_id.as_deref(), Some("pen-thread"));
    let thread = a.db.read(|c| repo::get(c, "pen-thread")).unwrap().unwrap();
    assert_eq!(thread.title, "Pen: This week");
    // Not by its own thread's hand.
    let agent = Actor::Agent {
        task_id: Some("pen-thread".into()),
    };
    assert_eq!(tag(a.pens_delete(&today.id, &agent).await), "Conflict");
    a.pens_delete(&today.id, &Actor::User).await.unwrap();
    assert!(a.db.read(|c| repo::get(c, "pen-thread")).unwrap().is_none());
    // Its tasks stay.
    assert_eq!(pen_of(a, &b.web_task), None);
}

#[test]
fn makes_the_pens_thread_and_a_pens_own_thread_the_first_time_and_the_same_ones_after() {
    let b = board();
    let a = &b.a;
    // The pens thread: one per profile, keyed among its scratch tasks, its title pinned, in To do.
    let thread = a.pens_thread(&b.profile).unwrap();
    assert_eq!(
        (
            thread.task_type,
            thread.project_id.clone(),
            thread.title.as_str(),
            thread.title_pinned,
            thread.status,
            thread.key.as_str()
        ),
        (
            Some(huntaway_protocol::contracts::TaskType::Pens),
            None,
            "Pens",
            true,
            huntaway_protocol::contracts::Status::Todo,
            "S-2"
        )
    );
    assert_eq!(a.pens_thread(&b.profile).unwrap().id, thread.id);
    assert_eq!(
        a.pens_thread("nobody").unwrap_err(),
        Fail::Error(RpcError::not_found("profile", "nobody"))
    );
    // A pen's own: titled after it, numbered after the pens thread, and the pen says it's its thread.
    let today = a.pens_create(&new_pen(&b.profile, "Today")).unwrap();
    let own = a.pen_thread(&today.id).unwrap();
    assert_eq!(
        (own.task_type, own.title.as_str(), own.key.as_str()),
        (
            Some(huntaway_protocol::contracts::TaskType::Pen),
            "Pen: Today",
            "S-3"
        )
    );
    let listed = a.pens_list(&b.profile).unwrap();
    assert_eq!(
        listed
            .iter()
            .find(|p| p.id == today.id)
            .unwrap()
            .thread_id
            .as_deref(),
        Some(own.id.as_str())
    );
    assert_eq!(a.pen_thread(&today.id).unwrap().id, own.id);
    // Made again once it was deleted.
    a.db.tx(|tx| repo::delete(tx, &own.id)).unwrap();
    let again = a.pen_thread(&today.id).unwrap();
    assert_ne!(again.id, own.id);
    assert_eq!(
        a.pen_thread("gone").unwrap_err(),
        Fail::Error(RpcError::not_found("pen", "gone"))
    );
    // The scratch task stays S-1.
    assert_eq!(
        a.db.read(|c| repo::get(c, &b.scratch))
            .unwrap()
            .unwrap()
            .key,
        "S-1"
    );
}
