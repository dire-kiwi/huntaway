//! The macros: the cases of packages/a2ui/test/macros.test.ts. Its first two cases parse Express with `@a2ui/agent`,
//! which isn't ported: here they start from the messages the parser gives.

use std::sync::{Arc, Mutex, OnceLock};

use huntaway_a2ui::builder::basic::{button, card, column, row, text};
use huntaway_a2ui::builder::{Action, Value, flatten_component_tree, record};
use huntaway_a2ui::error::A2uiError;
use huntaway_a2ui::macros::{
    DEFAULT_COMMON_REF_PREFIX, DEFAULT_MACRO_CATALOG_ID, LogLevel, Macro, MacroExpander,
    MacroExpanderOptions, MacroSchemaOptions, OnError, Param, SurfaceCatalogs, define_macro, param,
    type_schema,
};
use huntaway_a2ui::{BASIC_CATALOG_ID, basic_catalog};
use serde_json::{Value as Json, json};

fn product_card() -> Macro {
    define_macro(
        "ProductCard",
        Some("Renders a product showcase card."),
        vec![
            (
                "title",
                param::dynamic_string().describe("Display name of the product."),
            ),
            ("price", param::string().describe("Formatted price string.")),
            (
                "on_buy",
                param::action().describe("Action triggered when the user clicks buy."),
            ),
            (
                "in_stock",
                param::boolean()
                    .describe("Whether the item is available.")
                    .with_default(true),
            ),
        ],
        |a, _| {
            let in_stock = a.get("in_stock").and_then(Value::as_bool).unwrap_or(true);
            Ok(card(record([(
                "child",
                Value::from(column(record([(
                    "children",
                    Value::Array(vec![
                        text(record([
                            ("text", a["title"].clone()),
                            ("variant", "body".into()),
                        ]))
                        .into(),
                        text(record([
                            ("text", a["price"].clone()),
                            ("variant", "caption".into()),
                        ]))
                        .into(),
                        button(record([
                            (
                                "child",
                                Value::from(text(record([(
                                    "text",
                                    if in_stock { "Buy Now" } else { "Out of Stock" },
                                )]))),
                            ),
                            ("action", a["on_buy"].clone()),
                            ("variant", "primary".into()),
                        ]))
                        .into(),
                    ]),
                )]))),
            )]))
            .into())
        },
    )
    .unwrap()
}

fn status_badge() -> Macro {
    define_macro(
        "StatusBadge",
        None,
        vec![("status", param::string()), ("title", param::string())],
        |a, _| {
            let status = a["status"].as_str().unwrap_or_default().to_uppercase();
            Ok(card(record([(
                "child",
                Value::from(row(record([(
                    "children",
                    Value::Array(vec![
                        text(record([
                            ("text", Value::from(status)),
                            ("variant", "caption".into()),
                        ]))
                        .into(),
                        text(record([("text", a["title"].clone())])).into(),
                    ]),
                )]))),
            )]))
            .into())
        },
    )
    .unwrap()
}

fn update(components: Json, surface: &str) -> Json {
    json!({ "version": "1.0", "updateComponents": { "surfaceId": surface, "components": components } })
}

fn components_of(messages: &[Json]) -> Vec<Json> {
    messages
        .iter()
        .flat_map(|m| {
            m.get("updateComponents")
                .or_else(|| m.get("createSurface"))
                .and_then(|b| b.get("components"))
                .and_then(Json::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

fn bare() -> MacroExpanderOptions {
    MacroExpanderOptions {
        envelope_keys: huntaway_a2ui::macros::EnvelopeKeys::Bare,
        ..Default::default()
    }
}

#[test]
fn lists_the_macros_in_the_catalogs_and_lowers_a_call_to_basic_components() {
    let mut expander = MacroExpander::new(vec![product_card()], bare()).unwrap();
    let catalogs = expander.transform_catalogs(&[basic_catalog()]).unwrap();
    assert_eq!(
        catalogs.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec![BASIC_CATALOG_ID, DEFAULT_MACRO_CATALOG_ID]
    );
    let schema = catalogs[1].component("ProductCard").unwrap().to_string();
    assert!(schema.contains("Renders a product showcase card."));
    assert!(schema.contains("Display name of the product."));

    // What the parser gives for `root = ProductCard("Shoes", "$5", Event("buy"))` on the surface "main" (a surface
    // with no default catalog, the macro naming the macros' catalog).
    let parsed = [
        json!({ "version": "1.0", "createSurface": { "surfaceId": "main", "components": [
        { "id": "root", "component": "ProductCard", "catalogId": DEFAULT_MACRO_CATALOG_ID, "title": "Shoes", "price": "$5", "on_buy": { "event": { "name": "buy" } } }
    ] } }),
    ];
    let transport = expander.transform_to_transport(&parsed, None).unwrap();
    assert_eq!(
        components_of(&transport),
        json!([
            { "component": "Text", "id": "root__text_1", "catalogId": BASIC_CATALOG_ID, "text": "Shoes", "variant": "body" },
            { "component": "Text", "id": "root__text_2", "catalogId": BASIC_CATALOG_ID, "text": "$5", "variant": "caption" },
            { "component": "Text", "id": "root__text_3", "catalogId": BASIC_CATALOG_ID, "text": "Buy Now", "variant": "body" },
            { "component": "Button", "id": "root__button_1", "catalogId": BASIC_CATALOG_ID, "child": "root__text_3", "variant": "primary", "action": { "event": { "name": "buy" } } },
            { "component": "Column", "id": "root__column_1", "catalogId": BASIC_CATALOG_ID, "children": ["root__text_1", "root__text_2", "root__button_1"], "justify": "start", "align": "stretch" },
            { "component": "Card", "id": "root", "catalogId": BASIC_CATALOG_ID, "child": "root__column_1" },
        ])
        .as_array()
        .unwrap()
        .clone()
    );
}

#[test]
fn passes_a_binding_through_to_the_lowered_components() {
    let mut expander = MacroExpander::new(vec![product_card()], bare()).unwrap();
    expander.transform_catalogs(&[basic_catalog()]).unwrap();
    // What the parser gives for `root = ProductCard($/item/name, "$5", Event("buy"), false)`.
    let parsed = [
        json!({ "version": "1.0", "createSurface": { "surfaceId": "main", "components": [
        { "id": "root", "component": "ProductCard", "catalogId": DEFAULT_MACRO_CATALOG_ID, "title": { "@path": "/item/name" }, "price": "$5", "on_buy": { "event": { "name": "buy" } }, "in_stock": false }
    ] } }),
    ];
    let components = components_of(&expander.transform_to_transport(&parsed, None).unwrap());
    assert_eq!(components[0]["text"], json!({ "@path": "/item/name" }));
    assert_eq!(components[2]["text"], "Out of Stock");
}

#[test]
fn expands_a_macro_in_place_and_keeps_the_other_components() {
    let mut expander = MacroExpander::new(vec![status_badge()], Default::default()).unwrap();
    let out = expander
        .transform_to_transport(&[update(json!([{ "id": "t", "component": "Text", "text": "Hi" }, { "id": "b", "component": "StatusBadge", "status": "ok", "title": "API" }]), "main")], None)
        .unwrap();
    let ids: Vec<Json> = components_of(&out)
        .iter()
        .map(|c| c["id"].clone())
        .collect();
    assert_eq!(
        ids,
        vec![
            json!("t"),
            json!("b__text_1"),
            json!("b__text_2"),
            json!("b__row_1"),
            json!("b")
        ]
    );
}

#[test]
fn returns_a_message_without_macros_as_it_is() {
    let mut expander = MacroExpander::new(vec![status_badge()], Default::default()).unwrap();
    let message = update(
        json!([{ "id": "t", "component": "Text", "text": "Hi" }]),
        "main",
    );
    assert_eq!(
        expander
            .transform_to_transport(std::slice::from_ref(&message), None)
            .unwrap(),
        vec![message]
    );
}

/// What an expander logged.
type Logged = Arc<Mutex<Vec<(LogLevel, String)>>>;

fn logged() -> (Logged, MacroExpanderOptions) {
    let logged = Arc::new(Mutex::new(Vec::new()));
    let sink = logged.clone();
    let options = MacroExpanderOptions {
        log: Some(Arc::new(move |level, message: &str| {
            sink.lock().unwrap().push((level, message.to_string()))
        })),
        ..Default::default()
    };
    (logged, options)
}

#[test]
fn keeps_a_macro_that_fails_and_logs_it_when_on_error_is_passthrough() {
    let (logged, options) = logged();
    let mut expander = MacroExpander::new(vec![status_badge()], options).unwrap();
    let bad = json!({ "id": "b", "component": "StatusBadge", "status": "ok" });
    assert_eq!(
        components_of(
            &expander
                .transform_to_transport(&[update(json!([bad.clone()]), "main")], None)
                .unwrap()
        ),
        vec![bad]
    );
    assert_eq!(*logged.lock().unwrap(), vec![(LogLevel::Error, "Failed to expand macro 'StatusBadge': Macro 'StatusBadge' is missing the required argument 'title'.".to_string())]);
}

#[test]
fn fails_with_a_validation_error_for_a_failing_macro_when_on_error_is_raise() {
    let mut expander = MacroExpander::new(
        vec![status_badge()],
        MacroExpanderOptions {
            on_error: OnError::Raise,
            ..Default::default()
        },
    )
    .unwrap();
    let err = expander
        .transform_to_transport(
            &[update(
                json!([{ "id": "b", "component": "StatusBadge", "status": 3, "title": "x" }]),
                "main",
            )],
            None,
        )
        .unwrap_err();
    assert!(matches!(err, A2uiError::Validation(_)), "{err:?}");
    assert_eq!(
        err.message(),
        "Failed to expand macro 'StatusBadge' (id='b'): Parameter 'status' of macro 'StatusBadge' expects a string, got number."
    );
}

#[test]
fn refuses_a_v0_8_envelope() {
    let mut expander = MacroExpander::new(vec![status_badge()], Default::default()).unwrap();
    let err = expander.transform_to_transport(&[json!({ "version": "v0.8", "surfaceUpdate": { "surfaceId": "s", "components": [] } })], None).unwrap_err();
    assert!(err.is_validation(), "{err:?}");
}

static RECURSIVE: OnceLock<Macro> = OnceLock::new();

#[test]
fn fails_with_a_recursion_error_for_a_macro_that_renders_itself() {
    let recursive = RECURSIVE
        .get_or_init(|| {
            define_macro(
                "RecursiveCard",
                None,
                vec![("title", param::string())],
                |a, _| {
                    let inner = RECURSIVE
                        .get()
                        .unwrap()
                        .call(record([("title", a["title"].clone())]))?;
                    Ok(card(record([("child", inner)])).into())
                },
            )
            .unwrap()
        })
        .clone();
    let mut expander = MacroExpander::new(vec![recursive], Default::default()).unwrap();
    let err = expander
        .transform_to_transport(
            &[update(
                json!([{ "id": "r", "component": "RecursiveCard", "title": "x" }]),
                "main",
            )],
            None,
        )
        .unwrap_err();
    assert_eq!(
        err,
        A2uiError::Recursion("Macro expansion exceeded maximum recursion depth of 16.".into())
    );
}

#[test]
fn stops_recording_surfaces_at_256_evicting_the_oldest_with_a_warning() {
    let (logged, options) = logged();
    let mut expander = MacroExpander::new(vec![status_badge()], options).unwrap();
    let creates: Vec<Json> = (0..257).map(|i| json!({ "version": "1.0", "createSurface": { "surfaceId": format!("s{i}"), "catalogId": BASIC_CATALOG_ID } })).collect();
    expander.transform_to_transport(&creates, None).unwrap();
    assert_eq!(
        *logged.lock().unwrap(),
        vec![(
            LogLevel::Warn,
            "Evicted oldest tracked surface 's0' from MacroExpander (limit=256)".to_string()
        )]
    );
}

#[test]
fn reads_per_call_surface_catalogs_without_recording_them() {
    let mut expander = MacroExpander::new(
        vec![status_badge()],
        MacroExpanderOptions {
            catalog_id: Some("https://example.com/m.json".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let message = [update(
        json!([{ "id": "b", "component": "StatusBadge", "status": "ok", "title": "x" }]),
        "s",
    )];
    assert_eq!(
        components_of(&expander.transform_to_transport(&message, None).unwrap()).len(),
        1
    );
    let surfaces: SurfaceCatalogs = [(
        "s".to_string(),
        Some("https://example.com/m.json".to_string()),
    )]
    .into_iter()
    .collect();
    assert_eq!(
        components_of(
            &expander
                .transform_to_transport(&message, Some(&surfaces))
                .unwrap()
        )
        .len(),
        4
    );
    assert_eq!(
        components_of(&expander.transform_to_transport(&message, None).unwrap()).len(),
        1
    );
}

#[test]
fn adds_the_macros_to_a_v1_catalog_cut_to_passthrough_components() {
    let keep = MacroExpander::new(
        vec![status_badge()],
        MacroExpanderOptions {
            passthrough_components: Some(vec!["Text".into()]),
            ..Default::default()
        },
    )
    .unwrap()
    .transform_to_inference_catalog(&basic_catalog())
    .unwrap();
    let mut names = keep.component_names();
    names.sort();
    assert_eq!(names, vec!["StatusBadge", "Text"]);
    let refs = keep.to_json()["$defs"].to_string();
    assert!(refs.contains("#/components/StatusBadge"));
    assert!(!refs.contains("#/components/Card"));
    let none = MacroExpander::new(
        vec![status_badge()],
        MacroExpanderOptions {
            passthrough_components: Some(vec![]),
            ..Default::default()
        },
    )
    .unwrap()
    .transform_to_inference_catalog(&basic_catalog())
    .unwrap();
    assert_eq!(none.component_names(), vec!["StatusBadge"]);
}

#[test]
fn prunes_the_base_catalogs_and_adds_the_macro_catalog_beside_them() {
    let catalogs = MacroExpander::new(
        vec![status_badge()],
        MacroExpanderOptions {
            passthrough_components: Some(vec!["Text".into(), "Row".into()]),
            ..Default::default()
        },
    )
    .unwrap()
    .transform_catalogs(&[basic_catalog()])
    .unwrap();
    let names: Vec<Vec<String>> = catalogs
        .iter()
        .map(|c| {
            let mut n = c.component_names();
            n.sort();
            n
        })
        .collect();
    assert_eq!(
        names,
        vec![
            vec!["Row".to_string(), "Text".to_string()],
            vec!["StatusBadge".to_string()]
        ]
    );
}

#[test]
fn refuses_a_macro_named_as_a_basic_component() {
    let collides = define_macro("Text", None, vec![], |_, _| {
        Ok(card(record([(
            "child",
            Value::from(text(record([("text", "x")]))),
        )]))
        .into())
    })
    .unwrap();
    let err = MacroExpander::new(vec![collides], Default::default())
        .unwrap()
        .transform_to_inference_catalog(&basic_catalog())
        .unwrap_err();
    assert!(matches!(err, A2uiError::Catalog(_)), "{err:?}");
}

#[test]
fn refuses_a_reserved_or_invalid_macro_name_when_it_is_declared() {
    let make = |name: &str| {
        define_macro(name, None, vec![], |_, _| {
            Ok(text(record([("text", "x")])).into())
        })
    };
    assert!(make("Surface").unwrap_err().is_validation());
    assert!(make("no-dash").unwrap_err().is_validation());
    assert!(make("Ｓｕｒｆａｃｅ").unwrap_err().is_validation());
    assert!(make("Größe").is_ok());
}

fn schema(p: Param) -> Json {
    Json::Object(type_schema(
        &p.ty,
        p.description.as_deref(),
        DEFAULT_COMMON_REF_PREFIX,
    ))
}

#[test]
fn maps_the_readmes_types_as_python_does() {
    assert_eq!(
        schema(param::string().describe("A name.")),
        json!({ "type": "string", "description": "A name." })
    );
    assert_eq!(schema(param::integer()), json!({ "type": "integer" }));
    assert_eq!(
        schema(param::literal(["a", "b"])),
        json!({ "type": "string", "enum": ["a", "b"] })
    );
    assert_eq!(
        schema(param::literal([1, 2])),
        json!({ "type": "number", "enum": [1, 2] })
    );
    assert_eq!(
        schema(param::child()),
        json!({ "$ref": "common_types.json#/$defs/Child" })
    );
    assert_eq!(
        schema(param::child_list()),
        json!({ "$ref": "common_types.json#/$defs/ChildList" })
    );
    assert_eq!(
        schema(param::component_list()),
        json!({ "$ref": "common_types.json#/$defs/ChildList" })
    );
    assert_eq!(
        schema(param::dynamic_child_list()),
        json!({ "$ref": "common_types.json#/$defs/ChildList" })
    );
    assert_eq!(
        schema(param::action()),
        json!({ "$ref": "common_types.json#/$defs/Action" })
    );
    assert_eq!(
        schema(param::dynamic_value()),
        json!({ "$ref": "common_types.json#/$defs/DynamicValue" })
    );
    assert_eq!(
        schema(param::check_rules()),
        json!({ "type": "array", "items": { "$ref": "common_types.json#/$defs/CheckRule" } })
    );
    assert_eq!(
        schema(param::extensions()),
        json!({ "$ref": "common_types.json#/$defs/Extensions" })
    );
    assert_eq!(schema(param::record(None)), json!({ "type": "object" }));
    assert_eq!(
        schema(param::record(Some(param::dynamic_string()))),
        json!({ "type": "object", "additionalProperties": { "$ref": "common_types.json#/$defs/DynamicString" } })
    );
    assert_eq!(
        schema(param::any().describe("Anything.")),
        json!({ "description": "Anything." })
    );
}

#[test]
fn maps_unions_dynamic_ones_to_the_common_types_others_to_one_of() {
    assert_eq!(
        schema(param::union(vec![
            param::string(),
            param::data_binding(),
            param::function_call()
        ])),
        json!({ "$ref": "common_types.json#/$defs/DynamicString" })
    );
    assert_eq!(
        schema(param::union(vec![
            param::number(),
            param::integer(),
            param::data_binding()
        ])),
        json!({ "$ref": "common_types.json#/$defs/DynamicNumber" })
    );
    assert_eq!(
        schema(param::union(vec![
            param::component_list(),
            param::dynamic_child_list()
        ])),
        json!({ "$ref": "common_types.json#/$defs/ChildList" })
    );
    assert_eq!(
        schema(param::union(vec![
            param::literal(["x"]),
            param::data_binding()
        ])),
        json!({ "oneOf": [{ "type": "string", "enum": ["x"] }, { "$ref": "common_types.json#/$defs/DataBinding" }] })
    );
}

#[test]
fn maps_sub_models_to_object_schemas() {
    assert_eq!(
        schema(param::tab_item()),
        json!({
            "type": "object",
            "properties": { "title": { "$ref": "common_types.json#/$defs/DynamicString" }, "child": { "$ref": "common_types.json#/$defs/Child" } },
            "required": ["title", "child"],
            "additionalProperties": false,
        })
    );
    assert_eq!(
        schema(
            param::object(
                vec![
                    ("a", param::string().describe("A.")),
                    ("b", param::number().optional())
                ],
                false
            )
            .describe("Pair.")
        ),
        json!({ "type": "object", "properties": { "a": { "type": "string", "description": "A." }, "b": { "type": "number" } }, "required": ["a"], "description": "Pair." })
    );
}

#[test]
fn a_direct_call_fills_in_the_defaults() {
    let tree = product_card()
        .call(record([
            ("title", Value::from("Shoes")),
            ("price", "$5".into()),
            ("on_buy", Action::event("buy").into()),
        ]))
        .unwrap();
    let flat = flatten_component_tree(&tree, Some("p"));
    assert_eq!(flat[flat.len() - 2]["component"], "Column");
    assert_eq!(flat[2]["text"], "Buy Now");
}

#[test]
fn leaves_parameters_with_a_default_or_optional_out_of_required() {
    let schema = product_card().to_json_schema(&MacroSchemaOptions {
        include_component_const: true,
        ..Default::default()
    });
    assert_eq!(
        schema["required"],
        json!(["component", "title", "price", "on_buy"])
    );
}

fn probe() -> Macro {
    define_macro(
        "Probe",
        None,
        vec![
            ("tabs", param::array(param::tab_item())),
            ("byName", param::record(Some(param::child()))),
            ("event", param::action_event()),
            (
                "pick",
                param::union(vec![param::literal(["a"]), param::data_binding()]),
            ),
        ],
        |a, _| {
            let tab = a["tabs"].as_array().unwrap()[0].as_object().unwrap();
            assert!(matches!(tab["child"], Value::Ref(_)));
            assert_eq!(
                a["byName"].as_object().unwrap()["x"],
                Value::Ref("x-id".into())
            );
            assert!(matches!(&a["event"], Value::ActionEvent(e) if e.name == "go"));
            assert!(matches!(a["pick"], Value::Binding(_)));
            Ok(text(record([("text", "ok")])).into())
        },
    )
    .unwrap()
}

#[test]
fn coerces_nested_ids_sub_models_and_union_branches() {
    let mut expander = MacroExpander::new(
        vec![probe()],
        MacroExpanderOptions {
            on_error: OnError::Raise,
            ..Default::default()
        },
    )
    .unwrap();
    let out = expander
        .transform_to_transport(
            &[update(json!([{ "id": "p", "component": "Probe", "tabs": [{ "title": "T", "child": "c1" }], "byName": { "x": "x-id" }, "event": { "name": "go" }, "pick": { "@path": "/p" } }]), "main")],
            None,
        )
        .unwrap();
    assert_eq!(
        components_of(&out),
        vec![json!({ "component": "Text", "id": "p", "text": "ok", "variant": "body" })]
    );
}

#[test]
fn refuses_a_sub_model_with_an_unknown_key() {
    let mut expander = MacroExpander::new(
        vec![probe()],
        MacroExpanderOptions {
            on_error: OnError::Raise,
            ..Default::default()
        },
    )
    .unwrap();
    let err = expander
        .transform_to_transport(&[update(json!([{ "id": "p", "component": "Probe", "tabs": [{ "title": "T", "child": "c1", "extra": 1 }], "byName": {}, "event": { "name": "go" }, "pick": "a" }]), "main")], None)
        .unwrap_err();
    assert!(matches!(err, A2uiError::Validation(_)), "{err:?}");
    assert_eq!(
        err.message(),
        "Failed to expand macro 'Probe' (id='p'): tabs[0] does not accept 'extra'."
    );
}
