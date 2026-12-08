//! Learning (packages/contracts/src/learning.ts; HE-125, docs/plan/16-learning.md): what is worked out of a question's
//! kind, a quiz card in a thread's request, and the learning tools' calls a thread keeps without their answer keys. The
//! types and constants (`QuizCard`, `QUIZ_METADATA`, `APPLIED_KINDS`, `KEYLESS_BRIEF`…) are generated.

use serde_json::{Map, Value};

use crate::contracts::{
    APPLIED_KINDS, KEYLESS_BRIEF, QUIZ_METADATA, QuestionKind, QuizCard, ThreadMetadata,
};

/// Whether a question's kind is an applied one (`predict`, `fix`, `write`): checked by running something.
pub fn is_applied(kind: QuestionKind) -> bool {
    APPLIED_KINDS.contains(&kind.as_str())
}

// ---- the question card -----------------------------------------------------------------------------------------

/// The quiz card a request's metadata holds (`metadata[QUIZ_METADATA]`), if it is one.
pub fn quiz_card_of(metadata: Option<&ThreadMetadata>) -> Option<QuizCard> {
    let card = metadata?.get(QUIZ_METADATA)?;
    // serde reads a missing `Option` as `None`; the schema's `NullOr` fields must be there.
    let present = |key: &str| card.get(key).is_some();
    if !(present("options") && present("starter") && present("language")) {
        return None;
    }
    serde_json::from_value(card.clone()).ok()
}

// ---- the answer key in a thread ----------------------------------------------------------------------------------

/// HE-128: the learning tools' arguments that are an answer key (`quiz_ask`'s `expected` and `check`, `quiz_mark`'s
/// corrected `expected`, and HE-134's `quiz_prepare`'s, a builder's question handed to the board). A thread keeps the
/// agent's calls of them without these, so what a client is sent of a thread never holds an open question's answer.
fn keyed_arguments(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "quiz_ask" => Some(&["expected", "check"]),
        // HE-134: a question the subject's builder hands to the board.
        "quiz_prepare" => Some(&["expected", "check"]),
        "quiz_mark" => Some(&["expected"]),
        _ => None,
    }
}

/// The learning tool whose result lists questions with their answer keys.
const KEYED_RESULT: &str = "learning_get";

/// Whether a tool call (its name and server, as a thread keeps them) is one of the learning tools that hold an answer
/// key.
pub fn holds_answer_key(name: &str, server: Option<&str>) -> bool {
    matches!(server, None | Some("huntaway"))
        && (keyed_arguments(name).is_some() || name == KEYED_RESULT)
}

/// A learning tool's input without its answer key (any other's as it is, and one that isn't an object).
pub fn keyless_input(name: &str, input: &Value) -> Value {
    match (keyed_arguments(name), input) {
        (Some(keyed), Value::Object(o)) => Value::Object(
            o.iter()
                .filter(|(k, _)| !keyed.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        _ => input.clone(),
    }
}

/// `learning_get`'s result text with its questions' `expected` and `check` null, written as `JSON.stringify` writes it
/// (any other tool's as it is). One that can't be read (cut short, say) is [`KEYLESS_BRIEF`].
pub fn keyless_result(name: &str, content: &str) -> String {
    if name != KEYED_RESULT {
        return content.to_owned();
    }
    let Ok(Value::Object(mut value)) = crate::json_text::from_str::<Value>(content) else {
        return KEYLESS_BRIEF.to_owned();
    };
    let Some(Value::Array(questions)) = value.get_mut("questions") else {
        return KEYLESS_BRIEF.to_owned();
    };
    if !questions.iter().all(Value::is_object) {
        return KEYLESS_BRIEF.to_owned();
    }
    for q in questions.iter_mut() {
        if let Value::Object(q) = q {
            q.insert("expected".into(), Value::Null);
            q.insert("check".into(), Value::Null);
        }
    }
    let mut out = String::new();
    js_stringify(&Value::Object(value), &mut out);
    out
}

/// `JSON.stringify(value)` of a value `JSON.parse` gave: numbers as JavaScript writes them, and an object's array-index
/// keys (`"0"`, `"12"`) first, in increasing order, as JavaScript keeps an object's keys.
fn js_stringify(value: &Value, out: &mut String) {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => {
            out.push_str(&serde_json::to_string(value).expect("JSON of a JSON value"));
        }
        Value::Number(n) => out.push_str(&crate::json::js_number::text(
            n.as_f64().unwrap_or(f64::NAN),
        )),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                js_stringify(item, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, v)) in js_key_order(o).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).expect("JSON of a string"));
                out.push(':');
                js_stringify(v, out);
            }
            out.push('}');
        }
    }
}

/// An object's entries in JavaScript's order: array indices (canonical whole numbers below 2³² − 1) first, by value,
/// then the rest as they came.
fn js_key_order(o: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let index = |k: &str| -> Option<u32> {
        let n: u32 = k.parse().ok()?;
        (n != u32::MAX && n.to_string() == k).then_some(n)
    };
    let mut indices: Vec<(u32, (&String, &Value))> = o
        .iter()
        .filter_map(|e| index(e.0).map(|n| (n, e)))
        .collect();
    indices.sort_by_key(|(n, _)| *n);
    indices
        .into_iter()
        .map(|(_, e)| e)
        .chain(o.iter().filter(|(k, _)| index(k).is_none()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn applied_kinds() {
        let applied: Vec<QuestionKind> = QuestionKind::ALL
            .into_iter()
            .filter(|k| is_applied(*k))
            .collect();
        assert_eq!(
            applied,
            [
                QuestionKind::Predict,
                QuestionKind::Fix,
                QuestionKind::Write
            ]
        );
    }

    fn metadata(v: Value) -> ThreadMetadata {
        serde_json::from_value(v).unwrap()
    }

    fn card() -> Value {
        json!({
            "subject_id": "s-1",
            "question_id": "q-1",
            "number": 3,
            "kind": "pick",
            "objectives": ["O1"],
            "final": false,
            "options": ["a", "b"],
            "starter": null,
            "language": null,
        })
    }

    #[test]
    fn a_quiz_card_is_the_requests_metadata_quiz() {
        let m = metadata(json!({ "quiz": card(), "other": 1 }));
        let c = quiz_card_of(Some(&m)).expect("a card");
        assert_eq!(
            (c.number, c.kind, c.r#final),
            (3, QuestionKind::Pick, false)
        );
        assert_eq!(c.options, Some(vec!["a".to_string(), "b".to_string()]));
        assert_eq!(c.hint, None);
        let mut hinted = card();
        hinted["hint"] = json!("Look at the timer");
        let m = metadata(json!({ "quiz": hinted }));
        assert_eq!(
            quiz_card_of(Some(&m)).and_then(|c| c.hint).as_deref(),
            Some("Look at the timer")
        );

        assert_eq!(quiz_card_of(None), None);
        assert_eq!(quiz_card_of(Some(&metadata(json!({})))), None);
        assert_eq!(
            quiz_card_of(Some(&metadata(json!({ "quiz": "card" })))),
            None
        );
        for (key, bad) in [
            ("kind", json!("guess")),
            ("number", json!(1.5)),
            ("final", json!(null)),
        ] {
            let mut c = card();
            c[key] = bad;
            assert_eq!(
                quiz_card_of(Some(&metadata(json!({ "quiz": c })))),
                None,
                "{key}"
            );
        }
        for key in ["options", "starter", "language", "subject_id"] {
            let mut c = card();
            c.as_object_mut().unwrap().remove(key);
            assert_eq!(
                quiz_card_of(Some(&metadata(json!({ "quiz": c })))),
                None,
                "without {key}"
            );
        }
    }

    #[test]
    fn the_learning_tools_that_hold_an_answer_key() {
        for name in ["quiz_ask", "quiz_prepare", "quiz_mark", "learning_get"] {
            assert!(holds_answer_key(name, None), "{name}");
            assert!(holds_answer_key(name, Some("huntaway")), "{name}");
            assert!(!holds_answer_key(name, Some("other")), "{name}");
        }
        for name in ["quiz_hint", "Bash", "learning_set", ""] {
            assert!(!holds_answer_key(name, None), "{name}");
        }
    }

    #[test]
    fn inputs_without_their_answer_keys() {
        let ask = json!({ "question": "Why?", "expected": "Because", "kind": "explain", "check": "run it" });
        assert_eq!(
            keyless_input("quiz_ask", &ask),
            json!({ "question": "Why?", "kind": "explain" })
        );
        assert_eq!(
            serde_json::to_string(&keyless_input("quiz_prepare", &ask)).unwrap(),
            r#"{"question":"Why?","kind":"explain"}"#
        );
        assert_eq!(
            keyless_input("quiz_mark", &ask),
            json!({ "question": "Why?", "kind": "explain", "check": "run it" })
        );
        assert_eq!(keyless_input("learning_get", &ask), ask);
        assert_eq!(keyless_input("Bash", &ask), ask);
        for other in [
            json!(["expected"]),
            json!("expected"),
            json!(null),
            json!(3),
        ] {
            assert_eq!(keyless_input("quiz_ask", &other), other);
        }
    }

    #[test]
    fn learning_gets_result_without_its_answer_keys() {
        assert_eq!(keyless_result("quiz_ask", "not json"), "not json");
        let brief = r#"{ "subject": {"id": "s"}, "questions": [ {"id": "q-1", "expected": "x", "check": "y", "n": 1.0},
            {"id": "q-2", "w": 1e2, "big": 12345678901234567890} ], "at": 0.5 }"#;
        assert_eq!(
            keyless_result("learning_get", brief),
            r#"{"subject":{"id":"s"},"questions":[{"id":"q-1","expected":null,"check":null,"n":1},{"id":"q-2","w":100,"big":12345678901234567000,"expected":null,"check":null}],"at":0.5}"#
        );
        assert_eq!(
            keyless_result("learning_get", r#"{"questions":[]}"#),
            r#"{"questions":[]}"#
        );
        // JavaScript's objects keep their array-index keys first.
        assert_eq!(
            keyless_result(
                "learning_get",
                r#"{"b":1,"questions":[{"2":0,"x":0,"1":0}],"10":2,"9":3,"01":4}"#
            ),
            r#"{"9":3,"10":2,"b":1,"questions":[{"1":0,"2":0,"x":0,"expected":null,"check":null}],"01":4}"#
        );
        assert_eq!(
            keyless_result(
                "learning_get",
                r#"{"questions":[],"s":"\u001F\u2028é\/\"\\\n"}"#
            ),
            "{\"questions\":[],\"s\":\"\\u001f\u{2028}é/\\\"\\\\\\n\"}"
        );
        for unreadable in [
            r#"{"questions":[{"id":"q-1","expected":"#,
            r#"{"subject":{}}"#,
            r#"{"questions":{}}"#,
            r#"{"questions":[{}, null]}"#,
            r#"{"questions":[[]]}"#,
            r#"[{"questions":[]}]"#,
            "null",
            "",
        ] {
            assert_eq!(
                keyless_result("learning_get", unreadable),
                KEYLESS_BRIEF,
                "{unreadable}"
            );
        }
    }
}
