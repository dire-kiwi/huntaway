//! A2UI's macros conformance suite (conformance/agent/macros/macros.yaml, as packages/a2ui/test/conformance runs it):
//! every case, run with the suite's reference macros (ported from suite-macros.ts below), gives what the TypeScript
//! gave (`tests/fixtures/conformance.json`, from `scripts/fixtures.mjs`): the same messages, the same catalog
//! document, or the same error class and message. Cases that name a golden also match it, as the TypeScript test
//! checks. What it doesn't check: `validatePayload` (`@a2ui/agent`'s renderer validation of the lowered payload),
//! which is not ported.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use huntaway_a2ui::builder::basic::{
    BASIC_CATALOG_V1_0_ID, TEXT_VARIANTS, button, card, column, list, row, text, text_field,
};
use huntaway_a2ui::builder::{
    AccessibilityAttributes, Action, ActionEvent, ComponentFactory, DataBinding, Record, Value,
    catalog_nodes, define_component, record,
};
use huntaway_a2ui::catalog::{Catalog, basic_catalog};
use huntaway_a2ui::error::A2uiError;
use huntaway_a2ui::macros::{
    Macro, MacroExpander, MacroExpanderOptions, OnError, RenderArgs, SurfaceCatalogs, define_macro,
    param,
};
use serde_json::{Map, Value as Json, json};

const FOO_CID: &str = "https://example.com/catalogs/foo/v1/catalog.json";
const BAR_CID: &str = "https://example.com/catalogs/bar/v1/catalog.json";
const BRAND_CID: &str = "https://example.com/brand.json";
const BRAND_SURFACE_CID: &str = "https://example.com/brand_surface.json";
const CAT_A_CID: &str = "https://example.com/catalog_a.json";
const CAT_B_CID: &str = "https://example.com/catalog_b.json";
const BAZ_MACROS_CID: &str = "https://example.com/catalogs/baz_macros.json";
const V10_BASIC_CID: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
const V09_BASIC_CID: &str = "https://a2ui.org/specification/v0_9/standard_catalog.json";

// The suite's reference macros (suite-macros.ts).

fn s(args: &RenderArgs, name: &str) -> String {
    args.get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn v(args: &RenderArgs, name: &str) -> Value {
    args.get(name).cloned().unwrap_or(Value::Null)
}

/// JavaScript's `${n}` of a number.
fn js_num(value: &Value) -> String {
    match value {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap_or_default();
            if f.fract() == 0.0 {
                format!("{}", f as i64)
            } else {
                f.to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

fn node(f: &ComponentFactory, props: Record) -> Value {
    f.make(props).into()
}

fn children(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn m(
    name: &str,
    description: &str,
    params: Vec<(&str, huntaway_a2ui::macros::Param)>,
    render: impl Fn(&RenderArgs) -> Result<Value, A2uiError> + Send + Sync + 'static,
) -> Macro {
    define_macro(name, Some(description), params, move |args, _| render(args)).unwrap()
}

fn status_badge() -> Macro {
    m(
        "StatusBadge",
        "Status badge with uppercase status and title.",
        vec![("status", param::string()), ("title", param::string())],
        |a| {
            Ok(card(record([(
                "child",
                Value::from(row(record([(
                    "children",
                    children(vec![
                        text(record([
                            ("text", Value::from(s(a, "status").to_uppercase())),
                            ("variant", "caption".into()),
                        ]))
                        .into(),
                        text(record([
                            ("text", Value::from(s(a, "title"))),
                            ("variant", "body".into()),
                        ]))
                        .into(),
                    ]),
                )]))),
            )]))
            .into())
        },
    )
}

static RECURSIVE: OnceLock<Macro> = OnceLock::new();

fn v10_suite_macros() -> Vec<Macro> {
    let status = status_badge();
    let nested_status = status.clone();
    let recursive = RECURSIVE
        .get_or_init(|| {
            m(
                "RecursiveCard",
                "Macro composing itself recursively.",
                vec![("title", param::string())],
                |a| {
                    let inner = RECURSIVE
                        .get()
                        .unwrap()
                        .call(record([("title", s(a, "title"))]))?;
                    Ok(card(record([("child", inner)])).into())
                },
            )
        })
        .clone();
    vec![
        status,
        m(
            "SlotContainer",
            "Container accepting an external child slot.",
            vec![("title", param::string()), ("content", param::child())],
            |a| {
                Ok(card(record([(
                    "child",
                    Value::from(column(record([(
                        "children",
                        children(vec![
                            text(record([
                                ("text", Value::from(s(a, "title"))),
                                ("variant", "body".into()),
                            ]))
                            .into(),
                            v(a, "content"),
                        ]),
                    )]))),
                )]))
                .into())
            },
        ),
        m(
            "MultiSlotContainer",
            "Container accepting a list of child slots.",
            vec![
                ("header", param::string()),
                ("items", param::component_list()),
            ],
            |a| {
                let mut items = vec![Value::from(text(record([
                    ("text", Value::from(s(a, "header"))),
                    ("variant", "body".into()),
                ])))];
                items.extend(v(a, "items").as_array().unwrap_or(&[]).iter().cloned());
                Ok(card(record([(
                    "child",
                    Value::from(column(record([("children", children(items))]))),
                )]))
                .into())
            },
        ),
        m(
            "ActionButton",
            "Button with coerced action.",
            vec![("label", param::string()), ("action", param::action())],
            |a| {
                Ok(button(record([
                    (
                        "child",
                        Value::from(text(record([("text", s(a, "label"))]))),
                    ),
                    ("action", v(a, "action")),
                    ("variant", "primary".into()),
                ]))
                .into())
            },
        ),
        m(
            "BoundMetric",
            "Metric card displaying a dynamic value.",
            vec![
                ("label", param::string()),
                ("value", param::dynamic_string()),
            ],
            |a| {
                Ok(card(record([(
                    "child",
                    Value::from(column(record([(
                        "children",
                        children(vec![
                            text(record([
                                ("text", Value::from(s(a, "label"))),
                                ("variant", "caption".into()),
                            ]))
                            .into(),
                            text(record([
                                ("text", v(a, "value")),
                                ("variant", "body".into()),
                            ]))
                            .into(),
                        ]),
                    )]))),
                )]))
                .into())
            },
        ),
        m(
            "ConfigCard",
            "Configuration card displaying primitives and metadata.",
            vec![
                ("name", param::string()),
                ("port", param::integer()),
                ("active", param::boolean()),
            ],
            |a| {
                let line = |t: String| -> Value {
                    text(record([
                        ("text", Value::from(t)),
                        ("variant", "body".into()),
                    ]))
                    .into()
                };
                Ok(card(record([(
                    "child",
                    Value::from(column(record([(
                        "children",
                        children(vec![
                            line(s(a, "name")),
                            line(format!("Port: {}", js_num(&v(a, "port")))),
                            line(format!(
                                "Active: {}",
                                v(a, "active").as_bool().unwrap_or_default()
                            )),
                        ]),
                    )]))),
                )]))
                .into())
            },
        ),
        m(
            "NestedMacroCard",
            "Macro composing another macro.",
            vec![("title", param::string()), ("status", param::string())],
            move |a| {
                let badge = nested_status.call(record([
                    ("status", s(a, "status")),
                    ("title", format!("{} Status", s(a, "title"))),
                ]))?;
                Ok(card(record([(
                    "child",
                    Value::from(column(record([(
                        "children",
                        children(vec![
                            text(record([
                                ("text", Value::from(s(a, "title"))),
                                ("variant", "body".into()),
                            ]))
                            .into(),
                            badge,
                        ]),
                    )]))),
                )]))
                .into())
            },
        ),
        recursive,
        m(
            "ComplexCard",
            "Card testing protocol common types in macro parameter schemas.",
            vec![
                ("title", param::string()),
                ("dynamic_title", param::dynamic_string()),
                ("metric", param::dynamic_number()),
                ("is_active", param::dynamic_boolean()),
                ("tags", param::dynamic_string_list()),
                ("anything", param::dynamic_value()),
                ("on_click", param::action()),
                ("checks", param::check_rules()),
                ("accessibility", param::accessibility()),
                ("footer", param::child()),
                ("items", param::component_list()),
                ("theme", param::literal(["primary", "secondary"])),
            ],
            |a| {
                Ok(card(record([(
                    "child",
                    Value::from(text(record([("text", s(a, "title"))]))),
                )]))
                .into())
            },
        ),
        m(
            "PayloadButton",
            "Button sending dynamic payload values inside an Action event context.",
            vec![
                ("label", param::string()),
                ("event_name", param::string()),
                ("payload", param::dynamic_value()),
                ("extra", param::dynamic_value()),
            ],
            |a| {
                let event = ActionEvent::new(s(a, "event_name")).with_context(record([
                    ("payload", v(a, "payload")),
                    ("extra", v(a, "extra")),
                ]));
                Ok(button(record([
                    (
                        "child",
                        Value::from(text(record([("text", s(a, "label"))]))),
                    ),
                    ("variant", "primary".into()),
                    ("action", Action::Event(event).into()),
                ]))
                .into())
            },
        ),
        m(
            "DynamicFormCard",
            "Form card with dynamic child list, check rules, and submit action.",
            vec![
                ("label", param::string()),
                ("placeholder", param::dynamic_string()),
                ("items", param::child_list()),
                ("checks", param::check_rules()),
                ("on_submit", param::action()),
            ],
            |a| {
                Ok(card(record([(
                    "child",
                    Value::from(column(record([(
                        "children",
                        children(vec![
                            text_field(record([
                                ("label", Value::from(s(a, "label"))),
                                ("value", DataBinding::new("/form/email").into()),
                                ("placeholder", v(a, "placeholder")),
                                ("checks", v(a, "checks")),
                            ]))
                            .into(),
                            list(record([("children", v(a, "items"))])).into(),
                            button(record([
                                ("child", Value::from(text(record([("text", "Submit")])))),
                                ("variant", "primary".into()),
                                ("action", v(a, "on_submit")),
                            ]))
                            .into(),
                        ]),
                    )]))),
                )]))
                .into())
            },
        ),
        m(
            "AnnotatedBadge",
            "Status badge whose root Card defines default accessibility and metadata extensions.",
            vec![("status", param::string()), ("title", param::string())],
            |a| {
                Ok(card(record([
                    (
                        "child",
                        Value::from(row(record([(
                            "children",
                            children(vec![
                                text(record([
                                    ("text", Value::from(s(a, "status").to_uppercase())),
                                    ("variant", "caption".into()),
                                ]))
                                .into(),
                                text(record([
                                    ("text", Value::from(s(a, "title"))),
                                    ("variant", "body".into()),
                                ]))
                                .into(),
                            ]),
                        )]))),
                    ),
                    (
                        "accessibility",
                        AccessibilityAttributes {
                            description: Some(Box::new("Default badge description".into())),
                            ..Default::default()
                        }
                        .into(),
                    ),
                    (
                        "extensions",
                        Value::Object(record([(
                            "macroMeta",
                            Value::Object(record([("source", "AnnotatedBadge")])),
                        )])),
                    ),
                ]))
                .into())
            },
        ),
        m(
            "DeclaredA11yCard",
            "Card declaring accessibility as an explicit macro parameter.",
            vec![
                ("title", param::string()),
                ("accessibility", param::accessibility().optional()),
            ],
            |a| {
                let label = match a.get("accessibility") {
                    Some(Value::Accessibility(AccessibilityAttributes {
                        label: Some(l), ..
                    })) if l.as_str().is_some() => {
                        format!("Custom: {}", l.as_str().unwrap_or_default())
                    }
                    _ => "Internal".to_string(),
                };
                Ok(card(record([
                    (
                        "child",
                        Value::from(text(record([("text", s(a, "title"))]))),
                    ),
                    (
                        "accessibility",
                        AccessibilityAttributes {
                            label: Some(Box::new(label.into())),
                            ..Default::default()
                        }
                        .into(),
                    ),
                ]))
                .into())
            },
        ),
        m(
            "WeightedCard",
            "Card declaring weight as an explicit macro parameter.",
            vec![
                ("label", param::string()),
                ("weight", param::number().optional()),
            ],
            |a| {
                Ok(card(record([
                    (
                        "child",
                        Value::from(text(record([("text", s(a, "label"))]))),
                    ),
                    ("weight", v(a, "weight")),
                ]))
                .into())
            },
        ),
        m(
            "PositiveCountCard",
            "Card raising ValidationError when count is negative.",
            vec![("count", param::integer())],
            |a| {
                let count = v(a, "count");
                if count.as_f64().unwrap_or_default() < 0.0 {
                    return Err(A2uiError::Validation("count must be non-negative".into()));
                }
                Ok(card(record([(
                    "child",
                    Value::from(text(record([(
                        "text",
                        format!("Count: {}", js_num(&count)),
                    )]))),
                )]))
                .into())
            },
        ),
    ]
}

fn scoped_suite_macros() -> HashMap<&'static str, Vec<Macro>> {
    let foo_nodes = catalog_nodes(FOO_CID);
    let bar_nodes = catalog_nodes(BAR_CID);
    let foo_panel = foo_nodes.define("FooPanel", &["children"]);
    let foo_header = foo_nodes.define("FooHeader", &["title"]);
    let bar_badge = bar_nodes.define("BarBadge", &["tag"]);
    let bar_button = bar_nodes.define("BarButton", &["label", "action"]);
    let brand_box = Arc::new(define_component("BrandBox", None, &["child"]));
    let chart = define_component("Chart", None, &["series"]);
    let chart_card = define_component("ChartCard", None, &["child"]);
    let inner_scoped_node = define_component("InnerBadgeScoped", None, &["label"]);
    let inner_inherited_node = define_component("InnerBadgeInherited", None, &["label"]);
    let deferred_cycle_node = define_component("DeferredCycle", None, &["label"]);
    let cycle_a_node = define_component("CycleA", None, &["label"]);
    let cycle_b_node = define_component("CycleB", None, &["label"]);
    let fake_surface = define_component("Surface", None, &[]);
    let variants = || param::literal(TEXT_VARIANTS).with_default("body");

    let bb = brand_box.clone();
    let brand_text = m(
        "Text",
        "Custom brand Text macro wrapping a basic Text inside a Card.",
        vec![("text", param::string()), ("variant", variants())],
        |a| {
            Ok(card(record([(
                "child",
                Value::from(text(record([
                    ("text", Value::from(format!("[Brand] {}", s(a, "text")))),
                    ("variant", v(a, "variant")),
                ]))),
            )]))
            .into())
        },
    );
    let unannotated = m(
        "UnannotatedBrandCard",
        "Brand card emitting unannotated Card, BrandBox, and Text nodes.",
        vec![("title", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                node(
                    &bb,
                    record([(
                        "child",
                        Value::from(text(record([
                            ("text", Value::from(s(a, "title"))),
                            ("variant", "body".into()),
                        ]))),
                    )]),
                ),
            )]))
            .into())
        },
    );
    let brand_badge = m(
        "BrandBadge",
        "Brand badge emitting basic Card and Text with explicit catalogId.",
        vec![("label", param::string())],
        |a| {
            Ok(card(record([
                ("catalogId", Value::from(BASIC_CATALOG_V1_0_ID)),
                (
                    "child",
                    text(record([
                        ("text", Value::from(format!("[Badge] {}", s(a, "label")))),
                        ("variant", "body".into()),
                        ("catalogId", BASIC_CATALOG_V1_0_ID.into()),
                    ]))
                    .into(),
                ),
            ]))
            .into())
        },
    );
    let bb = brand_box.clone();
    let inner_scoped = m(
        "InnerBadgeScoped",
        "Scoped inner badge emitting BrandBox and unannotated basic Text.",
        vec![("label", param::string())],
        move |a| {
            Ok(node(
                &bb,
                record([
                    ("catalogId", Value::from(BRAND_CID)),
                    (
                        "child",
                        text(record([
                            (
                                "text",
                                Value::from(format!("Scoped Badge: {}", s(a, "label"))),
                            ),
                            ("variant", "caption".into()),
                        ]))
                        .into(),
                    ),
                ]),
            ))
        },
    );
    let outer_scoped = m(
        "OuterPanelScoped",
        "Scoped outer panel emitting unannotated Text alongside deferred InnerBadgeScoped.",
        vec![("title", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                Value::from(column(record([(
                    "children",
                    children(vec![
                        text(record([
                            ("text", Value::from(s(a, "title"))),
                            ("variant", "body".into()),
                        ]))
                        .into(),
                        node(
                            &inner_scoped_node,
                            record([
                                ("label", Value::from(s(a, "title"))),
                                ("catalogId", BRAND_CID.into()),
                            ]),
                        ),
                    ]),
                )]))),
            )]))
            .into())
        },
    );
    let brand_chart = m(
        "Chart",
        "Brand Chart macro emitting ChartCard wrapping an unannotated Chart primitive.",
        vec![("series", param::string())],
        move |a| {
            Ok(node(
                &chart_card,
                record([(
                    "child",
                    node(
                        &chart,
                        record([("series", format!("[Brand] {}", s(a, "series")))]),
                    ),
                )]),
            ))
        },
    );
    let bb = brand_box.clone();
    let brand_surface_text = m(
        "Text",
        "Brand surface Text macro emitting cross-catalog basic Card and Text around BrandBox.",
        vec![("text", param::string()), ("variant", variants())],
        move |a| {
            let inner = text(record([
                ("text", Value::from(format!("[Brand] {}", s(a, "text")))),
                ("variant", v(a, "variant")),
                ("catalogId", BASIC_CATALOG_V1_0_ID.into()),
            ]));
            Ok(card(record([
                ("catalogId", Value::from(BASIC_CATALOG_V1_0_ID)),
                (
                    "child",
                    node(
                        &bb,
                        record([
                            ("catalogId", Value::from(BRAND_SURFACE_CID)),
                            ("child", inner.into()),
                        ]),
                    ),
                ),
            ]))
            .into())
        },
    );
    let bb = brand_box.clone();
    let brand_surface_badge = m(
        "BrandBadge",
        "Brand surface badge emitting cross-catalog basic Card and Text around BrandBox.",
        vec![("label", param::string())],
        move |a| {
            let inner = text(record([
                ("text", Value::from(format!("[Badge] {}", s(a, "label")))),
                ("variant", "body".into()),
                ("catalogId", BASIC_CATALOG_V1_0_ID.into()),
            ]));
            Ok(card(record([
                ("catalogId", Value::from(BASIC_CATALOG_V1_0_ID)),
                (
                    "child",
                    node(
                        &bb,
                        record([
                            ("catalogId", Value::from(BRAND_SURFACE_CID)),
                            ("child", inner.into()),
                        ]),
                    ),
                ),
            ]))
            .into())
        },
    );
    let baz_macro = m(
        "BazMacro",
        "Composite macro combining FooCatalog and BarCatalog primitives with explicit catalogIds.",
        vec![
            ("headline", param::dynamic_string()),
            ("badge_tag", param::string()),
            ("cta_label", param::string()),
            ("on_cta", param::action()),
        ],
        move |a| {
            Ok(node(
                &foo_panel,
                record([(
                    "children",
                    children(vec![
                        node(&foo_header, record([("title", v(a, "headline"))])),
                        node(&bar_badge, record([("tag", s(a, "badge_tag"))])),
                        node(
                            &bar_button,
                            record([
                                ("label", Value::from(s(a, "cta_label"))),
                                ("action", v(a, "on_cta")),
                            ]),
                        ),
                    ]),
                )]),
            ))
        },
    );
    let product = m(
        "ProductCard",
        "Macro sharing its name with ProductCard primitive in catalog_a.json.",
        vec![("name", param::string())],
        |a| {
            Ok(card(record([(
                "child",
                Value::from(text(record([(
                    "text",
                    format!("Product: {}", s(a, "name")),
                )]))),
            )]))
            .into())
        },
    );
    let bb = brand_box.clone();
    let brand_box_macro = m(
        "BrandBox",
        "Macro wrapping a same-named BrandBox primitive from catalog_a.json.",
        vec![("title", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                node(
                    &bb,
                    record([
                        ("catalogId", Value::from(CAT_A_CID)),
                        ("child", text(record([("text", s(a, "title"))])).into()),
                    ]),
                ),
            )]))
            .into())
        },
    );
    let bb = brand_box.clone();
    let inner_inherited = m(
        "InnerBadgeInherited",
        "Deferred inner macro inheriting enclosing catalogId when surface catalog is registered.",
        vec![("label", param::string())],
        move |a| {
            Ok(node(
                &bb,
                record([
                    ("catalogId", Value::from(CAT_A_CID)),
                    (
                        "child",
                        text(record([
                            (
                                "text",
                                Value::from(format!("Inherited Badge: {}", s(a, "label"))),
                            ),
                            ("variant", "caption".into()),
                        ]))
                        .into(),
                    ),
                ]),
            ))
        },
    );
    let outer_inherited = m(
        "OuterPanelInherited",
        "Outer macro emitting unannotated deferred InnerBadgeInherited node.",
        vec![("title", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                Value::from(column(record([(
                    "children",
                    children(vec![
                        text(record([
                            ("text", Value::from(s(a, "title"))),
                            ("variant", "body".into()),
                        ]))
                        .into(),
                        node(&inner_inherited_node, record([("label", s(a, "title"))])),
                    ]),
                )]))),
            )]))
            .into())
        },
    );
    let deferred = m(
        "DeferredCycle",
        "Deferred self-recursive macro node.",
        vec![("label", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                node(&deferred_cycle_node, record([("label", s(a, "label"))])),
            )]))
            .into())
        },
    );
    let cycle_a = m(
        "CycleA",
        "Mutually recursive deferred macro A referencing CycleB.",
        vec![("label", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                node(&cycle_b_node, record([("label", s(a, "label"))])),
            )]))
            .into())
        },
    );
    let cycle_b = m(
        "CycleB",
        "Mutually recursive deferred macro B referencing CycleA.",
        vec![("label", param::string())],
        move |a| {
            Ok(card(record([(
                "child",
                node(&cycle_a_node, record([("label", s(a, "label"))])),
            )]))
            .into())
        },
    );
    let emits_surface = m(
        "EmitsSurface",
        "Macro illegally emitting reserved Surface component in v1.0.",
        vec![],
        move |_| Ok(node(&fake_surface, Record::new())),
    );
    HashMap::from([
        (
            BRAND_CID,
            vec![
                brand_text,
                unannotated,
                brand_badge,
                inner_scoped,
                outer_scoped,
                brand_chart,
            ],
        ),
        (
            BRAND_SURFACE_CID,
            vec![brand_surface_text, brand_surface_badge],
        ),
        (BAZ_MACROS_CID, vec![baz_macro]),
        (
            CAT_B_CID,
            vec![
                product,
                brand_box_macro,
                inner_inherited,
                outer_inherited,
                deferred,
                cycle_a,
                cycle_b,
                emits_surface,
            ],
        ),
    ])
}

/// A v1.0 macro of the name `name`, for the cases that register one (`colliding_macro`).
fn colliding_macro(name: &str) -> Result<Macro, A2uiError> {
    define_macro(name, None, vec![], |_, _| {
        Ok(card(record([(
            "child",
            Value::from(text(record([("text", "colliding")]))),
        )]))
        .into())
    })
}

// The runner (Python's `run_case`, as macros.test.ts has it).

fn str_of<'a>(c: &'a Json, key: &str) -> Option<&'a str> {
    c.get(key).and_then(Json::as_str)
}

fn strings(c: &Json, key: &str) -> Option<Vec<String>> {
    c.get(key).and_then(Json::as_array).map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    })
}

fn envelope_version(c: &Json) -> Option<String> {
    str_of(c, "envelope_version")
        .map(str::to_string)
        .or_else(|| (str_of(c, "version") == Some("v1.0")).then(|| "1.0".to_string()))
}

fn catalog_version(c: &Json) -> &'static str {
    match envelope_version(c) {
        Some(v) if v.strip_prefix('v').unwrap_or(&v) == "1.0" => "1.0",
        _ => "0.9.1",
    }
}

struct Runner<'a> {
    custom: &'a Map<String, Json>,
    cache: HashMap<String, Catalog>,
}

impl Runner<'_> {
    fn resolve(&mut self, cid: &str, version: &str) -> Catalog {
        if let Some(c) = self.cache.get(cid) {
            return c.clone();
        }
        let catalog = if let Some(Json::Object(custom)) = self.custom.get(cid) {
            let version = custom
                .get("protocolVersion")
                .and_then(Json::as_str)
                .unwrap_or(version)
                .to_string();
            Catalog::from_json(custom.clone(), &version, cid)
        } else if cid == V10_BASIC_CID {
            basic_catalog()
        } else if cid == V09_BASIC_CID || version != "1.0" {
            let Json::Object(doc) = json!({ "catalogId": cid, "components": {} }) else {
                unreachable!()
            };
            Catalog::from_json(doc, "0.9.1", cid)
        } else {
            basic_catalog().derive(cid)
        };
        self.cache.insert(cid.to_string(), catalog.clone());
        catalog
    }

    fn base_catalog_for(&mut self, c: &Json) -> Catalog {
        let v = catalog_version(c);
        self.resolve(
            if v == "1.0" {
                V10_BASIC_CID
            } else {
                V09_BASIC_CID
            },
            v,
        )
    }

    fn select_macros(&self, c: &Json) -> Result<Vec<Macro>, A2uiError> {
        if c.get("empty_macros") == Some(&Json::Bool(true)) {
            return Ok(Vec::new());
        }
        if let Some(name) = str_of(c, "colliding_macro") {
            return Ok(vec![colliding_macro(name)?]);
        }
        if let Some(scope) = str_of(c, "macro_catalog_id") {
            return Ok(scoped_suite_macros()
                .remove(scope)
                .unwrap_or_else(|| panic!("no scoped macros for {scope}")));
        }
        Ok(v10_suite_macros())
    }

    fn build_expander(&mut self, c: &Json) -> Result<MacroExpander, A2uiError> {
        let scoped = c.get("expander_scoped") != Some(&Json::Bool(false));
        let catalog_id = str_of(c, "expander_catalog_id")
            .or(if scoped {
                str_of(c, "macro_catalog_id")
            } else {
                None
            })
            .map(str::to_string);
        let version = catalog_version(c);
        let base_catalogs = strings(c, "base_catalogs")
            .unwrap_or_default()
            .iter()
            .map(|cid| self.resolve(cid, version))
            .collect();
        MacroExpander::new(
            self.select_macros(c)?,
            MacroExpanderOptions {
                passthrough_components: strings(c, "passthrough_components"),
                catalog_id,
                base_catalogs,
                protocol_version: str_of(c, "expander_protocol_version").map(str::to_string),
                on_error: if str_of(c, "on_error") == Some("raise") {
                    OnError::Raise
                } else {
                    OnError::Passthrough
                },
                ..Default::default()
            },
        )
    }

    fn messages_of(c: &Json) -> Vec<Json> {
        if let Some(Json::Array(given)) = c.get("messages") {
            return given
                .iter()
                .filter(|m| m.get("version").is_some_and(Json::is_string))
                .cloned()
                .collect();
        }
        let version = envelope_version(c).unwrap_or_else(|| "v0.9".into());
        let surface_id = str_of(c, "surface_id").unwrap_or("conformance");
        let components = match c.get("input") {
            Some(Json::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
            None => vec![Json::Null],
        };
        let update = json!({ "version": version, "updateComponents": { "surfaceId": surface_id, "components": components } });
        match str_of(c, "catalog_id") {
            None => vec![update],
            Some(cid) => vec![
                json!({ "version": version, "createSurface": { "surfaceId": surface_id, "catalogId": cid } }),
                update,
            ],
        }
    }

    fn surface_catalogs_of(c: &Json) -> Option<SurfaceCatalogs> {
        c.get("surface_catalogs")
            .and_then(Json::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string)))
                    .collect()
            })
    }

    fn run(&mut self, c: &Json) -> Result<Json, A2uiError> {
        let doc_of = |cat: Catalog| json!({ "id": cat.id, "protocolVersion": cat.protocol_version, "doc": cat.to_json() });
        Ok(match str_of(c, "action") {
            Some("to_catalog") => {
                json!({ "kind": "catalog", "catalog": doc_of(self.build_expander(c)?.to_catalog()?) })
            }
            Some("transform_catalog") => {
                let base = self.base_catalog_for(c);
                self.build_expander(c)?
                    .transform_to_inference_catalog(&base)?;
                json!({ "kind": "none" })
            }
            Some("transform_to_inference_catalog") => {
                let base = self.base_catalog_for(c);
                json!({ "kind": "catalog", "catalog": doc_of(self.build_expander(c)?.transform_to_inference_catalog(&base)?) })
            }
            _ => {
                let messages = Self::messages_of(c);
                let surfaces = Self::surface_catalogs_of(c);
                let out = self
                    .build_expander(c)?
                    .transform_to_transport(&messages, surfaces.as_ref())?;
                json!({ "kind": "messages", "input": messages, "surfaceCatalogs": surfaces.map(|s| json!(s)).unwrap_or(Json::Null), "messages": out })
            }
        })
    }
}

#[test]
fn every_case_gives_what_the_typescript_gave() {
    let suite: Json = serde_json::from_str(include_str!("fixtures/conformance.json")).unwrap();
    let goldens: Json = serde_json::from_str(include_str!("fixtures/goldens.json")).unwrap();
    let custom: Json = serde_json::from_str(include_str!("fixtures/custom_catalogs.json")).unwrap();
    let custom = custom.as_object().unwrap();
    let mut failures = Vec::new();
    let cases = suite.as_array().unwrap();
    for entry in cases {
        let id = entry["id"].as_str().unwrap();
        let c = &entry["case"];
        let mut runner = Runner {
            custom,
            cache: HashMap::new(),
        };
        let got = match runner.run(c) {
            Ok(outcome) => outcome,
            Err(e) => json!({ "kind": "error", "class": e.class(), "message": e.message() }),
        };
        if got != entry["outcome"] {
            failures.push(format!(
                "{id}:\n  rust: {got}\n  ts:   {}",
                entry["outcome"]
            ));
            continue;
        }
        if let Some(golden) = str_of(c, "golden")
            && got["kind"] == "messages"
            && got["messages"] != goldens[golden]
        {
            failures.push(format!("{id}: not its golden {golden}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}
