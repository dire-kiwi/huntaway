//! A read-only server's RPC (apps/server/src/ReadOnlyMain.ts, rpc/readOnly.ts, rpc/AuthLive.ts's `AuthReadOnly`;
//! docs/plan/06-server.md, A read-only server; R9.4): what a rehearsal folder (`import.json` with `rehearsal: true`) is
//! served by. It reads; it changes nothing. Held at three places here, as in the TypeScript:
//!
//! 1. Sessions ([`authorize`]): the board token gives `read` and no other scope, so every change is `Forbidden`; the
//!    hub token and a hub's sealed sessions are `Unauthorized`.
//! 2. Handlers ([`route`]): every RPC that is not a read, and every RPC of a group with no read (admin, desktop, links,
//!    settings sync, telemetry, terminals, tools, Spaces, config archives), dies with `RefusedOnReadOnly` without
//!    acting, should it get past (1); `public.*`, `hub.hosts.*`, `hub.devices.*`, `speech.*` and the learning guide
//!    have read-only handlers of their own; the other reads are the board's handlers.
//! 3. Nothing is started: the composition root (`main.rs`, `serve_read_only`) builds the areas but none of their
//!    loops, the reactor, recovery, MCP, the hooks, webhooks, links, updates or telemetry export.
//!
//! Not held as the TypeScript holds it: its spawner narrowed to reading git (`ReadOnlySpawner`) and its refusing HTTP
//! client. The Rust server's areas spawn and fetch through their own crates; on a rehearsal only reads run, and no
//! loop does, so what they run is the board's reads' git (docs/plan/rust/05-risks-and-open.md).

use huntaway_protocol::envelope::header;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::MethodInfo;
use huntaway_protocol::session::{Scope, Session, bearer};
use serde_json::Value;

use super::{Reply, Server, fail, success};

/// The groups a read-only server serves (`ReadOnlyServed`): the board's, but the browser's, plugins' and teleport's.
const SERVED: &[&str] = &[
    "PublicRpcs",
    "HostRpcGroup",
    "HubHostRpcs",
    "DeviceRpcs",
    "LinkRpcs",
    "SettingsSyncRpcs",
    "AdminRpcs",
    "ToolRpcs",
    "ProfileRpcs",
    "ConfigRpcs",
    "ProjectRpcs",
    "TaskRpcs",
    "BoardRpcs",
    "PenRpcs",
    "AttachmentRpcs",
    "ApprovalRulesRpcs",
    "ThreadRpcs",
    "PermissionRpcs",
    "CheckpointRpcs",
    "GitRpcs",
    "TerminalRpcs",
    "AsanaRpcs",
    "ConfigArchiveRpcs",
    "FanoutRpcs",
    "GithubRepoRpcs",
    "DesktopRpcs",
    "SpacesRpcs",
    "AgentToolsRpcs",
    "TelemetryRpcs",
    "AnalyticsRpcs",
    "PushRpcs",
    "TaskDocumentRpcs",
    "AutomationRpcs",
    "AssistantRpcs",
    "WorkflowRpcs",
    "SpeechRpcs",
    "LearningRpcs",
    "GuideRpcs",
    "ImageRpcs",
];

/// The served groups with no read handler: every one of their RPCs is refused.
const REFUSED: &[&str] = &[
    "LinkRpcs",
    "SettingsSyncRpcs",
    "AdminRpcs",
    "ToolRpcs",
    "TerminalRpcs",
    "ConfigArchiveRpcs",
    "DesktopRpcs",
    "SpacesRpcs",
    "TelemetryRpcs",
];

/// How a read-only server takes a method.
pub enum Route {
    /// Not in its groups: an unknown tag.
    Unknown,
    /// The board's own handler.
    Board,
    /// Dies without acting (`RefusedOnReadOnly`).
    Refused(&'static str),
    /// A read-only answer of its own.
    Own(fn(&Server, &Value) -> Reply),
}

/// What a refused handler dies with: `RefusedOnReadOnly`, as the TypeScript's defect is encoded.
pub fn refused(rpc: &str) -> Reply {
    Reply::Exit(huntaway_protocol::envelope::Exit::Failure {
        cause: vec![huntaway_protocol::envelope::Cause::Die {
            defect: serde_json::json!({
                "name": "RefusedOnReadOnly",
                "message": format!("RefusedOnReadOnly: {{ \"rpc\": \"{rpc}\" }}"),
            }),
        }],
    })
}

/// The route of `info` on a read-only server.
pub fn route(info: &MethodInfo) -> Route {
    if !SERVED.contains(&info.group) {
        return Route::Unknown;
    }
    let tag = info.tag;
    // Every RPC that isn't a read dies, whatever handler its group has (`refuseChanges` is laid over them all).
    if info.scope.is_some_and(|s| s != Scope::Read) {
        return Route::Refused(tag);
    }
    match tag {
        "public.openToken" => {
            return Route::Own(|_, _| fail(RpcError::not_found("route", "public.openToken")));
        }
        "public.pair" => {
            return Route::Own(|_, _| {
                fail(RpcError::Unavailable {
                    what: "pairing".into(),
                    reason: "a read-only rehearsal pairs no device".into(),
                })
            });
        }
        "hub.hosts.openRelay" => {
            return Route::Own(|_, payload| {
                let id = payload.get("host_id").and_then(Value::as_str).unwrap_or("");
                fail(RpcError::invalid(
                    "host_id",
                    format!("a read-only rehearsal reaches no other host ({id})"),
                ))
            });
        }
        "hub.hosts.watch" | "hub.hosts.list" => return Route::Board,
        "hub.devices.list" => {
            return Route::Own(|_, _| {
                success(serde_json::json!({ "devices": [], "pairing": null, "current": null }))
            });
        }
        "hub.devices.startPairing" => {
            return Route::Own(|_, _| {
                fail(RpcError::Unavailable {
                    what: "pairing".into(),
                    reason: "a read-only rehearsal pairs no device".into(),
                })
            });
        }
        "hub.devices.unpair" => {
            return Route::Own(|_, _| {
                fail(RpcError::invalid(
                    "session",
                    "a read-only rehearsal has no paired device",
                ))
            });
        }
        "speech.status" => {
            return Route::Own(|_, _| {
                success(serde_json::json!({
                    "unsupported": "a read-only server doesn't transcribe",
                    "models": [], "active": null, "downloading": null, "failed": null,
                }))
            });
        }
        _ => {}
    }
    if info.group == "GuideRpcs" {
        return Route::Own(|_, _| {
            fail(RpcError::Unavailable {
                what: "learning".into(),
                reason: "Learning is an experiment: switch it on in Settings → Experiments".into(),
            })
        });
    }
    if info.scope.is_none() {
        return Route::Board;
    }
    let group_of = |prefix: &'static str| prefix;
    if tag.starts_with("hub.hosts.") {
        return Route::Refused(group_of("hub.hosts"));
    }
    if tag.starts_with("hub.devices.") {
        return Route::Refused(group_of("hub.devices"));
    }
    if tag.starts_with("speech.") {
        return Route::Refused(group_of("speech"));
    }
    if REFUSED.contains(&info.group) || info.scope != Some(Scope::Read) {
        return Route::Refused(tag);
    }
    Route::Board
}

/// `Auth` on a read-only server (`AuthReadOnly`): the board token, narrowed to `read`.
pub fn authorize(
    server: &Server,
    headers: &[(String, String)],
    scope: Scope,
) -> Result<Session, RpcError> {
    if header(headers, "x-huntaway-link").is_some()
        || header(headers, "x-huntaway-session").is_some()
    {
        return Err(RpcError::Unauthorized {});
    }
    let authorization = header(headers, "authorization");
    let given = bearer(authorization.as_deref()).ok_or(RpcError::Unauthorized {})?;
    if !server.identity.is_board_token(given) {
        return Err(RpcError::Unauthorized {});
    }
    if scope == Scope::Read {
        Ok(Session {
            kind: huntaway_protocol::session::SessionKind::Board,
            scopes: vec![Scope::Read],
            device_id: None,
            via_link: None,
        })
    } else {
        Err(RpcError::forbidden(scope.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ReadOnlyMain.test.ts's "a change that got past Auth meets a handler that dies without acting": every RPC that
    /// isn't a read is refused by its route, whatever the session; the reads of groups with reads reach the board's
    /// handlers or a read-only one of their own.
    #[test]
    fn a_change_that_got_past_auth_meets_a_handler_that_dies_without_acting() {
        let mut changes = 0;
        for m in huntaway_protocol::rpc::all() {
            match (m.scope, route(m)) {
                (_, Route::Unknown) => assert!(!SERVED.contains(&m.group), "{}", m.tag),
                (Some(Scope::Read), Route::Refused(_)) => assert!(
                    REFUSED.contains(&m.group)
                        || m.tag.starts_with("hub.")
                        || m.tag.starts_with("speech."),
                    "{} is a read of a group with reads",
                    m.tag
                ),
                (Some(Scope::Read) | None, _) => {}
                (Some(_), Route::Refused(_)) => changes += 1,
                (Some(_), _) => panic!("{} changes and isn't refused", m.tag),
            }
        }
        assert!(changes > 100, "{changes}");
    }

    #[test]
    fn its_session_is_the_board_tokens_narrowed_to_read() {
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let config = huntaway_platform::config::ServerConfig::test(dir.path());
        let data = huntaway_store::datadir::DataDir::open(dir.path()).unwrap();
        let identity = huntaway_platform::identity::Identity::load(&data, &config).unwrap();
        let events = Arc::new(huntaway_platform::events::Events::new());
        let (db, _) =
            huntaway_platform::db::Db::open(&data, events.clone(), false, &mut |_| {}).unwrap();
        let db = Arc::new(db);
        let record = huntaway_store::datadir::files::ImportRecord {
            from: "/old".into(),
            at: "2026-11-12T01:02:03.000Z".into(),
            old_host_id: None,
            rehearsal: true,
            database: "huntaway-2.db".into(),
        };
        let board = crate::board::Board::new(db.clone(), None);
        let server = Server::new_with(config, identity, db, board, events, Some(record));
        let bearer = |t: &str| vec![("authorization".to_owned(), format!("Bearer {t}"))];
        let token = server.identity.token.clone();
        assert!(authorize(&server, &bearer(&token), Scope::Read).is_ok());
        assert_eq!(
            authorize(&server, &bearer(&token), Scope::Operate).unwrap_err(),
            RpcError::forbidden("operate")
        );
        assert_eq!(
            authorize(&server, &bearer("nope"), Scope::Read).unwrap_err(),
            RpcError::Unauthorized {}
        );
        let hub = server.identity.hub_token.clone();
        assert_eq!(
            authorize(&server, &bearer(&hub), Scope::Link).unwrap_err(),
            RpcError::Unauthorized {}
        );
        let mut sealed = bearer(&token);
        sealed.push(("x-huntaway-link".into(), "x".into()));
        assert_eq!(
            authorize(&server, &sealed, Scope::Read).unwrap_err(),
            RpcError::Unauthorized {}
        );
        let info = server.about.info(None);
        assert_eq!(
            (info.read_only, info.agents, info.capabilities.clone()),
            (true, false, vec!["read_only".to_owned()])
        );
        assert_eq!(info.rehearsal.unwrap().from, "/old");
    }
}
