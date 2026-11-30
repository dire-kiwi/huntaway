//! The builder: the cases of packages/a2ui/test/builder.test.ts.

use huntaway_a2ui::builder::basic::{button, card, column, list, required, text, text_field};
use huntaway_a2ui::builder::{
    AccessibilityAttributes, Action, CheckRule, ComponentTree, DataBinding, DynamicChildList,
    IdAllocator, Value, catalog_nodes, flatten_component_tree, record,
};
use serde_json::{Value as Json, json};

fn flat(root: impl Into<Value>, id: Option<&str>) -> Json {
    Json::Array(
        flatten_component_tree(&root.into(), id)
            .into_iter()
            .map(Json::Object)
            .collect(),
    )
}

#[test]
fn emits_children_before_their_parent_ids_allocated_in_pre_order_under_the_roots_id() {
    let tree = card(record([(
        "child",
        Value::from(column(record([(
            "children",
            Value::Array(vec![
                text(record([("text", "a")])).into(),
                button(record([
                    ("child", Value::from(text(record([("text", "b")])))),
                    ("action", Action::event("go").into()),
                ]))
                .into(),
            ]),
        )]))),
    )]));
    assert_eq!(
        flat(tree, Some("r")),
        json!([
            { "component": "Text", "id": "r__text_1", "text": "a", "variant": "body" },
            { "component": "Text", "id": "r__text_2", "text": "b", "variant": "body" },
            { "component": "Button", "id": "r__button_1", "child": "r__text_2", "variant": "default", "action": { "event": { "name": "go" } } },
            { "component": "Column", "id": "r__column_1", "children": ["r__text_1", "r__button_1"], "justify": "start", "align": "stretch" },
            { "component": "Card", "id": "r", "child": "r__column_1" },
        ])
    );
}

#[test]
fn keeps_a_references_id_namespaces_an_authors_id_and_emits_a_node_in_two_slots_once() {
    let shared = Value::from(text(record([
        ("text", Value::from("shared")),
        ("id", "label".into()),
    ])));
    let tree = column(record([(
        "children",
        Value::Array(vec![shared.clone(), Value::Ref("outside".into()), shared]),
    )]));
    assert_eq!(
        flat(tree, Some("r")),
        json!([
            { "component": "Text", "id": "r__label", "text": "shared", "variant": "body" },
            { "component": "Column", "id": "r", "children": ["r__label", "outside", "r__label"], "justify": "start", "align": "stretch" },
        ])
    );
}

#[test]
fn does_not_hand_out_an_id_an_author_took() {
    let mut allocator = IdAllocator::new("p", ["p__text_1".to_string()]);
    assert_eq!(allocator.allocate("Text", None), "p__text_2");
    assert_eq!(allocator.allocate("Text", Some("mine")), "p__mine");
}

#[test]
fn writes_the_v1_envelope_fields_and_checks_with_their_at_keys_and_templates_as_path_and_component_id()
 {
    let field = text_field(record([
        ("label", Value::from("Email")),
        ("value", DataBinding::new("/email").into()),
        (
            "checks",
            Value::Array(vec![
                CheckRule::new(required(DataBinding::new("/email"), None), Some("Required")).into(),
            ]),
        ),
        (
            "accessibility",
            AccessibilityAttributes {
                label: Some(Box::new("Email field".into())),
                ..Default::default()
            }
            .into(),
        ),
        ("extensions", Value::Object(record([("trace", 1i64)]))),
        ("catalogId", "https://example.com/c.json".into()),
    ]));
    let l = list(record([(
        "children",
        DynamicChildList::new("/items", Value::Ref("row".into())),
    )]));
    assert_eq!(
        flat(
            column(record([(
                "children",
                Value::Array(vec![field.into(), l.into()])
            )])),
            Some("f")
        ),
        json!([
            {
                "component": "TextField",
                "id": "f__textfield_1",
                "@catalogId": "https://example.com/c.json",
                "@accessibility": { "label": "Email field" },
                "@metadata": { "extensions": { "trace": 1 } },
                "label": "Email",
                "value": { "@path": "/email" },
                "variant": "shortText",
                "@checks": [{ "condition": { "@call": "required", "args": { "value": { "@path": "/email" } } }, "message": "Required" }],
            },
            { "component": "List", "id": "f__list_1", "children": { "path": "/items", "componentId": "row" }, "direction": "vertical", "align": "stretch" },
            { "component": "Column", "id": "f", "children": ["f__textfield_1", "f__list_1"], "justify": "start", "align": "stretch" },
        ])
    );
}

#[test]
fn flattens_a_list_of_roots_each_in_its_own_scope_and_a_tree_under_root() {
    let roots = Value::Array(vec![
        text(record([("text", "a")])).into(),
        text(record([("text", "b")])).into(),
    ]);
    let ids: Vec<Json> = flatten_component_tree(&roots, Some("row"))
        .into_iter()
        .map(|c| c["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!("row_0"), json!("row_1")]);
    let tree = ComponentTree {
        root: card(record([(
            "child",
            Value::from(text(record([("text", "x")]))),
        )])),
        surface_id: None,
    };
    let ids: Vec<Json> = tree
        .flatten()
        .into_iter()
        .map(|c| c["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!("root__text_1"), json!("root")]);
}

#[test]
fn stamps_the_catalogs_id_on_its_nodes_unless_a_node_names_another() {
    let foo = catalog_nodes("https://example.com/foo.json");
    let header = foo.define("FooHeader", &["title"]);
    assert_eq!(
        flat(header.make(record([("title", "Hi")])), Some("h")),
        json!([{ "component": "FooHeader", "id": "h", "@catalogId": "https://example.com/foo.json", "title": "Hi" }])
    );
    assert_eq!(
        header
            .make(record([
                ("title", "x"),
                ("catalogId", "https://example.com/other.json")
            ]))
            .catalog_id
            .as_deref(),
        Some("https://example.com/other.json")
    );
    assert_eq!(header.component, "FooHeader");
}
