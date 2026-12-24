//! The sidebar, the assistants' pages and the threads workspace.

use huntaway_client::logic::inbox::Only;

use super::*;
use crate::page::Page;
use crate::scenes::pages;

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

fn menu_on(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = middle(rt, key);
    menu_at(rt, x, y);
}

#[test]
fn a_groups_name_opens_its_board_and_its_arrow_folds_it() {
    let mut rt = app("board");
    click(&mut rt, &format!("group/{STUDIO}/Services"));
    assert_eq!(rt.state.scope(), Some(Scope::Group { host: STUDIO.into(), name: "Services".into() }));
    assert!(there(&rt, "board/group/p-api"));
    click(&mut rt, "board/group/p-api");
    assert_eq!(rt.state.scope(), Some(Scope::Project { host: STUDIO.into(), id: "p-api".into() }));
    click(&mut rt, &format!("fold/{STUDIO}/Services"));
    assert!(!there(&rt, &format!("project/{STUDIO}/p-api")));
}

#[test]
fn a_project_is_put_in_a_group_from_its_menu() {
    let mut rt = app("board");
    let calls = agreeing(&mut rt);
    menu_on(&mut rt, &format!("project/{STUDIO}/p-he"));
    click(&mut rt, "group/Services");
    assert_eq!(called(&calls, "projects.update"), [json!({ "id": "p-he", "patch": { "group_name": "Services" } })]);
}

#[test]
fn a_group_is_renamed_with_all_its_projects_and_its_board_goes_along() {
    let mut rt = app("group");
    let calls = agreeing(&mut rt);
    menu_on(&mut rt, &format!("group/{STUDIO}/Services"));
    click(&mut rt, "rename");
    rt.state.asked.first = rune::TextEdit::new("Back end");
    click(&mut rt, "ask/go");
    let sent = called(&calls, "projects.update");
    assert_eq!(sent.len(), 2, "the hidden one goes along");
    assert!(sent.iter().all(|p| p["patch"]["group_name"] == "Back end"));
    assert_eq!(rt.state.picked, Some(Scope::Group { host: STUDIO.into(), name: "Back end".into() }));
    assert!(rt.state.prefs.turned.contains(&format!("{STUDIO}:Back end")), "it stays folded");
}

#[test]
fn a_refused_group_is_said_in_the_sidebar() {
    let mut rt = app("board");
    answering(&mut rt, |_| Err(refused("The project is archived.")));
    menu_on(&mut rt, &format!("project/{STUDIO}/p-api"));
    click(&mut rt, "group-none");
    assert!(there(&rt, "groups/error"));
    click(&mut rt, "groups/error/close");
    assert!(!there(&rt, "groups/error"));
}

#[test]
fn a_hidden_project_is_found_under_the_others() {
    let mut rt = app("board");
    let key = format!("project/{STUDIO}/p-he");
    menu_on(&mut rt, &key);
    click(&mut rt, "hide");
    assert!(!there(&rt, &key));
    click(&mut rt, &format!("hidden/{STUDIO}"));
    assert!(there(&rt, &key));
}

#[test]
fn a_pinned_project_is_shown_in_the_profile_it_was_opened_from() {
    let mut rt = app("board");
    let key = format!("project/{STUDIO}/p-site");
    assert!(!there(&rt, &key));
    rt.state.prefs.marks.pinned.insert(format!("{STUDIO}:p-site"));
    rt.state.show(Scope::Profile("Work".into()));
    settle(&mut rt);
    click(&mut rt, &key);
    assert_eq!(rt.state.profile(), Some("Work"));
}

#[test]
fn a_profile_is_shown_as_it_was_left() {
    let mut rt = app("board");
    click(&mut rt, &format!("project/{STUDIO}/p-he"));
    click(&mut rt, "profile/Personal");
    assert_eq!(rt.state.scope(), Some(Scope::Profile("Personal".into())));
    click(&mut rt, "profile/Work");
    assert_eq!(rt.state.scope(), Some(Scope::Project { host: STUDIO.into(), id: "p-he".into() }));
    click(&mut rt, "profile/Work");
    assert_eq!(rt.state.scope(), Some(Scope::Profile("Work".into())));
}

#[test]
fn archiving_the_shown_project_goes_back_to_its_profile() {
    let mut rt = app("board-project");
    let calls = agreeing(&mut rt);
    menu_on(&mut rt, &format!("project/{STUDIO}/p-he"));
    click(&mut rt, "archive");
    assert!(called(&calls, "projects.update").is_empty(), "it asks first");
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "projects.update"), [json!({ "id": "p-he", "patch": { "archived": true } })]);
    assert_eq!(rt.state.picked, None);
}

#[test]
fn the_assistant_is_a_page_that_isnt_closed() {
    let mut rt = app("board");
    click(&mut rt, "assistant");
    assert_eq!(rt.state.open, Some(task_ref("t-assistant")));
    assert!(!there(&rt, "task/close") && !there(&rt, "board/header"));
    press(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!(rt.state.open, Some(task_ref("t-assistant")));
    click(&mut rt, "profile/Work");
    assert_eq!(rt.state.open, None);
    assert!(there(&rt, "board/header"));
}

#[test]
fn an_assistant_that_has_no_thread_yet_is_made() {
    let mut rt = app("board");
    Arc::make_mut(&mut rt.state.board).tasks.remove(&(STUDIO.to_owned(), "t-assistant".to_owned()));
    let calls = agreeing(&mut rt);
    click(&mut rt, "assistant");
    assert_eq!(called(&calls, "assistant.get"), [json!({ "profile_id": "work", "here": true })]);
    assert_eq!(rt.state.open, None);
}

#[test]
fn an_assistant_goes_to_another_computer() {
    let mut rt = app("assistant-page");
    let calls = answering(&mut rt, |_| Err(refused("It is busy.")));
    click(&mut rt, "assistant/host");
    click(&mut rt, &format!("pick/{LAPTOP}"));
    assert_eq!(called(&calls, "profiles.update"), [json!({ "id": "work", "patch": { "assistant_host": LAPTOP } })]);
    assert_eq!(rt.state.task.refused.as_deref(), Some("Couldn't move the assistant: It is busy."));
}

#[test]
fn a_projects_assistant_has_a_button_where_its_host_has_those() {
    let mut rt = app("board");
    assert!(!there(&rt, &format!("project/{LAPTOP}/p-notes/assistant")));
    for h in &mut Arc::make_mut(&mut rt.state.board).hosts {
        h.capabilities = vec![crate::page::PROJECT_ASSISTANTS.into()];
    }
    let calls = agreeing(&mut rt);
    settle(&mut rt);
    click(&mut rt, &format!("project/{LAPTOP}/p-notes/assistant"));
    assert_eq!(rt.state.page, Page::ProjectAssistant { host: LAPTOP.into(), id: "p-notes".into() });
    assert_eq!(called(&calls, "assistant.get"), [json!({ "profile_id": "work", "project_id": "p-notes" })]);
}

#[test]
fn the_threads_workspace_opens_what_waits_first() {
    let mut rt = app("board");
    click(&mut rt, "mode/threads");
    let first = rt.state.open.clone().expect("a thread");
    assert_eq!(first, task_ref("t-170"));
    assert!(!there(&rt, "task/close"));
    click(&mut rt, "mode/kanban");
    assert_eq!((rt.state.open.clone(), rt.state.scope()), (None, Some(Scope::Profile("Work".into()))));
}

#[test]
fn a_projects_board_becomes_its_threads_and_back() {
    let mut rt = app("board-project");
    let only = Only::Project(STUDIO.into(), "p-he".into());
    click(&mut rt, "mode/threads");
    assert_eq!(rt.state.prefs.inbox_only.get("Work"), Some(&only));
    assert!(!there(&rt, &format!("thread/{LAPTOP}/t-12")));
    click(&mut rt, "mode/kanban");
    assert_eq!(rt.state.scope(), Some(Scope::Project { host: STUDIO.into(), id: "p-he".into() }));
}

#[test]
fn a_settled_thread_gives_way_to_the_next() {
    let mut rt = app("threads");
    let calls = agreeing(&mut rt);
    click(&mut rt, "task/settle");
    assert_eq!(called(&calls, "tasks.update")[0], json!({ "id": TASK, "patch": { "settled": true } }));
    assert_eq!(rt.state.open, Some(task_ref("t-170")));
}

#[test]
fn a_thread_of_another_profile_brings_its_inbox() {
    let mut rt = app("threads");
    rt.state.open_task(task_ref("t-30"));
    settle(&mut rt);
    assert_eq!(rt.state.profile(), Some("Personal"));
    assert_eq!(rt.state.open, Some(task_ref("t-30")));
    assert!(there(&rt, &format!("thread/{STUDIO}/t-30")));
}

#[test]
fn threads_are_searched_and_unfolded_by_it() {
    let mut rt = app("threads");
    let settled = format!("thread/{STUDIO}/t-160");
    assert!(!there(&rt, &settled));
    click(&mut rt, "inbox/search");
    write(&mut rt, "model picks");
    assert!(there(&rt, &settled) && !there(&rt, &format!("thread/{STUDIO}/t-170")));
}

#[test]
fn an_empty_inbox_says_so() {
    let mut rt = app("threads-zero");
    assert_eq!(rt.state.open, None);
    click(&mut rt, "empty/switch");
    assert!(there(&rt, "board/header"));
}

#[test]
fn a_task_leads_to_where_it_is() {
    let mut rt = app("task");
    click(&mut rt, "task/place");
    assert_eq!(rt.state.scope(), Some(Scope::Project { host: STUDIO.into(), id: "p-he".into() }));
    assert_eq!(rt.state.open, Some(task_ref(TASK)), "it stays open over its board");
}

#[test]
fn what_the_sidebar_lists_has_a_menu() {
    let mut rt = app("sidebar");
    let calls = agreeing(&mut rt);
    menu_on(&mut rt, &format!("starred/{STUDIO}/{TASK}"));
    click(&mut rt, "star");
    assert_eq!(called(&calls, "tasks.update"), [json!({ "id": TASK, "patch": { "starred": false } })]);
    click(&mut rt, "section/reminders");
    assert!(!there(&rt, &format!("reminders/{STUDIO}/t-178")));
}

#[test]
fn the_search_of_projects_goes_round_and_opens_a_board_from_the_threads() {
    let mut rt = app("threads");
    press(&mut rt, Key::Command('k'), Mods { cmd: true, ctrl: true, ..Mods::NONE });
    write(&mut rt, "rune");
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Enter, Mods { shift: true, ..Mods::NONE });
    assert!(!rt.state.prefs.threads);
    assert_eq!(rt.state.scope(), Some(Scope::Project { host: LAPTOP.into(), id: "p-notes".into() }));
}

#[test]
fn a_place_in_the_sidebar_is_kept() {
    let mut s = State::default();
    pages::assistant(&mut s);
    let kept = serde_json::to_string(&s.prefs).expect("it is written");
    let back: crate::prefs::Prefs = serde_json::from_str(&kept).expect("and read");
    assert_eq!(back, s.prefs);
    assert_eq!(back.places["Work"].page, Page::Assistant("Work".into()));
}

#[test]
fn a_project_whose_folder_isnt_ready_shows_what_is_missing_in_place_of_its_board() {
    let mut rt = app("setup");
    let calls = agreeing(&mut rt);
    assert!(there(&rt, "setup/notice") && !there(&rt, "board/new"));
    click(&mut rt, "setup/check");
    assert_eq!(called(&calls, "projects.get").last(), Some(&json!({ "id": "p-site" })));
    rt.state.setup.message = rune::TextEdit::new("Leave out the videos");
    click(&mut rt, "setup/message");
    press(&mut rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
    assert_eq!(called(&calls, "projects.setupThread"), [json!({ "id": "p-site", "message": "Leave out the videos" })]);
    click(&mut rt, "setup/without");
    assert_eq!(called(&calls, "projects.update"), [json!({ "id": "p-site", "patch": { "use_worktrees": false } })]);
}

#[test]
fn a_refused_setup_thread_says_why() {
    let mut rt = app("setup");
    answering(&mut rt, |_| Err(refused("This host runs no agents.")));
    click(&mut rt, "setup/start");
    assert!(shows(&rt, "This host runs no agents."));
}

#[test]
fn the_setup_thread_is_there_until_the_folder_is_ready() {
    let mut rt = app("setup-thread");
    settle(&mut rt);
    assert_eq!(rt.state.open.as_ref().map(|t| t.id.as_str()), Some("s-1"));
    assert!(there(&rt, "setup/notice") && !there(&rt, "task/close"));
    escape(&mut rt);
    assert!(rt.state.open.is_some(), "a page isn't closed");
    let all = Arc::make_mut(&mut rt.state.board);
    let p = all.projects.iter_mut().find(|p| p.id == "p-site").unwrap();
    (p.is_git, p.has_commits) = (true, true);
    settle(&mut rt);
    assert!(rt.state.open.is_none() && there(&rt, "board/new"), "its board is back");
}

#[test]
fn a_setup_thread_leaves_with_its_page() {
    let mut rt = app("setup-thread");
    settle(&mut rt);
    click(&mut rt, "profile/Work");
    settle(&mut rt);
    assert!(rt.state.open.is_none() && !there(&rt, "setup/notice"));
}

#[test]
fn a_plugin_has_a_page_and_one_that_isnt_running_has_none() {
    let mut rt = app("plugin");
    assert!(shows(&rt, "This month") && there(&rt, "plugin/open"));
    assert!(there(&rt, "plugin/costs") && !there(&rt, "plugin/broken"));
    click(&mut rt, &format!("project/{STUDIO}/p-he"));
    assert!(there(&rt, "board/new"));
    click(&mut rt, "plugin/costs");
    assert_eq!(rt.state.page, Page::Plugin { id: "costs".into(), path: String::new() });
}

#[test]
fn a_page_of_a_plugin_that_sends_on_is_followed() {
    let mut rt = app("plugin");
    let ask = |path: &str| json!({ "plugin": "costs", "slot": "page", "path": path, "query": {}, "task_id": null });
    rt.state.reads.put(STUDIO, "plugins.page", ask(""), json!({ "type": "redirect", "path": "/week" }));
    rt.state.reads.put(STUDIO, "plugins.page", ask("week"), json!({ "type": "html", "title": "This week", "html": "<p>Little</p>", "empty": false }));
    settle(&mut rt);
    assert_eq!(rt.state.page, Page::Plugin { id: "costs".into(), path: "week".into() });
    assert!(shows(&rt, "This week"));
}

#[test]
fn a_plugin_says_something_of_a_task() {
    let mut rt = app("plugin");
    rt.state.open_task(task_ref(TASK));
    settle(&mut rt);
    assert!(shows(&rt, "$4.20 of $10 this week"));
}
