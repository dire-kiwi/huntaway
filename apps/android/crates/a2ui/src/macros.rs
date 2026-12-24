//! The board's macros made of basic components (`board.ts`): what an agent writes as `Choice` and `Confirm`.

use serde_json::{Map, Value, json};

use crate::catalog::{BASIC, MACROS, VERSION};

/// Where a `Choice` keeps what is picked.
const PICKS: &str = "/choice";

/// A block's messages as they are drawn. A `Choice` drawn again on a surface starts without the picks of the one before.
pub fn lowered(messages: &[Value]) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    for message in messages {
        let body = &message["updateComponents"];
        let redraws = body["components"].as_array().is_some_and(|c| c.iter().any(|c| c["component"] == "Choice"));
        let reset = json!({ "version": VERSION, "updateDataModel": { "surfaceId": body["surfaceId"], "path": PICKS } });
        if redraws && !out.contains(&reset) {
            out.push(reset);
        }
    }
    for message in messages {
        let mut message = message.clone();
        for key in ["createSurface", "updateComponents"] {
            if let Some(components) = message.get_mut(key).and_then(|b| b.get_mut("components")).and_then(Value::as_array_mut) {
                let mut made = Vec::with_capacity(components.len());
                for component in components.drain(..) {
                    match component["component"].as_str() {
                        Some("Choice") if component["catalogId"] == MACROS => made.extend(choice(&component)?),
                        Some("Confirm") if component["catalogId"] == MACROS => made.extend(confirm(&component)?),
                        _ => made.push(component),
                    }
                }
                *components = made;
            }
        }
        out.push(message);
    }
    Ok(out)
}

fn basic(component: &str, id: &str, props: Value) -> Value {
    let mut out = Map::new();
    out.insert("component".into(), json!(component));
    out.insert("id".into(), json!(id));
    if let Value::Object(props) = props {
        out.extend(props);
    }
    out.insert("catalogId".into(), json!(BASIC));
    Value::Object(out)
}

fn card(from: &Value, id: &str, child: &str) -> Value {
    let mut card = basic("Card", id, json!({ "child": child }));
    for key in ["accessibility", "checks", "metadata"] {
        if !from[key].is_null() {
            card[key] = from[key].clone();
        }
    }
    card
}

fn is_dynamic(value: &Value) -> bool {
    value.is_string() || value["@path"].is_string() || value["@call"].is_string()
}

fn text<'a>(component: &'a Value, macro_: &str, key: &str, or: &'a str) -> Result<&'a str, String> {
    match &component[key] {
        Value::Null => Ok(or),
        Value::String(text) => Ok(text),
        _ => Err(format!("{macro_} '{key}' must be a string.")),
    }
}

fn choice(c: &Value) -> Result<Vec<Value>, String> {
    if !is_dynamic(&c["question"]) {
        return Err("Choice requires a string or dynamic 'question'.".to_string());
    }
    let given = c["options"].as_array().ok_or("Choice requires an 'options' array.")?;
    if !given.iter().all(|o| is_dynamic(&o["label"]) && o["value"].is_string()) {
        return Err("Choice options must be {label, value} objects.".to_string());
    }
    let options: Vec<Value> = given.iter().map(|o| json!({ "label": o["label"], "value": o["value"] })).collect();
    let event = text(c, "Choice", "event", "choose")?;
    let button = text(c, "Choice", "button", "Choose")?;
    let multiple = match &c["multiple"] {
        Value::Null => false,
        Value::Bool(on) => *on,
        _ => return Err("Choice 'multiple' must be a boolean.".to_string()),
    };
    let named = c["id"].as_str().filter(|id| !id.is_empty());
    let id = named.unwrap_or("root");
    let key: String = named.unwrap_or(event).chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    let picked = json!({ "@path": format!("{PICKS}/{key}") });
    let short = options.len() <= 4 && options.iter().all(|o| o["label"].as_str().is_none_or(|l| l.encode_utf16().count() <= 24));
    let of = |kind: &str| format!("{id}__{kind}");
    let (question, picker, label) = (of("text_1"), of("choicepicker_1"), of("text_2"));
    let (press, row, column) = (of("button_1"), of("row_1"), of("column_1"));
    let required = json!({ "@call": "required", "args": { "value": picked }, "catalogId": BASIC });
    Ok(vec![
        basic("Text", &question, json!({ "text": c["question"], "variant": "body" })),
        basic(
            "ChoicePicker",
            &picker,
            json!({
                "variant": if multiple { "multipleSelection" } else { "mutuallyExclusive" },
                "options": options,
                "value": picked,
                "displayStyle": if short { "chips" } else { "checkbox" },
                "filterable": false,
            }),
        ),
        basic("Text", &label, json!({ "text": button, "variant": "body" })),
        basic(
            "Button",
            &press,
            json!({
                "child": label,
                "variant": "primary",
                "action": { "event": { "name": event, "context": { "choice": picked } } },
                "checks": [{ "condition": required, "message": "Pick an option first." }],
            }),
        ),
        basic("Row", &row, json!({ "children": [press], "justify": "end", "align": "stretch" })),
        basic("Column", &column, json!({ "children": [question, picker, row], "justify": "start", "align": "stretch" })),
        card(c, id, &column),
    ])
}

fn confirm(c: &Value) -> Result<Vec<Value>, String> {
    if !is_dynamic(&c["title"]) {
        return Err("Confirm requires a string or dynamic 'title'.".to_string());
    }
    let detail = Some(&c["detail"]).filter(|d| !d.is_null());
    if detail.is_some_and(|d| !is_dynamic(d)) {
        return Err("Confirm 'detail' must be a string or dynamic string.".to_string());
    }
    let go = text(c, "Confirm", "confirm", "Go ahead")?;
    let cancel = text(c, "Confirm", "cancel", "Cancel")?;
    let event = text(c, "Confirm", "event", "confirm")?;
    let id = c["id"].as_str().filter(|id| !id.is_empty()).unwrap_or("root");
    let of = |kind: &str| format!("{id}__{kind}");
    let more = usize::from(detail.is_some());
    let (title, about) = (of("text_1"), of("text_2"));
    let (no, yes) = (of(&format!("text_{}", 2 + more)), of(&format!("text_{}", 3 + more)));
    let (first, second, row, column) = (of("button_1"), of("button_2"), of("row_1"), of("column_1"));
    let sends = |confirmed: bool| json!({ "event": { "name": event, "context": { "confirmed": confirmed } } });
    let mut out = vec![basic("Text", &title, json!({ "text": c["title"], "variant": "body" }))];
    let mut children = vec![title];
    if let Some(detail) = detail {
        out.push(basic("Text", &about, json!({ "text": detail, "variant": "caption" })));
        children.push(about);
    }
    children.push(row.clone());
    out.extend([
        basic("Text", &no, json!({ "text": cancel, "variant": "body" })),
        basic("Button", &first, json!({ "child": no, "variant": "default", "action": sends(false) })),
        basic("Text", &yes, json!({ "text": go, "variant": "body" })),
        basic("Button", &second, json!({ "child": yes, "variant": "primary", "action": sends(true) })),
        basic("Row", &row, json!({ "children": [first, second], "justify": "end", "align": "stretch" })),
        basic("Column", &column, json!({ "children": children, "justify": "start", "align": "stretch" })),
        card(c, id, &column),
    ]);
    Ok(out)
}
