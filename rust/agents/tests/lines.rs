//! `decode_line` against what the TypeScript's `decodeLine` made of the same lines (lines.test.ts's cases and every
//! line of the 22 recorded Claude sessions; tests/fixtures/lines.json): each line as decoded, as JSON text, or the
//! same reason to skip it.

mod common;

use std::collections::BTreeMap;

use common::{fixture, same};
use huntaway_agents::claude::lines::{LineProblem, decode_line};
use serde_json::Value;

fn check(case: &Value) {
    let raw = case["raw"].as_str().unwrap();
    match (decode_line(raw), case.get("line")) {
        (Ok(line), Some(want)) => same(&line, want, raw),
        (Err(problem), None) => {
            let mut ours = serde_json::to_value(&problem).unwrap();
            ours.as_object_mut().unwrap().shift_remove("issue");
            same(&ours, &case["problem"], raw);
        }
        (got, _) => panic!("{raw}\n ours: {got:?}\ntheirs: {case}"),
    }
}

#[test]
fn the_typescripts_cases_decode_alike() {
    let f = fixture("lines.json");
    for case in f["cases"].as_array().unwrap() {
        check(case);
    }
}

#[test]
fn every_recorded_line_decodes_alike_but_those_it_means_to_skip() {
    let f = fixture("lines.json");
    let mut problems = BTreeMap::<String, usize>::new();
    let mut decoded = 0;
    for case in f["recorded"].as_array().unwrap() {
        check(case);
        match decode_line(case["raw"].as_str().unwrap()) {
            Ok(_) => decoded += 1,
            Err(p) => {
                let key = match &p {
                    LineProblem::Ignored { r#type, subtype } => {
                        format!("Ignored:{}/{}", r#type, subtype.as_deref().unwrap_or(""))
                    }
                    LineProblem::Unknown { r#type, subtype } => {
                        format!("Unknown:{}/{}", r#type, subtype.as_deref().unwrap_or(""))
                    }
                    LineProblem::Malformed { r#type, issue, .. } => panic!("{type}: {issue}"),
                    LineProblem::NotJson => "NotJson".into(),
                    LineProblem::Codex => "Codex".into(),
                };
                *problems.entry(key).or_default() += 1;
            }
        }
    }
    let want: BTreeMap<String, usize> = [
        ("Ignored:system/status", 56),
        ("Ignored:system/hook_started", 2),
        ("Ignored:system/hook_response", 2),
        ("Ignored:system/api_retry", 2),
        ("Ignored:system/thinking_tokens", 11),
        ("Unknown:future_message/", 1),
        ("NotJson", 1),
    ]
    .into_iter()
    .map(|(k, n)| (k.to_owned(), n))
    .collect();
    assert_eq!(problems, want);
    assert_eq!(decoded, 848);
}
