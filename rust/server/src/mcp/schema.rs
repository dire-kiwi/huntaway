//! What a tool is called with, against the schema it was told of.

use serde_json::{Value, json};

use super::{Told, Tool, no};

const HINT: &str = "If you haven't loaded this tool's schema (e.g. with ToolSearch), load it first.";

/// The arguments, with none that the tool doesn't have and all that it needs. `host` is taken everywhere: it says on
/// which host a call is run.
pub fn check_names(tool: &Tool, args: &Value) -> Told<Value> {
    let empty = Default::default();
    let known = tool.input["properties"].as_object().unwrap_or(&empty);
    let mut names: Vec<&str> = known.keys().map(String::as_str).collect();
    names.sort_unstable();
    let (names, tool_name) = (names.join(", "), &tool.name);
    if args.is_null() {
        return check_names(tool, &json!({}));
    }
    let Some(given) = args.as_object() else { return Err(no(format!("{tool_name}'s arguments must be an object"))) };
    let mut keys: Vec<&String> = given.keys().collect();
    keys.sort();
    if let Some(extra) = keys.into_iter().find(|k| !known.contains_key(*k) && *k != "host") {
        return Err(no(format!("{tool_name} has no argument {}; its arguments are {names}. {HINT}", json!(extra))));
    }
    for needed in tool.input["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if given.get(needed).is_none_or(|v| v.is_null() || v == "") {
            return Err(no(format!("{tool_name} needs {needed} (its arguments are {names}). {HINT}")));
        }
    }
    Ok(args.clone())
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
}
fn is_a(kind: &str, v: &Value) -> bool {
    match kind {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "number" => v.is_number(),
        "integer" => number(v).is_some_and(|n| n.fract() == 0.0),
        _ => true,
    }
}
/// What is wrong with a value, and where.
fn fault(schema: &Value, v: &Value, at: &str) -> Option<String> {
    let say = |what: String| Some(if at.is_empty() { what } else { format!("{at}: {what}") });
    if let Some(any) = schema["anyOf"].as_array() {
        let faults: Vec<String> = any.iter().map_while(|s| fault(s, v, at)).collect();
        if faults.len() < any.len() {
            return None;
        }
        // The one it was meant as says the most.
        return any.iter().position(|s| s["type"].as_str().is_some_and(|k| is_a(k, v))).and_then(|i| faults.get(i)).or(faults.first()).cloned();
    }
    if let Some(words) = schema["enum"].as_array()
        && !words.contains(v)
    {
        let words: Vec<String> = words.iter().map(Value::to_string).collect();
        return say(format!("expected {}, got {v}", words.join(" | ")));
    }
    if let Some(kind) = schema["type"].as_str().filter(|k| !is_a(k, v)) {
        return say(format!("expected {kind}, got {}", crate::platform::text::head(&v.to_string(), 80)));
    }
    let limit = |name: &str| schema[name].as_f64();
    let within = |size: Option<f64>, least: &str, most: &str, what: &str| {
        let size = size?;
        if let Some(least) = limit(least).filter(|l| size < *l) {
            return say(format!("expected {what} of at least {least}"));
        }
        limit(most).filter(|m| size > *m).and_then(|most| say(format!("expected {what} of at most {most}")))
    };
    let bad = within(number(v), "minimum", "maximum", "a value")
        .or_else(|| within(v.as_str().map(|s| s.encode_utf16().count() as f64), "minLength", "maxLength", "a length"))
        .or_else(|| within(v.as_array().map(|a| a.len() as f64), "minItems", "maxItems", "a number of items"));
    if bad.is_some() {
        return bad;
    }
    let below = |name: &str| if at.is_empty() { name.to_owned() } else { format!("{at}.{name}") };
    if let Some(list) = v.as_array().filter(|_| schema["items"].is_object()) {
        return list.iter().enumerate().find_map(|(i, x)| fault(&schema["items"], x, &below(&i.to_string())));
    }
    let map = v.as_object()?;
    for name in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !map.contains_key(name) {
            return say(format!("{name} is missing"));
        }
    }
    map.iter().find_map(|(name, x)| {
        let own = &schema["properties"][name];
        fault(if own.is_null() { &schema["additionalProperties"] } else { own }, x, &below(name))
    })
}

pub fn check(tool: &Tool, args: &Value) -> Told<()> {
    let mut schema = tool.input.clone();
    if tool.name == "wait" {
        // Its bounds are for the agent to know: a longer wait is cut to them.
        for bound in ["minimum", "maximum"] {
            schema["properties"]["seconds"].as_object_mut().map(|s| s.remove(bound));
        }
    }
    match fault(&schema, args, "") {
        Some(why) => Err(no(format!("{}'s arguments don't fit its schema: {why}", tool.name))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::find;

    #[test]
    fn arguments_are_held_to_what_a_tool_says() {
        let tool = find("huntaway", "send_to_task").unwrap();
        let said = |args: Value| check_names(tool, &args).and_then(|a| check(tool, &a)).map_err(|e| e.message);
        assert_eq!(said(json!({"task_id": "A-1", "message": "Hi", "host": "x"})), Ok(()));
        assert!(said(json!({"task_id": "A-1"})).unwrap_err().starts_with("send_to_task needs message (its arguments are message, profile, task_id)."));
        assert!(said(json!({"task_id": "A-1", "message": "Hi", "to": 1})).unwrap_err().starts_with("send_to_task has no argument \"to\";"));
        assert_eq!(said(json!({"task_id": 3, "message": "Hi"})), Err("send_to_task's arguments don't fit its schema: task_id: expected string, got 3".into()));
        assert_eq!(said(json!([])), Err("send_to_task's arguments must be an object".into()));
    }

    #[test]
    fn schemas_within_schemas() {
        let wait = find("huntaway", "wait").unwrap();
        assert_eq!(check(wait, &json!({"reason": "x", "seconds": 999_999, "last_seen": {"A-1": {"review": null}}, "pull_request": 7})), Ok(()));
        assert!(check(wait, &json!({"reason": "x", "last_seen": {"A-1": {"status": "nope"}}})).is_err());
        let field = find("huntaway", "get_task_field").unwrap();
        let why = check(field, &json!({"task_id": "A-1", "field": "x", "limit": 9000})).unwrap_err().message;
        assert_eq!(why, "get_task_field's arguments don't fit its schema: limit: expected a value of at most 4000");
    }
}
