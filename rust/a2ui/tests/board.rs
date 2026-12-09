//! The board's catalogs, rules and macros: the TypeScript's answers (`tests/fixtures/{catalogs,board,rules}.json`,
//! from `scripts/fixtures.mjs`), and the cases of packages/a2ui/test/board.test.ts and rules.test.ts that don't need
//! the Express parser.

use std::collections::HashSet;

use huntaway_a2ui::macros::{MacroExpander, MacroExpanderOptions};
use huntaway_a2ui::{
    BASIC_CATALOG_ID, BOARD_RULES, Catalog, FALLBACK_SURFACE, basic_catalog, board_catalogs,
    board_macros, board_rules, board_transform, error_text, surface_ids_of,
};
use serde_json::{Value, json};

fn doc_of(c: &Catalog) -> Value {
    json!({ "id": c.id, "protocolVersion": c.protocol_version, "doc": c.to_json() })
}

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_rules_are_the_typescripts() {
    let f = fixture(include_str!("fixtures/rules.json"));
    assert_eq!(BOARD_RULES, f["boardRules"].as_str().unwrap());
    assert_eq!(board_rules(), f["rules"].as_str().unwrap());
    assert_eq!(FALLBACK_SURFACE, f["fallbackSurface"].as_str().unwrap());
    // rules.test.ts and board.test.ts
    let text = board_rules();
    assert!(text.starts_with("# Interactive replies on the Huntaway board"));
    assert!(text.contains("a2ui-action"));
    assert!(text.contains("A2UI Express"));
    assert!(text.contains("• Button("));
    assert!(text.contains("Choice("));
    assert!(text.contains("Confirm("));
}

#[test]
fn the_catalogs_are_the_typescripts() {
    let f = fixture(include_str!("fixtures/catalogs.json"));
    assert_eq!(
        Value::Array(board_catalogs().iter().map(doc_of).collect()),
        f["board"]
    );
    for case in f["transformCatalogs"].as_array().unwrap() {
        let keep: Vec<String> = serde_json::from_value(case["keep"].clone()).unwrap();
        let mut expander = MacroExpander::new(
            board_macros(),
            MacroExpanderOptions {
                passthrough_components: Some(keep.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let got: Vec<Value> = expander
            .transform_catalogs(&[basic_catalog()])
            .unwrap()
            .iter()
            .map(doc_of)
            .collect();
        assert_eq!(
            Value::Array(got),
            case["catalogs"],
            "transform_catalogs keeping {keep:?}"
        );
    }
    for case in f["transformToInferenceCatalog"].as_array().unwrap() {
        let keep: Option<Vec<String>> = serde_json::from_value(case["keep"].clone()).unwrap();
        let mut expander = MacroExpander::new(
            board_macros(),
            MacroExpanderOptions {
                passthrough_components: keep.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        let got = doc_of(
            &expander
                .transform_to_inference_catalog(&basic_catalog())
                .unwrap(),
        );
        assert_eq!(
            got, case["catalog"],
            "transform_to_inference_catalog keeping {keep:?}"
        );
    }
}

/// Each thread's blocks, parsed by the TypeScript's Express parser, lowered by one transform as the TypeScript's did.
#[test]
fn the_board_transform_is_the_typescripts() {
    let threads = fixture(include_str!("fixtures/board.json"));
    let mut checked = 0;
    for blocks in threads.as_array().unwrap() {
        let mut transform = board_transform();
        for block in blocks.as_array().unwrap() {
            // A block the parser refused never reaches the transform.
            let Some(messages) = block.as_array() else {
                continue;
            };
            for m in messages {
                let got = match transform.apply(m["messages"].as_array().unwrap()) {
                    Ok(out) => json!({ "out": out }),
                    Err(e) => json!({ "error": { "class": e.class(), "message": e.message() } }),
                };
                let want = if m.get("out").is_some() {
                    json!({ "out": m["out"] })
                } else {
                    json!({ "error": m["error"] })
                };
                assert_eq!(got, want, "lowering {}", m["source"]);
                checked += 1;
            }
        }
    }
    assert!(checked >= 15, "only {checked} blocks checked");
}

/// What a block lowers to (its `createSurface` and `updateComponents` components), in a thread of its own.
fn lowered(messages: Value) -> Vec<Value> {
    let out = board_transform()
        .apply(messages.as_array().unwrap())
        .unwrap();
    out.iter()
        .flat_map(|m| {
            m.get("updateComponents")
                .or_else(|| m.get("createSurface"))
                .and_then(|b| b.get("components"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

fn update(components: Value) -> Value {
    json!([{ "version": "1.0", "createSurface": { "surfaceId": "s", "catalogId": BASIC_CATALOG_ID } }, { "version": "1.0", "updateComponents": { "surfaceId": "s", "components": components } }])
}

fn of<'a>(components: &'a [Value], name: &str) -> Vec<&'a Value> {
    components
        .iter()
        .filter(|c| c["component"] == name)
        .collect()
}

#[test]
fn choice_keeps_the_button_disabled_until_theres_a_pick() {
    let components = lowered(update(
        json!([{ "id": "root", "component": "Choice", "question": "Q?", "options": [{ "label": "A", "value": "a" }] }]),
    ));
    let buttons = of(&components, "Button");
    assert_eq!(
        buttons[0]["checks"],
        json!([{ "condition": { "@call": "required", "args": { "value": { "@path": "/choice/root" } }, "catalogId": BASIC_CATALOG_ID }, "message": "Pick an option first." }])
    );
}

#[test]
fn choice_keeps_two_choices_picks_on_one_surface_apart() {
    let components = lowered(update(json!([
        { "id": "root", "component": "Column", "children": ["c1", "c2"] },
        { "id": "c1", "component": "Choice", "question": "Q1?", "options": [{ "label": "A", "value": "a" }] },
        { "id": "c2", "component": "Choice", "question": "Q2?", "options": [{ "label": "B", "value": "b" }] },
    ])));
    let paths: HashSet<String> = of(&components, "ChoicePicker")
        .iter()
        .map(|p| p["value"].to_string())
        .collect();
    assert_eq!(paths.len(), 2);
    let sent: HashSet<String> = of(&components, "Button")
        .iter()
        .map(|b| b["action"].to_string())
        .collect();
    assert_eq!(sent.len(), 2);
}

#[test]
fn a_choice_drawn_again_clears_the_surfaces_picks_first() {
    let mut transform = board_transform();
    transform.apply(update(json!([{ "id": "root", "component": "Choice", "question": "First?", "options": [{ "label": "Small", "value": "small" }] }])).as_array().unwrap()).unwrap();
    let again = json!([{ "version": "1.0", "updateComponents": { "surfaceId": "s", "components": [{ "id": "root", "component": "Choice", "question": "Second?", "options": [{ "label": "Yes", "value": "yes" }] }] } }]);
    let out = transform.apply(again.as_array().unwrap()).unwrap();
    assert_eq!(
        out[0],
        json!({ "version": "1.0", "updateDataModel": { "surfaceId": "s", "path": "/choice" } })
    );
}

#[test]
fn a_wrong_call_is_an_error_not_a_component() {
    let err = board_transform().apply(update(json!([{ "id": "root", "component": "Choice", "question": "Q?", "options": [{ "label": "A" }] }])).as_array().unwrap()).unwrap_err();
    assert_eq!(
        err.message(),
        "Failed to expand macro 'Choice' (id='root'): options[0] requires 'value'."
    );
}

#[test]
fn surface_ids_and_error_text() {
    let messages = json!([
        { "version": "1.0", "createSurface": { "surfaceId": "a", "catalogId": BASIC_CATALOG_ID } },
        { "version": "1.0", "updateComponents": { "surfaceId": "a", "components": [] } },
        { "version": "1.0", "deleteSurface": { "surfaceId": "b" } },
        "not a message",
    ]);
    assert_eq!(surface_ids_of(messages.as_array().unwrap()), vec!["a", "b"]);
    assert_eq!(
        error_text(
            "Unknown component 'Nope'. - Help: Please correct the syntax error in your Express DSL."
        ),
        "Unknown component 'Nope'."
    );
    assert_eq!(error_text("plain"), "plain");
}
