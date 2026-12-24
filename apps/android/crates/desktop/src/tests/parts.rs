//! A task's review, summary, workflows, rewinding, context and an assistant's memory.

use super::*;
use crate::task::Tab;

#[test]
fn a_review_is_asked_for_and_its_rounds_are_unfolded() {
    let mut rt = app("task-review");
    assert!(!shows(&rt, "src/route.rs"));
    click(&mut rt, "round/6");
    assert!(shows(&rt, "src/route.rs") && shows(&rt, "Left out: 1 file git brought in"));
    click(&mut rt, "round/6/0");
    assert!(!shows(&rt, "let to ="), "a file folds");
    let calls = agreeing(&mut rt);
    click(&mut rt, "review/again");
    assert_eq!(called(&calls, "tasks.review"), [json!({ "id": "b-6" })]);
    click(&mut rt, "review/open/r-2");
    assert_eq!(rt.state.open, Some(task_ref("r-2")));
}

#[test]
fn a_reviewers_thread_leads_back_to_its_task() {
    let mut rt = app("review-thread");
    assert!(shows(&rt, "Review · Claude"));
    assert!(!shown(&rt).iter().any(|e| e.key.as_deref() == Some("task/tab/details")), "it is only a thread");
    click(&mut rt, "task/back");
    assert_eq!(rt.state.open, Some(task_ref("b-6")));
}

#[test]
fn more_rounds_are_asked_for_once_they_ran_out() {
    let mut rt = app("task-review");
    change(&mut rt.state, "b-6", |t| t.status = Status::NeedsAttention);
    for p in &mut Arc::make_mut(&mut rt.state.board).projects {
        p.review_rounds = Some(2);
    }
    let calls = agreeing(&mut rt);
    rt.state.task.tab = Some(Tab::Details);
    settle(&mut rt);
    assert!(shows(&rt, "2 more rounds of fixes"));
    click(&mut rt, "review/more");
    assert_eq!(called(&calls, "tasks.extendReview"), [json!({ "id": "b-6" })]);
}

#[test]
fn the_summary_over_a_thread_unfolds() {
    let mut rt = app("task-rewound");
    let calls = agreeing(&mut rt);
    assert!(!shows(&rt, "has them"));
    click(&mut rt, "summary/bar");
    assert!(shows(&rt, "has them"));
    click(&mut rt, "summary/again");
    assert_eq!(called(&calls, "tasks.summarize").len(), 1);
    click(&mut rt, "rewind/keep");
    assert_eq!(called(&calls, "checkpoints.cancelRewind"), [json!({ "task_id": "b-6" })]);
}

#[test]
fn a_workflow_has_a_tab_and_is_run_and_stopped() {
    let mut rt = app("task-workflow");
    let calls = answering(&mut rt, |m| Ok(if m == "workflows.runsOfTask" { scenes::runs() } else { Value::Null }));
    assert!(shows(&rt, "The token is logged."));
    click(&mut rt, "flow/stop/run-2");
    assert_eq!(called(&calls, "workflows.stopRun"), [json!({ "id": "run-2" })]);

    let mut rt = app("task-workflow");
    let calls = answering(&mut rt, |m| Ok(if m == "workflows.runsOfTask" { scenes::runs() } else { Value::Null }));
    click(&mut rt, "flow/run/f-2");
    assert_eq!(called(&calls, "workflows.run"), [json!({ "id": "f-2", "task_id": "b-6" })]);
    // The tab goes with its workflow, and the thread takes its place.
    rt.state.task.tab = Some(Tab::Flow("Gone".into()));
    settle(&mut rt);
    let task = rt.state.task(&task_ref("b-6")).unwrap();
    assert_eq!(crate::task::shown(&rt.state, task), Tab::Thread);
}

#[test]
fn the_context_is_told_by_its_parts() {
    let mut rt = app("task-context");
    click(&mut rt, "task/context");
    assert!(shows(&rt, "Autocompact buffer") && shows(&rt, "158k of 200k tokens"));
    click(&mut rt, "context/close");
    assert_eq!(rt.state.over, None);
}

fn turned(m: &str) -> Result<Value, CallError> {
    Ok(match m {
        "checkpoints.turns" => scenes::turns(),
        "checkpoints.rewind" => json!({ "message": { "text": "Move the routes", "auto": false } }),
        _ => Value::Null,
    })
}

#[test]
fn rewinding_brings_the_message_back_to_be_reworded() {
    let mut rt = app("task-rewound");
    let calls = answering(&mut rt, turned);
    let field = composer::owner(&task_ref("b-6"));
    click(&mut rt, &field);
    write(&mut rt, "/rewind");
    press(&mut rt, Key::Enter, Mods::NONE);
    assert!(called(&calls, "tasks.send").is_empty(), "it isn't for the agent");
    assert_eq!(rt.state.over, Some(Over::Rewind(task_ref("b-6"))));
    settle(&mut rt);
    click(&mut rt, "rewind/to/2");
    click(&mut rt, "rewind/branch");
    click(&mut rt, "rewind/go");
    let asked = json!({ "task_id": "b-6", "message_id": 10, "conversation": true, "branch": true });
    assert_eq!(called(&calls, "checkpoints.rewind"), [asked]);
    assert_eq!(rt.state.composer.text(&task_ref("b-6")), "Move the routes");
    assert_eq!(rt.state.over, None);
}

#[test]
fn a_conversation_that_cant_go_back_stays() {
    let mut rt = app("rewind-which");
    let calls = answering(&mut rt, turned);
    settle(&mut rt);
    click(&mut rt, "rewind/to/4");
    assert!(shows(&rt, "The agent's conversation can't go back") && shows(&rt, "the agent still remembers what came after"));
    click(&mut rt, "rewind/go");
    let asked = &called(&calls, "checkpoints.rewind")[0];
    assert_eq!((&asked["conversation"], &asked["branch"]), (&json!(false), &json!(false)));
    assert_eq!(rt.state.composer.text(&task_ref("b-6")), "", "its message was read already");
}

/// The answers to what the memory reads, with `written` to the one that saves.
fn remembers(rt: &mut Runtime<State>, written: Result<Value, CallError>) -> Calls {
    answering(rt, move |m| match m {
        "assistant.memory" => Ok(scenes::memories()),
        "assistant.memoryFile" => Ok(json!({ "content": "One\n" })),
        "assistant.writeMemoryFile" => written.clone(),
        "assistant.restoreMemory" => Ok(json!({ "content": "Old\n" })),
        "assistant.memoryDiff" => Ok(json!({ "diff": "" })),
        "assistant.memoryHistory" => Ok(json!({ "commits": [{ "sha": "abcdef1234", "author": "You", "date": "", "message": "Edit" }] })),
        _ => Ok(Value::Null),
    })
}

#[test]
fn a_memory_is_written_and_saved() {
    let mut rt = app("memory");
    let calls = remembers(&mut rt, Ok(json!({ "content": "One\nTwo\n" })));
    settle(&mut rt);
    click(&mut rt, "memory/MEMORY.md");
    settle(&mut rt);
    click(&mut rt, "memory/editor");
    write(&mut rt, "Two");
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("memory/revert")));
    press(&mut rt, Key::Command('s'), Mods { cmd: true, ctrl: true, ..Mods::NONE });
    let saved = &called(&calls, "assistant.writeMemoryFile")[0];
    assert_eq!((&saved["path"], &saved["expected"], &saved["profile_id"]), (&json!("MEMORY.md"), &json!("One\n"), &json!("work")));
    assert!(saved["content"].as_str().unwrap().contains("Two") && saved.get("force").is_none());
}

#[test]
fn a_memory_the_assistant_changed_meanwhile_is_asked_about() {
    let mut rt = app("memory");
    let calls = remembers(&mut rt, Err(CallError { tag: "Conflict".into(), text: "changed".into() }));
    settle(&mut rt);
    click(&mut rt, "memory/editor");
    write(&mut rt, "Mine");
    click(&mut rt, "memory/save");
    assert!(shows(&rt, "The assistant changed USER.md since you opened it."));
    click(&mut rt, "memory/mine");
    assert_eq!(called(&calls, "assistant.writeMemoryFile")[1]["force"], true);
    // What is written stays while another task is open.
    rt.state.open_task(task_ref(TASK));
    settle(&mut rt);
    rt.state.open_task(task_ref("t-a"));
    rt.state.task.tab = Some(Tab::Memory);
    settle(&mut rt);
    assert!(shown(&rt).iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("Mine"))));
}

#[test]
fn restoring_a_memory_asks_before_it_drops_what_is_written() {
    let mut rt = app("memory");
    let calls = remembers(&mut rt, Ok(Value::Null));
    settle(&mut rt);
    click(&mut rt, "memory/editor");
    write(&mut rt, "Mine");
    click(&mut rt, "memory/history");
    settle(&mut rt);
    click(&mut rt, "memory/at/abcdef1234");
    click(&mut rt, "memory/restore");
    assert!(called(&calls, "assistant.restoreMemory").is_empty() && shows(&rt, "Restoring drops the changes you haven't saved"));
    click(&mut rt, "memory/restore");
    assert_eq!(called(&calls, "assistant.restoreMemory"), [json!({ "profile_id": "work", "path": "USER.md", "rev": "abcdef1234" })]);
    assert!(!shown(&rt).iter().any(|e| e.key.as_deref() == Some("memory/revert")), "nothing of it is left to save");
}

#[test]
fn another_assistants_memory_is_sent_to_this_one() {
    let mut rt = app("memory-import");
    let calls = remembers(&mut rt, Ok(Value::Null));
    settle(&mut rt);
    click(&mut rt, "import/answer");
    write(&mut rt, "They like tea.");
    click(&mut rt, "import/go");
    assert_eq!(called(&calls, "assistant.importMemory"), [json!({ "profile_id": "work", "text": "They like tea." })]);
    assert_eq!((rt.state.over.clone(), rt.state.task.tab.clone()), (None, Some(Tab::Thread)));
}
