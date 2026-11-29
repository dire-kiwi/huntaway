//! HostSettings.test.ts, ported.

use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::domain::{
    HostEffort, HostSettingsPatch, HostSettingsPatchTerminalToolsItem, PermissionMode,
};
use huntaway_store::rows::settings::{get, set};

use super::*;

fn db() -> Db {
    Db::memory(Arc::new(Events::new()))
}

fn patch(json: serde_json::Value) -> HostSettingsPatch {
    serde_json::from_value(json).unwrap()
}

fn field_of(result: Result<Settings, Fail>) -> (String, String) {
    match result {
        Err(Fail::Error(RpcError::Invalid { field, reason })) => (field, reason),
        other => panic!("expected Invalid, got {other:?}"),
    }
}

fn row(db: &Db, key: &str) -> Option<String> {
    db.read(|c| get(c, key)).unwrap()
}

#[test]
fn refuses_a_setting_of_the_wrong_type_rather_than_clearing_it_null_and_blank_clear() {
    let db = db();
    let out = update(
        &db,
        &patch(serde_json::json!({ "default_model": "haiku", "default_effort": "high" })),
    )
    .unwrap();
    assert_eq!(
        (out.default_model.as_deref(), out.default_effort),
        (Some("haiku"), Some(HostEffort::High))
    );
    for bad in [
        serde_json::json!({ "default_model": 123 }),
        serde_json::json!({ "default_permission_mode": 5 }),
        serde_json::json!({ "default_effort": ["high"] }),
        serde_json::json!({ "scratch_host": true }),
    ] {
        assert!(
            serde_json::from_value::<HostSettingsPatch>(bad.clone()).is_err(),
            "{bad}"
        );
    }
    let out = update(&db, &patch(serde_json::json!({}))).unwrap();
    assert_eq!(
        (out.default_model.as_deref(), out.default_effort),
        (Some("haiku"), Some(HostEffort::High)),
        "nothing cleared"
    );
    let out = update(
        &db,
        &patch(serde_json::json!({ "default_model": null, "default_effort": null })),
    )
    .unwrap();
    assert_eq!((out.default_model, out.default_effort), (None, None));
    let out = update(
        &db,
        &patch(serde_json::json!({ "default_model": " opus " })),
    )
    .unwrap();
    assert_eq!(out.default_model.as_deref(), Some("opus"));
    let out = update(&db, &patch(serde_json::json!({ "default_model": "  " }))).unwrap();
    assert_eq!(out.default_model, None);
    assert_eq!(row(&db, "default_model"), None, "blank deletes the row");
}

#[test]
fn checks_the_public_url_and_keeps_it_without_trailing_slashes() {
    let db = db();
    let out = update(
        &db,
        &patch(serde_json::json!({ "public_url": " https://board.example.com// " })),
    )
    .unwrap();
    assert_eq!(out.public_url.as_deref(), Some("https://board.example.com"));
    let long = format!("https://{}", "x".repeat(500));
    for bad in ["ftp://x", "board.example.com", "https://a b", long.as_str()] {
        let (field, _) = field_of(update(
            &db,
            &patch(serde_json::json!({ "public_url": bad })),
        ));
        assert_eq!(field, "public_url", "{bad}");
    }
    assert_eq!(
        update(&db, &patch(serde_json::json!({ "public_url": "" })))
            .unwrap()
            .public_url,
        None
    );
}

#[test]
fn refuses_a_scratch_host_as_no_host_is_linked_yet() {
    let db = db();
    let (field, _) = field_of(update(
        &db,
        &patch(serde_json::json!({ "scratch_host": "abc" })),
    ));
    assert_eq!(field, "scratch_host");
    assert_eq!(
        update(&db, &patch(serde_json::json!({ "scratch_host": null })))
            .unwrap()
            .scratch_host,
        None
    );
}

#[test]
fn checks_the_socks_proxy() {
    let db = db();
    let out = update(
        &db,
        &patch(serde_json::json!({ "socks_proxy": "socks5h://127.0.0.1" })),
    )
    .unwrap();
    assert_eq!(
        out.socks_proxy,
        Some(Some("socks5://127.0.0.1:1080".to_owned()))
    );
    let (field, reason) = field_of(update(
        &db,
        &patch(serde_json::json!({ "socks_proxy": "http://x" })),
    ));
    assert_eq!(
        (field.as_str(), reason.as_str()),
        (
            "socks_proxy",
            "give a SOCKS5 proxy's address, like socks5://127.0.0.1:1080"
        )
    );
    assert_eq!(
        update(&db, &patch(serde_json::json!({ "socks_proxy": " " })))
            .unwrap()
            .socks_proxy,
        Some(None)
    );
}

#[test]
fn tidies_terminal_tools_and_gives_each_a_usable_unique_id() {
    let db = db();
    let tool = |id: Option<&str>, name: &str, command: &str| HostSettingsPatchTerminalToolsItem {
        id: id.map(str::to_owned),
        name: name.into(),
        command: command.into(),
    };
    let out = update(
        &db,
        &HostSettingsPatch {
            terminal_tools: Some(vec![
                tool(Some("lg"), " lazygit ", " lazygit "),
                tool(Some("lg"), "htop", "htop"),
                tool(Some("bad id!"), "btop", "btop"),
                tool(None, "k9s", "k9s"),
            ]),
            ..patch(serde_json::json!({}))
        },
    )
    .unwrap();
    let got: Vec<(&str, &str)> = out
        .terminal_tools
        .iter()
        .map(|t| (t.name.as_str(), t.command.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("lazygit", "lazygit"),
            ("htop", "htop"),
            ("btop", "btop"),
            ("k9s", "k9s")
        ]
    );
    assert_eq!(out.terminal_tools[0].id, "lg");
    let ids: std::collections::HashSet<&str> =
        out.terminal_tools.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids.len(), 4);
    assert!(out.terminal_tools.iter().all(|t| valid_tool_id(&t.id)));
    let (_, reason) = field_of(update(
        &db,
        &patch(serde_json::json!({ "terminal_tools": [{ "name": "x", "command": " " }] })),
    ));
    assert_eq!(reason, "each terminal tool needs a name and a command");
    let out = update(&db, &patch(serde_json::json!({ "terminal_tools": [] }))).unwrap();
    assert!(out.terminal_tools.is_empty());
    // A stored list another build left unreadable reads as none.
    db.tx(|tx| set(tx, "terminal_tools", Some("{nope")))
        .unwrap();
    assert!(
        db.read(|c| host_settings(c))
            .unwrap()
            .terminal_tools
            .is_empty()
    );
}

#[tokio::test]
async fn keeps_the_switches_and_emits_settings_changed_with_all_of_them() {
    let db = db();
    let mut watch = db.events().watch(None);
    let out = update(
        &db,
        &patch(serde_json::json!({ "release_prereleases": true, "settings_sync": true, "default_permission_mode": "acceptEdits" })),
    )
    .unwrap();
    assert_eq!(
        (
            out.release_prereleases,
            out.settings_sync,
            out.default_permission_mode
        ),
        (true, true, Some(PermissionMode::AcceptEdits))
    );
    let event = watch.live.recv().await.unwrap();
    assert_eq!(event.kind(), "settings_changed");
    assert_eq!(event.0["settings"], serde_json::to_value(&out).unwrap());
    let out = update(
        &db,
        &patch(serde_json::json!({ "release_prereleases": false })),
    )
    .unwrap();
    assert!(!out.release_prereleases);
    assert_eq!(row(&db, "release_prereleases"), None);
}

#[test]
fn keeps_the_experiments_switched_on_each_as_its_own_row_all_off_at_first() {
    let db = db();
    assert_eq!(
        db.read(|c| host_settings(c)).unwrap().experiments,
        Some(vec![])
    );
    let out = update(
        &db,
        &patch(serde_json::json!({ "experiments": ["fold_turns"] })),
    )
    .unwrap();
    assert_eq!(out.experiments, Some(vec!["fold_turns".to_owned()]));
    assert_eq!(row(&db, "experiment_fold_turns").as_deref(), Some("true"));
    // A patch without the list leaves them; an empty list switches them all off.
    let out = update(&db, &patch(serde_json::json!({ "default_model": "opus" }))).unwrap();
    assert_eq!(out.experiments, Some(vec!["fold_turns".to_owned()]));
    assert_eq!(
        update(&db, &patch(serde_json::json!({ "experiments": [] })))
            .unwrap()
            .experiments,
        Some(vec![])
    );
    assert_eq!(row(&db, "experiment_fold_turns"), None);
    // A row for an experiment this build doesn't have is ignored.
    db.tx(|tx| set(tx, "experiment_gone", Some("true")))
        .unwrap();
    assert_eq!(
        db.read(|c| host_settings(c)).unwrap().experiments,
        Some(vec![])
    );
}

#[test]
fn the_role_is_kept_only_when_it_is_access() {
    let db = db();
    let out = update(&db, &patch(serde_json::json!({ "role": "access" }))).unwrap();
    assert_eq!(out.role, Some(HostRole::Access));
    assert_eq!(row(&db, "host_role").as_deref(), Some("access"));
    let out = update(
        &db,
        &patch(serde_json::json!({ "role": "projects", "settings_sync": false })),
    )
    .unwrap();
    assert_eq!(
        (out.role, out.settings_sync),
        (Some(HostRole::Projects), false)
    );
    assert_eq!(row(&db, "host_role"), None);
    assert_eq!(row(&db, "settings_sync").as_deref(), Some("false"));
}
