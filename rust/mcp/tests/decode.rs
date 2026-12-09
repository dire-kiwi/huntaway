//! A tool's arguments are checked as the TypeScript's `toolHandler` decodes them, with Effect's messages:
//! `tests/fixtures/decode.json` is what Effect said of arguments `scripts/fixtures.mjs` made from each tool's schema.

use huntaway_mcp::params::{decode, params};
use serde_json::Value;

#[test]
fn every_recorded_case_gives_effects_message() {
    let cases: Vec<(String, String, Value, Option<String>)> =
        serde_json::from_str(include_str!("fixtures/decode.json")).expect("the cases");
    let mut wrong = Vec::new();
    for (server, tool, args, want) in &cases {
        let node = params(server, tool).unwrap_or_else(|| panic!("{server}/{tool}'s parameters"));
        let got = decode(node, args).err();
        if &got != want {
            wrong.push(format!(
                "{server}/{tool} {args}\n  want {want:?}\n  got  {got:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
