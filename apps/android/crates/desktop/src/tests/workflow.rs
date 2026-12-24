//! Changing a project's workflows on their canvas.

use huntaway_client::logic::workflow::{Graph, Node};
use serde_json::json;

use super::profiles::{pick, rewrite, save, tap};
use super::*;
use crate::scenes::project::ID;
use crate::settings::{self, Dialog};

const CANVAS: &str = "workflow/canvas";

fn node(id: &str) -> String {
    format!("{CANVAS}:node:{id}")
}

fn port(id: &str, port: &str) -> String {
    format!("{CANVAS}:port:{id}:{port}")
}

fn is_there(rt: &Runtime<State>, key: &str) -> bool {
    shown(rt).iter().any(|e| e.key.as_deref() == Some(key))
}

/// Picks a step by its top, where nothing goes in or out.
fn go_to(rt: &mut Runtime<State>, id: &str) {
    let [x, y, ..] = element(rt, &node(id)).rect;
    rt.pointer_move(x + 60.0, y + 14.0);
    rt.pointer_down(x + 60.0, y + 14.0);
    rt.pointer_up(x + 60.0, y + 14.0);
    settle(rt);
}

fn draw(rt: &mut Runtime<State>, from: &str, to: &str) {
    let (from, to) = (middle(rt, from), middle(rt, to));
    pull(rt, from, to);
}

fn pull(rt: &mut Runtime<State>, (x, y): (f32, f32), to: (f32, f32)) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    for step in 1..=10 {
        let gone = step as f32 / 10.0;
        rt.pointer_move(x + (to.0 - x) * gone, y + (to.1 - y) * gone);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(to.0, to.1);
    settle(rt);
}

/// The workflow as it was sent to be made.
fn made(calls: &Calls) -> (Value, Graph) {
    let one = called(calls, "workflows.create").remove(0)["workflow"].clone();
    let graph = serde_json::from_value(one["graph"].clone()).expect("a graph");
    (one, graph)
}

fn step(g: &Graph, id: &str) -> Node {
    g.node(id).unwrap_or_else(|| panic!("no {id}")).clone()
}

fn joined(g: &Graph, from: &str, port: &str, to: &str, input: Option<&str>) -> bool {
    g.edges.iter().any(|e| e.from == from && e.port == port && e.to == to && e.input.as_deref() == input)
}

#[test]
fn a_projects_workflows_are_turned_on_and_off_and_deleted() {
    let mut rt = app("project-workflows");
    let all = rt.state.read(STUDIO, "workflows.list", json!({ "project_id": ID }), None).value().cloned().expect("the scene's");
    let calls = answering(&mut rt, move |method| Ok(if method == "workflows.list" { all.clone() } else { Value::Null }));
    click(&mut rt, "workflows/use");
    assert_eq!(called(&calls, "projects.update"), [json!({ "id": ID, "patch": { "use_workflows": true } })]);
    click(&mut rt, "workflows/w-1/on");
    assert_eq!(called(&calls, "workflows.update"), [json!({ "id": "w-1", "patch": { "enabled": false } })]);
    click(&mut rt, "workflows/w-2/delete");
    assert!(shows(&rt, "Delete the workflow \"Summarise, then a skill\"? Its runs stop, and their output goes from the tasks' tabs."));
    click(&mut rt, "confirm/go");
    assert_eq!(called(&calls, "workflows.delete"), [json!({ "id": "w-2" })]);
}

#[test]
fn a_workflow_is_saved_as_it_was_changed() {
    let mut rt = app("project-workflows");
    let calls = agreeing(&mut rt);
    // Asked for again, now that there is a board, which has nothing to say of them.
    click(&mut rt, "workflows/w-1/name");
    assert!(shows(&rt, "Edit Work, pull request and review") && shows(&rt, "The project's start prompt:") != shows(&rt, "The board's default start prompt."));
    rewrite(&mut rt, "workflow/name", "Ours");
    click(&mut rt, "workflow/on");
    save(&mut rt);
    let sent = called(&calls, "workflows.update").remove(0);
    assert_eq!((&sent["id"], &sent["patch"]["name"], &sent["patch"]["enabled"]), (&json!("w-1"), &json!("Ours"), &json!(false)));
    assert_eq!(sent["patch"]["graph"]["nodes"].as_array().map(Vec::len), Some(8));
    assert!(!settings::is_open(&rt.state, &Dialog::Workflow));
}

#[test]
fn one_that_does_what_the_board_would_takes_over_from_it() {
    let mut rt = app("project-workflows");
    let calls = agreeing(&mut rt);
    click(&mut rt, "workflows/new/0");
    click(&mut rt, "workflow/go");
    let (sent, graph) = made(&calls);
    assert_eq!((&sent["name"], &sent["project_id"], &sent["enabled"]), (&json!("The board's default"), &json!(ID), &json!(true)));
    assert_eq!(step(&graph, "fix").num("max_rounds"), 3.0, "the project's own rounds");
    assert_eq!(called(&calls, "projects.update"), [json!({ "id": ID, "patch": { "use_workflows": true } })]);
    // One that is off leaves the board to it.
    click(&mut rt, "workflows/new/0");
    click(&mut rt, "workflow/on");
    click(&mut rt, "workflow/go");
    assert_eq!((called(&calls, "workflows.create").len(), called(&calls, "projects.update").len()), (2, 1));
}

#[test]
fn one_needs_a_name_and_a_refusal_keeps_it_open() {
    let mut rt = app("project-workflows");
    answering(&mut rt, |method| if method == "workflows.create" { Err(refused("It has two starts.")) } else { Ok(Value::Null) });
    click(&mut rt, "workflows/new/6");
    save(&mut rt);
    assert!(shows(&rt, "Give it a name."));
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    assert!(shows(&rt, "It has two starts.") && !shows(&rt, "Give it a name."));
    assert!(settings::is_open(&rt.state, &Dialog::Workflow));
}

#[test]
fn all_of_a_workflow_is_in_sight_as_it_opens() {
    let mut rt = app("project-workflows");
    click(&mut rt, "workflows/new/1");
    settle(&mut rt);
    let canvas = element(&rt, CANVAS).rect;
    for id in ["work", "summary", "attention"] {
        let [x, y, w, h] = element(&rt, &node(id)).rect;
        assert!(x >= canvas[0] && x + w <= canvas[0] + canvas[2] && y >= canvas[1] && y + h <= canvas[1] + canvas[3], "{id}");
    }
}

#[test]
fn steps_are_joined_by_a_line_between_them() {
    let mut rt = app("workflow-split");
    let calls = agreeing(&mut rt);
    draw(&mut rt, &port("ab1", "way:b"), &port("writer", "in"));
    draw(&mut rt, &port("writer", "way:done"), &port("ab1", "in"));
    assert!(shows(
        &rt,
        "That would make a loop. To go round again, go through a column, or send to the task's agent: its next turn starts the workflow again."
    ));
    draw(&mut rt, &port("compose1", "value:text"), &port("compose1", "in:what"));
    draw(&mut rt, &port("notes", "value:text"), &port("writer", "in:prompt"));
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    let (_, graph) = made(&calls);
    assert!(joined(&graph, "ab1", "b", "writer", None) && !joined(&graph, "writer", "done", "ab1", None));
    assert!(
        joined(&graph, "notes", "text", "writer", Some("prompt")) && !joined(&graph, "compose1", "text", "writer", Some("prompt")),
        "one takes the other's place"
    );
    assert!(joined(&graph, "task1", "description", "compose1", Some("what")), "a value can't be its own");
}

#[test]
fn a_value_let_go_of_on_the_way_in_goes_where_it_can() {
    let mut rt = app("workflow-values");
    let calls = agreeing(&mut rt);
    click(&mut rt, "workflow/add/Open a PR");
    click(&mut rt, "workflow/add/Send to task");
    // One input is the one that is meant; of two, it is to be said which.
    draw(&mut rt, &port("notes", "value:text"), &port("send1", "in"));
    draw(&mut rt, &port("notes", "value:text"), &port("pr1", "in"));
    assert!(shows(&rt, "Drop the value on one of the step's inputs (the diamonds on its left)."));
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    let (_, graph) = made(&calls);
    assert!(joined(&graph, "notes", "text", "send1", Some("message")));
    assert!(graph.edges.iter().all(|e| e.to != "pr1"));
}

#[test]
fn what_is_picked_is_removed_by_a_key() {
    let mut rt = app("workflow");
    let calls = agreeing(&mut rt);
    go_to(&mut rt, "reviewer");
    press(&mut rt, Key::Text("x".into()), Mods::NONE);
    assert!(!is_there(&rt, &node("reviewer")) && shows(&rt, "Click a step to change it."));
    go_to(&mut rt, "attention");
    press(&mut rt, Key::Delete, Mods::NONE);
    save(&mut rt);
    let (_, graph) = made(&calls);
    assert_eq!((graph.nodes.len(), graph.edges.len()), (6, 5));
}

#[test]
fn a_start_stays_while_there_is_no_column() {
    let mut rt = app("project-workflows");
    let calls = agreeing(&mut rt);
    click(&mut rt, "workflows/new/6");
    go_to(&mut rt, "start");
    press(&mut rt, Key::Delete, Mods::NONE);
    assert!(is_there(&rt, &node("start")) && shows(&rt, "A workflow needs a start or a column."));
    click(&mut rt, "workflow/add/Column");
    go_to(&mut rt, "start");
    click(&mut rt, "workflow/remove");
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    assert_eq!(made(&calls).1.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["column1"]);
}

#[test]
fn a_step_is_moved_on_the_grid() {
    let mut rt = app("workflow-split");
    let calls = agreeing(&mut rt);
    let [x, y, ..] = element(&rt, &node("notes")).rect;
    let scale = rt.state.workflow.scale();
    pull(&mut rt, (x + 60.0, y + 14.0), (x + 60.0 + 33.0 * scale, y + 14.0 + 48.0 * scale));
    assert!(shows(&rt, "House rules"));
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    let notes = step(&made(&calls).1, "notes");
    assert_eq!((notes.x, notes.y), (50.0, 380.0));
}

#[test]
fn a_steps_id_goes_along_with_its_lines_once_it_is_written() {
    let mut rt = app("workflow");
    let calls = agreeing(&mut rt);
    rewrite(&mut rt, "workflow/id", "first look");
    assert_eq!(element(&rt, "workflow/id").text.as_deref(), Some("firstlook"));
    assert!(is_there(&rt, &node("reviewer")), "not while it is written");
    go_to(&mut rt, "summary");
    assert!(is_there(&rt, &node("firstlook")));
    assert_eq!(element(&rt, "workflow/id").text.as_deref(), Some("summary"));
    // The id of another step isn't taken.
    rewrite(&mut rt, "workflow/id", "fix");
    save(&mut rt);
    let (_, graph) = made(&calls);
    assert!(joined(&graph, "firstlook", "pass", "summary", None) && joined(&graph, "review", "done", "firstlook", None));
}

#[test]
fn an_agent_step_has_its_own_login_model_skills_and_servers() {
    let mut rt = app("workflow");
    let calls = agreeing(&mut rt);
    pick(&mut rt, "workflow/output", "text");
    rewrite(&mut rt, "workflow/tab", "");
    pick(&mut rt, "workflow/who/0/config", "c-codex");
    click(&mut rt, "workflow/skill/tldr");
    tap(&mut rt, "workflow/skill");
    typed(&mut rt, "/own-one");
    press(&mut rt, Key::Enter, Mods::NONE);
    tap(&mut rt, "workflow/server/database");
    tap(&mut rt, "workflow/input_only");
    save(&mut rt);
    let one = step(&made(&calls).1, "reviewer");
    assert_eq!((one.said("output"), one.said("claude_config_id"), one.more.get("tab")), ("text", "c-codex", None));
    assert_eq!((one.list("skills"), one.list("disabled_mcp_servers")), (vec!["tldr".to_owned(), "own-one".into()], vec!["database".to_owned()]));
    assert!(one.flag("input_only"));
}

#[test]
fn a_name_that_is_begun_is_finished_from_the_list() {
    let mut rt = app("workflow");
    let calls = agreeing(&mut rt);
    tap(&mut rt, "workflow/prompt");
    write(&mut rt, "Look at {{branch}} for {{task.d");
    assert!(shows(&rt, "The task's description"));
    press(&mut rt, Key::Enter, Mods::NONE);
    write(&mut rt, " and {{");
    press(&mut rt, Key::Escape, Mods::NONE);
    assert!(!shows(&rt, "The task's description") && settings::is_open(&rt.state, &Dialog::Workflow));
    write(&mut rt, "su");
    click(&mut rt, "value/summary.text");
    typed(&mut rt, ".");
    save(&mut rt);
    let said = step(&made(&calls).1, "reviewer").said("prompt").to_owned();
    assert_eq!(said, "Look at {{branch}} for {{task.description}} and {{summary.text}}.");
}

#[test]
fn a_number_is_kept_to_what_it_can_be() {
    let mut rt = app("workflow-split");
    let calls = agreeing(&mut rt);
    rewrite(&mut rt, "workflow/weight/0", "5000");
    rewrite(&mut rt, "workflow/weight/1", "2.5");
    assert_eq!(element(&rt, "workflow/weight/0").text.as_deref(), Some("1000"));
    click(&mut rt, "workflow/path/add");
    click(&mut rt, "workflow/path/a/remove");
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    let (_, graph) = made(&calls);
    assert_eq!(step(&graph, "ab1").more["weights"], json!([2.5, 50]));
    assert!(graph.edges.iter().all(|e| e.from != "ab1"), "the line of A went with it");
}

#[test]
fn a_value_is_taken_out_of_an_input_again() {
    let mut rt = app("workflow-values");
    let calls = agreeing(&mut rt);
    click(&mut rt, "workflow/unwire/rules");
    assert!(shows(&rt, "Nothing wired"));
    rewrite(&mut rt, "workflow/template", "{{what}}");
    rewrite(&mut rt, "workflow/name", "Mine");
    save(&mut rt);
    let (_, graph) = made(&calls);
    assert_eq!(graph.edges.iter().filter(|e| e.to == "compose1").count(), 1);
}

#[test]
fn changes_arent_lost_without_being_asked_about() {
    let mut rt = app("project-workflows");
    click(&mut rt, "workflows/new/1");
    click(&mut rt, "workflow/cancel");
    assert!(!settings::is_open(&rt.state, &Dialog::Workflow), "nothing was changed");
    click(&mut rt, "workflows/new/1");
    click(&mut rt, "workflow/add/Agent");
    click(&mut rt, "workflow/cancel");
    assert!(shows(&rt, "Close the workflow without saving your changes?"));
    click(&mut rt, "confirm/cancel");
    assert!(settings::is_open(&rt.state, &Dialog::Workflow));
    click(&mut rt, "workflow/cancel");
    click(&mut rt, "confirm/go");
    assert!(!settings::is_open(&rt.state, &Dialog::Workflow) && rt.state.top.is_empty());
}

#[test]
fn a_column_has_no_prompt_where_nobody_is_told_anything() {
    let mut rt = app("workflow-column");
    let calls = agreeing(&mut rt);
    pick(&mut rt, "workflow/done_when", "finish");
    rewrite(&mut rt, "workflow/prompt", "Do it.");
    assert!(shows(&rt, "Do it. · until the agent says so"));
    pick(&mut rt, "workflow/status", "needs_attention");
    assert!(!is_there(&rt, "workflow/prompt") && !is_there(&rt, "workflow/done_when"));
    save(&mut rt);
    let work = step(&made(&calls).1, "work");
    assert_eq!((work.said("status"), work.said("prompt"), work.more.get("done_when")), ("needs_attention", "", None));
}

#[test]
fn the_help_leads_to_the_guide() {
    let mut rt = app("project-workflows");
    click(&mut rt, "help/Workflows");
    click(&mut rt, "help/guide");
    assert_eq!(rt.state.page, crate::page::Page::Guide("workflows".into()));
    assert!(rt.state.top.is_empty());
}
