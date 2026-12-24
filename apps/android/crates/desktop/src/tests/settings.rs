//! Settings, and what they decide: notifications and the keys.

use huntaway_client::Board;
use huntaway_client::logic::notify::{Event, Mode};
use huntaway_client::model::{Review, Task};

use super::*;
use crate::notify;
use crate::page::Page;
use crate::settings::Tab;

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// Changes a task as news of the board does.
fn news_of(rt: &mut Runtime<State>, id: &str, by: impl FnOnce(&mut Task)) {
    let before: Board = (*rt.state.board).clone();
    // Under the same revision, so that the client's own board doesn't take its place.
    let task = Arc::make_mut(&mut rt.state.board).tasks.get_mut(&(STUDIO.into(), id.into())).unwrap();
    by(Arc::make_mut(task));
    notify::observe(&mut rt.state, &before);
    settle(rt);
}

/// Gives the app a board that agrees to every call, and says again what the scene has of `reads`.
fn keeping(rt: &mut Runtime<State>, reads: &'static [&'static str]) -> Calls {
    let had: Vec<_> = reads.iter().map(|m| (*m, rt.state.read(STUDIO, m, Value::Null, None).value().cloned().unwrap())).collect();
    answering(rt, move |method| Ok(had.iter().find(|(m, _)| *m == method).map_or(Value::Null, |(_, v)| v.clone())))
}

fn told(rt: &Runtime<State>) -> Vec<(&str, Event)> {
    let mut all: Vec<_> = rt.state.notify.shown.iter().map(|(t, e)| (t.id.as_str(), *e)).collect();
    all.sort_by_key(|(id, _)| *id);
    all
}

#[test]
fn a_task_that_needs_someone_is_told_until_it_doesnt() {
    let mut rt = app("board");
    agreeing(&mut rt);
    settle(&mut rt);
    let asks = |t: &mut Task| (t.status, t.attention_reason) = (Status::NeedsAttention, Some("Which one?".into()));
    news_of(&mut rt, "t-178", asks);
    assert!(told(&rt).is_empty(), "it is off until it is asked for");
    rt.state.prefs.notify.mode = Mode::Both;
    news_of(&mut rt, "t-178", |t| t.status = Status::InProgress);
    news_of(&mut rt, "t-178", asks);
    assert_eq!(told(&rt), [("t-178", Event::Attention)]);
    assert!(rt.state.notify.chimed > 0);
    // Someone else has answered it.
    news_of(&mut rt, "t-178", |t| t.status = Status::InProgress);
    assert!(told(&rt).is_empty());
    // What is being looked at isn't news, nor what is opened stays it.
    news_of(&mut rt, "t-178", asks);
    rt.state.open_task(task_ref("t-178"));
    settle(&mut rt);
    assert!(told(&rt).is_empty());
    news_of(&mut rt, "t-178", |t| t.status = Status::InProgress);
    news_of(&mut rt, "t-178", asks);
    assert!(told(&rt).is_empty());
}

#[test]
fn what_was_moved_here_and_what_happened_meanwhile_isnt_news() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    settle(&mut rt);
    rt.state.prefs.notify.mode = Mode::Notify;
    rt.state.prefs.notify.done = true;
    rt.state.update_task(&task_ref("t-178"), json!({ "status": "done" }));
    news_of(&mut rt, "t-178", |t| t.status = Status::Done);
    assert_eq!((called(&calls, "tasks.update").len(), told(&rt).len()), (1, 0));
    news_of(&mut rt, "t-179", |t| t.status = Status::Done);
    assert_eq!((told(&rt), rt.state.notify.chimed), (vec![("t-179", Event::Done)], 0));

    let mut before = (*rt.state.board).clone();
    before.sessions.insert(STUDIO.into(), Session::Offline("It went to sleep".into()));
    change(&mut rt.state, "t-177", |t| t.status = Status::Done);
    notify::observe(&mut rt.state, &before);
    assert_eq!(told(&rt), [("t-179", Event::Done)]);
}

#[test]
fn a_task_is_ready_to_review_once_it_stays_so() {
    let mut rt = app("board");
    agreeing(&mut rt);
    settle(&mut rt);
    rt.state.prefs.notify.mode = Mode::Notify;
    let ready = |t: &mut Task| (t.status, t.running, t.review) = (Status::InReview, false, None);
    news_of(&mut rt, "t-178", ready);
    news_of(&mut rt, "t-179", ready);
    assert!(told(&rt).is_empty() && rt.state.notify.waits.len() == 2);
    news_of(&mut rt, "t-179", |t| t.review = Some(Review { state: "running".into(), ..Review::default() }));
    rt.state.notify.waits.values_mut().for_each(|at| *at = 0);
    settle(&mut rt);
    assert_eq!(told(&rt), [("t-178", Event::Review)]);
}

#[test]
fn the_windows_title_counts_what_needs_attention() {
    let mut rt = app("board");
    agreeing(&mut rt);
    settle(&mut rt);
    let count = rt.state.board.tasks.values().filter(|t| t.kind == "task" && t.status == Status::NeedsAttention).count();
    settle(&mut rt);
    assert!(count > 0);
    assert_eq!(rt.state.notify.title, format!("({count}) Work · Huntaway"));
    click(&mut rt, "settings");
    click(&mut rt, "notify/count");
    assert_eq!(rt.state.notify.title, "Work · Huntaway");
}

#[test]
fn notifications_are_set_here_and_for_other_devices() {
    let mut rt = app("settings-notifications");
    let calls = keeping(&mut rt, &["hub.push.info"]);
    click(&mut rt, "notify/mode/sound");
    assert!(!there(&rt, "can"));
    click(&mut rt, "notify/try");
    assert!(rt.state.notify.chimed > 0);
    click(&mut rt, "notify/mode/off");
    assert_eq!((rt.state.prefs.notify.mode, there(&rt, "notify/try")), (Mode::Off, false));
    click(&mut rt, "notify/merge");
    assert!(rt.state.prefs.notify.merge);
    click(&mut rt, "help/When a task");
    assert!(shows(&rt, "Its automatic review") || shows(&rt, "automatic review passes"));
    escape(&mut rt);
    assert!(!shows(&rt, "automatic review passes") && rt.state.page == Page::Settings(Tab::Notifications));

    rt.wheel(900.0, 700.0, -600.0);
    settle(&mut rt);
    click(&mut rt, "push/d-1/done");
    let sent = called(&calls, "hub.push.update");
    assert_eq!((sent[0]["id"].as_str(), sent[0]["events"]["done"].as_bool(), sent[0]["events"]["attention"].as_bool()), (Some("d-1"), Some(true), Some(true)));
    click(&mut rt, "push/d-2/test");
    assert_eq!(called(&calls, "hub.push.test"), [json!({ "id": "d-2" })]);
    assert!(shows(&rt, "Sent."));
    click(&mut rt, "push/d-2/off");
    assert_eq!(called(&calls, "hub.push.unsubscribe"), [json!({ "id": "d-2" })]);
}

#[test]
fn a_shortcut_is_another_key_and_then_its_own_again() {
    let mut rt = app("settings-keys");
    click(&mut rt, "shortcut/project.search");
    typed(&mut rt, "a");
    assert!(shows(&rt, "a is “Open the profile's assistant” here"));
    typed(&mut rt, "x");
    assert_eq!(rt.state.prefs.keys.get("project.search").map(String::as_str), Some("x"));
    typed(&mut rt, "g");
    assert_eq!(rt.state.over, None);
    typed(&mut rt, "x");
    assert_eq!(rt.state.over, Some(Over::Projects));
    escape(&mut rt);
    click(&mut rt, "shortcut/project.search/reset");
    assert!(!rt.state.prefs.keys.contains_key("project.search"));
    click(&mut rt, "shortcut/search");
    escape(&mut rt);
    assert!(!shows(&rt, "Press a key…") && rt.state.page == Page::Settings(Tab::Shortcuts));
    typed(&mut rt, "a");
    assert_eq!(rt.state.page, Page::Assistant("Work".into()));
}

#[test]
fn an_experiment_is_switched_on_for_the_board() {
    let mut rt = app("settings-experiments");
    let (calls, answer) = answering_late(&mut rt, "host.updateSettings");
    click(&mut rt, "experiment/a2ui");
    assert_eq!(called(&calls, "host.updateSettings"), [json!({ "patch": { "experiments": ["fold_turns", "a2ui"] } })]);
    // It is shown at once, and taken back when it is refused.
    let on = |rt: &Runtime<State>| crate::settings::experiments::on(&rt.state).len();
    assert_eq!(on(&rt), 2);
    answer.send(Err(refused("Only the board's own computer may."))).unwrap();
    settle(&mut rt);
    assert!(on(&rt) == 1 && shows(&rt, "Only the board's own computer may."));
}

#[test]
fn an_archived_project_is_brought_back() {
    let mut rt = app("settings-archived");
    let calls = answering(&mut rt, |_| Err(refused("Its folder is gone.")));
    click(&mut rt, &format!("unarchive/{STUDIO}:p-old"));
    assert_eq!(called(&calls, "projects.update"), [json!({ "id": "p-old", "patch": { "archived": false } })]);
    assert!(shows(&rt, "Unarchiving Old site: Its folder is gone."));
}

#[test]
fn a_phone_is_paired_and_let_go() {
    let mut rt = app("settings-network");
    let calls = keeping(&mut rt, &["hub.devices.list", "host.info"]);
    assert!(shows(&rt, "123 456") && shows(&rt, "Good for 4:12 and one phone"));
    let had = rune::clipboard::memory();
    rt.use_clipboard(&had);
    assert!(!shows(&rt, &rt.state.link.token.clone()) || rt.state.link.token.is_empty());
    click(&mut rt, "network/copy");
    click(&mut rt, "devices/stop");
    click(&mut rt, "devices/phone/unpair");
    assert_eq!(called(&calls, "hub.devices.revoke"), [json!({ "id": "phone" })]);
    assert_eq!(called(&calls, "hub.devices.stopPairing").len(), 1);
}

#[test]
fn a_voice_model_is_picked_and_removed() {
    let mut rt = app("settings-voice");
    let calls = keeping(&mut rt, &["speech.status"]);
    click(&mut rt, "speech.select/small");
    click(&mut rt, "speech.cancel/large");
    click(&mut rt, "speech.remove/small");
    click(&mut rt, "confirm/go");
    let small = json!({ "model": "small" });
    assert_eq!((called(&calls, "speech.select"), called(&calls, "speech.remove")), (vec![small.clone()], vec![small]));
    assert_eq!(called(&calls, "speech.cancel").len(), 1);
}

#[test]
fn each_assistants_google_account_is_tested_by_itself() {
    let mut rt = app("settings-assistant");
    let (calls, answer) = answering_late(&mut rt, "assistant.google");
    click(&mut rt, &format!("google/{STUDIO}/work/check"));
    assert_eq!(called(&calls, "assistant.google")[0], json!({ "profile_id": "work", "check": true }));
    answer.send(Ok(json!({ "connected": true, "account": "sam@example.com", "verified": true, "host": "Studio" }))).unwrap();
    settle(&mut rt);
    let said = shown(&rt).iter().filter(|e| e.text.as_deref().is_some_and(|t| t.contains("Google took its sign-in"))).count();
    assert_eq!(said, 1);
}
