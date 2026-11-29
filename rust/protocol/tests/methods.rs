//! The RPC catalog against the TypeScript's: every method of packages/contracts/src/rpc, as scripts/gen.mjs read it
//! from the groups' runtime values into tests/fixtures/methods.json, has a Rust method with the same tag, group, scope,
//! stream-ness and error tags, in the same order; and the Rust table has nothing else.

use huntaway_protocol::rpc::{self, Method};
use serde_json::Value;

#[test]
fn every_typescript_method_has_a_rust_one() {
    let ts: Vec<Value> = serde_json::from_str(include_str!("fixtures/methods.json")).unwrap();
    let rust: Vec<_> = rpc::all().collect();
    let mut problems = vec![];
    for m in &ts {
        let tag = m["tag"].as_str().unwrap();
        let Some(r) = rpc::find(tag) else {
            problems.push(format!("{tag}: no Rust method"));
            continue;
        };
        let scope = r.scope.map(|s| s.as_str());
        if m["scope"].as_str() != scope {
            problems.push(format!(
                "{tag}: scope {:?} in TS, {scope:?} in Rust",
                m["scope"]
            ));
        }
        if m["group"].as_str() != Some(r.group) {
            problems.push(format!(
                "{tag}: group {} in TS, {} in Rust",
                m["group"], r.group
            ));
        }
        if m["stream"].as_bool() != Some(r.stream) {
            problems.push(format!(
                "{tag}: stream {} in TS, {} in Rust",
                m["stream"], r.stream
            ));
        }
        if m["auth"].as_bool() != Some(r.auth) {
            problems.push(format!(
                "{tag}: auth {} in TS, {} in Rust",
                m["auth"], r.auth
            ));
        }
        let errors: Vec<&str> = m["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.as_str().unwrap())
            .collect();
        if errors != r.errors {
            problems.push(format!(
                "{tag}: errors {errors:?} in TS, {:?} in Rust",
                r.errors
            ));
        }
    }
    for r in &rust {
        if !ts.iter().any(|m| m["tag"] == r.tag) {
            problems.push(format!("{}: in Rust, not in TS", r.tag));
        }
    }
    let order: Vec<&str> = ts.iter().map(|m| m["tag"].as_str().unwrap()).collect();
    let rust_order: Vec<&str> = rust.iter().map(|m| m.tag).collect();
    if problems.is_empty() && order != rust_order {
        problems.push("the methods are in another order".into());
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert_eq!(ts.len(), 248);
}

#[test]
fn every_error_tag_is_an_rpc_error() {
    for m in rpc::all() {
        for e in m.errors {
            assert!(
                huntaway_protocol::errors::RpcError::TAGS.contains(e),
                "{}: {e}",
                m.tag
            );
        }
    }
}

#[test]
fn a_method_knows_its_types() {
    use huntaway_protocol::rpc::tasks;
    assert_eq!(tasks::Get::TAG, "tasks.get");
    assert_eq!(
        tasks::Get::SCOPE,
        Some(huntaway_protocol::session::Scope::Read)
    );
    let payload: <tasks::Get as Method>::Payload =
        serde_json::from_str(r#"{"id":"HE-2"}"#).unwrap();
    assert_eq!(payload.id, "HE-2");
    let req = tasks::Request::decode("tasks.get", serde_json::json!({"id": "HE-2"}))
        .unwrap()
        .unwrap();
    assert_eq!(req.tag(), "tasks.get");
    assert!(tasks::Request::decode("projects.get", Value::Null).is_none());
    assert_eq!(rpc::board::Watch::INFO, *rpc::find("board.watch").unwrap());
    assert!(
        rpc::find("board.watch").unwrap().stream,
        "board.watch streams its messages"
    );
    assert_eq!(rpc::public::Health::SCOPE, None);
    assert!(!rpc::find("public.health").unwrap().auth);
}
