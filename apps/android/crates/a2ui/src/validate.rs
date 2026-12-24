//! Whether a component's properties and a function's arguments are what the catalogs say. The words of an error are zod's.

use serde_json::{Map, Value};

use crate::catalog::{self, Kind};

type Result = std::result::Result<(), String>;

const DEEPEST: usize = 50;
const DEEPEST_CALL: usize = 5;

/// One component of a message: its properties, then the functions called in them.
pub fn component(component: &Value) -> Result {
    let (name, id) = (component["component"].as_str().unwrap_or_default(), component["id"].as_str().unwrap_or_default());
    let catalog_id = component["catalogId"].as_str().unwrap_or_default();
    let Some(kind) = catalog::find(catalog_id).and_then(|c| c.components.get(name)) else {
        return Err(format!("Unknown component type '{name}' not found in catalog '{catalog_id}'."));
    };
    let issues = properties(kind, component);
    if !issues.is_empty() {
        return Err(format!("Validation failed for component '{name}' ({id}): {}", issues.join(", ")));
    }
    component
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !["id", "component", "catalogId", "metadata"].contains(&k.as_str()))
        .try_for_each(|(_, v)| calls(v, catalog_id))
}

fn properties(kind: &Kind, props: &Value) -> Vec<String> {
    let mut out = Vec::new();
    // `checks` come from what is written before the component's own properties: their issues are first.
    for (i, rule) in props["checks"].as_array().into_iter().flatten().enumerate() {
        dynamic("boolean", Value::is_boolean, Some(&rule["condition"]), &format!("checks.{i}.condition"), &mut out);
    }
    for (name, schema) in kind.props.iter().filter(|(_, s)| !s.is_null()) {
        let value = props.get(name);
        if value.is_some() || kind.required.contains(name) {
            holds(schema, value, name, &mut out);
        }
    }
    out
}

/// The functions called anywhere in a value. Those of another catalog than the component's aren't looked at.
fn calls(value: &Value, catalog_id: &str) -> Result {
    match value {
        Value::Array(items) => items.iter().try_for_each(|v| calls(v, catalog_id)),
        Value::Object(map) => {
            if let Some(key) = map.keys().find(|k| k.starts_with('@') && !k.starts_with("@@") && !["@path", "@call"].contains(&k.as_str())) {
                return Err(format!(
                    "Unrecognized reserved protocol directive '{key}' in v1.0 dynamic object. Reserved keys must be in @path, @call, or escaped with prefix doubling (e.g. '@{key}')."
                ));
            }
            if let Some(name) = map.get("@call").and_then(Value::as_str)
                && map.get("catalogId").and_then(Value::as_str) == Some(catalog_id)
            {
                function(name, catalog_id, &map["args"])?;
            }
            map.values().try_for_each(|v| calls(v, catalog_id))
        }
        _ => Ok(()),
    }
}

fn function(name: &str, catalog_id: &str, args: &Value) -> Result {
    let Some(function) = catalog::find(catalog_id).and_then(|c| c.functions.get(name)) else {
        return Err(format!("Unrecognized function '{name}'"));
    };
    let mut issues = Vec::new();
    for (param, schema) in &function.params {
        let value = args.get(param);
        if value.is_some() || function.required.contains(param) {
            holds(schema, value, param, &mut issues);
        }
    }
    if issues.is_empty() { Ok(()) } else { Err(format!("Validation failed for function '{name}': {}", issues.join(", "))) }
}

fn received(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

fn expected(what: &str, value: Option<&Value>, path: &str) -> String {
    format!("{path}: Expected {what}, received {}", received(value))
}

fn is_dynamic(value: &Value) -> bool {
    ["@path", "path", "@call", "call"].iter().any(|k| value[*k].is_string())
}

/// A value of `what`, a `$path` or a function call.
fn dynamic(what: &str, is: fn(&Value) -> bool, value: Option<&Value>, path: &str, out: &mut Vec<String>) {
    if value.is_some_and(is) || value.is_some_and(is_dynamic) {
        return;
    }
    if value.is_some_and(Value::is_object) {
        out.push(format!("{path}: Either '@path' or 'path' must be provided."));
        return;
    }
    let object = expected("object", value, path);
    out.push([&expected(what, value, path), &object, &object, &object].map(String::as_str).join("; "));
}

fn strings(value: Option<&Value>, path: &str, out: &mut Vec<String>) {
    for (i, item) in value.and_then(Value::as_array).into_iter().flatten().enumerate() {
        if !item.is_string() {
            out.push(expected("string", Some(item), &format!("{path}.{i}")));
        }
    }
}

/// What is wrong with a value where the schema stands, one issue at a time.
fn holds(schema: &Value, value: Option<&Value>, path: &str, out: &mut Vec<String>) {
    let plain = |what: &str, is: bool, out: &mut Vec<String>| {
        if !is {
            out.push(expected(what, value, path));
        }
    };
    let is = |f: fn(&Value) -> bool| value.is_some_and(f);
    match catalog::shared(schema) {
        Some("DynamicString") => return dynamic("string", Value::is_string, value, path, out),
        Some("DynamicNumber") => return dynamic("number", Value::is_number, value, path, out),
        Some("DynamicBoolean") => return dynamic("boolean", Value::is_boolean, value, path, out),
        Some("DynamicStringList") => {
            let mut wrong = Vec::new();
            strings(value, path, &mut wrong);
            if wrong.is_empty() {
                return dynamic("array", Value::is_array, value, path, out);
            }
            let object = expected("object", value, path);
            wrong.extend([object.clone(), object.clone(), object]);
            return out.push(wrong.join("; "));
        }
        Some("DynamicValue") => {
            if value.is_none_or(Value::is_null) {
                out.push(["string", "number", "boolean", "array", "object", "object", "object", "object"].map(|what| expected(what, value, path)).join("; "));
            }
            return;
        }
        Some("Child" | "ComponentId") => return plain("string", is(Value::is_string), out),
        Some("ChildList") => {
            let mut wrong = Vec::new();
            strings(value, path, &mut wrong);
            let Some(Value::Object(template)) = value else {
                if !is(Value::is_array) {
                    wrong.push(expected("array", value, path));
                }
                if !wrong.is_empty() {
                    wrong.push(expected("object", value, path));
                    out.push(wrong.join("; "));
                }
                return;
            };
            wrong.push(expected("array", value, path));
            for key in ["componentId", "path"] {
                if !template.get(key).is_some_and(Value::is_string) {
                    wrong.push(expected("string", template.get(key), &format!("{path}.{key}")));
                }
            }
            if wrong.len() > 1 {
                out.push(wrong.join("; "));
            }
            return;
        }
        Some("Action") => return action(value, path, out),
        _ => {}
    }
    if schema["oneOf"].is_array() || schema["allOf"].is_array() {
        // An icon's name, a link and a date's ends: words, or what stands for them.
        let picture = value.is_some_and(|v| v["svgPath"].is_string() || is_dynamic(&v["svgPath"]));
        if !picture {
            dynamic("string", Value::is_string, value, path, out);
        }
        return;
    }
    if schema["enum"].is_array() {
        if !is(Value::is_string) {
            let words = catalog::words(schema).unwrap_or_default();
            plain(&words.iter().map(|w| format!("'{w}'")).collect::<Vec<_>>().join(" | "), false, out);
        }
        return;
    }
    match schema["type"].as_str() {
        Some("string") => plain("string", is(Value::is_string), out),
        Some("boolean") => plain("boolean", is(Value::is_boolean), out),
        Some("number") => plain("number", is(Value::is_number), out),
        Some("integer") => match value {
            Some(Value::Number(n)) if !n.is_i64() && !n.is_u64() => out.push(format!("{path}: Expected integer, received float")),
            _ => plain("number", is(Value::is_number), out),
        },
        Some("array") => {
            let Some(Value::Array(list)) = value else { return plain("array", false, out) };
            let least = schema["minItems"].as_u64().unwrap_or(0);
            if (list.len() as u64) < least {
                out.push(format!("{path}: Array must contain at least {least} element(s)"));
            }
            for (i, item) in list.iter().enumerate() {
                holds(&schema["items"], Some(item), &format!("{path}.{i}"), out);
            }
        }
        Some("object") => {
            if !is(Value::is_object) {
                return plain("object", false, out);
            }
            let required = schema["required"].as_array();
            for (key, schema) in schema["properties"].as_object().into_iter().flatten() {
                let inner = value.and_then(|v| v.get(key));
                if inner.is_some() || required.is_some_and(|r| r.iter().any(|r| r == key)) {
                    holds(schema, inner, &format!("{path}.{key}"), out);
                }
            }
        }
        _ if value.is_none() => out.push(format!("{path}: Required")),
        _ => {}
    }
}

/// An action is an event for the agent, or a function called here.
fn action(value: Option<&Value>, path: &str, out: &mut Vec<String>) {
    let Some(Value::Object(given)) = value else {
        let object = expected("object", value, path);
        return out.push(format!("{object}; {object}"));
    };
    let but = |map: &Map<String, Value>, known: &[&str], path: &str| {
        let others: Vec<String> = map.keys().filter(|k| !known.contains(&k.as_str())).map(|k| format!("'{k}'")).collect();
        (!others.is_empty()).then(|| format!("{path}: Unrecognized key(s) in object: {}", others.join(", ")))
    };
    // What doesn't fit either, and what is only too much: an action with a key too many is told of that alone.
    let (mut event, mut more) = (Vec::new(), Vec::new());
    let at = format!("{path}.event");
    match given.get("event") {
        Some(Value::Object(e)) => {
            if !e.get("name").is_some_and(Value::is_string) {
                event.push(expected("string", e.get("name"), &format!("{at}.name")));
            }
            if let Some(said) = e.get("userMessage") {
                dynamic("string", Value::is_string, Some(said), &format!("{at}.userMessage"), &mut event);
            }
            if let Some(context) = e.get("context").filter(|c| !c.is_object()) {
                event.push(expected("object", Some(context), &format!("{at}.context")));
            }
            more.extend(but(e, &["name", "userMessage", "context"], &at));
        }
        other => event.push(expected("object", other, &at)),
    }
    more.extend(but(given, &["event"], path));
    if event.is_empty() {
        out.append(&mut more);
        return;
    }
    let at = format!("{path}.functionCall");
    match given.get("functionCall") {
        Some(Value::Object(call)) => {
            if !call.get("@call").is_some_and(Value::is_string) {
                out.push(format!("{at}: Either '@call' or 'call' must be provided."));
            }
            out.extend(but(given, &["functionCall"], path));
        }
        other => {
            let object = expected("object", other, &at);
            event.append(&mut more);
            event.extend([object.clone(), object]);
            event.extend(but(given, &["functionCall"], path));
            out.push(event.join("; "));
        }
    }
}

/// A path as a JSON pointer, or relative to where it stands.
fn is_path(path: &str) -> bool {
    let whole = |segment: &str| {
        let mut rest = segment.chars();
        while let Some(c) = rest.next() {
            if c == '~' && !matches!(rest.next(), Some('0' | '1')) {
                return false;
            }
        }
        true
    };
    path.split('/').all(whole)
}

/// Whether a message is within the bounds of depth, and its paths can be read.
pub fn bounds(value: &Value) -> Result {
    walk(value, 0, 0)
}

fn walk(value: &Value, depth: usize, call: usize) -> Result {
    if depth > DEEPEST {
        return Err(format!("Global recursion limit exceeded: Depth > {DEEPEST}"));
    }
    match value {
        Value::Array(items) => items.iter().try_for_each(|v| walk(v, depth + 1, call)),
        Value::Object(map) => {
            for key in ["path", "@path"] {
                if let Some(path) = map.get(key).and_then(Value::as_str).filter(|p| !is_path(p)) {
                    return Err(format!("Invalid path syntax: '{path}'"));
                }
            }
            let deeper = called(map);
            if deeper.is_some() && call >= DEEPEST_CALL {
                return Err(format!("Recursion limit exceeded: functionCall depth > {DEEPEST_CALL}"));
            }
            map.iter().try_for_each(|(k, v)| walk(v, depth + 1, call + usize::from(deeper == Some(k.as_str()))))
        }
        _ => Ok(()),
    }
}

/// The key under which a function call has what is inside it.
fn called(map: &Map<String, Value>) -> Option<&'static str> {
    if map.get("functionCall").is_some_and(|c| c.is_object() || c.is_array()) {
        return Some("functionCall");
    }
    ((map.contains_key("call") || map.contains_key("@call")) && map.contains_key("args")).then_some("args")
}
