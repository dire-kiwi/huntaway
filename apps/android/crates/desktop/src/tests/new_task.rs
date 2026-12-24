//! New tasks: what their description says, where they go, and what is kept of them.

use super::*;

fn there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

fn send(rt: &mut Runtime<State>) {
    press(rt, Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::NONE });
}

fn said(rt: &Runtime<State>) -> String {
    rt.state.new_task.description.text.clone()
}

fn made(calls: &Calls) -> Vec<Value> {
    called(calls, "tasks.create").into_iter().map(|p| p["task"].clone()).collect()
}

/// The board of the project on Studio, whose tasks have worktrees, with the dialog open.
fn writing(answer: impl Fn(&str) -> Result<Value, CallError> + Send + Sync + 'static) -> (Runtime<State>, Calls) {
    let mut rt = app("board-project");
    for p in &mut Arc::make_mut(&mut rt.state.board).projects {
        (p.is_git, p.use_worktrees) = (true, true);
    }
    let calls = answering(&mut rt, answer);
    begin_task(&mut rt);
    (rt, calls)
}

fn numbered(_: &str) -> Result<Value, CallError> {
    Ok(json!({ "id": "t-new", "number": 180 }))
}

#[test]
fn a_new_task_is_made_where_it_is_picked_to_and_the_board_stays() {
    let mut rt = app("board");
    let calls = answering(&mut rt, numbered);
    click(&mut rt, "column/To do/new");
    assert!(!rt.state.top.is_empty(), "it asks where first");
    click(&mut rt, &format!("pick/{LAPTOP}/p-notes"));
    assert!(element(&rt, "new/create").disabled, "nothing is written yet");
    write(&mut rt, "Write the notes");
    click(&mut rt, "new/start");
    assert!(shows(&rt, "Create & start") && shows(&rt, "New task in Rune notes"));
    click(&mut rt, "new/create");
    let task = &made(&calls)[0];
    assert_eq!(
        (&task["project_id"], &task["description"], &task["status"], &task["start"]),
        (&json!("p-notes"), &json!("Write the notes"), &json!("todo"), &json!(true))
    );
    assert_eq!((&rt.state.over, &rt.state.open), (&None, &None));

    // The next one starts where the last went, and starts its agent as that did.
    typed(&mut rt, "c");
    press(&mut rt, Key::Enter, Mods::NONE);
    write(&mut rt, "And more");
    send(&mut rt);
    let task = &made(&calls)[1];
    assert_eq!((&task["project_id"], &task["start"]), (&json!("p-notes"), &json!(true)));
}

#[test]
fn a_new_thread_is_opened_where_threads_are_the_workspace() {
    let mut rt = app("threads");
    answering(&mut rt, |_| Ok(json!({ "id": "t-178", "number": 178 })));
    begin_task(&mut rt);
    write(&mut rt, "Look into it");
    send(&mut rt);
    assert_eq!(rt.state.open.as_ref().map(|t| t.id.as_str()), Some("t-178"));
}

#[test]
fn a_host_that_runs_no_agents_isnt_asked_to_start_one() {
    let mut rt = app("board");
    for host in &mut Arc::make_mut(&mut rt.state.board).hosts {
        host.agents = Some(host.id != LAPTOP);
    }
    let calls = answering(&mut rt, numbered);
    begin_task(&mut rt);
    write(&mut rt, "Write the notes in:he");
    click(&mut rt, "new/start");
    assert!(shows(&rt, "Create & start"));
    click(&mut rt, "reads/in/remove");
    write(&mut rt, " in:rn ");
    assert!(!there(&rt, "new/start") && !shows(&rt, "Create & start"));
    click(&mut rt, "new/create");
    assert_eq!((&made(&calls)[0]["project_id"], &made(&calls)[0]["start"]), (&json!("p-notes"), &json!(false)));
}

#[test]
fn the_words_of_a_description_say_who_works_on_it_and_how() {
    let (mut rt, calls) = writing(numbered);
    write(&mut rt, "Fix the /plan board !opus ^high #HE-178 now");
    for chip in ["reads/plan", "reads/model/0", "reads/effort", "reads/after/HE-178"] {
        assert!(there(&rt, chip), "{chip}");
    }
    click(&mut rt, "reads/effort/remove");
    assert_eq!(said(&rt), "Fix the /plan board !opus #HE-178 now");
    click(&mut rt, "new/worktree");
    send(&mut rt);
    let task = &made(&calls)[0];
    assert_eq!(
        (&task["description"], &task["labels"], &task["model"], &task["effort"]),
        (&json!("Fix the board now"), &json!(["plan"]), &json!("opus"), &Value::Null)
    );
    assert_eq!((&task["depends_on"], &task["use_worktree"]), (&json!(["t-178"]), &json!(false)));
    // The model is picked for the next one.
    begin_task(&mut rt);
    write(&mut rt, "Next");
    click(&mut rt, "reads/model/remove");
    assert!(rt.state.new_task.description.text == "Next" && !there(&rt, "reads/model/remove"));
}

#[test]
fn a_word_is_completed_from_a_list() {
    let (mut rt, calls) = writing(numbered);
    write(&mut rt, "Fix it !so");
    assert!(there(&rt, "new/word/sonnet"));
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(said(&rt), "Fix it !sonnet ");
    write(&mut rt, "^");
    press(&mut rt, Key::Down, Mods::NONE);
    press(&mut rt, Key::Tab, Mods::NONE);
    let effort = said(&rt);
    assert!(effort.starts_with("Fix it !sonnet ^") && !effort.contains("default"), "{effort}");
    write(&mut rt, "/pl");
    escape(&mut rt);
    assert!(!there(&rt, "new/words") && rt.state.over.is_some(), "only the list closes");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(said(&rt).ends_with("/pl\n"));
    click(&mut rt, "new/type/in:");
    assert!(said(&rt).ends_with("\nin:") && there(&rt, "new/words"));
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(said(&rt).ends_with("in:\n"), "a line that ends so is prose");
    assert!(made(&calls).is_empty());
}

#[test]
fn a_word_that_could_become_another_is_what_it_is_once_the_task_is_made() {
    let mut rt = app("board-project");
    let board = Arc::make_mut(&mut rt.state.board);
    let mut longer = board.projects.iter().find(|p| p.id == "p-notes").unwrap().clone();
    (longer.id, longer.key, longer.name) = ("p-rnx".into(), "RNX".into(), "Rune notes, next".into());
    board.projects.push(longer);
    let calls = answering(&mut rt, numbered);
    begin_task(&mut rt);
    write(&mut rt, "Tidy up in:rn");
    assert!(shows(&rt, "New task in Huntaway"), "it may become in:rnx");
    send(&mut rt);
    assert_eq!((&made(&calls)[0]["project_id"], &made(&calls)[0]["description"]), (&json!("p-notes"), &json!("Tidy up")));
}

#[test]
fn a_prompt_makes_a_task_with_each_model_it_names() {
    let count = Arc::new(Mutex::new(0));
    let counted = count.clone();
    let (mut rt, calls) = writing(move |method| {
        if method != "tasks.create" {
            return Ok(Value::Null);
        }
        let mut count = counted.lock().unwrap();
        *count += 1;
        if *count == 2 { Err(refused("The host is away.")) } else { Ok(json!({ "id": format!("t-{count}"), "number": 180 + *count })) }
    });
    write(&mut rt, "Draw the logo !opus !sonnet");
    assert!(shows(&rt, "Create 2 tasks"));
    send(&mut rt);
    assert!(shows(&rt, "Made HE-181, but not the one with"));
    assert_eq!(said(&rt), "Draw the logo !sonnet", "what is made isn't asked for again");
    send(&mut rt);
    let made = made(&calls);
    assert_eq!(made.iter().map(|t| t["model"].as_str().unwrap()).collect::<Vec<_>>(), ["opus", "sonnet", "sonnet"]);
    assert!(made[0]["fanout_id"].is_string() && made.iter().all(|t| t["fanout_id"] == made[0]["fanout_id"]), "they are compared");
    assert!(rt.state.over.is_none());
}

#[test]
fn what_is_written_is_kept_for_its_place() {
    let (mut rt, _) = writing(numbered);
    write(&mut rt, "Half a thought");
    click(&mut rt, "new/cancel");
    begin_task(&mut rt);
    assert_eq!(said(&rt), "Half a thought");
    // Another place has its own.
    click(&mut rt, "new/place");
    click(&mut rt, &format!("pick/{LAPTOP}/p-notes"));
    assert_eq!(said(&rt), "");
    write(&mut rt, "For the notes");
    click(&mut rt, "new/cancel");
    begin_task(&mut rt);
    assert_eq!(said(&rt), "Half a thought");
    // What was changed goes along, and the other place keeps what it has.
    write(&mut rt, "s");
    click(&mut rt, "new/place");
    click(&mut rt, &format!("pick/{LAPTOP}/p-notes"));
    assert_eq!(said(&rt), "Half a thoughts");
    assert!(shows(&rt, "New task in Rune notes"));
}

#[test]
fn another_task_starts_with_the_words_of_the_last() {
    let (mut rt, calls) = writing(numbered);
    click(&mut rt, "new/another");
    click(&mut rt, "new/description");
    write(&mut rt, "First /plan");
    send(&mut rt);
    assert_eq!((said(&rt).as_str(), shows(&rt, "Created HE-180")), ("/plan ", true));
    write(&mut rt, "Second");
    send(&mut rt);
    let all: Vec<_> = made(&calls).iter().map(|t| (t["description"].clone(), t["labels"].clone())).collect();
    assert_eq!(all, [(json!("First"), json!(["plan"])), (json!("Second"), json!(["plan"]))]);
    click(&mut rt, "new/cancel");
    begin_task(&mut rt);
    assert!(!shows(&rt, "Created HE-180"));
}

#[test]
fn a_set_has_a_task_in_each_of_its_projects() {
    let mut rt = app("board-project");
    let board = Arc::make_mut(&mut rt.state.board);
    for p in &mut board.projects {
        (p.is_git, p.use_worktrees) = (true, true);
    }
    let calls = answering(&mut rt, numbered);
    begin_task(&mut rt);
    write(&mut rt, "Rename the setting");
    click(&mut rt, "new/also");
    let other = shown(&rt).into_iter().filter_map(|e| e.key).find(|k| k.starts_with("new/also/")).unwrap();
    click(&mut rt, &other);
    assert!(shows(&rt, "A set needs a title.") && element(&rt, "new/create").disabled);
    click(&mut rt, "new/set-title");
    write(&mut rt, "Rename it");
    click(&mut rt, "new/create");
    let task = &made(&calls)[0];
    assert_eq!((&task["title"], &task["also_in"]), (&json!("Rename it"), &json!([other.trim_start_matches("new/also/")])));
}

#[test]
fn an_asana_task_says_what_the_new_one_is_about() {
    let mut rt = app("board-project");
    for p in &mut Arc::make_mut(&mut rt.state.board).profiles {
        p.asana_user = Some("Sam Reyes".into());
    }
    let found = json!([{ "gid": "12", "name": "Print the posters", "url": "u12", "notes": "Fifty of them." }]);
    let calls = answering(&mut rt, move |m| if m == "profiles.asanaTasks" { Ok(found.clone()) } else { numbered(m) });
    begin_task(&mut rt);
    click(&mut rt, "new/asana");
    click(&mut rt, "asana/12");
    assert_eq!(said(&rt), "Print the posters\n\nFifty of them.");
    assert!(there(&rt, "new/link/0") && rt.state.top.is_empty());
    send(&mut rt);
    assert_eq!(made(&calls)[0]["external_links"][0]["id"], "12");
}

#[test]
fn a_new_task_that_is_refused_behind_its_closed_dialog_isnt_lost() {
    let mut rt = app("board-project");
    let (_, answer) = answering_late(&mut rt, "tasks.create");
    begin_task(&mut rt);
    write(&mut rt, "Write the notes");
    click(&mut rt, "new/create");
    click(&mut rt, "new/cancel");
    answer.send(Err(refused("The host is away."))).unwrap();
    settle(&mut rt);
    assert!(shows(&rt, "The new task wasn't made: The host is away."));
    begin_task(&mut rt);
    assert_eq!(said(&rt), "Write the notes");
    assert!(shows(&rt, "The host is away."));
}

/// "First" is being made, and more was written in the dialog since it was opened again.
fn a_second_draft() -> (Runtime<State>, Sender<Result<Value, CallError>>) {
    let mut rt = app("board-project");
    let (_, answer) = answering_late(&mut rt, "tasks.create");
    begin_task(&mut rt);
    write(&mut rt, "First");
    click(&mut rt, "new/create");
    click(&mut rt, "new/description");
    write(&mut rt, " and more");
    assert_eq!(said(&rt), "First", "what was sent isn't written on");
    click(&mut rt, "new/cancel");
    begin_task(&mut rt);
    write(&mut rt, "Second");
    assert_eq!(said(&rt), "Second");
    (rt, answer)
}

#[test]
fn a_second_draft_outlives_the_first_ones_making() {
    let (mut rt, answer) = a_second_draft();
    answer.send(Ok(json!({ "id": "t-178", "number": 178 }))).unwrap();
    settle(&mut rt);
    write(&mut rt, " one");
    assert_eq!((&rt.state.over, &rt.state.open), (&Some(Over::NewTask), &None));
    assert_eq!(said(&rt), "Second one");
    assert!(!element(&rt, "new/create").disabled);

    let (mut rt, answer) = a_second_draft();
    answer.send(Err(refused("The host is away."))).unwrap();
    settle(&mut rt);
    assert_eq!(said(&rt), "Second");
    click(&mut rt, "new/cancel");
    assert!(shows(&rt, "The new task wasn't made: The host is away."));
    begin_task(&mut rt);
    assert_eq!(said(&rt), "First", "the refused one comes back");
    send(&mut rt);
    begin_task(&mut rt);
    assert_eq!(said(&rt), "Second", "and then the other");
}

#[test]
fn a_task_waits_for_the_models_it_may_name() {
    let mut rt = app("board-project");
    let board = Arc::make_mut(&mut rt.state.board);
    for p in &mut board.profiles {
        p.claude_config_ids = vec!["c-claude".into(), "c-codex".into()];
    }
    let (calls, answer) = answering_late(&mut rt, "configs.models");
    begin_task(&mut rt);
    write(&mut rt, "Fix it !gpt-6.2-sol ");
    send(&mut rt);
    assert!(made(&calls).is_empty() && shows(&rt, "It's created once they're in."));
    answer.send(Ok(json!([{ "id": "gpt-6.2-sol", "label": "Sol", "efforts": [] }]))).unwrap();
    settle(&mut rt);
    settle(&mut rt);
    assert_eq!(made(&calls)[0]["model"], "gpt-6.2-sol");
}

#[test]
fn a_new_task_goes_in_the_pen_that_is_shown() {
    let mut rt = app("pens-one");
    let calls = answering(&mut rt, numbered);
    begin_task(&mut rt);
    write(&mut rt, "For the pen");
    send(&mut rt);
    let put = called(&calls, "tasks.update").into_iter().find(|p| p["id"] == "t-new").unwrap();
    assert!(put["patch"]["pen"].is_string());
}
