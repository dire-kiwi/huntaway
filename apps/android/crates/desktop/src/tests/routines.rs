//! What an assistant does by itself and what it writes each morning.

use super::*;
use crate::scenes::routines::{BRIEF, HOOK, routines};

/// Opens `scene` with a board that takes everything, and has its routines.
fn taking(scene: &str) -> (Runtime<State>, Calls) {
    let mut rt = app(scene);
    let calls = answering(&mut rt, |method| match method {
        "automations.list" => Ok(routines()),
        "automations.create" | "automations.update" => Ok(routines()["automations"][2].clone()),
        "tasks.document" => Err(refused("later")),
        _ => Ok(json!({})),
    });
    (rt, calls)
}

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// Puts `said` in the field keyed `key` in place of what it has.
fn put(rt: &mut Runtime<State>, key: &str, said: &str) {
    click(rt, key);
    press(rt, Key::Text("a".into()), Mods { cmd: true, ctrl: true, ..Mods::default() });
    write(rt, said);
}

#[test]
fn a_routine_is_turned_off_run_and_unfolded() {
    let (mut rt, calls) = taking("routines");
    click(&mut rt, &format!("automation/{BRIEF}/on"));
    assert_eq!(called(&calls, "automations.update"), [json!({ "id": BRIEF, "patch": { "enabled": false } })]);
    click(&mut rt, &format!("automation/{BRIEF}/run"));
    assert_eq!(called(&calls, "automations.run"), [json!({ "id": BRIEF })]);
    click(&mut rt, &format!("automation/{BRIEF}/runs"));
    assert_eq!(called(&calls, "automations.runs"), [json!({ "id": BRIEF })]);
}

#[test]
fn a_routine_that_isnt_run_says_why() {
    let mut rt = app("routines");
    answering(&mut rt, |method| if method == "automations.run" { Err(refused("It runs already")) } else { Ok(routines()) });
    click(&mut rt, &format!("automation/{BRIEF}/run"));
    assert!(shows(&rt, "It runs already"));
}

#[test]
fn a_routine_is_only_deleted_once_that_is_said() {
    let (mut rt, calls) = taking("routines");
    click(&mut rt, "automation/inbox/delete");
    assert!(shows(&rt, "Delete routine Inbox check"));
    escape(&mut rt);
    assert!(!there(&rt, "confirm") && there(&rt, "routines"), "only what is on top closes");
    click(&mut rt, "automation/inbox/delete");
    assert!(called(&calls, "automations.delete").is_empty());
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "automations.delete"), [json!({ "id": "inbox" })]);
    assert!(!there(&rt, "confirm"));
}

#[test]
fn a_refused_delete_stays_and_says_why() {
    let mut rt = app("routines");
    answering(&mut rt, |method| if method == "automations.delete" { Err(refused("It is running")) } else { Ok(routines()) });
    click(&mut rt, "automation/inbox/delete");
    click(&mut rt, "confirm/go");
    assert!(there(&rt, "confirm") && shows(&rt, "It is running"));
}

#[test]
fn a_routine_is_written_and_made() {
    let (mut rt, calls) = taking("routines");
    click(&mut rt, "routines/new");
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::default() });
    assert!(shows(&rt, "Give it a name."));
    put(&mut rt, "edit/name", "Backups");
    put(&mut rt, "edit/time", "9:05, 16:30");
    click(&mut rt, "edit/days/fri");
    put(&mut rt, "edit/message", "Check that the backups ran.");
    click(&mut rt, "edit/save");
    let made = called(&calls, "automations.create");
    let want = json!({
        "profile_id": "work",
        "automation": {
            "name": "Backups", "enabled": true, "active_hours": null, "precheck": null, "budget_usd": null,
            "trigger": { "kind": "daily", "time": "9:05, 16:30", "weekdays": ["mon", "tue", "wed", "thu"] },
            "action": { "kind": "message_assistant", "message": "Check that the backups ran.", "mode": "fresh" },
        },
    });
    assert_eq!(made, [want]);
}

#[test]
fn what_a_webhook_was_stays_as_the_rest_of_it_is_changed() {
    let (mut rt, calls) = taking("routines");
    click(&mut rt, &format!("automation/{HOOK}/edit"));
    put(&mut rt, "edit/name", "Triage");
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::default() });
    let patch = called(&calls, "automations.update").pop().expect("it was saved")["patch"].clone();
    assert_eq!(patch["name"], "Triage");
    assert_eq!(patch["trigger"], routines()["automations"][2]["trigger"]);
    assert!(patch.get("secret").is_none(), "its secret stays");
    assert!(!there(&rt, "edit"));
}

#[test]
fn a_new_webhook_stays_open_to_show_its_address() {
    let (mut rt, _) = taking("routines");
    click(&mut rt, "routines/new");
    put(&mut rt, "edit/name", "Issue triage");
    click(&mut rt, "edit/when/webhook");
    assert!(shows(&rt, "Shown here once it's saved."));
    click(&mut rt, "edit/make-secret");
    let secret = |rt: &Runtime<State>| shown(rt).into_iter().any(|e| e.text.is_some_and(|t| t.len() == 40 && t.chars().all(|c| c.is_ascii_hexdigit())));
    assert!(secret(&rt));
    let (x, y) = middle(&rt, "edit/page");
    rt.wheel(x, y, -5000.0);
    settle(&mut rt);
    put(&mut rt, "edit/message", "Triage {{body.issue.title}}.");
    click(&mut rt, "edit/save");
    assert!(there(&rt, "edit") && shows(&rt, "/hooks/4f1c09"));
    click(&mut rt, "edit/cancel");
    assert!(!there(&rt, "edit"));
}

#[test]
fn a_list_over_the_editor_closes_before_it() {
    let mut rt = app("automation-new");
    click(&mut rt, "edit/when/interval");
    click(&mut rt, "edit/unit");
    assert!(there(&rt, "pick"));
    escape(&mut rt);
    assert!(!there(&rt, "pick") && there(&rt, "edit"));
    click(&mut rt, "edit/unit");
    click(&mut rt, "pick/hours");
    assert!(!there(&rt, "pick") && shows(&rt, "hours"));
    escape(&mut rt);
    assert!(!there(&rt, "edit"));
}

#[test]
fn check_ins_are_added() {
    let mut rt = app("routines-none");
    let calls = answering(&mut rt, |method| match method {
        "automations.list" => Ok(json!({ "automations": [], "time_zone": {} })),
        "assistant.google" => Ok(json!({ "connected": true })),
        _ => Ok(json!({})),
    });
    settle(&mut rt);
    click(&mut rt, "check-in/google");
    click(&mut rt, "check-in/days/mon");
    click(&mut rt, "check-in/add");
    let want = json!({ "profile_id": "work", "times": ["11:00", "16:30"], "weekdays": ["tue", "wed", "thu", "fri"], "google": true });
    assert_eq!(called(&calls, "assistant.addCheckIn"), [want]);
    assert!(!there(&rt, "check-in"));
}

#[test]
fn an_item_of_a_brief_is_rated_and_that_is_kept() {
    let (mut rt, calls) = taking("brief");
    let at = "studio:t-a";
    let at = rt.state.prefs.rated.keys().next().cloned().unwrap_or_else(|| at.into());
    click(&mut rt, "brief/item/0/down");
    click(&mut rt, "brief/item/1/up");
    let sent = called(&calls, "assistant.briefFeedback");
    assert_eq!(sent[0], json!({ "profile_id": "work", "rating": "down", "kind": "calendar", "topic": "Rune", "text": "11:00 Rune, with the desktop team" }));
    assert_eq!(sent[1]["rating"], "clear");
    let kept = &rt.state.prefs.rated[&at];
    assert_eq!((kept.get("calendar:rune").map(String::as_str), kept.get("mail:alex")), (Some("down"), None));
}

#[test]
fn a_rating_that_isnt_saved_is_taken_back() {
    let mut rt = app("brief");
    answering(&mut rt, |method| if method == "assistant.briefFeedback" { Err(refused("No memory")) } else { Err(refused("later")) });
    click(&mut rt, "brief/item/1/down");
    assert!(shows(&rt, "That rating wasn't saved: No memory"));
    let kept = rt.state.prefs.rated.values().next().expect("the ratings");
    assert_eq!(kept.get("mail:alex").map(String::as_str), Some("up"));
}

#[test]
fn another_days_brief_is_picked() {
    let mut rt = app("brief");
    assert!(shows(&rt, "Two things need you before lunch."));
    click(&mut rt, "brief/days-trigger");
    click(&mut rt, "brief/2");
    assert!(shows(&rt, "A quiet day."));
}

#[test]
fn a_brief_is_set_up() {
    let mut rt = app("brief-none");
    let calls = answering(&mut rt, |method| match method {
        "assistant.addBrief" => Ok(json!({})),
        _ => Err(refused("later")),
    });
    put(&mut rt, "brief/time", "06:45");
    click(&mut rt, "brief/setup/add");
    let want = json!({ "profile_id": "work", "time": "06:45", "weekdays": ["mon", "tue", "wed", "thu", "fri"] });
    assert_eq!(called(&calls, "assistant.addBrief"), [want]);
}

#[test]
fn a_projects_assistant_has_neither_a_brief_nor_routines() {
    let mut rt = app("assistant");
    assert!(there(&rt, "task/tab/brief") && there(&rt, "task/tab/routines"));
    change(&mut rt.state, "t-a", |t| t.assistant_project_id = Some("p-he".into()));
    settle(&mut rt);
    assert!(there(&rt, "task/tab/memory") && !there(&rt, "task/tab/brief") && !there(&rt, "task/tab/routines"));
}
