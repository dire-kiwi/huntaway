//! The methods of the contract this server doesn't serve yet (docs/plan/rust/04-milestones.md, R1.5): every method
//! of `huntaway_protocol::rpc`'s catalog that no group here registers is answered as one it serves would be up to its
//! handler (its payload decoded, its session checked), then fails with
//! `Unavailable { what: "<method> on the Rust host", reason: … }`.
//!
//! Why `Unavailable`: it is the contract's error for "something this host cannot do now" (packages/contracts/src/
//! errors.ts: no tmux, no gh, agents can't run here, a peer that needs an update), which the TS server answers for a
//! feature it can't give (`public.pair` and `hub.devices.startPairing` on a read-only rehearsal, `tasks.send` with
//! agents off), and which the web client shows as "<What>: <reason>" (apps/web/src/state/mutation.ts). A method the
//! contract doesn't have stays a `Die` ("Unknown request tag: …"), as Effect's server answers it.
//! `scripts/wire-diff.mjs` counts either as a method the Rust host doesn't serve yet.

use huntaway_protocol::envelope::Exit;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::{self, MethodInfo};
use serde_json::Value;

use super::{Registry, Reply, Server, die, fail, word};

/// Why a catalogued method isn't served.
pub const NOT_PORTED: &str =
    "the Rust host doesn't serve this yet (HE-141): use the TypeScript server for it";

/// `Unavailable` for `method` on this host.
pub fn unavailable_error(tag: &str) -> RpcError {
    RpcError::Unavailable {
        what: format!("{tag} on the Rust host"),
        reason: NOT_PORTED.to_owned(),
    }
}

/// A catalogued method this server doesn't serve: its payload decoded and its session checked as if it did, then
/// `Unavailable`.
pub fn unavailable(
    server: &Server,
    info: &MethodInfo,
    payload: &Value,
    headers: &[(String, String)],
) -> Reply {
    if let Err(why) = decode_payload(info.tag, payload) {
        return die(why);
    }
    if info.auth
        && let Some(scope) = info.scope
        && let Err(e) = server.authorize(headers, scope)
    {
        return fail(e);
    }
    fail(unavailable_error(info.tag))
}

/// Whether a reply is the `Unavailable` of a method not served.
pub fn is_unavailable(reply: &Reply, tag: &str) -> bool {
    let Reply::Exit(Exit::Failure { cause }) = reply else {
        return false;
    };
    let want = serde_json::to_value(unavailable_error(tag)).unwrap_or(Value::Null);
    cause.iter().any(|c| match c {
        huntaway_protocol::envelope::Cause::Fail { error } => *error == want,
        _ => false,
    })
}

/// Decodes `payload` as the contract's payload of `tag`, worded as Effect words a refusal.
pub fn decode_payload(tag: &str, payload: &Value) -> Result<(), String> {
    macro_rules! groups {
        ($($group:ident),* $(,)?) => {
            $(
                if let Some(decoded) = rpc::$group::Request::decode(tag, payload.clone()) {
                    return decoded.map(|_| ()).map_err(|e| word(&e, payload));
                }
            )*
        };
    }
    groups!(
        admin,
        agent_tools,
        analytics,
        approval_rules,
        asana,
        assistant,
        attachments,
        automations,
        board,
        browser,
        checkpoints,
        config_archives,
        desktop,
        devices,
        fanout,
        git,
        github_repos,
        host,
        hub,
        images,
        learning,
        learning_guide,
        link,
        pens,
        permissions,
        plugins,
        profiles,
        projects,
        public,
        push,
        settings_sync,
        spaces,
        speech,
        task_documents,
        tasks,
        telemetry,
        teleport,
        terminal,
        threads,
        tools,
        workflows,
    );
    Ok(())
}

/// Every method of the contract, in its order, and whether this server serves it: what `huntaway-rs methods` lists.
pub fn listing(registry: &Registry) -> Vec<(&'static MethodInfo, bool)> {
    rpc::all()
        .map(|m| (m, registry.get(m.tag).is_some()))
        .collect()
}
