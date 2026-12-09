//! The tools' catalog (`src/fixtures/tools.json`, recorded from the TypeScript server) reads, in each server's order, and
//! writes back as `tools/list` showed it.

use huntaway_prompts::tools::{TOOLS_JSON, server_tools, servers, tool};
use serde_json::Value;

#[test]
fn every_server_lists_its_tools_in_order() {
    let names: Vec<&str> = servers().iter().map(|s| s.server.as_str()).collect();
    assert_eq!(
        names,
        ["huntaway", "gh", "desktop", "spaces", "browser", "images"]
    );
    let board: Vec<&str> = server_tools("huntaway")
        .expect("the board's")
        .iter()
        .map(|t| t.name())
        .collect();
    // packages/shared's BOARD_TOOLS order: the questions first, the workflows last.
    assert_eq!(board.first(), Some(&"request_user_input"));
    assert!(
        board.contains(&"a2ui_check")
            && board.contains(&"quiz_prepare")
            && board.contains(&"html_render")
    );
    for s in servers() {
        let mut seen: Vec<&str> = s.tools.iter().map(|t| t.name()).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(
            seen.len(),
            s.tools.len(),
            "{}'s tools are named once each",
            s.server
        );
        for t in &s.tools {
            assert_eq!(t.input_schema()["type"], "object", "{}", t.name());
            assert!(
                t.description().is_some_and(|d| !d.is_empty()),
                "{}",
                t.name()
            );
            // The board's own server gives no hints; the others say whether each only reads.
            assert_eq!(
                t.listed.contains_key("annotations"),
                s.server != "huntaway",
                "{}",
                t.name()
            );
        }
    }
}

/// HE-156: Gemini refuses every request with a tool that has an empty string among an enum's values.
#[test]
fn no_tools_enum_has_an_empty_string() {
    fn check(v: &Value, tool: &str) {
        if let Some(values) = v.get("enum").and_then(Value::as_array) {
            assert!(!values.iter().any(|x| x == ""), "{tool}: {values:?}");
        }
        match v {
            Value::Object(o) => o.values().for_each(|x| check(x, tool)),
            Value::Array(a) => a.iter().for_each(|x| check(x, tool)),
            _ => {}
        }
    }
    for t in servers().iter().flat_map(|s| &s.tools) {
        check(
            &serde_json::to_value(t.input_schema()).expect("JSON"),
            t.name(),
        );
    }
}

#[test]
fn a_tool_is_listed_as_the_typescript_listed_it() {
    let recorded: Value = serde_json::from_str(TOOLS_JSON).expect("the catalog");
    for (i, s) in servers().iter().enumerate() {
        for (j, t) in s.tools.iter().enumerate() {
            let listed = serde_json::to_string(&t.listed).expect("JSON");
            assert_eq!(
                listed,
                recorded[i]["tools"][j]["listed"].to_string(),
                "{}",
                t.name()
            );
        }
    }
    let wait = tool("huntaway", "wait").expect("wait");
    assert!(wait.meta.rerunnable && wait.meta.for_reviewers);
    assert!(
        tool("huntaway", "submit_review")
            .expect("submit_review")
            .meta
            .reviewers_only
    );
    assert!(tool("gh", "pr_view").expect("pr_view").meta.read_only);
    assert_eq!(
        tool("huntaway", "delete_task")
            .expect("delete_task")
            .meta
            .approval_kind
            .as_deref(),
        Some("delete_task")
    );
    assert!(tool("huntaway", "nothing").is_none());
}
