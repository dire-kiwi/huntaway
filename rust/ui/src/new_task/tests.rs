//! What a new task's text makes of it, on the demo board.

use std::rc::Rc;

use huntaway_client::board::Board;
use huntaway_widgets::Status;
use serde_json::{Value, json};

use super::offer::{Offer, offer, ref_items};
use super::*;
use crate::extras::Extras;

fn demo() -> Board {
    let demo: Value = serde_json::from_str(crate::DEMO_FIXTURE).unwrap();
    Extras::board_of_snapshot(&demo["snapshot"])
}

#[test]
fn a_plain_task_is_created_as_the_react_dialog_creates_it() {
    let board = demo();
    let f = Facts::new(&board, "Default", None, "Fix the login page");
    let opts = Options {
        status: Status::Todo,
        worktree: None,
        start: false,
        add_another: false,
    };
    let p = f.payload(&opts, &f.runs[0], &[], None, &[]);
    let project = f.project.as_ref().unwrap();
    assert_eq!(
        p,
        json!({"task": {
            "description": "Fix the login page",
            "start": false,
            "status": "todo",
            "project_id": project.id,
            "use_worktree": project.use_worktrees && project.is_git,
        }})
    );
    assert_eq!(f.noun, "task");
}

#[test]
fn tokens_set_options_and_leave_the_text() {
    let board = demo();
    let f = Facts::new(&board, "Default", None, "");
    let any = f.key(&f.dep_tasks[0]);
    let f = Facts::new(
        &board,
        "Default",
        None,
        &format!("/plan Fix it !opus ^high #{any}"),
    );
    assert_eq!(f.text, "Fix it");
    assert_eq!(f.labels, ["plan"]);
    assert_eq!(f.named, ["opus"]);
    assert_eq!(f.effort.as_deref(), Some("high"));
    assert_eq!(f.depends_on.len(), 1);
    let p = f.payload(
        &Options {
            status: Status::Backlog,
            worktree: Some(true),
            start: false,
            add_another: false,
        },
        &f.runs[0],
        &[Attached {
            id: "a".into(),
            name: "n.txt".into(),
            path: "/d/attachments/a/n.txt".into(),
        }],
        None,
        &[],
    );
    assert_eq!(p["task"]["labels"], json!(["plan"]));
    assert_eq!(
        p["task"]["description"],
        json!("Fix it\n\nAttached files:\n- /d/attachments/a/n.txt")
    );
    assert_eq!(p["task"]["model"], json!("opus"));
    assert_eq!(p["task"]["effort"], json!("high"));
    assert_eq!(p["task"]["status"], json!("backlog"));
    assert_eq!(p["task"]["depends_on"].as_array().unwrap().len(), 1);
}

#[test]
fn offers_the_tokens_values_and_the_at_list() {
    let board = demo();
    let o = Offer {
        facts: Some(Rc::new(Facts::new(&board, "Default", None, "/"))),
        refs: ref_items(&board, "Default"),
    };
    assert!(offer(&o, "Fix it /", 8).is_some());
    let c = offer(&o, "/", 1).unwrap();
    assert_eq!(c.title.as_deref(), Some("TYPE, LABEL OR COMMAND"));
    assert_eq!(c.items[0].code.as_ref(), "/task");
    assert_eq!(c.items[0].insert, "/task ");
    let at = offer(&o, "see @DEM", 8).unwrap();
    assert_eq!(at.range, 4..8);
    assert!(at.items.iter().any(|i| i.code.as_ref() == "DEMO"));
}
