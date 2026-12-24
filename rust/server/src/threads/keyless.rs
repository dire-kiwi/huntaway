//! The answers to a quiz, which its thread must not show: what an agent gave a tool, or was given by one, without them.

use serde_json::{Value, json};

use super::store::text;

use crate::platform::json;

const UNKEPT: &str = "[the subject's record, with its answer keys: not kept in the thread]";
const RESULT: &str = "learning_get";

fn keyed(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "quiz_ask" | "quiz_prepare" => Some(&["expected", "check"]),
        "quiz_mark" => Some(&["expected"]),
        _ => None,
    }
}

/// Whether this tool call holds a quiz's answers.
pub fn holds(call: &Value) -> bool {
    let name = text(call, "name");
    matches!(call["server"].as_str(), None | Some("huntaway")) && (keyed(name).is_some() || name == RESULT)
}

fn input(name: &str, input: &mut Value) {
    if let (Some(keys), Some(fields)) = (keyed(name), input.as_object_mut()) {
        fields.retain(|k, _| !keys.contains(&k.as_str()));
    }
}

fn result(name: &str, content: &str) -> String {
    if name != RESULT {
        return content.to_owned();
    }
    let Ok(mut value) = json::from_str::<Value>(content) else { return UNKEPT.into() };
    match value.get_mut("questions").and_then(Value::as_array_mut) {
        Some(questions) if questions.iter().all(Value::is_object) => {
            for q in questions {
                q["expected"] = Value::Null;
                q["check"] = Value::Null;
            }
            value.to_string()
        }
        _ => UNKEPT.into(),
    }
}

/// A call or a patch of one, without the answers.
pub fn without(name: &str, fields: &mut Value) {
    if let Some(given) = fields.get_mut("input") {
        input(name, given);
    }
    if let Some(content) = fields["result"]["content"].as_str() {
        fields["result"]["content"] = json!(result(name, content));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_are_left_out() {
        let mut call = json!({"name": "quiz_ask", "server": "huntaway", "input": {"question": "1 + 1", "expected": "2", "check": "x"}});
        assert!(holds(&call));
        without("quiz_ask", &mut call);
        assert_eq!(call["input"], json!({"question": "1 + 1"}));
        assert_eq!(result(RESULT, "nothing of the sort"), UNKEPT);
        assert_eq!(result(RESULT, r#"{"questions":[{"expected":"2"}]}"#), r#"{"questions":[{"expected":null,"check":null}]}"#);
        assert!(!holds(&json!({"name": "quiz_ask", "server": "another"})));
    }
}
