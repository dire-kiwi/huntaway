//! The analytics page, the guide and what is left of the logins' plans.

use huntaway_client::logic::analytics::Range;
use huntaway_client::logic::board::iso;
use huntaway_client::logic::time::{Day, Zone};
use serde_json::json;

use super::profiles::{pick, reach, tap};
use super::*;
use crate::page::Page;

const HOUR: i64 = 3_600_000;

/// The day it is as the test runs.
fn today() -> Day {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    Zone::default().day_at(i64::try_from(now.as_millis()).unwrap())
}

fn begins(day: Day) -> String {
    iso(Zone::default().starts(day))
}

/// Two prompts and a run today, on a task of the profile that is asked for.
fn prompted(payload: &Value) -> Value {
    let id = if payload["profile_id"] == "home" { "t-30" } else { "t-177" };
    let project = if id == "t-30" { "p-site" } else { "p-he" };
    let at = |after: i64| iso(Zone::default().starts(today()) + 10 * HOUR + after);
    json!({
        "events": [{ "at": at(0), "task_id": id, "kind": "prompt", "text": "Go on" }, { "at": at(HOUR / 4), "task_id": id, "kind": "prompt", "text": "Now the tests" }],
        "runs": [{ "task_id": id, "kind": "agent", "started_at": at(0), "ended_at": at(HOUR) }],
        "tasks": [{ "id": id, "project_id": project, "kind": "task", "number": 7, "title": format!("The task {id}"), "status": "in_progress" }],
        "projects": [{ "id": project, "name": format!("Project {project}"), "key": "P" }],
    })
}

/// The page, asked for from the sidebar, on a board that knows of those prompts.
fn report() -> (Runtime<State>, Calls) {
    let mut rt = app("board");
    let calls = answering_payload(&mut rt, |method, payload| Ok(if method == "analytics.report" { prompted(payload) } else { Value::Null }));
    click(&mut rt, "analytics");
    settle(&mut rt);
    (rt, calls)
}

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

#[test]
fn a_report_is_of_every_profile_until_it_is_narrowed() {
    let (mut rt, calls) = report();
    assert_eq!(rt.state.page, Page::Analytics(None));
    let asked = called(&calls, "analytics.report");
    assert_eq!(asked.len(), 3, "each profile on each host that is there: {asked:?}");
    assert_eq!(asked[0]["to"], json!(begins(today().monday().plus(7))), "to the end of this week");
    assert!(there(&rt, "project/p-he") && there(&rt, "project/p-site"));
    click(&mut rt, "analytics/profile/Personal");
    assert!(!there(&rt, "project/p-he") && there(&rt, "project/p-site"));
    assert_eq!(called(&calls, "analytics.report").len(), 3, "what is known says how long the others took too");
    click(&mut rt, "analytics/profile/");
    pick(&mut rt, "analytics/project", "p-he");
    assert!(there(&rt, "project/p-he") && !there(&rt, "project/p-site"));
    tap(&mut rt, "project/p-he");
    assert!(!there(&rt, "task/t-177"), "it is folded");
    tap(&mut rt, "project/p-he");
    tap(&mut rt, "task/t-177");
    assert_eq!(rt.state.open.as_ref().map(|t| t.id.as_str()), Some("t-177"));
}

#[test]
fn a_report_of_other_days_is_asked_for_and_the_last_stays_until_it_is_there() {
    let (mut rt, calls) = report();
    pick(&mut rt, "analytics/preset", "today");
    settle(&mut rt);
    let to = called(&calls, "analytics.report").last().unwrap()["to"].clone();
    assert_eq!((called(&calls, "analytics.report").len(), to), (6, json!(begins(today().plus(1)))));
    pick(&mut rt, "analytics/preset", "custom");
    let had = called(&calls, "analytics.report").len();
    super::profiles::rewrite(&mut rt, "analytics/day/0", "2026-11-1");
    assert_eq!(called(&calls, "analytics.report").len(), had, "that isn't a day yet");
    write(&mut rt, "6");
    settle(&mut rt);
    let from = called(&calls, "analytics.report").last().unwrap()["from"].clone();
    assert!(from.as_str().unwrap() < "2026-11-16T00:00:00.000Z", "{from}: with what came before, to know of a break");
    assert_eq!(rt.state.prefs.analytics.custom.as_ref().unwrap().0, "2026-11-16");
}

#[test]
fn a_host_that_cant_say_doesnt_keep_the_rest_from_being_shown() {
    let mut rt = app("board");
    let _calls = answering_payload(&mut rt, |method, payload| match method {
        "analytics.report" if payload["profile_id"] == "home" => Err(refused("Its database is locked")),
        "analytics.report" => Ok(prompted(payload)),
        _ => Ok(Value::Null),
    });
    click(&mut rt, "analytics");
    settle(&mut rt);
    assert!(shows(&rt, "Studio: Its database is locked") && there(&rt, "project/p-he"));
}

#[test]
fn the_calendar_goes_from_month_to_month_and_shows_a_day() {
    let (mut rt, calls) = report();
    click(&mut rt, "analytics/tab/calendar");
    settle(&mut rt);
    assert!(shows(&rt, &today().say("%B %Y")));
    let day = format!("day/{}", today());
    reach(&mut rt, "timeline");
    let had = called(&calls, "analytics.report").len();
    tap(&mut rt, "analytics/before");
    settle(&mut rt);
    assert!(shows(&rt, &today().plus_months(-1).say("%B %Y")) && called(&calls, "analytics.report").len() > had);
    assert!(!there(&rt, "timeline"), "no day of it is picked");
    tap(&mut rt, "analytics/today");
    tap(&mut rt, &day);
    tap(&mut rt, "analytics/mode/week");
    settle(&mut rt);
    settle(&mut rt);
    assert!(shows(&rt, &Range { from: today().monday(), to: today().monday().plus(7) }.said()));
    let [_, y, ..] = element(&rt, "analytics/week").rect;
    let block = element(&rt, "block/0").rect;
    assert!(block[1] >= y && block[1] < SIZE.1, "it begins where something happens: {block:?}");
}

#[test]
fn space_is_got_back_from_the_projects_with_done_work() {
    let mut rt = app("analytics-disk");
    let calls = answering_payload(&mut rt, |method, _| {
        Ok(match method {
            "projects.removeMergedWorktrees" => json!([
                { "task_id": "t-150", "number": 150, "title": "Pair a phone with a PIN", "removed": true, "detail": "" },
                { "task_id": "t-148", "number": 148, "title": "Search the network", "removed": false, "detail": "It has changes" },
            ]),
            _ => Value::Null,
        })
    });
    click(&mut rt, "analytics/reclaim");
    assert!(called(&calls, "projects.removeMergedWorktrees").is_empty() && shows(&rt, "Reclaim space"));
    click(&mut rt, "confirm/go");
    settle(&mut rt);
    assert_eq!(called(&calls, "projects.removeMergedWorktrees"), [json!({ "id": "p-he" })], "only the project with a done task's worktree");
    assert!(shows(&rt, "Removed 1, kept 1, freeing 2.1 GB") && shows(&rt, "kept: It has changes"));
    assert!(!called(&calls, "analytics.diskUsage").is_empty(), "it is measured again");
    click(&mut rt, "reclaimed/dismiss");
    assert!(!there(&rt, "reclaimed"));
}

#[test]
fn the_guide_goes_to_the_part_that_a_link_names() {
    let mut rt = app("board");
    click(&mut rt, "guide");
    assert_eq!(rt.state.page, Page::Guide("board".into()));
    click(&mut rt, "guide/workflows");
    let top = element(&rt, "guide/page/workflows").rect[1];
    let part = "guide/at/values-and-inputs";
    assert!(element(&rt, part).rect[1] > SIZE.1);
    click(&mut rt, "guide/part/values-and-inputs");
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    let at = element(&rt, part).rect[1];
    assert!((top - 1.0..top + 80.0).contains(&at), "{at} is by the top, {top}");
    click(&mut rt, "guide/workflows");
    settle(&mut rt);
    assert!(element(&rt, part).rect[1] > SIZE.1, "the page is at its top again");
}

#[test]
fn what_is_left_of_a_plan_is_checked_and_folds() {
    let mut rt = app("usage");
    // Before the clock goes on: these windows end soon after the scene's own time.
    assert_eq!(element(&rt, "alert").accessible_name.as_deref(), Some("Running low"));
    let calls = agreeing(&mut rt);
    settle(&mut rt);
    assert_eq!(called(&calls, "host.usage"), [json!({ "refresh": false })]);
    click(&mut rt, "usage/check");
    assert_eq!(called(&calls, "host.usage").last(), Some(&json!({ "refresh": true })));
    click(&mut rt, "usage/fold");
    assert!(!there(&rt, "usage/all") && rt.state.prefs.hides_usage);
}

#[test]
fn what_a_host_tells_of_is_asked_for_again() {
    let mut rt = app("project-workflows");
    // Gives it a newer board, and says how often the list was asked for since.
    let again = |rt: &mut Runtime<State>, change: &dyn Fn(&mut huntaway_client::Board)| {
        let mut next = (*rt.state.board).clone();
        change(&mut next);
        next.revision += 1;
        let before = std::mem::replace(&mut rt.state.board, Arc::new(next));
        let calls = agreeing(rt);
        rt.state.board = before;
        settle(rt);
        called(&calls, "workflows.list").len()
    };
    let topic = |id: &str| (STUDIO.to_owned(), format!("workflows/{id}"));
    assert_eq!(again(&mut rt, &|b| _ = b.news.insert(topic("p-api"), 4)), 0, "it is another project's");
    assert_eq!(again(&mut rt, &|b| _ = b.news.insert(topic("p-he"), 5)), 1);
    assert_eq!(again(&mut rt, &|_| {}), 0, "nothing is new");
    let session = |to: Session| move |b: &mut huntaway_client::Board| drop(b.sessions.insert(STUDIO.into(), to.clone()));
    assert_eq!(again(&mut rt, &session(Session::Connecting)), 0);
    assert_eq!(again(&mut rt, &session(Session::Live)), 1, "it may have changed while the host was away");
}
