//! The wire objects the tests build (packages/client/test/fixtures.ts): each the demo board's own (rust/ui's fixture,
//! captured from the TS server), with the test fixtures' ids and names, and the fields a test gives on top.

use std::sync::OnceLock;

use serde_json::{Value, json};

const DEMO: &str = include_str!("../../../ui/fixtures/demo-board.json");

fn demo() -> &'static Value {
    static DEMO_SNAPSHOT: OnceLock<Value> = OnceLock::new();
    DEMO_SNAPSHOT.get_or_init(|| serde_json::from_str::<Value>(DEMO).unwrap()["snapshot"].clone())
}

/// `base` with every field of `over` set on it.
pub fn with(mut base: Value, over: Value) -> Value {
    if let (Some(b), Value::Object(o)) = (base.as_object_mut(), over) {
        for (k, v) in o {
            b.insert(k, v);
        }
    }
    base
}

pub const AT: &str = "2026-11-01T09:00:00.000Z";

pub fn profile(over: Value) -> Value {
    let base = with(
        demo()["profiles"][0].clone(),
        json!({"id": "profile-1", "name": "Default", "claude_config_ids": ["config-1"], "created_at": AT}),
    );
    with(base, over)
}

pub fn config(over: Value) -> Value {
    let base = with(
        demo()["configs"][0].clone(),
        json!({"id": "config-1", "name": "Claude", "created_at": AT}),
    );
    with(base, over)
}

pub fn project(over: Value) -> Value {
    let base = with(
        demo()["projects"][0].clone(),
        json!({"id": "project-1", "profile_id": "profile-1", "name": "Demo", "key": "DEMO", "archived_at": null, "setup_task_id": null, "created_at": AT, "updated_at": AT}),
    );
    with(base, over)
}

pub fn task(over: Value) -> Value {
    let first = demo()["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"] == "task" && t["task_type"].is_null() && t["parent_id"].is_null())
        .unwrap()
        .clone();
    let base = with(
        first,
        json!({
            "id": "task-1", "profile_id": "profile-1", "project_id": "project-1", "number": 1, "key": "DEMO-1",
            "title": "A task", "status": "todo", "position": 1, "starred": false, "remind_at": null, "reminder": null,
            "pen_id": null, "fanout_id": null, "running": false, "claude_config_id": null, "done_at": null,
            "resolution": null, "created_at": AT, "updated_at": AT, "last_activity_at": AT,
        }),
    );
    with(base, over)
}

pub fn pen(over: Value) -> Value {
    with(
        json!({
            "id": "pen-1", "profile_id": "profile-1", "name": "Pen", "position": 1, "active": true, "thread_id": null,
            "color": "blue", "created_at": AT, "updated_at": AT, "task_count": 0,
        }),
        over,
    )
}

pub fn usage(over: Value) -> Value {
    with(
        json!({
            "config_id": "config-1", "limits": [], "plan": null, "updated_at": null, "error": null, "out_until": null,
            "accounts": null,
        }),
        over,
    )
}

pub fn settings(over: Value) -> Value {
    with(demo()["settings"].clone(), over)
}

pub fn snapshot(over: Value) -> Value {
    with(
        json!({
            "type": "snapshot", "seq": 1, "profiles": [profile(json!({}))], "configs": [config(json!({}))],
            "projects": [project(json!({}))], "archived_projects": [], "tasks": [task(json!({}))], "pens": [],
            "settings": settings(json!({})), "usage": [], "approvals": [],
        }),
        over,
    )
}

/// `host.info` of the fake host `host`.
pub fn info(host: &str, over: Value) -> Value {
    with(
        json!({
            "host_id": host, "host_name": format!("{host}'s machine"), "build_id": "test", "version": "0.0.0-test",
            "protocol": huntaway_protocol::host::PROTOCOL, "capabilities": [], "read_only": false, "commit": null,
            "updates_from": null, "agents": true, "agent_clis": [], "data_dir": "/tmp/x", "hostname": host,
            "home": null,
        }),
        over,
    )
}

/// The hub's entry for `host` (`hub.hosts.watch`).
pub fn host_entry(host: &str, over: Value) -> Value {
    with(
        json!({
            "id": host, "name": format!("{host} link"), "local": false, "connected": true, "mode": "outbound",
            "agents": true, "url": format!("http://{host}"), "version": "0.0.0-test",
            "protocol": huntaway_protocol::host::PROTOCOL, "capabilities": [], "commit": null, "updates_from": null,
            "last_seen": null, "last_message_at": null, "uplink": false, "status": "connected",
        }),
        over,
    )
}
