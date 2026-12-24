//! The catalogs an agent writes against: A2UI's basic one, and the board's macros, `Choice` and `Confirm`.

use std::sync::LazyLock;

use indexmap::IndexMap;
use serde_json::Value;

pub const BASIC: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
pub const MACROS: &str = "https://a2ui.org/catalogs/macros";
pub const VERSION: &str = "1.0";

/// What a property holds beside data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holds {
    Data,
    /// The id of a component.
    Child,
    /// A list of ids, or a template with a path.
    Children,
    Action,
}

pub struct Kind {
    /// Its properties in the order they are written without names. `checks` is the last.
    pub props: IndexMap<String, Value>,
    pub required: Vec<String>,
    pub checked: bool,
}

pub struct Function {
    pub params: IndexMap<String, Value>,
    pub required: Vec<String>,
}

pub struct Catalog {
    pub id: String,
    pub components: IndexMap<String, Kind>,
    pub functions: IndexMap<String, Function>,
}

static CATALOGS: LazyLock<Vec<Catalog>> = LazyLock::new(|| {
    let read: Value = serde_json::from_str(include_str!("../data/catalogs.json")).expect("the crate's own catalogs");
    read.as_array().into_iter().flatten().map(catalog).collect()
});

pub fn catalogs() -> &'static [Catalog] {
    &CATALOGS
}

pub fn find(id: &str) -> Option<&'static Catalog> {
    CATALOGS.iter().find(|c| c.id == id)
}

/// The catalog that defines a component. No two define one of the same name.
pub fn of_component(name: &str) -> Option<&'static Catalog> {
    CATALOGS.iter().find(|c| c.components.contains_key(name))
}

pub fn of_function(name: &str) -> Option<&'static Catalog> {
    CATALOGS.iter().find(|c| c.functions.contains_key(name))
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s| *s != "component").map(str::to_string).collect()
}

fn catalog(doc: &Value) -> Catalog {
    // The one definition of a catalog's own that its properties use.
    let defined = |schema: &Value| match schema["$ref"].as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
        Some(name) => doc["$defs"][name].clone(),
        None => schema.clone(),
    };
    let entries = |key: &str| doc[key].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v)).collect::<Vec<_>>();
    let components = entries("components").into_iter().map(|(name, schema)| {
        let mixed = schema["allOf"].as_array();
        let own = mixed.and_then(|all| all.iter().find(|s| s["properties"].is_object())).unwrap_or(schema);
        let checked = mixed.is_some_and(|all| all.iter().any(|s| s["$ref"].as_str().is_some_and(|r| r.ends_with("/Checkable"))));
        let mut props: IndexMap<String, Value> = own["properties"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), defined(v))).collect();
        props.shift_remove("component");
        if checked {
            props.insert("checks".to_string(), Value::Null);
        }
        (name, Kind { props, required: strings(&own["required"]), checked })
    });
    let functions = entries("functions").into_iter().map(|(name, schema)| {
        let args = &schema["properties"]["args"];
        let params = args["properties"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())).collect();
        (name, Function { params, required: strings(&args["required"]) })
    });
    Catalog { id: doc["catalogId"].as_str().unwrap_or_default().to_string(), components: components.collect(), functions: functions.collect() }
}

/// The name of the shared definition a schema refers to (`DynamicString`, `Child`…).
pub fn shared(schema: &Value) -> Option<&str> {
    schema["$ref"].as_str()?.rsplit_once("common_types.json#/$defs/").map(|(_, name)| name)
}

fn choices(schema: &Value) -> impl Iterator<Item = &Value> {
    ["oneOf", "anyOf", "allOf"].into_iter().flat_map(|k| schema[k].as_array().into_iter().flatten())
}

/// What a property of this schema holds.
pub fn holds(schema: &Value) -> Holds {
    match shared(schema) {
        Some("ChildList") => Holds::Children,
        Some("Child") => Holds::Child,
        Some("Action") => Holds::Action,
        _ => choices(schema).map(holds).find(|h| *h != Holds::Data).unwrap_or(Holds::Data),
    }
}

/// Whether a `$path` may stand for the whole value.
pub fn admits_path(schema: &Value) -> bool {
    match shared(schema) {
        Some(name) => name.starts_with("Dynamic") || matches!(name, "DataBinding" | "ChildList"),
        None => choices(schema).any(admits_path),
    }
}

/// Whether a number may stand for the value.
pub fn accepts_number(schema: &Value) -> bool {
    matches!(schema["type"].as_str(), Some("number" | "integer"))
        || matches!(shared(schema), Some("DynamicNumber" | "DynamicValue"))
        || choices(schema).any(accepts_number)
}

/// The words a value is one of, when it is.
pub fn words(schema: &Value) -> Option<Vec<&str>> {
    match schema["enum"].as_array() {
        Some(words) => Some(words.iter().filter_map(Value::as_str).collect()),
        None => choices(schema).find_map(words),
    }
}

/// The schema of a list's items. A list of children's is that of a child.
pub fn items(schema: &Value) -> Option<Value> {
    if shared(schema) == Some("ChildList") {
        return Some(serde_json::json!({ "$ref": "common_types.json#/$defs/Child" }));
    }
    schema["items"].is_object().then(|| schema["items"].clone())
}

pub fn property(schema: &Value, name: &str) -> Option<Value> {
    schema["properties"][name].is_object().then(|| schema["properties"][name].clone())
}

/// Whether a list's items are `{label, value}`, so that words alone can stand for them.
pub fn takes_options(schema: &Value) -> bool {
    let props = &schema["items"]["properties"];
    props["label"].is_object() && props["value"].is_object()
}

/// Whether a name can be an id.
pub fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
}
