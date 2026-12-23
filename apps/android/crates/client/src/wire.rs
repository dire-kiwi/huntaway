//! Effect RPC's messages as NDJSON (effect/src/rpc/RpcMessage.ts), read leniently: what a newer or older host sends
//! differently is skipped, never fatal.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::CallError;

/// What versions of the protocol this client speaks (`PROTOCOL` in packages/contracts/src/capabilities.ts).
pub(crate) const PROTOCOL: i64 = 1;

pub(crate) fn request(id: u64, method: &str, payload: &Value, token: &str) -> String {
    let headers = if token.is_empty() { json!([]) } else { json!([["authorization", format!("Bearer {token}")]]) };
    json!({ "_tag": "Request", "id": id, "tag": method, "payload": payload, "headers": headers }).to_string() + "\n"
}

pub(crate) fn ack(id: u64) -> String {
    json!({ "_tag": "Ack", "requestId": id }).to_string() + "\n"
}

pub(crate) fn interrupt(id: u64) -> String {
    json!({ "_tag": "Interrupt", "requestId": id }).to_string() + "\n"
}

pub(crate) fn ping() -> String {
    "{\"_tag\":\"Ping\"}\n".into()
}

/// The whole lines of `buffer`, read and taken out of it.
pub(crate) fn lines(buffer: &mut Vec<u8>) -> Vec<Value> {
    let Some(end) = buffer.iter().rposition(|b| *b == b'\n') else { return Vec::new() };
    let rest = buffer.split_off(end + 1);
    let whole = std::mem::replace(buffer, rest);
    whole.split(|b| *b == b'\n').filter(|line| !line.is_empty()).filter_map(parse).collect()
}

fn parse(line: &[u8]) -> Option<Value> {
    // JavaScript cuts text by UTF-16 units, so an emoji can arrive as half a pair, which is no character to Rust.
    serde_json::from_slice(line).ok().or_else(|| serde_json::from_str(&without_half_pairs(std::str::from_utf8(line).ok()?)).ok())
}

/// `json` with every `\uXXXX` that is half a surrogate pair made U+FFFD, which is one UTF-16 unit too.
fn without_half_pairs(json: &str) -> String {
    let unit = |at: usize| -> Option<u32> {
        let hex = json.get(at..at + 6)?.strip_prefix("\\u")?;
        u32::from_str_radix(hex, 16).ok()
    };
    let mut out = String::with_capacity(json.len());
    let mut at = 0;
    while let Some(next) = json[at..].find('\\') {
        out.push_str(&json[at..at + next]);
        at += next;
        let len = match (unit(at), unit(at + 6)) {
            (Some(0xd800..=0xdbff), Some(0xdc00..=0xdfff)) => 12,
            (Some(0xd800..=0xdfff), _) => {
                out.push_str("\\ufffd");
                at += 6;
                continue;
            }
            (Some(_), _) => 6,
            // An escape is one more character, which may be a backslash.
            (None, _) => 1 + json[at + 1..].chars().next().map_or(0, char::len_utf8),
        };
        out.push_str(&json[at..at + len]);
        at += len;
    }
    out + &json[at..]
}

/// Reads a `T` whose fields all have defaults, leaving out the ones that don't fit it.
pub(crate) fn lenient<T: DeserializeOwned + Default>(value: &Value) -> T {
    if let Ok(whole) = T::deserialize(value) {
        return whole;
    }
    let fits = |k: &str, v: &Value| !v.is_null() && T::deserialize(&json!({ k: v })).is_ok();
    let fields: Map<String, Value> = value.as_object().into_iter().flatten().filter(|(k, v)| fits(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    T::deserialize(&Value::Object(fields)).unwrap_or_default()
}

/// `item` with the fields of `patch` in place of its own; a null takes a field away. Its id and type stay.
pub(crate) fn patched<T: Clone + Default + Serialize + DeserializeOwned>(item: &T, patch: &Map<String, Value>) -> T {
    let Ok(Value::Object(mut fields)) = serde_json::to_value(item) else { return item.clone() };
    for (k, v) in patch.iter().filter(|(k, _)| *k != "id" && *k != "type" && *k != "host_id") {
        if v.is_null() {
            fields.remove(k);
        } else {
            fields.insert(k.clone(), v.clone());
        }
    }
    lenient(&Value::Object(fields))
}

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn number(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

/// What a call's `Exit` answers: its value, or why not in words for the person.
pub(crate) fn exit(exit: &mut Value) -> Result<Value, CallError> {
    if text(exit, "_tag") == "Success" {
        return Ok(exit.get_mut("value").map(Value::take).unwrap_or_default());
    }
    let causes = exit.get("cause").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let of = |tag: &str| causes.iter().find(|c| text(c, "_tag") == tag);
    if let Some(error) = of("Fail").and_then(|c| c.get("error")) {
        return Err(error_of(error));
    }
    let Some(defect) = of("Die").and_then(|c| c.get("defect")) else {
        return Err(CallError { tag: "Interrupted".into(), text: "The host stopped that call.".into() });
    };
    let said = defect.as_str().unwrap_or_else(|| text(defect, "message"));
    Err(if said.starts_with("Unknown request tag") {
        CallError { tag: "Unavailable".into(), text: "This host needs an update.".into() }
    } else {
        CallError { tag: "Defect".into(), text: if said.is_empty() { "Something went wrong on the host.".into() } else { said.into() } }
    })
}

/// A tagged error in words, as `errorText` in apps/mobile/src/state/core.ts.
fn error_of(e: &Value) -> CallError {
    let get = |key: &str| Some(text(e, key)).filter(|t| !t.is_empty());
    let (what, reason, detail) = (get("what"), get("reason"), get("detail"));
    let tag = get("_tag").unwrap_or("Error");
    let text = match tag {
        "NotFound" => format!("No {}{} here.", what.unwrap_or("such thing"), get("id").map(|id| format!(" {id}")).unwrap_or_default()),
        "Invalid" => match get("field") {
            Some(field) => format!("{field}: {}", reason.unwrap_or("not valid")),
            None => reason.unwrap_or("Not valid.").into(),
        },
        "Conflict" => detail.or(reason).unwrap_or("It conflicts with the board as it is now.").into(),
        "Unavailable" => {
            let mut chars = what.unwrap_or("").chars();
            let what = chars.next().map(|c| format!("{}{}: ", c.to_uppercase(), chars.as_str())).unwrap_or_default();
            format!("{what}{}", reason.unwrap_or("not available"))
        }
        "Unauthorized" => "The board turned this token down.".into(),
        "Forbidden" => "This token may not do that.".into(),
        "HostOffline" => format!("{} is offline.", get("host_name").unwrap_or("That host")),
        _ => get("message").or(reason).or(detail).unwrap_or(tag).into(),
    };
    CallError { tag: tag.into(), text }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Status, Task};

    #[test]
    fn frames_requests_with_the_token_in_each() {
        let sent: Value = serde_json::from_str(request(7, "host.info", &Value::Null, "abc").trim_end()).unwrap();
        assert_eq!(sent, json!({ "_tag": "Request", "id": 7, "tag": "host.info", "payload": null, "headers": [["authorization", "Bearer abc"]] }));
        assert!(request(1, "host.info", &Value::Null, "").contains("\"headers\":[]"));
    }

    /// See serde_json in Cargo.toml.
    #[test]
    fn writes_floats_under_cranelift() {
        let sent = request(1, "tasks.update", &json!([1.5, 0.1, -3e-7, 1234567.891234, 2.0 / 3.0]), "");
        assert!(sent.contains("[1.5,0.1,-3e-7,1234567.891234,0.6666666666666666]"), "{sent}");
    }

    #[test]
    fn takes_whole_lines_and_keeps_the_rest() {
        let mut buffer = b"{\"a\":1}\n\nnot json\n{\"b\":".to_vec();
        assert_eq!(lines(&mut buffer), [json!({ "a": 1 })]);
        assert!(lines(&mut buffer).is_empty());
        buffer.extend_from_slice(b"2}\n");
        assert_eq!(lines(&mut buffer), [json!({ "b": 2 })]);
        assert!(buffer.is_empty());
    }

    #[test]
    fn reads_text_cut_in_the_middle_of_an_emoji() {
        let read = |json: &str| parse(json.as_bytes()).unwrap().as_str().unwrap().to_owned();
        assert_eq!(read(r#""a\ud83d""#), "a\u{fffd}");
        assert_eq!(read(r#""\ude00 b\n""#), "\u{fffd} b\n");
        assert_eq!(read(r#""\ud83d\ude00\ud83d é""#), "😀\u{fffd} é");
        assert_eq!(read(r#""\\ud83d \ud83d""#), "\\ud83d \u{fffd}");
        assert_eq!(read(r#""\ud83dé""#), "\u{fffd}é");
        assert!(parse(br#""\"#).is_none());
    }

    #[test]
    fn keeps_what_it_can_read_of_a_task() {
        let task: Task = lenient(&json!({
            "id": "t", "title": "Fine", "status": "someday", "position": "high", "description": null, "running": true, "new_field": [1]
        }));
        assert_eq!((task.id.as_str(), task.title.as_str(), task.status, task.running), ("t", "Fine", Status::Backlog, true));
        assert_eq!(lenient::<Task>(&json!("what")), Task::default());
    }

    #[test]
    fn patches_fields_and_clears_nulls() {
        let task = Task { id: "t".into(), title: "A".into(), pr_url: Some("x".into()), position: 1.5, ..Task::default() };
        let patch = json!({ "id": "other", "status": "done", "pr_url": null, "fanout_id": true });
        let next = patched(&task, patch.as_object().unwrap());
        assert_eq!(next, Task { status: Status::Done, pr_url: None, ..task });
    }

    #[test]
    fn says_errors_in_words() {
        let fail = |error: Value| exit(&mut json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })).unwrap_err().text;
        assert_eq!(fail(json!({ "_tag": "NotFound", "what": "task", "id": "t1" })), "No task t1 here.");
        assert_eq!(fail(json!({ "_tag": "Invalid", "field": "title", "reason": "is empty" })), "title: is empty");
        assert_eq!(fail(json!({ "_tag": "Conflict", "reason": "merging", "detail": "It is merging." })), "It is merging.");
        assert_eq!(fail(json!({ "_tag": "Unavailable", "what": "agent", "reason": "off" })), "Agent: off");
        assert_eq!(fail(json!({ "_tag": "Unauthorized" })), "The board turned this token down.");
        assert_eq!(fail(json!({ "_tag": "PluginFailed", "plugin": "docs", "reason": "invalid", "message": "No such page" })), "No such page");
        assert_eq!(fail(json!({ "_tag": "Odd" })), "Odd");
        let die = |defect: Value| exit(&mut json!({ "_tag": "Failure", "cause": [{ "_tag": "Die", "defect": defect }] })).unwrap_err();
        assert_eq!(die(json!("Unknown request tag: x.y")).tag, "Unavailable");
        assert_eq!(die(json!({ "name": "Error", "message": "boom" })).text, "boom");
        assert_eq!(exit(&mut json!({ "_tag": "Success", "value": 3 })), Ok(json!(3)));
        assert!(exit(&mut json!("nonsense")).is_err());
    }
}
