//! Express against the TypeScript (`@a2ui/agent` 0.1): the same sources give the same first syntax error or the same
//! statements (`tests/fixtures/express_syntax.json`), and each block compiles to the same messages, or fails with the
//! same words (`tests/fixtures/express_blocks.json`). Both from `scripts/fixtures.mjs`, over `scripts/corpus.mjs`.

use huntaway_a2ui::express::compiler::statements_json;
use huntaway_a2ui::express::{Compiler, normalize_source, parse};
use huntaway_a2ui::{BASIC_CATALOG_ID, macros::DEFAULT_MACRO_CATALOG_ID};
use serde_json::{Value, json};

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_syntax_is_the_typescripts() {
    let cases = fixture(include_str!("fixtures/express_syntax.json"));
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        if normalize_source(source) != case["normalized"].as_str().unwrap() {
            failures.push(format!(
                "{source:?}: normalized {:?}, not {}",
                normalize_source(source),
                case["normalized"]
            ));
            continue;
        }
        let got = match parse(source) {
            Ok(statements) => json!({ "error": null, "statements": statements_json(&statements) }),
            Err(e) => {
                json!({ "error": { "line": e.line, "column": e.column, "message": e.message, "lexer": e.lexer }, "statements": null })
            }
        };
        let want = json!({ "error": case["error"], "statements": case["statements"] });
        if got != want {
            failures.push(format!("{source:?}:\n  rust: {got}\n  ts:   {want}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.as_array().unwrap().len(),
        failures.join("\n")
    );
}

#[test]
fn each_block_compiles_as_the_typescripts() {
    let cases = fixture(include_str!("fixtures/express_blocks.json"));
    let compiler = Compiler::new(&[BASIC_CATALOG_ID, DEFAULT_MACRO_CATALOG_ID]);
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        let got = match compiler.compile(source, "reply-block-0") {
            Ok(messages) => json!({ "messages": messages }),
            Err(e) => json!({ "error": e }),
        };
        if got != case["compiled"] {
            failures.push(format!(
                "{source:?}:\n  rust: {got}\n  ts:   {}",
                case["compiled"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.as_array().unwrap().len(),
        failures.join("\n")
    );
}

fn check_json(r: &huntaway_a2ui::thread::CheckResult) -> Value {
    serde_json::to_value(r).unwrap()
}

#[test]
fn check_is_the_typescripts_for_each_block() {
    use huntaway_a2ui::thread::{ThreadSurfaces, check};
    let cases = fixture(include_str!("fixtures/express_blocks.json"));
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        let board = check_json(&check(source, ThreadSurfaces::board(), &[]));
        if board != case["check"] {
            failures.push(format!(
                "{source:?} (board):\n  rust: {board}\n  ts:   {}",
                case["check"]
            ));
        }
        let basic = check_json(&check(source, ThreadSurfaces::basic(), &[]));
        if basic != case["checkBasic"] {
            failures.push(format!(
                "{source:?} (basic):\n  rust: {basic}\n  ts:   {}",
                case["checkBasic"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn check_is_the_typescripts_for_each_thread() {
    use huntaway_a2ui::thread::board_check;
    let cases = fixture(include_str!("fixtures/express_threads.json"));
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let before: Vec<String> = serde_json::from_value(case["before"].clone()).unwrap();
        let got = check_json(&board_check(text, &before));
        if got != case["check"] {
            failures.push(format!(
                "{text:?} after {before:?}:\n  rust: {got}\n  ts:   {}",
                case["check"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Broken variants of the corpus's blocks (`mutations` in scripts/corpus.mjs): the same first syntax error, and the
/// same answer from check().
#[test]
fn mutated_blocks_fail_as_the_typescripts() {
    use huntaway_a2ui::thread::board_check;
    let cases = fixture(include_str!("fixtures/express_mutations.json"));
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        let got = match parse(source) {
            Ok(statements) => json!({ "error": null, "statements": statements_json(&statements) }),
            Err(e) => {
                json!({ "error": { "line": e.line, "column": e.column, "message": e.message, "lexer": e.lexer }, "statements": null })
            }
        };
        let want = json!({ "error": case["error"], "statements": case["statements"] });
        if got != want {
            failures.push(format!(
                "{source:?} (syntax):\n  rust: {got}\n  ts:   {want}"
            ));
        }
        let checked = check_json(&board_check(source, &[]));
        if checked != case["check"] {
            failures.push(format!(
                "{source:?} (check):\n  rust: {checked}\n  ts:   {}",
                case["check"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.as_array().unwrap().len() * 2,
        failures.join("\n")
    );
}
